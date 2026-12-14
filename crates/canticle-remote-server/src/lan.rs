//! The addresses a phone on the same network can use to reach this computer.
//!
//! The old approach asked the OS which local address it would use to reach the internet
//! (a UDP "connect" to a public address). On an isolated church Wi-Fi with no internet
//! route that returns nothing, and on a machine with Docker, a VPN or a virtual switch it
//! can return an address no phone can reach. Instead this lists every interface, keeps
//! the private IPv4 addresses that are up, and puts Wi-Fi and Ethernet before virtual
//! adapters. The route-based answer is only used to order otherwise equal choices.

use std::net::{IpAddr, Ipv4Addr};

/// One IPv4 address on a local interface, as the ranking sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub name: String,
    pub ip: Ipv4Addr,
    pub up: bool,
    pub point_to_point: bool,
}

/// How likely an interface is to be on the same network as the phones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    /// Wi-Fi or wired Ethernet by its usual name on macOS, Linux or Windows.
    Physical,
    /// A name this list does not recognise; usually still a real adapter.
    Other,
    /// Docker, VM, VPN, WSL and similar adapters no phone can reach.
    Virtual,
}

const VIRTUAL_PREFIXES: &[&str] = &[
    "docker",
    "br-",
    "veth",
    "virbr",
    "vmnet",
    "vboxnet",
    "vnic",
    "utun",
    "tun",
    "tap",
    "tailscale",
    "zt",
    "wg",
    "awdl",
    "llw",
    "anpi",
    "bridge",
    "lxc",
    "lxd",
    "cni",
    "flannel",
    "podman",
    "ppp",
];

const VIRTUAL_WORDS: &[&str] = &[
    "vethernet",
    "virtual",
    "vmware",
    "virtualbox",
    "hyper-v",
    "wsl",
    "vpn",
    "tailscale",
    "zerotier",
    "wireguard",
    "openvpn",
    "tap-windows",
    "npcap",
    "loopback",
    "bluetooth",
    "docker",
];

const PHYSICAL_PREFIXES: &[&str] = &["en", "eth", "wl", "wlan", "wlp", "enp", "eno", "ens"];
const PHYSICAL_WORDS: &[&str] = &[
    "wi-fi",
    "wifi",
    "wlan",
    "wireless",
    "ethernet",
    "local area connection",
];

fn kind(name: &str, point_to_point: bool) -> Kind {
    let lower = name.to_ascii_lowercase();
    if point_to_point
        || VIRTUAL_WORDS.iter().any(|w| lower.contains(w))
        || VIRTUAL_PREFIXES.iter().any(|p| lower.starts_with(p))
    {
        Kind::Virtual
    } else if PHYSICAL_WORDS.iter().any(|w| lower.contains(w))
        || PHYSICAL_PREFIXES.iter().any(|p| lower.starts_with(p))
    {
        Kind::Physical
    } else {
        Kind::Other
    }
}

/// RFC 1918 private ranges: the addresses a church or home router hands out.
fn is_private_lan(ip: Ipv4Addr) -> bool {
    ip.is_private() && !ip.is_loopback() && !ip.is_link_local()
}

/// Order usable addresses best first. Only private IPv4 addresses on interfaces that are
/// up are kept. Virtual adapters are dropped when any other choice exists, and listed
/// last otherwise. `route_hint` (the address the OS would use for the internet, if any)
/// goes first among equally good choices.
pub fn rank(candidates: &[Candidate], route_hint: Option<Ipv4Addr>) -> Vec<Ipv4Addr> {
    let mut usable: Vec<(Kind, bool, &str, Ipv4Addr)> = candidates
        .iter()
        .filter(|c| c.up && is_private_lan(c.ip))
        .map(|c| {
            (
                kind(&c.name, c.point_to_point),
                Some(c.ip) != route_hint,
                c.name.as_str(),
                c.ip,
            )
        })
        .collect();
    if usable.iter().any(|(k, ..)| *k != Kind::Virtual) {
        usable.retain(|(k, ..)| *k != Kind::Virtual);
    }
    usable.sort();
    let mut out: Vec<Ipv4Addr> = Vec::new();
    for (.., ip) in usable {
        if !out.contains(&ip) {
            out.push(ip);
        }
    }
    out
}

