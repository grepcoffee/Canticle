//! OSC (Open Sound Control) send/receive over UDP, matching the real app's
//! `/freeshow/*` message convention (`src/electron/utils/api.ts`'s `osc-js` usage).

use std::net::UdpSocket;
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
    let packet = rosc::OscPacket::Message(rosc::OscMessage { addr: addr.to_string(), args });
    let encoded = rosc::encoder::encode(&packet)?;
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.send_to(&encoded, target_addr)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sends_and_receives_a_real_osc_message_over_udp() {
        let receiver = OscReceiver::bind("127.0.0.1:0").expect("bind receiver");
        receiver.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let addr = receiver.local_addr().unwrap();

        send_message(&addr.to_string(), "/freeshow/slide/next", vec![rosc::OscType::Int(1)]).expect("send");

        let packet = receiver.recv().expect("receive within timeout");
        match packet {
            rosc::OscPacket::Message(msg) => {
                assert_eq!(msg.addr, "/freeshow/slide/next");
                assert_eq!(msg.args, vec![rosc::OscType::Int(1)]);
            }
            other => panic!("expected a Message packet, got {other:?}"),
        }
    }
}
