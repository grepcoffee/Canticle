//! TCP connects that answer as quickly on Windows as on macOS and Linux.
//!
//! On Windows a connection to a closed port is not refused at once: the stack treats the
//! peer's reset like a lost SYN and tries again, so `connect` reports "refused" only after
//! about two seconds, or "timed out" if the caller's timeout is shorter. For loopback, where
//! nothing can be lost on the way, Canticle switches those retries off (Microsoft's
//! documented `SIO_TCP_INITIAL_RTO` with `TCP_INITIAL_RTO_NO_SYN_RETRANSMISSIONS`), so a
//! closed port is refused in milliseconds. Connections to other computers keep Windows'
//! retries: a Wi-Fi network does drop packets.

use std::io::{self, ErrorKind};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

/// Open a TCP connection to `address`, waiting at most `timeout`.
pub(crate) fn connect(address: &SocketAddr, timeout: Duration) -> io::Result<TcpStream> {
    refuse_self_connect(open(address, timeout)?)
}

/// A connect to a closed port on this computer can succeed by connecting to itself: the
/// system may give the connecting socket the very port it is calling, and TCP then joins
/// the two ends of that one socket. Nothing is listening, so report it as refused.
fn refuse_self_connect(stream: TcpStream) -> io::Result<TcpStream> {
    if stream.local_addr()? == stream.peer_addr()? {
        return Err(io::Error::new(
            ErrorKind::ConnectionRefused,
            "nothing is listening (the connection reached only itself)",
        ));
    }
    Ok(stream)
}

fn open(address: &SocketAddr, timeout: Duration) -> io::Result<TcpStream> {
    #[cfg(windows)]
    if address.ip().is_loopback() {
        return windows::connect_loopback(address, timeout);
    }
    TcpStream::connect_timeout(address, timeout)
}

/// What a failed connect means for Arena.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConnectFailure {
    /// Nothing listens on the port: the computer is there, Arena's webserver isn't.
    Refused,
    /// No answer at all.
    TimedOut,
    /// Some other network error (no route to the host, etc.).
    Other,
}

/// Classify a connect error to `address`. On loopback a timeout means the port is closed:
/// this computer always answers itself, and on Windows a closed port can outlast a short
/// timeout (see the module notes) if the fast refusal is unavailable. A timeout to another
/// computer stays a timeout: it may be off, asleep, or behind a firewall.
pub(crate) fn classify(address: &SocketAddr, kind: ErrorKind) -> ConnectFailure {
    match kind {
        ErrorKind::ConnectionRefused => ConnectFailure::Refused,
        ErrorKind::TimedOut | ErrorKind::WouldBlock if address.ip().is_loopback() => {
            ConnectFailure::Refused
        }
        ErrorKind::TimedOut | ErrorKind::WouldBlock => ConnectFailure::TimedOut,
        _ => ConnectFailure::Other,
    }
}

/// Addresses in the order to try them: IPv4 first. Arena's webserver listens on IPv4
/// (127.0.0.1 or a network address), while `localhost` usually resolves to `::1` first,
/// where nothing answers; on Windows that dead end costs seconds.
pub(crate) fn ipv4_first(addresses: &mut [SocketAddr]) {
    addresses.sort_by_key(SocketAddr::is_ipv6);
}

#[cfg(windows)]
mod windows {
    use std::io;
    use std::net::{SocketAddr, TcpStream};
    use std::os::windows::io::AsRawSocket;
    use std::time::Duration;

    use socket2::{Domain, Protocol, SockAddr, Socket, Type};
    use windows_sys::Win32::Networking::WinSock::{
        WSAIoctl, SIO_TCP_INITIAL_RTO, SOCKET, TCP_INITIAL_RTO_PARAMETERS,
    };

    /// `TCP_INITIAL_RTO_UNSPECIFIED_RTT`: keep the default initial RTO.
    const UNSPECIFIED_RTT: u16 = u16::MAX;
    /// `TCP_INITIAL_RTO_NO_SYN_RETRANSMISSIONS` as the header defines it, `(UCHAR)-2`.
    const NO_SYN_RETRANSMISSIONS: u8 = 0xFE;