/// This computer's LAN addresses for the phone Remote, best first. Empty when none are
/// found (no network, or only public or link-local addresses). Never sends a packet.
pub fn lan_addresses() -> Vec<IpAddr> {
    let candidates: Vec<Candidate> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|iface| match iface.ip() {
            IpAddr::V4(ip) => Some(Candidate {
                up: iface.is_oper_up() || iface.oper_status == if_addrs::IfOperStatus::Unknown,
                point_to_point: iface.is_p2p(),
                name: iface.name,
                ip,
            }),
            IpAddr::V6(_) => None,
        })
        .collect();
    rank(&candidates, route_hint())
        .into_iter()
        .map(IpAddr::V4)
        .collect()
}

/// The local address the OS would pick for an internet route. A UDP "connect" sends
/// nothing; on a network with no default route it simply fails.
fn route_hint() -> Option<Ipv4Addr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("8.8.8.8:80").ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) => Some(ip),
        IpAddr::V6(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(name: &str, ip: [u8; 4]) -> Candidate {
        Candidate {
            name: name.into(),
            ip: Ipv4Addr::from(ip),
            up: true,
            point_to_point: false,
        }
    }

    #[test]
    fn wifi_and_ethernet_come_before_virtual_adapters_which_are_dropped() {
        let list = [
            c("docker0", [172, 17, 0, 1]),
            c("vEthernet (WSL)", [172, 29, 64, 1]),
            c("lo", [127, 0, 0, 1]),
            c("utun3", [10, 8, 0, 2]),
            c("Wi-Fi", [192, 168, 1, 23]),
            c("Ethernet", [10, 0, 0, 5]),
            c("vmnet8", [192, 168, 56, 1]),
        ];
        assert_eq!(
            rank(&list, None),
            vec![Ipv4Addr::new(10, 0, 0, 5), Ipv4Addr::new(192, 168, 1, 23)]
        );
    }

    #[test]
    fn works_on_an_isolated_network_with_no_internet_route() {
        let list = [c("wlp2s0", [192, 168, 50, 10]), c("lo", [127, 0, 0, 1])];
        assert_eq!(rank(&list, None), vec![Ipv4Addr::new(192, 168, 50, 10)]);
    }

    #[test]
    fn the_route_address_goes_first_among_equals() {
        let list = [c("en0", [192, 168, 1, 23]), c("en7", [10, 0, 0, 5])];
        assert_eq!(
            rank(&list, Some(Ipv4Addr::new(192, 168, 1, 23))),
            vec![Ipv4Addr::new(192, 168, 1, 23), Ipv4Addr::new(10, 0, 0, 5)]
        );
    }

    #[test]
    fn skips_down_public_link_local_and_point_to_point_addresses() {
        let mut down = c("eth1", [192, 168, 9, 9]);
        down.up = false;
        let mut p2p = c("eth2", [10, 20, 0, 1]);
        p2p.point_to_point = true;
        let list = [
            down,
            p2p,
            c("eth0", [203, 0, 113, 7]),
            c("Ethernet 2", [169, 254, 3, 4]),
            c("Wi-Fi", [172, 16, 4, 2]),
        ];
        assert_eq!(rank(&list, None), vec![Ipv4Addr::new(172, 16, 4, 2)]);
    }

    #[test]
    fn a_virtual_only_machine_still_lists_something() {
        let list = [c("docker0", [172, 17, 0, 1])];
        assert_eq!(rank(&list, None), vec![Ipv4Addr::new(172, 17, 0, 1)]);
    }

    #[test]
    fn lan_addresses_reads_real_interfaces_without_panicking() {
        for ip in lan_addresses() {
            assert!(!ip.is_loopback());
        }
    }
}
