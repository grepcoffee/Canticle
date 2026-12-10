//! OSC (Open Sound Control) send/receive over UDP, matching the real app's
//! `/freeshow/*` message convention (`src/electron/utils/api.ts`'s `osc-js` usage).

use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::Duration;

pub struct OscReceiver {
    socket: UdpSocket,
}

impl OscReceiver {
    pub fn bind(addr: &str) -> anyhow::Result<Self> {
        let socket = UdpSocket::bind(addr)?;
        Ok(Self { socket })
    }

    pub fn local_addr(&self) -> anyhow::Result<std::net::SocketAddr> {
        Ok(self.socket.local_addr()?)
    }

    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> anyhow::Result<()> {
        self.socket.set_read_timeout(timeout)?;
        Ok(())
    }

    /// Blocks (up to the configured read timeout) for one incoming OSC packet and
    /// decodes it.
    pub fn recv(&self) -> anyhow::Result<rosc::OscPacket> {
        let mut buf = [0u8; 4096];
        let (len, _from) = self.socket.recv_from(&mut buf)?;
        Ok(rosc::decoder::decode_udp(&buf[..len])?.1)
    }
}

pub fn send_message(target_addr: &str, addr: &str, args: Vec<rosc::OscType>) -> anyhow::Result<()> {
    let packet = rosc::OscPacket::Message(rosc::OscMessage {
        addr: addr.to_string(),
        args,
    });
    let encoded = rosc::encoder::encode(&packet)?;
    let target = pick_target(target_addr.to_socket_addrs()?)
        .ok_or_else(|| anyhow::anyhow!("{target_addr} did not resolve to an address"))?;
    let unspecified: SocketAddr = if target.is_ipv4() {
        (Ipv4Addr::UNSPECIFIED, 0).into()
    } else {
        (Ipv6Addr::UNSPECIFIED, 0).into()
    };
    let socket = UdpSocket::bind(unspecified)?;
    socket.send_to(&encoded, target)?;
    Ok(())
}

/// The one address a datagram goes to. UDP gets no refusal to fall back on, and sending
/// to every address could fire a cue twice at a dual-stack listener, so pick one:
/// IPv4 first, since OSC receivers commonly listen on IPv4 only and `localhost` (or an
/// mDNS name) may resolve to `::1`/`fe80::` before `127.0.0.1`.
fn pick_target(addresses: impl IntoIterator<Item = SocketAddr>) -> Option<SocketAddr> {
    let addresses: Vec<_> = addresses.into_iter().collect();
    addresses
        .iter()
        .find(|address| address.is_ipv4())
        .or(addresses.first())
        .copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sends_and_receives_a_real_osc_message_over_udp() {
        let receiver = OscReceiver::bind("127.0.0.1:0").expect("bind receiver");
        receiver
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let addr = receiver.local_addr().unwrap();

        send_message(
            &addr.to_string(),
            "/freeshow/slide/next",
            vec![rosc::OscType::Int(1)],
        )
        .expect("send");

        let packet = receiver.recv().expect("receive within timeout");
        match packet {
            rosc::OscPacket::Message(msg) => {
                assert_eq!(msg.addr, "/freeshow/slide/next");
                assert_eq!(msg.args, vec![rosc::OscType::Int(1)]);
            }
            other => panic!("expected a Message packet, got {other:?}"),
        }
    }

    #[test]
    fn prefers_ipv4_whatever_order_the_resolver_returns() {
        let v4: SocketAddr = "127.0.0.1:7000".parse().unwrap();
        let v6: SocketAddr = "[::1]:7000".parse().unwrap();
        assert_eq!(pick_target([v6, v4]), Some(v4));
        assert_eq!(pick_target([v4, v6]), Some(v4));
        assert_eq!(pick_target([v6]), Some(v6));
        assert_eq!(pick_target([]), None);
    }

    #[test]
    fn localhost_reaches_an_ipv4_listener() {
        let receiver = OscReceiver::bind("127.0.0.1:0").expect("bind receiver");
        receiver
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let port = receiver.local_addr().unwrap().port();
        send_message(
            &format!("localhost:{port}"),
            "/x",
            vec![rosc::OscType::Int(1)],
        )
        .expect("send");
        receiver.recv().expect("receive within timeout");
    }

    #[test]
    fn sends_to_an_ipv6_only_target() {
        // Hosts without IPv6 loopback can't run this.
        let Ok(receiver) = OscReceiver::bind("[::1]:0") else {
            return;
        };
        receiver
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let addr = receiver.local_addr().unwrap();
        send_message(&addr.to_string(), "/x", vec![rosc::OscType::Int(1)]).expect("send");
        receiver.recv().expect("receive within timeout");
    }
}
