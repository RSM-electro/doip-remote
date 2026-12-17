//! Relay handshake protocol shared by `doip-client` and `doip-server`.
//!
//! # Wire format
//!
//! The handshake consists of length-prefixed JSON control frames:
//!
//! ```text
//! +----------------+---------------------------+
//! | u32 BE length  | compact JSON (length B)   |
//! +----------------+---------------------------+
//! ```
//!
//! A client starts with [`ClientMessage::Hello`]. The server answers with
//! [`ServerMessage::Waiting`], [`ServerMessage::Paired`] or
//! [`ServerMessage::Error`]. After `Paired`, both sides either use the optional
//! [`TunnelMessage`] framing (when the peer advertised [`CAP_TUNNEL_FRAMES`]) or
//! fall back to the original raw byte stream. The relay itself never parses
//! DoIP or tunnel frames; it only forwards bytes.
//!
//! Control frames are limited to [`MAX_CONTROL_FRAME`] bytes. The length prefix
//! is read before the body, so oversized frames are rejected without allocating.
//!
//! # Framed tunnel (optional)
//!
//! The original protocol switches to a raw byte stream after `Paired`. To carry
//! out-of-band traffic (the vehicle's UDP DoIP announcement), both clients may
//! advertise [`CAP_TUNNEL_FRAMES`] in [`Hello::caps`]. The server then echoes the
//! other peer's capabilities in [`ServerMessage::Paired::peer_caps`] and both
//! sides use [`TunnelMessage`] frames:
//!
//! ```text
//! +----------+----------------+---------------------+
//! | u8 kind  | u32 BE length  | payload (length B)  |
//! +----------+----------------+---------------------+
//! ```
//!
//! Framing is only used when **both** peers advertise the capability. If either
//! side does not, both fall back to the original raw stream, so old clients and
//! old servers keep working.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use doip_core::Role;

/// Version of the relay handshake implemented by this crate.
pub const PROTOCOL_VERSION: u16 = 1;

/// Default TCP port of the relay server.
pub const DEFAULT_RELAY_PORT: u16 = 13500;

/// Maximum allowed size of one JSON control frame.
pub const MAX_CONTROL_FRAME: usize = 16 * 1024;

/// Maximum accepted session identifier length.
pub const MAX_SESSION_ID_LEN: usize = 128;

/// Maximum accepted session token length.
pub const MAX_TOKEN_LEN: usize = 256;

/// Maximum accepted client name length.
pub const MAX_CLIENT_LEN: usize = 64;

/// Maximum accepted number of advertised capabilities.
pub const MAX_CAPS: usize = 8;

/// Maximum accepted length of one capability name.
pub const MAX_CAP_LEN: usize = 32;

/// Capability: the peer understands [`TunnelMessage`] framing after pairing.
///
/// Advertise it in [`Hello::caps`]. The server reports the other peer's
/// capabilities in [`ServerMessage::Paired::peer_caps`].
pub const CAP_TUNNEL_FRAMES: &str = "tunnel_frames_v1";

/// Capability: the peer understands [`TunnelMessage::CloseReason`] frames.
///
/// Advertised alongside [`CAP_TUNNEL_FRAMES`]. The Car only sends a close
/// reason when the other peer advertised it, so older peers keep their original
/// behavior and never see an unknown frame kind.
pub const CAP_CLOSE_REASON: &str = "close_reason_v1";

/// Largest payload accepted in one [`TunnelMessage`].
pub const MAX_TUNNEL_PAYLOAD: usize = 1024 * 1024;

/// [`TunnelMessage`] kind carrying ordinary DoIP bytes for the TCP bridge.
pub const TUNNEL_KIND_DATA: u8 = 0x01;

/// [`TunnelMessage`] kind carrying a captured UDP DoIP announcement.
pub const TUNNEL_KIND_UDP_BROADCAST: u8 = 0x02;

/// [`TunnelMessage`] kind carrying a JSON [`CloseReason`].
pub const TUNNEL_KIND_CLOSE_REASON: u8 = 0x03;