    pub(super) fn connect_loopback(
        address: &SocketAddr,
        timeout: Duration,
    ) -> io::Result<TcpStream> {
        let socket = Socket::new(
            Domain::for_address(*address),
            Type::STREAM,
            Some(Protocol::TCP),
        )?;
        // Best effort: older Windows without this control just answers more slowly, and
        // `classify` still reads a loopback timeout as a closed port.
        let _ = disable_syn_retransmissions(&socket);
        socket.connect_timeout(&SockAddr::from(*address), timeout)?;
        Ok(socket.into())
    }

    fn disable_syn_retransmissions(socket: &Socket) -> io::Result<()> {
        let parameters = TCP_INITIAL_RTO_PARAMETERS {
            Rtt: UNSPECIFIED_RTT,
            MaxSynRetransmissions: NO_SYN_RETRANSMISSIONS,
        };
        let mut returned = 0u32;
        // SAFETY: the socket handle is valid for the call; the input buffer is a live
        // TCP_INITIAL_RTO_PARAMETERS of the size given; no output buffer or overlapped I/O.
        let result = unsafe {
            WSAIoctl(
                socket.as_raw_socket() as SOCKET,
                SIO_TCP_INITIAL_RTO,
                std::ptr::from_ref(&parameters).cast(),
                std::mem::size_of::<TCP_INITIAL_RTO_PARAMETERS>() as u32,
                std::ptr::null_mut(),
                0,
                &mut returned,
                std::ptr::null_mut(),
                None,
            )
        };
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr, TcpListener};
    use std::time::Instant;

    #[test]
    fn a_loopback_timeout_is_a_closed_port_but_a_lan_timeout_is_not() {
        let loopback: SocketAddr = (Ipv4Addr::LOCALHOST, 8080).into();
        let loopback6: SocketAddr = (Ipv6Addr::LOCALHOST, 8080).into();
        let lan: SocketAddr = ([192, 168, 1, 20], 8080).into();
        for address in [loopback, loopback6, lan] {
            assert_eq!(
                classify(&address, ErrorKind::ConnectionRefused),
                ConnectFailure::Refused
            );
            assert_eq!(
                classify(&address, ErrorKind::HostUnreachable),
                ConnectFailure::Other
            );
        }
        assert_eq!(
            classify(&loopback, ErrorKind::TimedOut),
            ConnectFailure::Refused
        );
        assert_eq!(
            classify(&loopback6, ErrorKind::WouldBlock),
            ConnectFailure::Refused
        );
        assert_eq!(
            classify(&lan, ErrorKind::TimedOut),
            ConnectFailure::TimedOut
        );
        assert_eq!(
            classify(&lan, ErrorKind::WouldBlock),
            ConnectFailure::TimedOut
        );
    }

    #[test]
    fn ipv4_addresses_are_tried_first() {
        let v6: SocketAddr = (Ipv6Addr::LOCALHOST, 80).into();
        let v4: SocketAddr = (Ipv4Addr::LOCALHOST, 80).into();
        let lan: SocketAddr = ([10, 0, 0, 2], 80).into();
        let mut addresses = [v6, v4, lan];
        ipv4_first(&mut addresses);
        assert_eq!(addresses, [v4, lan, v6]);
    }

    /// A socket connected to its own address: what a connect to a closed loopback port
    /// turns into when the system picks that same port for the connecting end. macOS
    /// does not allow it.
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn a_connection_to_itself_is_refused() {
        use socket2::{Domain, Socket, Type};

        let socket = Socket::new(Domain::IPV4, Type::STREAM, None).unwrap();
        let any_port: SocketAddr = (Ipv4Addr::LOCALHOST, 0).into();
        socket.bind(&any_port.into()).unwrap();
        let address = socket.local_addr().unwrap();
        socket
            .connect_timeout(&address, Duration::from_secs(2))
            .unwrap();
        let address = address.as_socket().unwrap();
        let error = refuse_self_connect(socket.into()).unwrap_err();
        assert_eq!(classify(&address, error.kind()), ConnectFailure::Refused);
    }

    #[test]
    fn a_closed_loopback_port_fails_fast() {
        let address = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let started = Instant::now();
        let error = connect(&address, Duration::from_secs(5)).unwrap_err();
        assert_eq!(
            classify(&address, error.kind()),
            ConnectFailure::Refused,
            "{error}"
        );
        // Windows without the fast refusal would take about two seconds here.
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn an_open_loopback_port_connects() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        connect(&address, Duration::from_secs(2)).unwrap();
        listener.accept().unwrap();
    }
}
