//! Real mDNS/Bonjour service advertisement for the Remote/Stage/Controller/OutputStream
//! servers, ported directly from the real app's `src/electron/data/bonjour.ts`.
//!
//! On macOS specifically, pure-Rust/pure-JS mDNS libraries that send raw mDNS packets
//! (including host/A records) get flagged by `mDNSResponder` as a hostname conflict and
//! it renames the Mac - confirmed by reading `bonjour.ts`'s own comment explaining this
//! exact failure mode, not an assumption. The real app's fix is to shell out to the
//! native `dns-sd` command instead of using a JS mDNS library on macOS (it still uses
//! `bonjour-service`, a pure-JS implementation, on other platforms). This port follows
//! the same macOS path - `dns-sd -R <name> _freeshow._udp local <port> ip=<ip>
//! ips=<ips>`, the exact invocation `bonjour.ts`'s `publishViaDnsSd` uses. Non-macOS
//! (where the real app's `bonjour-service` fallback would apply) is out of scope here -
//! this is a macOS dev machine, and a full pure-Rust mDNS responder is separate, larger
//! scope than porting the mechanism this machine actually uses.

use std::net::IpAddr;
use std::process::{Child, Command, Stdio};

/// This machine's real, non-loopback LAN-facing IPv4 address - the same "UDP connect to
/// a public address, then read back the local socket address the OS picked" trick
/// `proworship-app`'s own `local_lan_addresses` already uses, rather than porting the real
/// `getLocalIPs()`'s full network-interface enumeration (that function's actual job -
/// finding the one address a phone on the LAN would use to reach this machine - is
/// already satisfied by the simpler technique).
pub fn local_ip() -> Option<IpAddr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("8.8.8.8:80").ok()?;
    socket.local_addr().ok().map(|a| a.ip())
}

/// Spawns the real `dns-sd -R <name> _freeshow._udp local <port> ip=<ip> ips=<ip>`
/// command, advertising `name` (e.g. `"REMOTE"`) on `port` over mDNS - mirroring the real
/// `uniqueName = freeshow-${name}-${instanceID}` convention (`instanceID` here is this
/// process's pid, in place of the real app's random hex, so repeated runs don't need
/// shared state to stay unique) so a phone's Bonjour browser sees a `freeshow-REMOTE-*`
/// service the same way it would from the real app. Returns `None` - never panics - if
/// `dns-sd` isn't on `PATH` (e.g. non-macOS) or no LAN address could be found; mDNS is a
/// discovery nice-to-have, not something a missing OS utility should bring the server
/// down over.
pub fn publish(name: &str, port: u16) -> Option<Child> {
    let ip = local_ip()?;
    let unique_name = format!("freeshow-{name}-{:x}", std::process::id());
    Command::new("dns-sd")
        .args([
            "-R",
            &unique_name,
            "_freeshow._udp",
            "local",
            &port.to_string(),
            &format!("ip={ip}"),
            &format!("ips={ip}"),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()
}

/// Stops advertising. Sends `SIGTERM` (via the real `kill` utility, the same
/// shell-out-rather-than-add-a-dependency approach `publish` already takes) rather than
/// `Child::kill`'s hardcoded `SIGKILL`, matching the real app's own `proc.kill("SIGTERM")`
/// in `unpublishPorts` - giving `dns-sd` a chance to send mDNS goodbye packets instead of
/// just vanishing from the network's cache until its TTL expires.
#[cfg(unix)]
pub fn unpublish(mut child: Child) {
    let pid = child.id().to_string();
    let _ = Command::new("kill").args(["-TERM", &pid]).status();
    let _ = child.wait();
}

#[cfg(not(unix))]
pub fn unpublish(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_ip_returns_a_real_non_loopback_address_or_none_without_panicking() {
        if let Some(ip) = local_ip() {
            assert!(
                !ip.is_loopback(),
                "a LAN-facing address must not be loopback, got {ip}"
            );
        }
    }

    /// Real end-to-end verification, not a mock: spawns the actual `dns-sd` binary,
    /// confirms via a real `ps` lookup that the process genuinely exists under that pid,
    /// then unpublishes and confirms via `ps` again that it's actually gone - not just
    /// that `Option` was `Some`/`None`.
    #[test]
    #[cfg(target_os = "macos")]
    fn publish_spawns_a_real_dns_sd_process_and_unpublish_actually_stops_it() {
        let Some(child) = publish("TEST", 59510) else {
            eprintln!(
                "skipping: no LAN address available or dns-sd not on PATH in this environment"
            );
            return;
        };
        let pid = child.id();

        std::thread::sleep(std::time::Duration::from_millis(200));
        let ps = std::process::Command::new("ps")
            .args(["-p", &pid.to_string()])
            .output()
            .expect("run real ps");
        assert!(
            String::from_utf8_lossy(&ps.stdout).contains(&pid.to_string()),
            "expected a real dns-sd process with pid {pid} to exist after publish"
        );

        unpublish(child);
        std::thread::sleep(std::time::Duration::from_millis(200));
        let ps_after = std::process::Command::new("ps")
            .args(["-p", &pid.to_string()])
            .output()
            .expect("run real ps");
        assert!(
            !String::from_utf8_lossy(&ps_after.stdout).contains(&pid.to_string()),
            "expected the real dns-sd process to be gone after unpublish"
        );
    }
}