/// Structured reason reported by the Car when the tunnel closes early.
///
/// Serialized as compact JSON, for example
/// `{"reason":"vehicle_unreachable","detail":"..."}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloseReason {
    /// Short machine-readable reason, e.g. `vehicle_unreachable`.
    pub reason: String,
    /// Human-readable detail for diagnostic logs.
    pub detail: String,
}

impl CloseReason {
    /// Builds a close reason from a short code and a detail message.
    #[must_use]
    pub fn new(reason: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            detail: detail.into(),
        }
    }
}

/// First message sent by a client that wants to join a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    /// Protocol version; must equal [`PROTOCOL_VERSION`].
    pub v: u16,
    /// Session identifier shared by both sides of the tunnel.
    pub session: String,
    /// Session token taken from the `DT1-...` code.
    pub token: String,
    /// Role claimed by this connection.
    pub role: Role,
    /// Optional client name/version for server logs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
    /// Optional capabilities understood by this client.
    ///
    /// Old clients omit the field and old servers ignore it, so the addition is
    /// backward compatible. See [`CAP_TUNNEL_FRAMES`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub caps: Vec<String>,
}

impl Hello {
    /// Checks version and field limits before the server registers the session.
    pub fn validate(&self) -> Result<(), HelloError> {
        if self.v != PROTOCOL_VERSION {
            return Err(HelloError::UnsupportedVersion {
                version: self.v,
                expected: PROTOCOL_VERSION,
            });
        }

        if !valid_text(&self.session, MAX_SESSION_ID_LEN) {
            return Err(HelloError::InvalidSession);
        }

        if !valid_text(&self.token, MAX_TOKEN_LEN) {
            return Err(HelloError::InvalidToken);
        }

        if let Some(client) = &self.client {
            if client.len() > MAX_CLIENT_LEN {
                return Err(HelloError::InvalidClient);
            }
        }

        if self.caps.len() > MAX_CAPS || self.caps.iter().any(|cap| !valid_text(cap, MAX_CAP_LEN)) {
            return Err(HelloError::InvalidCaps);
        }

        Ok(())
    }

    /// Returns `true` when this client advertised `cap`.
    #[must_use]
    pub fn has_cap(&self, cap: &str) -> bool {
        has_cap(&self.caps, cap)
    }
}

/// Returns `true` when `caps` contains `cap`.
#[must_use]
pub fn has_cap(caps: &[String], cap: &str) -> bool {
    caps.iter().any(|advertised| advertised == cap)
}

/// Checks that a string is non-blank and within the byte limit.
fn valid_text(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max
}

/// Messages accepted by the relay server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    /// Request to register one side of a session.
    Hello(Hello),
}

/// Messages sent by the relay server during the handshake.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    /// The connection is registered and is waiting for the other role.
    Waiting {
        /// Session identifier.
        session: String,
    },
    /// Both roles are present; the connection now carries tunnel bytes.
    ///
    /// When both peers advertised [`CAP_TUNNEL_FRAMES`], `peer_caps` lists the
    /// other peer's capabilities and the connection carries [`TunnelMessage`]
    /// frames. Otherwise `peer_caps` is empty and the original raw byte stream
    /// is used.
    Paired {
        /// Session identifier.
        session: String,
        /// Capabilities advertised by the other peer.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        peer_caps: Vec<String>,
    },
    /// The handshake failed; the server closes the connection afterwards.
    Error {
        /// Machine-readable error code.
        code: ErrorCode,
        /// Human-readable explanation for logs.
        message: String,
    },
}

impl ServerMessage {
    /// Builds an error message.
    pub fn error(code: ErrorCode, message: impl Into<String>) -> Self {
        Self::Error {
            code,
            message: message.into(),
        }
    }
}

/// Machine-readable reason for a rejected handshake.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// The control frame was malformed or too large.
    BadFrame,
    /// The client requested an unsupported protocol version.
    UnsupportedVersion,
    /// The `Hello` fields failed validation.
    InvalidHello,
    /// The token does not match the one registered for the session.
    TokenMismatch,
    /// The requested role is already connected for this session.
    RoleTaken,
    /// The server is holding too many pending sessions.
    TooManySessions,
    /// The peer did not arrive before the pending-session timeout.
    PendingTimeout,
    /// The client did not send a valid `Hello` in time.
    HandshakeTimeout,
    /// The server is shutting down.
    ServerShutdown,
}

