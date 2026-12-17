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

/// Size of a complete DoIP Vehicle Announcement UDP datagram.
///
/// The 8-byte DoIP header is followed by a 32-byte announcement payload:
/// VIN (17), logical address (2), EID (6), GID (6), further action (1).
pub(crate) const VEHICLE_ANNOUNCEMENT_LEN: usize = 40;

/// DoIP protocol version byte for the ISO 13400-2 2019+ header.
const DOIP_PROTOCOL_VERSION: u8 = 0x02;

/// Inverse protocol version byte.
const DOIP_PROTOCOL_INVERSE: u8 = 0xFD;

/// DoIP payload type for a Vehicle Announcement / Vehicle Identification Response.
const DOIP_VEHICLE_ANNOUNCEMENT_TYPE: u16 = 0x0004;

/// Payload length (after the 8-byte DoIP header) of a Vehicle Announcement.
const DOIP_VEHICLE_ANNOUNCEMENT_PAYLOAD_LEN: u32 = 32;

/// Parsed DoIP Vehicle Announcement identified by its UDP source address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VehicleAnnouncement {
    /// Vehicle IPv4 address taken from the UDP packet source.
    pub(crate) vehicle_ip: Ipv4Addr,
    /// VIN field from the announcement payload.
    pub(crate) vin: String,
    /// Logical address of the DoIP entity.
    pub(crate) logical_address: u16,
    /// Entity ID (EID), which matches the vehicle interface MAC on the Zeekr.
    pub(crate) mac: [u8; 6],
}

impl VehicleAnnouncement {
    /// Formats the EID as an uppercase colon-separated MAC address.
    pub(crate) fn mac_string(&self) -> String {
        format_mac(&self.mac)
    }
}

/// Formats six bytes as `AA:BB:CC:DD:EE:FF`.
pub(crate) fn format_mac(bytes: &[u8; 6]) -> String {
    bytes
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// Parses a DoIP Vehicle Announcement and extracts the vehicle IPv4 from `source`.
///
/// Returns `None` for anything that is not a 40-byte IPv4 Vehicle Announcement
/// (`0x02 0xFD`, payload type `0x0004`, payload length 32).
pub(crate) fn parse_vehicle_announcement(
    payload: &[u8],
    source: SocketAddr,
) -> Option<VehicleAnnouncement> {
    let SocketAddr::V4(source) = source else {
        return None;
    };

    if payload.len() != VEHICLE_ANNOUNCEMENT_LEN {
        return None;
    }

    if payload[0] != DOIP_PROTOCOL_VERSION || payload[1] != DOIP_PROTOCOL_INVERSE {
        return None;
    }

    let payload_type = u16::from_be_bytes([payload[2], payload[3]]);
    if payload_type != DOIP_VEHICLE_ANNOUNCEMENT_TYPE {
        return None;
    }

    let payload_len = u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]);
    if payload_len != DOIP_VEHICLE_ANNOUNCEMENT_PAYLOAD_LEN {
        return None;
    }

    let vin = std::str::from_utf8(&payload[8..25])
        .ok()?
        .trim_end_matches(['\0', ' '])
        .to_owned();
    let logical_address = u16::from_be_bytes([payload[25], payload[26]]);
    let mut mac = [0_u8; 6];
    mac.copy_from_slice(&payload[27..33]);

    Some(VehicleAnnouncement {
        vehicle_ip: *source.ip(),
        vin,
        logical_address,
        mac,
    })
}

/// Address the vehicle broadcasts to.
pub(crate) fn broadcast_target() -> SocketAddr {
    SocketAddr::from((Ipv4Addr::BROADCAST, DOIP_UDP_PORT))
}

/// Binds the capture socket used by the Car side.
///
/// The socket listens on `0.0.0.0:13400` with address reuse and `SO_BROADCAST`
/// enabled, so it receives the vehicle's broadcasts and can also be reused for
/// UDP discovery forwarding. Callers should downgrade a bind failure to a
/// warning (or a clear target-configuration error during discovery) and keep the
/// TCP tunnel alive.
pub(crate) async fn bind_capture() -> io::Result<UdpSocket> {
    let socket = socket2::Socket::new(
        socket2::Domain::IPV4,
        socket2::Type::DGRAM,
        Some(socket2::Protocol::UDP),
    )?;
    socket.set_reuse_address(true)?;
    socket.set_broadcast(true)?;
    socket.set_nonblocking(true)?;
    let address = SocketAddr::from((Ipv4Addr::UNSPECIFIED, DOIP_UDP_PORT));
    socket.bind(&address.into())?;
    let std_socket: std::net::UdpSocket = socket.into();
    UdpSocket::from_std(std_socket)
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
        assert!(is_vehicle_announcement("192.0.2.10:13400".parse().unwrap()));
        assert!(!is_vehicle_announcement(
            "192.0.2.10:50000".parse().unwrap()
        ));
    }

    #[test]
    fn broadcast_target_is_the_doip_discovery_address() {
        assert_eq!(broadcast_target(), "255.255.255.255:13400".parse().unwrap());
    }

    fn sample_announcement() -> [u8; VEHICLE_ANNOUNCEMENT_LEN] {
        let mut bytes = [0_u8; VEHICLE_ANNOUNCEMENT_LEN];
        bytes[0] = 0x02;
        bytes[1] = 0xFD;
        bytes[2..4].copy_from_slice(&0x0004_u16.to_be_bytes());
        bytes[4..8].copy_from_slice(&32_u32.to_be_bytes());
        bytes[8..25].copy_from_slice(b"L6T795ND0TN246438");
        bytes[25..27].copy_from_slice(&0x1001_u16.to_be_bytes());
        bytes[27..33].copy_from_slice(&[0x5A, 0x45, 0x45, 0x00, 0x00, 0x02]);
        bytes[33..39].copy_from_slice(&[0x00, 0x00, 0x00, 0x00, 0x00, 0x01]);
        bytes[39] = 0x00;
        bytes
    }

    #[test]
    fn parses_a_40_byte_vehicle_announcement_with_known_source_ip() {
        let payload = sample_announcement();
        let source: SocketAddr = "192.0.2.50:13400".parse().unwrap();

        let announcement =
            parse_vehicle_announcement(&payload, source).expect("valid announcement");

        assert_eq!(announcement.vehicle_ip, Ipv4Addr::new(192, 0, 2, 50));
        assert_eq!(announcement.mac_string(), "5A:45:45:00:00:02");
        assert_eq!(announcement.vin, "L6T795ND0TN246438");
        assert_eq!(announcement.logical_address, 0x1001);
    }

    #[test]
    fn rejects_malformed_vehicle_announcements() {
        let source: SocketAddr = "192.0.2.50:13400".parse().unwrap();
        let payload = sample_announcement();

        assert!(parse_vehicle_announcement(&payload[..payload.len() - 1], source).is_none());

        let mut wrong_inverse = payload;
        wrong_inverse[1] = 0x00;
        assert!(parse_vehicle_announcement(&wrong_inverse, source).is_none());

        let mut wrong_type = payload;
        wrong_type[3] = 0x05;
        assert!(parse_vehicle_announcement(&wrong_type, source).is_none());

        let mut wrong_len = payload;
        wrong_len[7] = 0x21;
        assert!(parse_vehicle_announcement(&wrong_len, source).is_none());

        let ipv6_source: SocketAddr = "[2001:db8::1]:13400".parse().unwrap();
        assert!(parse_vehicle_announcement(&payload, ipv6_source).is_none());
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
