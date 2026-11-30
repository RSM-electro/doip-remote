//! UDP DoIP vehicle-announcement capture and replay.
//!
//! The Car side listens on `0.0.0.0:13400` for the vehicle's unsolicited DoIP
//! vehicle announcements (UDP broadcast to `255.255.255.255:13400`). The Diag
//! side replays the captured payload to the same broadcast address so a local
//! ZDS can discover the remote car.
//!
//! The replay socket uses an ephemeral source port on purpose: ZDS normally owns
//! UDP port 13400, so binding it here would fail. The destination address and
//! port are what matter for discovery.

use std::{
    io,
    net::{Ipv4Addr, SocketAddr},
};

use tokio::net::UdpSocket;

/// UDP port used by DoIP vehicle discovery.
pub(crate) const DOIP_UDP_PORT: u16 = 13400;

/// Address the vehicle broadcasts to.
pub(crate) fn broadcast_target() -> SocketAddr {
    SocketAddr::from((Ipv4Addr::BROADCAST, DOIP_UDP_PORT))
}

/// Binds the capture socket used by the Car side.
///
/// This claims UDP port 13400 and fails when another DoIP stack already owns
/// it; callers should downgrade that to a warning and keep the TCP tunnel alive.
pub(crate) async fn bind_capture() -> io::Result<UdpSocket> {
    UdpSocket::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, DOIP_UDP_PORT))).await
}

/// Binds a replay socket with `SO_BROADCAST` enabled.
pub(crate) async fn bind_replay() -> io::Result<UdpSocket> {
    let socket = UdpSocket::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0))).await?;
    socket.set_broadcast(true)?;
    Ok(socket)
}

/// Returns `true` when a datagram looks like a vehicle announcement.
///
/// DoIP vehicles send from UDP port 13400. Our own replayed announcements use an
/// ephemeral source port, so this also prevents a feedback loop if both roles
/// run on the same machine.
pub(crate) fn is_vehicle_announcement(source: SocketAddr) -> bool {
    source.port() == DOIP_UDP_PORT
}

/// Sends a captured payload to `255.255.255.255:13400`.
pub(crate) async fn send_broadcast(socket: &UdpSocket, payload: &[u8]) -> io::Result<()> {
    send_to(socket, payload, broadcast_target()).await
}

/// Sends one datagram and verifies that the whole payload left the socket.
async fn send_to(socket: &UdpSocket, payload: &[u8], target: SocketAddr) -> io::Result<()> {
    let sent = socket.send_to(payload, target).await?;

    if sent != payload.len() {
        return Err(io::Error::new(
            io::ErrorKind::WriteZero,
            format!("sent {sent} of {} UDP bytes", payload.len()),
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn only_port_13400_is_treated_as_a_vehicle_source() {
        assert!(is_vehicle_announcement(
            "169.254.114.164:13400".parse().unwrap()
        ));
        assert!(!is_vehicle_announcement(
            "169.254.114.164:50000".parse().unwrap()
        ));
    }

    #[test]
    fn broadcast_target_is_the_doip_discovery_address() {
        assert_eq!(broadcast_target(), "255.255.255.255:13400".parse().unwrap());
    }

    #[tokio::test]
    async fn replay_socket_sends_the_exact_payload() {
        let receiver = UdpSocket::bind("127.0.0.1:0").await.expect("bind receiver");
        let target = receiver.local_addr().expect("receiver address");
        let sender = bind_replay().await.expect("bind replay socket");
        let payload = b"\x02\xfd\x00\x04\x00\x00\x00\x20";

        send_to(&sender, payload, target)
            .await
            .expect("send datagram");

        let mut buffer = [0_u8; 64];
        let (read, source) =
            tokio::time::timeout(Duration::from_secs(2), receiver.recv_from(&mut buffer))
                .await
                .expect("receive timed out")
                .expect("receive datagram");

        assert_eq!(&buffer[..read], payload);
        assert_ne!(source.port(), DOIP_UDP_PORT);
    }
}