/// Error produced while validating a [`Hello`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HelloError {
    /// The protocol version is not supported.
    #[error("unsupported protocol version {version}; expected {expected}")]
    UnsupportedVersion {
        /// Version requested by the client.
        version: u16,
        /// Version implemented by this build.
        expected: u16,
    },
    /// The session identifier is empty or too long.
    #[error("invalid session id: expected 1..={MAX_SESSION_ID_LEN} bytes")]
    InvalidSession,
    /// The token is empty or too long.
    #[error("invalid token: expected 1..={MAX_TOKEN_LEN} bytes")]
    InvalidToken,
    /// The optional client name is too long.
    #[error("invalid client name: expected at most {MAX_CLIENT_LEN} bytes")]
    InvalidClient,
    /// The advertised capability list is too long or contains invalid entries.
    #[error("invalid capabilities: expected at most {MAX_CAPS} names of 1..={MAX_CAP_LEN} bytes")]
    InvalidCaps,
}

/// Error produced while reading or writing a control frame.
#[derive(Debug, thiserror::Error)]
pub enum FrameError {
    /// The underlying socket failed.
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
    /// The frame body exceeded [`MAX_CONTROL_FRAME`].
    #[error("control frame too large: {len} bytes (max {max})")]
    TooLarge {
        /// Observed frame length.
        len: usize,
        /// Maximum accepted frame length.
        max: usize,
    },
    /// The frame length was zero.
    #[error("control frame is empty")]
    Empty,
    /// The frame body was not valid JSON for the expected message.
    #[error("invalid control frame JSON: {0}")]
    Json(#[from] serde_json::Error),
}

/// Reads one length-prefixed JSON control frame.
///
/// Only the exact frame body is read, so bytes sent after the frame stay in the
/// socket for the raw tunnel phase.
pub async fn read_message<T, R>(reader: &mut R) -> Result<T, FrameError>
where
    T: DeserializeOwned,
    R: AsyncRead + Unpin,
{
    let mut length = [0_u8; 4];
    reader.read_exact(&mut length).await?;
    let length = u32::from_be_bytes(length) as usize;

    if length == 0 {
        return Err(FrameError::Empty);
    }

    if length > MAX_CONTROL_FRAME {
        return Err(FrameError::TooLarge {
            len: length,
            max: MAX_CONTROL_FRAME,
        });
    }

    let mut body = vec![0_u8; length];
    reader.read_exact(&mut body).await?;

    Ok(serde_json::from_slice(&body)?)
}

/// Writes one length-prefixed JSON control frame and flushes it.
pub async fn write_message<T, W>(writer: &mut W, message: &T) -> Result<(), FrameError>
where
    T: Serialize + ?Sized,
    W: AsyncWrite + Unpin,
{
    let body = serde_json::to_vec(message)?;

    if body.is_empty() {
        return Err(FrameError::Empty);
    }

    if body.len() > MAX_CONTROL_FRAME {
        return Err(FrameError::TooLarge {
            len: body.len(),
            max: MAX_CONTROL_FRAME,
        });
    }

    let length = u32::try_from(body.len()).expect("frame length fits into u32");
    writer.write_all(&length.to_be_bytes()).await?;
    writer.write_all(&body).await?;
    writer.flush().await?;

    Ok(())
}

/// One frame on a tunnel that negotiated [`CAP_TUNNEL_FRAMES`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TunnelMessage {
    /// Ordinary TCP bytes for the DoIP bridge.
    Data {
        /// Bytes read from the vehicle or the diagnostic client.
        payload: Vec<u8>,
    },
    /// A captured UDP DoIP vehicle announcement to replay on the other side.
    UdpBroadcast {
        /// Raw UDP payload; the transport addresses are implied.
        payload: Vec<u8>,
    },
    /// Structured close reason sent by the Car before closing the tunnel.
    CloseReason {
        /// Reason and detail serialized as JSON in the frame payload.
        close: CloseReason,
    },
}

impl TunnelMessage {
    /// Returns the wire kind byte.
    #[must_use]
    pub fn kind(&self) -> u8 {
        match self {
            Self::Data { .. } => TUNNEL_KIND_DATA,
            Self::UdpBroadcast { .. } => TUNNEL_KIND_UDP_BROADCAST,
            Self::CloseReason { .. } => TUNNEL_KIND_CLOSE_REASON,
        }
    }
}

/// Error produced while reading or writing a [`TunnelMessage`].
#[derive(Debug, thiserror::Error)]
pub enum TunnelError {
    /// The underlying socket failed.
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
    /// The frame kind is unknown.
    #[error("unknown tunnel message kind 0x{kind:02x}")]
    UnknownKind {
        /// Observed kind byte.
        kind: u8,
    },
    /// The payload exceeded [`MAX_TUNNEL_PAYLOAD`].
    #[error("tunnel payload too large: {len} bytes (max {max})")]
    TooLarge {
        /// Observed payload length.
        len: usize,
        /// Maximum accepted payload length.
        max: usize,
    },
    /// The payload was empty.
    #[error("tunnel payload is empty")]
    Empty,
    /// A close-reason payload was not valid JSON.
    #[error("invalid close reason JSON: {0}")]
    Json(#[from] serde_json::Error),
}

impl From<TunnelError> for std::io::Error {
    fn from(error: TunnelError) -> Self {
        match error {
            TunnelError::Io(error) => error,
            other => Self::new(std::io::ErrorKind::InvalidData, other),
        }
    }
}

/// Reads one [`TunnelMessage`].
///
/// Returns `Ok(None)` on a clean EOF before a new frame starts. The kind and
/// length are read before the payload, so oversized frames are rejected without
/// allocating.
pub async fn read_tunnel_message<R>(reader: &mut R) -> Result<Option<TunnelMessage>, TunnelError>
where
    R: AsyncRead + Unpin,
{
    let mut kind = [0_u8; 1];
    match reader.read(&mut kind).await {
        Ok(0) => return Ok(None),
        Ok(_) => {}
        Err(error) => return Err(TunnelError::Io(error)),
    }

    let mut length = [0_u8; 4];
    reader.read_exact(&mut length).await?;
    let length = u32::from_be_bytes(length) as usize;

    if length == 0 {
        return Err(TunnelError::Empty);
    }

    if length > MAX_TUNNEL_PAYLOAD {
        return Err(TunnelError::TooLarge {
            len: length,
            max: MAX_TUNNEL_PAYLOAD,
        });
    }

    let mut payload = vec![0_u8; length];
    reader.read_exact(&mut payload).await?;

    let message = match kind[0] {
        TUNNEL_KIND_DATA => TunnelMessage::Data { payload },
        TUNNEL_KIND_UDP_BROADCAST => TunnelMessage::UdpBroadcast { payload },
        TUNNEL_KIND_CLOSE_REASON => TunnelMessage::CloseReason {
            close: serde_json::from_slice(&payload)?,
        },
        kind => return Err(TunnelError::UnknownKind { kind }),
    };

    Ok(Some(message))
}

/// Writes one [`TunnelMessage`] and flushes it.
pub async fn write_tunnel_message<W>(
    writer: &mut W,
    message: &TunnelMessage,
) -> Result<(), TunnelError>
where
    W: AsyncWrite + Unpin,
{
    let encoded;
    let payload: &[u8] = match message {
        TunnelMessage::Data { payload } | TunnelMessage::UdpBroadcast { payload } => payload,
        TunnelMessage::CloseReason { close } => {
            encoded = serde_json::to_vec(close)?;
            &encoded
        }
    };

    if payload.is_empty() {
        return Err(TunnelError::Empty);
    }

    if payload.len() > MAX_TUNNEL_PAYLOAD {
        return Err(TunnelError::TooLarge {
            len: payload.len(),
            max: MAX_TUNNEL_PAYLOAD,
        });
    }

    let length = u32::try_from(payload.len()).expect("tunnel payload length fits into u32");
    writer.write_all(&[message.kind()]).await?;
    writer.write_all(&length.to_be_bytes()).await?;
    writer.write_all(payload).await?;
    writer.flush().await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    fn hello(role: Role) -> Hello {
        Hello {
            v: PROTOCOL_VERSION,
            session: "session-1".to_owned(),
            token: "token-1".to_owned(),
            role,
            client: Some("test-client/0.1.0".to_owned()),
            caps: Vec::new(),
        }
    }

    #[tokio::test]
    async fn client_hello_roundtrips() {
        let (mut sender, mut receiver) = duplex(4096);
        let message = ClientMessage::Hello(hello(Role::Car));

        write_message(&mut sender, &message).await.unwrap();
        let decoded: ClientMessage = read_message(&mut receiver).await.unwrap();

        assert_eq!(decoded, message);
    }

    #[tokio::test]
    async fn server_messages_roundtrip() {
        let (mut sender, mut receiver) = duplex(4096);

        for message in [
            ServerMessage::Waiting {
                session: "session-1".to_owned(),
            },
            ServerMessage::Paired {
                session: "session-1".to_owned(),
                peer_caps: Vec::new(),
            },
            ServerMessage::error(ErrorCode::TokenMismatch, "token mismatch"),
        ] {
            write_message(&mut sender, &message).await.unwrap();
            let decoded: ServerMessage = read_message(&mut receiver).await.unwrap();
            assert_eq!(decoded, message);
        }
    }

    #[tokio::test]
    async fn frame_starts_with_big_endian_length() {
        let (mut sender, mut receiver) = duplex(4096);
        write_message(
            &mut sender,
            &ServerMessage::Paired {
                session: "s".to_owned(),
                peer_caps: Vec::new(),
            },
        )
        .await
        .unwrap();

        let mut prefix = [0_u8; 4];
        receiver.read_exact(&mut prefix).await.unwrap();
        let length = u32::from_be_bytes(prefix) as usize;

        let mut body = vec![0_u8; length];
        receiver.read_exact(&mut body).await.unwrap();
        assert_eq!(body, br#"{"type":"paired","session":"s"}"#);
    }

    #[tokio::test]
    async fn rejects_empty_frame() {
        let (mut sender, mut receiver) = duplex(64);
        sender.write_all(&0_u32.to_be_bytes()).await.unwrap();

        let error = read_message::<ServerMessage, _>(&mut receiver)
            .await
            .unwrap_err();
        assert!(matches!(error, FrameError::Empty));
    }

    #[tokio::test]
    async fn rejects_oversized_frame_without_reading_body() {
        let (mut sender, mut receiver) = duplex(64);
        let length = u32::try_from(MAX_CONTROL_FRAME + 1).unwrap();
        sender.write_all(&length.to_be_bytes()).await.unwrap();

        let error = read_message::<ServerMessage, _>(&mut receiver)
            .await
            .unwrap_err();
        assert!(matches!(error, FrameError::TooLarge { .. }));
    }

    #[tokio::test]
    async fn rejects_invalid_json() {
        let (mut sender, mut receiver) = duplex(64);
        sender.write_all(&1_u32.to_be_bytes()).await.unwrap();
        sender.write_all(b"{").await.unwrap();

        let error = read_message::<ServerMessage, _>(&mut receiver)
            .await
            .unwrap_err();
        assert!(matches!(error, FrameError::Json(_)));
    }

    #[test]
    fn validates_hello() {
        assert!(hello(Role::Car).validate().is_ok());

        let mut message = hello(Role::Car);
        message.v = PROTOCOL_VERSION + 1;
        assert!(matches!(
            message.validate(),
            Err(HelloError::UnsupportedVersion { .. })
        ));

        let mut message = hello(Role::Diag);
        message.session = "   ".to_owned();
        assert_eq!(message.validate(), Err(HelloError::InvalidSession));

        let mut message = hello(Role::Diag);
        message.token = String::new();
        assert_eq!(message.validate(), Err(HelloError::InvalidToken));

        let mut message = hello(Role::Diag);
        message.client = Some("x".repeat(MAX_CLIENT_LEN + 1));
        assert_eq!(message.validate(), Err(HelloError::InvalidClient));
    }

    #[test]
    fn roles_use_lowercase_json() {
        assert_eq!(serde_json::to_string(&Role::Car).unwrap(), "\"car\"");
        assert_eq!(serde_json::to_string(&Role::Diag).unwrap(), "\"diag\"");
    }

    #[test]
    fn hello_json_uses_type_tag_and_short_fields() {
        let json = serde_json::to_value(ClientMessage::Hello(hello(Role::Car))).unwrap();

        assert_eq!(json["type"], "hello");
        assert_eq!(json["v"], PROTOCOL_VERSION);
        assert_eq!(json["role"], "car");
        assert_eq!(json["session"], "session-1");
    }

    #[tokio::test]
    async fn tunnel_messages_roundtrip() {
        let (mut sender, mut receiver) = duplex(4096);

        for message in [
            TunnelMessage::Data {
                payload: b"doip bytes".to_vec(),
            },
            TunnelMessage::UdpBroadcast {
                payload: vec![0x02, 0xfd, 0x00, 0x04],
            },
            TunnelMessage::CloseReason {
                close: CloseReason::new("vehicle_unreachable", "dial timed out"),
            },
        ] {
            write_tunnel_message(&mut sender, &message).await.unwrap();
            let decoded = read_tunnel_message(&mut receiver).await.unwrap();
            assert_eq!(decoded, Some(message));
        }
    }

    #[tokio::test]
    async fn tunnel_frame_has_kind_and_big_endian_length() {
        let (mut sender, mut receiver) = duplex(64);
        write_tunnel_message(
            &mut sender,
            &TunnelMessage::Data {
                payload: b"hi".to_vec(),
            },
        )
        .await
        .unwrap();

        let mut frame = [0_u8; 7];
        receiver.read_exact(&mut frame).await.unwrap();

        assert_eq!(frame, [TUNNEL_KIND_DATA, 0, 0, 0, 2, b'h', b'i']);
    }

    #[tokio::test]
    async fn tunnel_clean_eof_returns_none() {
        let (sender, mut receiver) = duplex(64);
        drop(sender);

        assert_eq!(read_tunnel_message(&mut receiver).await.unwrap(), None);
    }

    #[tokio::test]
    async fn tunnel_rejects_unknown_kind() {
        let (mut sender, mut receiver) = duplex(64);
        sender.write_all(&[0x7f]).await.unwrap();
        sender.write_all(&2_u32.to_be_bytes()).await.unwrap();
        sender.write_all(b"xx").await.unwrap();

        let error = read_tunnel_message(&mut receiver).await.unwrap_err();
        assert!(matches!(error, TunnelError::UnknownKind { kind: 0x7f }));
    }

    #[tokio::test]
    async fn tunnel_rejects_oversized_payload_without_reading_it() {
        let (mut sender, mut receiver) = duplex(64);
        sender.write_all(&[TUNNEL_KIND_DATA]).await.unwrap();
        let length = u32::try_from(MAX_TUNNEL_PAYLOAD + 1).unwrap();
        sender.write_all(&length.to_be_bytes()).await.unwrap();

        let error = read_tunnel_message(&mut receiver).await.unwrap_err();
        assert!(matches!(error, TunnelError::TooLarge { .. }));
    }

    #[tokio::test]
    async fn tunnel_rejects_empty_payload() {
        let (mut sender, mut receiver) = duplex(64);
        sender.write_all(&[TUNNEL_KIND_DATA]).await.unwrap();
        sender.write_all(&0_u32.to_be_bytes()).await.unwrap();

        let error = read_tunnel_message(&mut receiver).await.unwrap_err();
        assert!(matches!(error, TunnelError::Empty));
    }

    #[test]
    fn legacy_hello_without_caps_deserializes() {
        let legacy = br#"{"type":"hello","v":1,"session":"s","token":"t","role":"car"}"#;
        let ClientMessage::Hello(hello) = serde_json::from_slice(legacy).unwrap();

        assert!(hello.caps.is_empty());
        assert!(!hello.has_cap(CAP_TUNNEL_FRAMES));
    }

    #[test]
    fn legacy_paired_without_peer_caps_deserializes() {
        let legacy = br#"{"type":"paired","session":"s"}"#;
        let message: ServerMessage = serde_json::from_slice(legacy).unwrap();

        match message {
            ServerMessage::Paired { peer_caps, .. } => assert!(peer_caps.is_empty()),
            other => panic!("expected paired, got {other:?}"),
        }
    }

    #[test]
    fn capabilities_are_serialized_when_present() {
        let mut hello = hello(Role::Car);
        hello.caps = vec![CAP_TUNNEL_FRAMES.to_owned()];

        let json = serde_json::to_value(ClientMessage::Hello(hello)).unwrap();
        assert_eq!(json["caps"][0], CAP_TUNNEL_FRAMES);
        assert!(has_cap(&[CAP_TUNNEL_FRAMES.to_owned()], CAP_TUNNEL_FRAMES));
    }

    #[test]
    fn validates_capabilities() {
        let mut message = hello(Role::Diag);
        message.caps = (0..=MAX_CAPS).map(|index| format!("cap-{index}")).collect();
        assert_eq!(message.validate(), Err(HelloError::InvalidCaps));

        let mut message = hello(Role::Diag);
        message.caps = vec!["x".repeat(MAX_CAP_LEN + 1)];
        assert_eq!(message.validate(), Err(HelloError::InvalidCaps));

        let mut message = hello(Role::Diag);
        message.caps = vec!["   ".to_owned()];
        assert_eq!(message.validate(), Err(HelloError::InvalidCaps));

        let mut message = hello(Role::Diag);
        message.caps = vec![CAP_TUNNEL_FRAMES.to_owned()];
        assert!(message.validate().is_ok());
    }

    #[test]
    fn close_reason_serializes_to_compact_json() {
        let close = CloseReason::new("vehicle_unreachable", "dial timed out");

        let json = serde_json::to_string(&close).unwrap();

        assert_eq!(
            json,
            r#"{"reason":"vehicle_unreachable","detail":"dial timed out"}"#
        );
    }

    #[test]
    fn close_reason_deserializes_from_json() {
        let json = br#"{"reason":"vehicle_unreachable","detail":"connection refused"}"#;

        let close: CloseReason = serde_json::from_slice(json).unwrap();

        assert_eq!(close.reason, "vehicle_unreachable");
        assert_eq!(close.detail, "connection refused");
    }

    #[tokio::test]
    async fn close_reason_tunnel_frame_roundtrips_as_kind_0x03() {
        let (mut sender, mut receiver) = duplex(4096);
        let message = TunnelMessage::CloseReason {
            close: CloseReason::new("vehicle_unreachable", "connection refused"),
        };

        write_tunnel_message(&mut sender, &message).await.unwrap();
        let decoded = read_tunnel_message(&mut receiver).await.unwrap();

        assert_eq!(message.kind(), TUNNEL_KIND_CLOSE_REASON);
        assert_eq!(decoded, Some(message));
    }

    #[tokio::test]
    async fn close_reason_frame_has_json_payload() {
        let (mut sender, mut receiver) = duplex(4096);
        write_tunnel_message(
            &mut sender,
            &TunnelMessage::CloseReason {
                close: CloseReason::new("vehicle_unreachable", "dial timed out"),
            },
        )
        .await
        .unwrap();

        let mut header = [0_u8; 5];
        receiver.read_exact(&mut header).await.unwrap();
        assert_eq!(header[0], TUNNEL_KIND_CLOSE_REASON);
        let length = u32::from_be_bytes([header[1], header[2], header[3], header[4]]) as usize;
        let mut body = vec![0_u8; length];
        receiver.read_exact(&mut body).await.unwrap();

        assert_eq!(
            String::from_utf8(body).unwrap(),
            r#"{"reason":"vehicle_unreachable","detail":"dial timed out"}"#
        );
    }

    #[tokio::test]
    async fn tunnel_rejects_invalid_close_reason_json() {
        let (mut sender, mut receiver) = duplex(64);
        sender.write_all(&[TUNNEL_KIND_CLOSE_REASON]).await.unwrap();
        sender.write_all(&2_u32.to_be_bytes()).await.unwrap();
        sender.write_all(b"{}").await.unwrap();

        let error = read_tunnel_message(&mut receiver).await.unwrap_err();
        assert!(matches!(error, TunnelError::Json(_)));
    }
}
