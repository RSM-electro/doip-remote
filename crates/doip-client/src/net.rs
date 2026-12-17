//! Relay sessions and network task lifecycle.
//!
//! Two roles share one relay session:
//!
//! * **Car** — connects to the relay, waits for the Diag peer, then dials the
//!   vehicle (`vehicle_ip:doip_port`) and bridges the two sockets. It also
//!   captures UDP DoIP vehicle announcements on port 13400.
//! * **Diag** — opens a local DoIP listener (`127.0.0.1:13400` by default),
//!   waits for the Car peer, then bridges the first local diagnostic
//!   connection to the relay and replays captured announcements as UDP
//!   broadcasts.
//!
//! Both clients advertise [`CAP_TUNNEL_FRAMES`]. When the peer supports it, the
//! post-pair stream carries [`TunnelMessage`] frames so UDP broadcasts can travel
//! next to raw DoIP bytes. Older peers keep the original raw byte-stream bridge.
//! Every task observes a [`CancellationToken`]; [`NetworkService`] owns the token
//! and a [`JoinSet`] of all spawned tasks, and [`NetworkService::shutdown`] waits
//! for them to close their sockets.

use std::{
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    time::Duration,
};

use doip_core::{Role, SessionCode};
use doip_protocol::{
    has_cap, read_message, read_tunnel_message, write_message, write_tunnel_message, ClientMessage,
    CloseReason, Hello, ServerMessage, TunnelMessage, CAP_CLOSE_REASON, CAP_TUNNEL_FRAMES,
    PROTOCOL_VERSION,
};
use tokio::{
    io::{copy_bidirectional, AsyncReadExt, AsyncWriteExt},
    net::{
        tcp::{OwnedReadHalf, OwnedWriteHalf},
        TcpListener, TcpSocket, TcpStream, UdpSocket,
    },
    sync::mpsc::{self, UnboundedSender},
    task::{JoinError, JoinSet},
    time::timeout,
};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::{app::ConnectionStatus, udp};

/// Shutdown budget before remaining network tasks are aborted.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(3);

/// Time allowed for the relay handshake connection (TCP connect to the relay).
const RELAY_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// Time allowed to write the `Hello` control frame during the relay handshake.
const CONTROL_WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// How long the client waits for the second peer after the relay handshake.
///
/// The server expires pending sessions after 300 s; this is a slightly larger
/// client-side bound so the server's `pending_timeout` error usually arrives
/// first.
const RELAY_PAIR_TIMEOUT: Duration = Duration::from_secs(330);

/// Time allowed to wait for a Vehicle Announcement and dial the vehicle.
///
/// Kept separate from [`RELAY_HANDSHAKE_TIMEOUT`] so relay and vehicle phases
/// have independent budgets and log which phase timed out.
const VEHICLE_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Name sent to the relay for its logs.
const CLIENT_NAME: &str = concat!("doip-client/", env!("CARGO_PKG_VERSION"));

/// Payload size of one `TunnelMessage::Data` frame.
const TUNNEL_CHUNK: usize = 64 * 1024;

/// Bound for queued outbound tunnel frames.
const FRAME_CHANNEL_CAPACITY: usize = 64;

/// UDP vehicle discovery is disabled in tests so they never bind port 13400 or
/// create a broadcast loop when both roles run on one machine.
const UDP_DISCOVERY_ENABLED: bool = !cfg!(test);

/// Network state changes surfaced to the UI loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetEvent {
    /// The tunnel status changed.
    Status(ConnectionStatus),
    /// The session ended (paired tunnel closed, error or cancellation).
    Finished,
}

/// Owns all network tasks and the cancellation token that stops them.
#[derive(Debug)]
pub struct NetworkService {
    cancel: CancellationToken,
    events: UnboundedSender<NetEvent>,
    tasks: JoinSet<()>,
}

impl NetworkService {
    /// Creates an idle service. Sessions are started by [`start_car`] and
    /// [`start_diag`].
    ///
    /// [`start_car`]: Self::start_car
    /// [`start_diag`]: Self::start_diag
    #[must_use]
    pub fn new(cancel: CancellationToken, events: UnboundedSender<NetEvent>) -> Self {
        Self {
            cancel,
            events,
            tasks: JoinSet::new(),
        }
    }

    /// Spawns the Car session: relay pairing, vehicle dial-out, bridge.
    ///
    /// With `hold`, the paired relay socket is kept open instead of dialing the
    /// vehicle. This is a connectivity test mode: it needs no vehicle and no
    /// local proxy.
    pub fn start_car(&mut self, session: SessionCode, hold: bool, bind_ip: Option<Ipv4Addr>) {
        let cancel = self.cancel.clone();
        let events = self.events.clone();
        self.tasks.spawn(async move {
            run_car(session, hold, bind_ip, cancel, events).await;
        });
    }

    /// Spawns the Diag session: local listener, relay pairing, bridge.
    ///
    /// With `hold`, no local listener is bound; the paired relay socket is kept
    /// open instead. This avoids the default `13400` collision when both roles
    /// run on the same machine.
    pub fn start_diag(&mut self, session: SessionCode, listen: SocketAddr, hold: bool) {
        let cancel = self.cancel.clone();
        let events = self.events.clone();
        self.tasks.spawn(async move {
            run_diag(session, listen, hold, cancel, events).await;
        });
    }

    /// Cancels every task, waits for the join set to drain and closes sockets.
    pub async fn shutdown(mut self) {
        self.cancel.cancel();

        let drained = tokio::time::timeout(SHUTDOWN_GRACE, async {
            while let Some(result) = self.tasks.join_next().await {
                if let Err(error) = result {
                    warn!("Network task ended with error: {error}");
                }
            }
        })
        .await;

        if drained.is_err() {
            warn!("Network tasks did not stop in time, aborting.");
            self.tasks.abort_all();
            while self.tasks.join_next().await.is_some() {}
        }

        info!("[OK] Network tasks stopped, sockets closed.");
    }
}

/// Connects to the relay and performs the handshake until `Paired`.
///
/// Emits [`ConnectionStatus::Waiting`] as soon as the relay accepts the
/// handshake and reports that the peer is still missing. Returns the paired
/// socket together with the capabilities advertised by the other peer.
async fn connect_relay(
    session: &SessionCode,
    role: Role,
    events: &UnboundedSender<NetEvent>,
) -> io::Result<(TcpStream, Vec<String>)> {
    info!(
        "Connecting to relay {} (session {})...",
        session.server, session.session_id
    );

    let mut stream = timeout(
        RELAY_HANDSHAKE_TIMEOUT,
        TcpStream::connect(session.server.as_str()),
    )
    .await
    .map_err(|_| {
        phase_timeout_error(TimeoutPhase::RelayHandshakeConnect, RELAY_HANDSHAKE_TIMEOUT)
    })??;

    let _ = stream.set_nodelay(true);

    let hello = ClientMessage::Hello(Hello {
        v: PROTOCOL_VERSION,
        session: session.session_id.clone(),
        token: session.token.clone(),
        role,
        client: Some(CLIENT_NAME.to_owned()),
        caps: vec![CAP_TUNNEL_FRAMES.to_owned(), CAP_CLOSE_REASON.to_owned()],
    });

    timeout(CONTROL_WRITE_TIMEOUT, write_message(&mut stream, &hello))
        .await
        .map_err(|_| phase_timeout_error(TimeoutPhase::RelayHandshakeHello, CONTROL_WRITE_TIMEOUT))?
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))?;

    loop {
        let message = timeout(
            RELAY_PAIR_TIMEOUT,
            read_message::<ServerMessage, _>(&mut stream),
        )
        .await
        .map_err(|_| phase_timeout_error(TimeoutPhase::RelayPairWait, RELAY_PAIR_TIMEOUT))?
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))?;

        match message {
            ServerMessage::Waiting { session } => {
                info!("Relay accepted session {session}; waiting for the peer...");
                let _ = events.send(NetEvent::Status(ConnectionStatus::Waiting));
            }
            ServerMessage::Paired { session, peer_caps } => {
                info!("[OK] Relay paired session {session}.");
                if has_cap(&peer_caps, CAP_TUNNEL_FRAMES) {
                    info!("[OK] Peer supports tunnel framing; UDP discovery forwarding is on.");
                } else {
                    info!(
                        "Peer uses the raw tunnel; UDP discovery forwarding is disabled for this session."
                    );
                }
                return Ok((stream, peer_caps));
            }
            ServerMessage::Error { code, message } => {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionRefused,
                    format!("relay rejected the session ({code:?}): {message}"),
                ));
            }
        }
    }
}

/// Car side: pair with the Diag, dial the vehicle and forward both directions.
async fn run_car(
    session: SessionCode,
    hold: bool,
    bind_ip: Option<Ipv4Addr>,
    cancel: CancellationToken,
    events: UnboundedSender<NetEvent>,
) {
    let result = car_session(&session, hold, bind_ip, &cancel, &events).await;

    if let Err(error) = result {
        warn!("Car session failed: {error}");
    }

    let _ = events.send(NetEvent::Finished);
}

async fn car_session(
    session: &SessionCode,
    hold: bool,
    bind_ip: Option<Ipv4Addr>,
    cancel: &CancellationToken,
    events: &UnboundedSender<NetEvent>,
) -> io::Result<()> {
    let (mut relay, peer_caps) = tokio::select! {
        () = cancel.cancelled() => return Err(cancelled_error()),
        result = connect_relay(session, Role::Car, events) => result?,
    };

    // The relay tunnel is live as soon as the peer pairs. The vehicle dial is
    // the next step; a failure there is reported as a disconnect reason.
    let _ = events.send(NetEvent::Status(ConnectionStatus::Connected));

    if hold {
        info!("[OK] Hold mode: relay session paired; no vehicle dial-out.");
        return hold_open(relay, cancel).await;
    }

    let framed = has_cap(&peer_caps, CAP_TUNNEL_FRAMES);
    let (vehicle, vehicle_stream, capture_socket) =
        match car_connect_vehicle(session, bind_ip, cancel).await {
            Ok(resolved) => resolved,
            Err(error) => {
                report_car_failure(&mut relay, &peer_caps, &error).await;
                return Err(error);
            }
        };
    let _ = vehicle_stream.set_nodelay(true);

    if framed {
        info!("[OK] Framed tunnel established: vehicle {vehicle} <-> relay.");
        car_framed(relay, vehicle_stream, capture_socket, cancel).await
    } else {
        info!("[OK] Tunnel established: vehicle {vehicle} <-> relay.");
        let mut vehicle_stream = vehicle_stream;
        bridge(&mut relay, &mut vehicle_stream, "vehicle", cancel).await;
        Ok(())
    }
}

/// Resolves the vehicle target (explicit or discovered) and dials it.
async fn car_connect_vehicle(
    session: &SessionCode,
    bind_ip: Option<Ipv4Addr>,
    cancel: &CancellationToken,
) -> io::Result<(String, TcpStream, Option<UdpSocket>)> {
    let explicit = non_empty(session.vehicle_ip.as_deref());
    let mut capture_socket = None;
    let mut discovered_ip = None;

    if explicit.is_none() && UDP_DISCOVERY_ENABLED {
        let socket = match udp::bind_capture().await {
            Ok(socket) => socket,
            Err(error) => {
                return Err(io::Error::new(
                    error.kind(),
                    format!(
                        "could not bind UDP 0.0.0.0:13400 for vehicle discovery: {error}. \
                         Set DOIP_VEHICLE_IP=<vehicle-ip> (or pass --vehicle-ip <IP[:PORT]>) \
                         to skip discovery."
                    ),
                ));
            }
        };
        info!("[OK] Listening for UDP DoIP Vehicle Announcements on 0.0.0.0:13400 (discovery).");

        let announcement = match timeout(
            VEHICLE_CONNECT_TIMEOUT,
            wait_for_vehicle_announcement(&socket, cancel),
        )
        .await
        {
            Ok(result) => result?,
            Err(_) => {
                let error =
                    phase_timeout_error(TimeoutPhase::VehicleDiscovery, VEHICLE_CONNECT_TIMEOUT);
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!(
                        "{error}. Set DOIP_VEHICLE_IP=<vehicle-ip> (or pass --vehicle-ip \
                         <IP[:PORT]>) to skip discovery."
                    ),
                ));
            }
        };

        discovered_ip = Some(announcement.vehicle_ip.to_string());
        capture_socket = Some(socket);
    }

    let target = select_vehicle_target(session.vehicle_ip.as_deref(), discovered_ip.as_deref())?;
    let vehicle = format_host_port(&target.host, session.doip_port);

    info!(
        vehicle = %vehicle,
        source = target.source.as_str(),
        "Selected vehicle target."
    );
    let vehicle_stream = dial_vehicle(&vehicle, &target.host, session.doip_port, bind_ip).await?;

    Ok((vehicle, vehicle_stream, capture_socket))
}

/// Maps a Car failure to the structured close reason sent to the Diag.
fn car_close_reason(error: &io::Error) -> CloseReason {
    let reason = match error.kind() {
        io::ErrorKind::InvalidInput => "vehicle_not_configured",
        _ => "vehicle_unreachable",
    };
    CloseReason::new(reason, error.to_string())
}

/// Sends a structured close reason to the Diag when the peer supports it.
async fn report_car_failure(relay: &mut TcpStream, peer_caps: &[String], error: &io::Error) {
    if error.kind() == io::ErrorKind::Interrupted {
        return;
    }

    if !has_cap(peer_caps, CAP_TUNNEL_FRAMES) || !has_cap(peer_caps, CAP_CLOSE_REASON) {
        info!("Peer does not support structured close reasons; closing the relay tunnel.");
        return;
    }

    let close = car_close_reason(error);
    info!(
        reason = %close.reason,
        detail = %close.detail,
        "Reporting close reason to Diag."
    );
    let message = TunnelMessage::CloseReason { close };
    if let Err(send_error) = write_tunnel_message(relay, &message).await {
        warn!(%send_error, "Could not send the close reason to Diag.");
    } else {
        let _ = relay.shutdown().await;
    }
}

/// Diag side: open the local listener, pair with the Car and bridge one client.
async fn run_diag(
    session: SessionCode,
    listen: SocketAddr,
    hold: bool,
    cancel: CancellationToken,
    events: UnboundedSender<NetEvent>,
) {
    let result = diag_session(&session, listen, hold, &cancel, &events).await;

    if let Err(error) = result {
        warn!("Diag session failed: {error}");
    }

    let _ = events.send(NetEvent::Finished);
}

async fn diag_session(
    session: &SessionCode,
    listen: SocketAddr,
    hold: bool,
    cancel: &CancellationToken,
    events: &UnboundedSender<NetEvent>,
) -> io::Result<()> {
    if hold {
        let (relay, _peer_caps) = tokio::select! {
            () = cancel.cancelled() => return Err(cancelled_error()),
            result = connect_relay(session, Role::Diag, events) => result?,
        };

        let _ = events.send(NetEvent::Status(ConnectionStatus::Connected));
        info!("[OK] Hold mode: relay session paired; no local listener bound.");
        return hold_open(relay, cancel).await;
    }

    // Bind first: an occupied port fails fast, before the Car is disturbed.
    let listener = TcpListener::bind(listen).await.map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("could not listen on {listen}: {error}"),
        )
    })?;

    serve_diag_inner(listener, session, cancel, events).await
}

/// Serves one already-bound Diag listener (used by the end-to-end test).
#[cfg(test)]
async fn serve_diag(
    listener: TcpListener,
    session: SessionCode,
    cancel: CancellationToken,
    events: UnboundedSender<NetEvent>,
) {
    let result = serve_diag_inner(listener, &session, &cancel, &events).await;

    if let Err(error) = result {
        warn!("Diag session failed: {error}");
    }

    let _ = events.send(NetEvent::Finished);
}

async fn serve_diag_inner(
    listener: TcpListener,
    session: &SessionCode,
    cancel: &CancellationToken,
    events: &UnboundedSender<NetEvent>,
) -> io::Result<()> {
    let listen = listener.local_addr()?;
    info!("[OK] Local DoIP listener on {listen}.");

    let (relay, peer_caps) = tokio::select! {
        () = cancel.cancelled() => return Err(cancelled_error()),
        result = connect_relay(session, Role::Diag, events) => result?,
    };

    let _ = events.send(NetEvent::Status(ConnectionStatus::Connected));

    if has_cap(&peer_caps, CAP_TUNNEL_FRAMES) {
        info!(
            "Relay paired with framing support. Waiting for ZDS/local diagnostic client on {listen}..."
        );
        return serve_diag_framed(listener, relay, cancel).await;
    }

    info!("Relay paired. Waiting for ZDS/local diagnostic client on {listen}...");
    let (mut local, peer) = tokio::select! {
        () = cancel.cancelled() => return Err(cancelled_error()),
        accepted = listener.accept() => accepted?,
    };

    info!("Diagnostic client connected from {peer}.");
    let _ = local.set_nodelay(true);
    info!("[OK] Tunnel established: relay <-> local client {peer}.");

    let mut relay = relay;
    bridge(&mut relay, &mut local, "diagnostic client", cancel).await;
    Ok(())
}

/// Forwards raw bytes until both sides finish or the token is cancelled.
async fn bridge(
    relay: &mut TcpStream,
    local: &mut TcpStream,
    local_name: &'static str,
    cancel: &CancellationToken,
) {
    let _ = relay.set_nodelay(true);
    let _ = local.set_nodelay(true);

    let result = tokio::select! {
        () = cancel.cancelled() => None,
        result = copy_bidirectional(relay, local) => Some(result),
    };

    let _ = relay.shutdown().await;
    let _ = local.shutdown().await;

    match result {
        Some(Ok((relay_to_local, local_to_relay))) => info!(
            local = local_name,
            relay_to_local, local_to_relay, "Tunnel closed."
        ),
        Some(Err(error)) => warn!(local = local_name, %error, "Tunnel failed."),
        None => info!(local = local_name, "Tunnel stopped by cancellation."),
    }
}

/// Car-side framed tunnel: DoIP bytes plus captured UDP announcements.
async fn car_framed(
    relay: TcpStream,
    vehicle: TcpStream,
    capture_socket: Option<UdpSocket>,
    cancel: &CancellationToken,
) -> io::Result<()> {
    let (relay_read, relay_write) = relay.into_split();
    let (vehicle_read, vehicle_write) = vehicle.into_split();
    let (frames_tx, frames_rx) = mpsc::channel(FRAME_CHANNEL_CAPACITY);

    let mut tasks: JoinSet<io::Result<()>> = JoinSet::new();
    tasks.spawn(relay_frame_writer(relay_write, frames_rx));
    tasks.spawn(car_relay_reader(relay_read, vehicle_write));
    tasks.spawn(car_vehicle_reader(vehicle_read, frames_tx.clone()));

    if UDP_DISCOVERY_ENABLED {
        tasks.spawn(car_udp_capture(
            capture_socket,
            frames_tx.clone(),
            cancel.clone(),
        ));
    }
    drop(frames_tx);

    let first = tokio::select! {
        () = cancel.cancelled() => None,
        result = tasks.join_next() => result,
    };
    report_task("car", first);

    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
    Ok(())
}

/// Writes every queued tunnel message to the relay.
async fn relay_frame_writer(
    mut relay: OwnedWriteHalf,
    mut frames: mpsc::Receiver<TunnelMessage>,
) -> io::Result<()> {
    while let Some(message) = frames.recv().await {
        write_tunnel_message(&mut relay, &message).await?;
    }

    let _ = relay.shutdown().await;
    Ok(())
}

/// Car: relay frames to the vehicle; Diag-originated announcements are ignored.
async fn car_relay_reader(mut relay: OwnedReadHalf, mut vehicle: OwnedWriteHalf) -> io::Result<()> {
    while let Some(message) = read_tunnel_message(&mut relay).await? {
        match message {
            TunnelMessage::Data { payload } => {
                vehicle.write_all(&payload).await?;
                vehicle.flush().await?;
            }
            TunnelMessage::UdpBroadcast { .. } => {
                warn!("Ignoring a UDP broadcast frame received by the Car side.");
            }
            TunnelMessage::CloseReason { close } => {
                warn!(
                    reason = %close.reason,
                    detail = %close.detail,
                    "Ignoring a close reason frame received by the Car side."
                );
            }
        }
    }

    let _ = vehicle.shutdown().await;
    Ok(())
}

/// Car: chunks bytes from the vehicle into `Data` frames.
async fn car_vehicle_reader(
    mut vehicle: OwnedReadHalf,
    frames: mpsc::Sender<TunnelMessage>,
) -> io::Result<()> {
    let mut buffer = vec![0_u8; TUNNEL_CHUNK];

    loop {
        let read = vehicle.read(&mut buffer).await?;
        if read == 0 {
            break;
        }

        let message = TunnelMessage::Data {
            payload: buffer[..read].to_vec(),
        };
        if frames.send(message).await.is_err() {
            break;
        }
    }

    Ok(())
}

/// Waits for the first valid DoIP Vehicle Announcement on the discovery socket.
async fn wait_for_vehicle_announcement(
    socket: &UdpSocket,
    cancel: &CancellationToken,
) -> io::Result<udp::VehicleAnnouncement> {
    let mut buffer = vec![0_u8; TUNNEL_CHUNK];

    loop {
        let (read, source) = tokio::select! {
            () = cancel.cancelled() => return Err(cancelled_error()),
            result = socket.recv_from(&mut buffer) => result?,
        };

        // Ignore our own replayed broadcast (ephemeral source port) if both
        // roles happen to run on the same machine.
        if !udp::is_vehicle_announcement(source) {
            continue;
        }

        if let Some(announcement) = udp::parse_vehicle_announcement(&buffer[..read], source) {
            info!(
                vehicle_ip = %announcement.vehicle_ip,
                mac = %announcement.mac_string(),
                vin = %announcement.vin,
                logical_address = %format!("0x{:04X}", announcement.logical_address),
                "Discovered vehicle via DoIP Vehicle Announcement."
            );
            return Ok(announcement);
        }

        info!(
            %source,
            bytes = read,
            "Ignoring a UDP packet from port 13400 that is not a DoIP Vehicle Announcement."
        );
    }
}

/// Car: receives vehicle UDP announcements and queues them for the relay.
///
/// Reuses the socket bound during target discovery when present; otherwise
/// binds `0.0.0.0:13400` now.
async fn car_udp_capture(
    socket: Option<UdpSocket>,
    frames: mpsc::Sender<TunnelMessage>,
    cancel: CancellationToken,
) -> io::Result<()> {
    let socket = match socket {
        Some(socket) => socket,
        None => match udp::bind_capture().await {
            Ok(socket) => socket,
            Err(error) => {
                warn!(
                    %error,
                    "UDP discovery disabled: could not bind 0.0.0.0:13400; continuing with the TCP tunnel."
                );
                // Stay alive so this task cannot be mistaken for a closed tunnel.
                cancel.cancelled().await;
                return Ok(());
            }
        },
    };

    info!("[OK] Receiving vehicle UDP DoIP announcements on 0.0.0.0:13400 for forwarding.");
    let mut buffer = vec![0_u8; TUNNEL_CHUNK];
    let mut last_vehicle_ip = None;

    loop {
        let (read, source) = tokio::select! {
            () = cancel.cancelled() => break,
            result = socket.recv_from(&mut buffer) => result?,
        };

        // Ignore our own replayed broadcast (ephemeral source port) if both
        // roles happen to run on the same machine.
        if !udp::is_vehicle_announcement(source) {
            continue;
        }

        if let Some(announcement) = udp::parse_vehicle_announcement(&buffer[..read], source) {
            let vehicle_ip = announcement.vehicle_ip;
            if last_vehicle_ip != Some(vehicle_ip) {
                if let Some(previous) = last_vehicle_ip {
                    info!(
                        previous = %previous,
                        latest = %vehicle_ip,
                        mac = %announcement.mac_string(),
                        "Multiple vehicle announcements received; using the latest vehicle IP."
                    );
                } else {
                    info!(
                        vehicle_ip = %vehicle_ip,
                        mac = %announcement.mac_string(),
                        vin = %announcement.vin,
                        "Discovered vehicle IP and MAC from UDP announcement."
                    );
                }
                last_vehicle_ip = Some(vehicle_ip);
            }
            info!(
                %source,
                bytes = read,
                vehicle_ip = %vehicle_ip,
                "Captured vehicle UDP DoIP announcement."
            );
        } else {
            info!(
                %source,
                bytes = read,
                "Captured UDP packet from port 13400 (not a DoIP Vehicle Announcement)."
            );
        }

        let message = TunnelMessage::UdpBroadcast {
            payload: buffer[..read].to_vec(),
        };
        if frames.send(message).await.is_err() {
            break;
        }
    }

    Ok(())
}

/// Diag: serve the local client while replaying UDP announcements immediately.
async fn serve_diag_framed(
    listener: TcpListener,
    relay: TcpStream,
    cancel: &CancellationToken,
) -> io::Result<()> {
    let listen = listener.local_addr()?;
    let (relay_read, relay_write) = relay.into_split();
    let (data_tx, data_rx) = mpsc::channel::<Vec<u8>>(FRAME_CHANNEL_CAPACITY);

    let replay = if UDP_DISCOVERY_ENABLED {
        match udp::bind_replay().await {
            Ok(socket) => {
                info!("[OK] UDP replay socket ready (broadcast enabled).");
                Some(socket)
            }
            Err(error) => {
                warn!(
                    %error,
                    "UDP replay disabled: could not create a broadcast socket; continuing with the TCP tunnel."
                );
                None
            }
        }
    } else {
        None
    };

    // Start the relay reader before accepting a local client: announcements must
    // be replayed even while ZDS has not connected yet.
    let mut tasks: JoinSet<io::Result<()>> = JoinSet::new();
    tasks.spawn(diag_relay_reader(
        relay_read,
        data_tx,
        replay,
        cancel.clone(),
    ));

    let accepted = tokio::select! {
        () = cancel.cancelled() => None,
        result = tasks.join_next() => {
            report_task("diag", result);
            None
        }
        accepted = listener.accept() => Some(accepted?),
    };

    let Some((local, peer)) = accepted else {
        tasks.abort_all();
        while tasks.join_next().await.is_some() {}
        return Ok(());
    };

    info!(listen = %listen, "Diagnostic client connected from {peer}.");
    let _ = local.set_nodelay(true);
    info!("[OK] Tunnel established: relay <-> local client {peer}.");

    let (local_read, local_write) = local.into_split();
    tasks.spawn(diag_local_reader(local_read, relay_write));
    tasks.spawn(diag_local_writer(local_write, data_rx));

    let first = tokio::select! {
        () = cancel.cancelled() => None,
        result = tasks.join_next() => result,
    };
    report_task("diag", first);

    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
    Ok(())
}

/// Diag: read frames, forward `Data` to the local client and replay broadcasts.
async fn diag_relay_reader(
    mut relay: OwnedReadHalf,
    data: mpsc::Sender<Vec<u8>>,
    replay: Option<UdpSocket>,
    cancel: CancellationToken,
) -> io::Result<()> {
    loop {
        let message = tokio::select! {
            () = cancel.cancelled() => return Ok(()),
            result = read_tunnel_message(&mut relay) => result?,
        };

        let Some(message) = message else {
            info!("Relay closed the framed tunnel.");
            return Ok(());
        };

        match message {
            TunnelMessage::Data { payload } => {
                if data.send(payload).await.is_err() {
                    info!("Local diagnostic client is gone; stopping the relay reader.");
                    return Ok(());
                }
            }
            TunnelMessage::UdpBroadcast { payload } => {
                replay_announcement(replay.as_ref(), &payload).await;
            }
            TunnelMessage::CloseReason { close } => {
                warn!(
                    reason = %close.reason,
                    detail = %close.detail,
                    "Relay tunnel closed by Car: reason={} detail={}.",
                    close.reason,
                    close.detail
                );
                return Ok(());
            }
        }
    }
}

/// Diag: replays one captured announcement as a UDP broadcast.
async fn replay_announcement(replay: Option<&UdpSocket>, payload: &[u8]) {
    let bytes = payload.len();

    match replay {
        Some(socket) => match udp::send_broadcast(socket, payload).await {
            Ok(()) => info!(
                bytes,
                "Replayed vehicle UDP DoIP announcement to 255.255.255.255:13400."
            ),
            Err(error) => warn!(%error, bytes, "Failed to replay the UDP DoIP announcement."),
        },
        None => warn!(
            bytes,
            "UDP replay socket unavailable; dropping the vehicle announcement."
        ),
    }
}

/// Diag: chunks bytes from the local client into `Data` frames.
async fn diag_local_reader(mut local: OwnedReadHalf, mut relay: OwnedWriteHalf) -> io::Result<()> {
    let mut buffer = vec![0_u8; TUNNEL_CHUNK];

    loop {
        let read = local.read(&mut buffer).await?;
        if read == 0 {
            break;
        }

        let message = TunnelMessage::Data {
            payload: buffer[..read].to_vec(),
        };
        write_tunnel_message(&mut relay, &message).await?;
    }

    let _ = relay.shutdown().await;
    Ok(())
}

/// Diag: writes `Data` payloads received from the relay to the local client.
async fn diag_local_writer(
    mut local: OwnedWriteHalf,
    mut data: mpsc::Receiver<Vec<u8>>,
) -> io::Result<()> {
    while let Some(payload) = data.recv().await {
        local.write_all(&payload).await?;
        local.flush().await?;
    }

    let _ = local.shutdown().await;
    Ok(())
}

/// Logs the outcome of the first tunnel task that finished.
fn report_task(side: &str, outcome: Option<Result<io::Result<()>, JoinError>>) {
    match outcome {
        None => info!(side, "Tunnel stopped by cancellation."),
        Some(Ok(Ok(()))) => info!(side, "Tunnel closed."),
        Some(Ok(Err(error))) => warn!(side, %error, "Tunnel task failed."),
        Some(Err(error)) => warn!(side, %error, "Tunnel task panicked."),
    }
}

/// Keeps a paired relay socket open without a local proxy or vehicle.
///
/// This is the `--hold` connectivity-test mode: bytes are read and discarded so
/// both peers can verify that pairing against the VPS works and the socket stays
/// alive. It is **not** a DoIP tunnel.
async fn hold_open(mut relay: TcpStream, cancel: &CancellationToken) -> io::Result<()> {
    let mut buffer = vec![0_u8; 4096];
    let mut received: u64 = 0;

    loop {
        let read = tokio::select! {
            () = cancel.cancelled() => {
                info!(received, "Hold mode stopped by cancellation.");
                break;
            }
            result = relay.read(&mut buffer) => result?,
        };

        if read == 0 {
            info!(received, "Peer closed the relay connection.");
            break;
        }

        received += read as u64;
        info!(received, bytes = read, "Hold mode: relay socket alive.");
    }

    let _ = relay.shutdown().await;
    Ok(())
}

/// Where the Car got its vehicle target from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VehicleTargetSource {
    /// Explicit `--vehicle-ip` / `DOIP_VEHICLE_IP` / session-code value.
    Explicit,
    /// DoIP Vehicle Announcement captured on UDP 13400.
    Discovered,
}

impl VehicleTargetSource {
    fn as_str(self) -> &'static str {
        match self {
            Self::Explicit => "explicit",
            Self::Discovered => "discovery",
        }
    }
}

/// Resolved vehicle host chosen for the Car dial-out.
#[derive(Debug, Clone, PartialEq, Eq)]
struct VehicleTarget {
    host: String,
    source: VehicleTargetSource,
}

/// Applies target priority: explicit configuration, then discovery, then error.
fn select_vehicle_target(
    explicit: Option<&str>,
    discovered: Option<&str>,
) -> Result<VehicleTarget, io::Error> {
    if let Some(host) = non_empty(explicit) {
        return Ok(VehicleTarget {
            host: host.to_owned(),
            source: VehicleTargetSource::Explicit,
        });
    }

    if let Some(host) = non_empty(discovered) {
        return Ok(VehicleTarget {
            host: host.to_owned(),
            source: VehicleTargetSource::Discovered,
        });
    }

    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "No vehicle IP configured. Set DOIP_VEHICLE_IP=<vehicle-ip> \
         (or pass --vehicle-ip <IP[:PORT]>) and retry.",
    ))
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

/// Formats `host:port`, bracketing IPv6 literals.
fn format_host_port(host: &str, port: u16) -> String {
    if host.parse::<IpAddr>().is_ok_and(|ip| ip.is_ipv6()) && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// How a failed vehicle dial is classified for logs and the close reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DialFailureClass {
    ConnectTimeout,
    ConnectionRefused,
    NetworkUnreachable,
    HostUnreachable,
    Other,
}

impl DialFailureClass {
    fn as_str(self) -> &'static str {
        match self {
            Self::ConnectTimeout => "connect_timeout",
            Self::ConnectionRefused => "connection_refused",
            Self::NetworkUnreachable => "network_unreachable",
            Self::HostUnreachable => "host_unreachable",
            Self::Other => "other",
        }
    }
}

/// Maps an OS error kind and raw errno/WSA code to a dial failure class.
fn classify_dial_failure(kind: io::ErrorKind, raw_os_error: Option<i32>) -> DialFailureClass {
    if let Some(code) = raw_os_error {
        match code {
            // Linux ETIMEDOUT / Windows WSAETIMEDOUT.
            110 | 10060 => return DialFailureClass::ConnectTimeout,
            // Linux ECONNREFUSED / Windows WSAECONNREFUSED.
            111 | 10061 => return DialFailureClass::ConnectionRefused,
            // Linux ENETUNREACH / Windows WSAENETUNREACH.
            101 | 10051 => return DialFailureClass::NetworkUnreachable,
            // Linux EHOSTUNREACH / Windows WSAEHOSTDOWN, WSAEHOSTUNREACH.
            113 | 10064 | 10065 => return DialFailureClass::HostUnreachable,
            _ => {}
        }
    }

    match kind {
        io::ErrorKind::TimedOut => DialFailureClass::ConnectTimeout,
        io::ErrorKind::ConnectionRefused => DialFailureClass::ConnectionRefused,
        io::ErrorKind::NetworkUnreachable => DialFailureClass::NetworkUnreachable,
        io::ErrorKind::HostUnreachable => DialFailureClass::HostUnreachable,
        _ => DialFailureClass::Other,
    }
}

fn classify_dial_error(error: &io::Error) -> DialFailureClass {
    classify_dial_failure(error.kind(), error.raw_os_error())
}

/// Best-effort local source IP the OS would use to reach `host:port`.
///
/// A connected UDP socket performs route selection without sending packets, so
/// this works even when the TCP dial failed before a socket existed.
async fn probe_local_source_ip(host: &str, port: u16, bind_ip: Option<Ipv4Addr>) -> Option<IpAddr> {
    let target = if let Some(bind_ip) = bind_ip {
        let mut addresses = tokio::net::lookup_host((host, port)).await.ok()?;
        let target = addresses.find(SocketAddr::is_ipv4)?;
        let socket = UdpSocket::bind(SocketAddr::new(IpAddr::V4(bind_ip), 0))
            .await
            .ok()?;
        socket.connect(target).await.ok()?;
        return socket.local_addr().ok().map(|address| address.ip());
    } else {
        tokio::net::lookup_host((host, port)).await.ok()?.next()?
    };

    let bind = if target.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    };
    let socket = UdpSocket::bind(bind).await.ok()?;
    socket.connect(target).await.ok()?;
    socket.local_addr().ok().map(|address| address.ip())
}

/// Connects the TCP socket to the vehicle, optionally from a fixed local IPv4.
async fn connect_vehicle_tcp(
    vehicle: &str,
    host: &str,
    port: u16,
    bind_ip: Option<Ipv4Addr>,
) -> io::Result<TcpStream> {
    let Some(bind_ip) = bind_ip else {
        return TcpStream::connect(vehicle).await;
    };

    let target = tokio::net::lookup_host((host, port))
        .await?
        .find(SocketAddr::is_ipv4)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::AddrNotAvailable,
                format!("no IPv4 address found for vehicle {vehicle}"),
            )
        })?;
    let socket = TcpSocket::new_v4()?;
    let bind_address = SocketAddr::new(IpAddr::V4(bind_ip), 0);
    socket.bind(bind_address).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("could not bind outgoing vehicle socket to {bind_address}: {error}"),
        )
    })?;
    let bound = socket.local_addr()?;
    info!(
        vehicle = %vehicle,
        target = %target,
        bound_addr = %bound,
        "Bound outgoing vehicle socket to local address {bound}."
    );
    socket.connect(target).await
}

/// Dial the vehicle with diagnostics on both success and failure.
async fn dial_vehicle(
    vehicle: &str,
    host: &str,
    port: u16,
    bind_ip: Option<Ipv4Addr>,
) -> io::Result<TcpStream> {
    info!("Dialing vehicle {vehicle}...");

    let result = timeout(
        VEHICLE_CONNECT_TIMEOUT,
        connect_vehicle_tcp(vehicle, host, port, bind_ip),
    )
    .await;

    let error = match result {
        Ok(Ok(stream)) => {
            match stream.local_addr() {
                Ok(local) => info!(
                    vehicle = %vehicle,
                    local_addr = %local,
                    local_ip = %local.ip(),
                    "Connected to vehicle."
                ),
                Err(error) => info!(
                    vehicle = %vehicle,
                    %error,
                    "Connected to vehicle (local_addr unavailable)."
                ),
            }
            return Ok(stream);
        }
        Ok(Err(error)) => io::Error::new(
            error.kind(),
            format!("could not connect to the vehicle at {vehicle}: {error}"),
        ),
        Err(_) => phase_timeout_error(TimeoutPhase::VehicleConnect, VEHICLE_CONNECT_TIMEOUT),
    };

    let classification = classify_dial_error(&error);
    let last_os_error = io::Error::last_os_error();
    let local_source_ip = probe_local_source_ip(host, port, bind_ip).await;

    warn!(
        vehicle = %vehicle,
        error_kind = ?error.kind(),
        raw_os_error = ?error.raw_os_error(),
        last_os_error = %last_os_error,
        last_os_error_raw = ?last_os_error.raw_os_error(),
        local_source_ip = ?local_source_ip,
        classification = %classification.as_str(),
        "Vehicle dial failed: {classification:?}."
    );

    Err(io::Error::new(
        error.kind(),
        format!(
            "vehicle unreachable at {vehicle} ({}): {error}",
            classification.as_str()
        ),
    ))
}

/// Network phase that can time out; logged verbatim so failures are unambiguous.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TimeoutPhase {
    RelayHandshakeConnect,
    RelayHandshakeHello,
    RelayPairWait,
    VehicleDiscovery,
    VehicleConnect,
}

impl TimeoutPhase {
    fn as_str(self) -> &'static str {
        match self {
            Self::RelayHandshakeConnect => "relay handshake (TCP connect)",
            Self::RelayHandshakeHello => "relay handshake (Hello write)",
            Self::RelayPairWait => "relay pair wait (waiting for peer)",
            Self::VehicleDiscovery => "vehicle discovery (UDP 13400)",
            Self::VehicleConnect => "vehicle connect",
        }
    }
}

fn timeout_error(phase: TimeoutPhase, duration: Duration) -> io::Error {
    io::Error::new(
        io::ErrorKind::TimedOut,
        format!(
            "timed out during {} after {} s",
            phase.as_str(),
            duration.as_secs()
        ),
    )
}

fn phase_timeout_error(phase: TimeoutPhase, duration: Duration) -> io::Error {
    let error = timeout_error(phase, duration);
    warn!(
        phase = phase.as_str(),
        timeout_secs = duration.as_secs(),
        "{error}"
    );
    error
}

fn cancelled_error() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "session cancelled")
}

#[cfg(test)]
mod tests {
    use super::*;
    use doip_protocol::{ErrorCode, MAX_CONTROL_FRAME};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        sync::mpsc,
    };

    fn session(relay: SocketAddr, id: &str, token: &str, role: Role) -> SessionCode {
        SessionCode {
            role,
            server: relay.to_string(),
            session_id: id.to_owned(),
            token: token.to_owned(),
            key: "test-key".to_owned(),
            bridge: true,
            doip_port: 13400,
            vehicle_ip: None,
        }
    }

    fn drain(receiver: &mut mpsc::UnboundedReceiver<NetEvent>) -> Vec<NetEvent> {
        let mut events = Vec::new();
        while let Ok(event) = receiver.try_recv() {
            events.push(event);
        }
        events
    }

    #[test]
    fn explicit_vehicle_target_overrides_discovery() {
        let target = select_vehicle_target(Some("192.0.2.10"), Some("192.0.2.20")).expect("target");

        assert_eq!(target.host, "192.0.2.10");
        assert_eq!(target.source, VehicleTargetSource::Explicit);
    }

    #[test]
    fn discovered_vehicle_target_is_used_without_explicit_config() {
        let target = select_vehicle_target(None, Some("192.0.2.20")).expect("target");

        assert_eq!(target.host, "192.0.2.20");
        assert_eq!(target.source, VehicleTargetSource::Discovered);
    }

    #[test]
    fn missing_vehicle_target_explains_doip_vehicle_ip() {
        let error = select_vehicle_target(None, None).expect_err("must fail");

        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(error.to_string().contains("DOIP_VEHICLE_IP"));
        assert!(error.to_string().contains("--vehicle-ip"));
    }

    #[test]
    fn dial_failure_classification_maps_kinds_and_os_codes() {
        use io::ErrorKind;

        assert_eq!(
            classify_dial_failure(ErrorKind::TimedOut, None),
            DialFailureClass::ConnectTimeout
        );
        assert_eq!(
            classify_dial_failure(ErrorKind::ConnectionRefused, None),
            DialFailureClass::ConnectionRefused
        );
        assert_eq!(
            classify_dial_failure(ErrorKind::NetworkUnreachable, None),
            DialFailureClass::NetworkUnreachable
        );
        assert_eq!(
            classify_dial_failure(ErrorKind::HostUnreachable, None),
            DialFailureClass::HostUnreachable
        );
        assert_eq!(
            classify_dial_failure(ErrorKind::Other, Some(10060)),
            DialFailureClass::ConnectTimeout
        );
        assert_eq!(
            classify_dial_failure(ErrorKind::Other, Some(10061)),
            DialFailureClass::ConnectionRefused
        );
        assert_eq!(
            classify_dial_failure(ErrorKind::Other, Some(10051)),
            DialFailureClass::NetworkUnreachable
        );
        assert_eq!(
            classify_dial_failure(ErrorKind::Other, Some(10065)),
            DialFailureClass::HostUnreachable
        );
        assert_eq!(
            classify_dial_failure(ErrorKind::Other, Some(10060)),
            DialFailureClass::ConnectTimeout
        );
        assert_eq!(
            classify_dial_failure(ErrorKind::Other, Some(111)),
            DialFailureClass::ConnectionRefused
        );
        assert_eq!(
            classify_dial_failure(ErrorKind::Other, Some(101)),
            DialFailureClass::NetworkUnreachable
        );
        assert_eq!(
            classify_dial_failure(ErrorKind::Other, Some(113)),
            DialFailureClass::HostUnreachable
        );
        assert_eq!(
            classify_dial_failure(ErrorKind::Other, None),
            DialFailureClass::Other
        );
        assert_eq!(
            classify_dial_failure(ErrorKind::ConnectionReset, Some(9999)),
            DialFailureClass::Other
        );
    }

    #[test]
    fn timeouts_are_split_and_name_the_timed_out_phase() {
        assert_eq!(RELAY_HANDSHAKE_TIMEOUT, Duration::from_secs(10));
        assert_eq!(VEHICLE_CONNECT_TIMEOUT, Duration::from_secs(10));

        let relay = timeout_error(TimeoutPhase::RelayHandshakeConnect, RELAY_HANDSHAKE_TIMEOUT);
        let vehicle = timeout_error(TimeoutPhase::VehicleConnect, VEHICLE_CONNECT_TIMEOUT);

        assert_eq!(relay.kind(), io::ErrorKind::TimedOut);
        assert_eq!(vehicle.kind(), io::ErrorKind::TimedOut);
        assert!(relay.to_string().contains("relay handshake"));
        assert!(relay.to_string().contains("10 s"));
        assert!(vehicle.to_string().contains("vehicle connect"));
        assert_ne!(relay.to_string(), vehicle.to_string());
        assert_ne!(
            TimeoutPhase::RelayHandshakeConnect.as_str(),
            TimeoutPhase::VehicleConnect.as_str()
        );
    }

    #[test]
    fn car_close_reason_maps_configuration_and_unreachable_errors() {
        let missing_config = car_close_reason(&io::Error::new(
            io::ErrorKind::InvalidInput,
            "no vehicle IP",
        ));
        assert_eq!(missing_config.reason, "vehicle_not_configured");
        assert!(missing_config.detail.contains("no vehicle IP"));

        let unreachable = car_close_reason(&io::Error::new(
            io::ErrorKind::TimedOut,
            "timed out during vehicle connect after 10 s",
        ));
        assert_eq!(unreachable.reason, "vehicle_unreachable");
        assert!(unreachable.detail.contains("vehicle connect"));
    }

    #[tokio::test]
    async fn car_failure_sends_a_structured_close_reason_frame() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = listener.local_addr().expect("address");

        let peer = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let ClientMessage::Hello(hello) = read_message::<ClientMessage, _>(&mut socket)
                .await
                .expect("read hello");
            write_message(
                &mut socket,
                &ServerMessage::Paired {
                    session: hello.session,
                    peer_caps: vec![CAP_TUNNEL_FRAMES.to_owned(), CAP_CLOSE_REASON.to_owned()],
                },
            )
            .await
            .expect("write paired");
            read_tunnel_message(&mut socket).await.expect("read frame")
        });

        let (events, _receiver) = mpsc::unbounded_channel();
        let cancel = CancellationToken::new();
        let car = session(address, "close-reason", "token", Role::Car);
        run_car(car, false, None, cancel, events).await;

        let message = peer
            .await
            .expect("peer task")
            .expect("close reason frame must be sent");
        match message {
            TunnelMessage::CloseReason { close } => {
                assert_eq!(close.reason, "vehicle_not_configured");
                assert!(close.detail.contains("DOIP_VEHICLE_IP"));
            }
            other => panic!("expected close reason, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn shutdown_stops_an_idle_service_promptly() {
        let cancel = CancellationToken::new();
        let (events, _receiver) = mpsc::unbounded_channel();
        let service = NetworkService::new(cancel, events);

        tokio::time::timeout(Duration::from_secs(2), service.shutdown())
            .await
            .expect("shutdown must not hang");
    }

    #[tokio::test]
    async fn handshake_waits_for_waiting_then_pairs() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = listener.local_addr().expect("address");

        let relay = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let ClientMessage::Hello(hello) = read_message::<ClientMessage, _>(&mut socket)
                .await
                .expect("read hello");

            assert_eq!(hello.role, Role::Car);
            assert_eq!(hello.session, "handshake-session");
            assert!(has_cap(&hello.caps, CAP_TUNNEL_FRAMES));

            write_message(
                &mut socket,
                &ServerMessage::Waiting {
                    session: hello.session.clone(),
                },
            )
            .await
            .expect("write waiting");
            write_message(
                &mut socket,
                &ServerMessage::Paired {
                    session: hello.session,
                    peer_caps: Vec::new(),
                },
            )
            .await
            .expect("write paired");
        });

        let (events, mut receiver) = mpsc::unbounded_channel();
        let (stream, peer_caps) = connect_relay(
            &session(address, "handshake-session", "token", Role::Car),
            Role::Car,
            &events,
        )
        .await
        .expect("paired stream");

        assert!(stream.peer_addr().is_ok());
        assert!(peer_caps.is_empty());
        assert!(drain(&mut receiver).contains(&NetEvent::Status(ConnectionStatus::Waiting)));
        relay.await.expect("relay task");
    }

    #[tokio::test]
    async fn handshake_reports_peer_capabilities() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = listener.local_addr().expect("address");

        let relay = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let ClientMessage::Hello(hello) = read_message::<ClientMessage, _>(&mut socket)
                .await
                .expect("read hello");

            write_message(
                &mut socket,
                &ServerMessage::Paired {
                    session: hello.session,
                    peer_caps: vec![CAP_TUNNEL_FRAMES.to_owned()],
                },
            )
            .await
            .expect("write paired");
        });

        let (events, _receiver) = mpsc::unbounded_channel();
        let (_stream, peer_caps) = connect_relay(
            &session(address, "caps-session", "token", Role::Diag),
            Role::Diag,
            &events,
        )
        .await
        .expect("paired stream");

        assert_eq!(peer_caps, vec![CAP_TUNNEL_FRAMES.to_owned()]);
        relay.await.expect("relay task");
    }

    #[tokio::test]
    async fn handshake_error_is_reported() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = listener.local_addr().expect("address");

        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let _ = read_message::<ClientMessage, _>(&mut socket)
                .await
                .expect("read hello");
            write_message(
                &mut socket,
                &ServerMessage::error(ErrorCode::TokenMismatch, "session token does not match"),
            )
            .await
            .expect("write error");
        });

        let (events, _receiver) = mpsc::unbounded_channel();
        let error = connect_relay(
            &session(address, "wrong-token", "token", Role::Car),
            Role::Car,
            &events,
        )
        .await
        .expect_err("handshake must fail");

        assert_eq!(error.kind(), io::ErrorKind::ConnectionRefused);
        assert!(error.to_string().contains("TokenMismatch"));
    }

    #[tokio::test]
    async fn oversized_handshake_reply_is_rejected() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = listener.local_addr().expect("address");

        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let _ = read_message::<ClientMessage, _>(&mut socket).await;
            let length = u32::try_from(MAX_CONTROL_FRAME + 1).expect("length fits");
            socket
                .write_all(&length.to_be_bytes())
                .await
                .expect("write length");
        });

        let (events, _receiver) = mpsc::unbounded_channel();
        let error = connect_relay(
            &session(address, "oversized", "token", Role::Car),
            Role::Car,
            &events,
        )
        .await
        .expect_err("oversized reply must fail");

        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    /// Echoes every byte until the peer closes.
    async fn spawn_echo_vehicle() -> (SocketAddr, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind echo");
        let address = listener.local_addr().expect("echo address");

        let task = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept echo");
            let mut buffer = [0_u8; 1024];

            loop {
                match socket.read(&mut buffer).await {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        if socket.write_all(&buffer[..read]).await.is_err() {
                            break;
                        }
                    }
                }
            }
        });

        (address, task)
    }

    /// Waits until the status stream reports `Connected`, returning every event.
    async fn wait_for_connected(rx: &mut mpsc::UnboundedReceiver<NetEvent>) -> Vec<NetEvent> {
        let mut seen = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);

        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            let event = timeout(remaining, rx.recv())
                .await
                .expect("timed out waiting for Connected")
                .expect("event channel closed");

            seen.push(event);
            if event == NetEvent::Status(ConnectionStatus::Connected) {
                return seen;
            }
        }
    }

    #[tokio::test]
    async fn hold_mode_pairs_and_keeps_the_relay_socket_open() {
        let relay = doip_server::Server::bind(doip_server::Config {
            listen: "127.0.0.1:0".parse().expect("relay address"),
            handshake_timeout: Duration::from_secs(2),
            pending_timeout: Duration::from_secs(10),
            max_pending_sessions: 8,
        })
        .await
        .expect("bind relay");

        let car = session(relay.local_addr(), "hold-e2e", "shared-token", Role::Car);
        let diag = session(relay.local_addr(), "hold-e2e", "shared-token", Role::Diag);

        let cancel = CancellationToken::new();
        let (car_tx, mut car_rx) = mpsc::unbounded_channel();
        let (diag_tx, mut diag_rx) = mpsc::unbounded_channel();

        let car_task = tokio::spawn(run_car(car, true, None, cancel.clone(), car_tx));
        let diag_task = tokio::spawn(run_diag(
            diag,
            "127.0.0.1:0".parse().expect("listen address"),
            true,
            cancel.clone(),
            diag_tx,
        ));

        let car_events = wait_for_connected(&mut car_rx).await;
        let diag_events = wait_for_connected(&mut diag_rx).await;

        // The second peer is paired immediately, so only the first one observes
        // `Waiting`; both must end up `Connected`.
        assert!(
            car_events.contains(&NetEvent::Status(ConnectionStatus::Waiting))
                || diag_events.contains(&NetEvent::Status(ConnectionStatus::Waiting)),
            "the first peer must observe the waiting state"
        );

        // Hold mode keeps the paired socket open until the session is cancelled.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(
            !car_task.is_finished(),
            "the Car hold session must stay alive after pairing"
        );

        cancel.cancel();

        timeout(Duration::from_secs(10), car_task)
            .await
            .expect("car task timed out")
            .expect("car task panicked");
        timeout(Duration::from_secs(10), diag_task)
            .await
            .expect("diag task timed out")
            .expect("diag task panicked");

        relay.shutdown().await;
    }

    #[tokio::test]
    async fn car_and_diag_forward_bytes_through_the_relay() {
        let (vehicle, vehicle_task) = spawn_echo_vehicle().await;

        let relay = doip_server::Server::bind(doip_server::Config {
            listen: "127.0.0.1:0".parse().expect("relay address"),
            handshake_timeout: Duration::from_secs(2),
            pending_timeout: Duration::from_secs(10),
            max_pending_sessions: 8,
        })
        .await
        .expect("bind relay");

        let local_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind local");
        let local_address = local_listener.local_addr().expect("local address");

        let car_session = SessionCode {
            vehicle_ip: Some(vehicle.ip().to_string()),
            doip_port: vehicle.port(),
            ..session(relay.local_addr(), "client-e2e", "shared-token", Role::Car)
        };
        let diag_session = session(relay.local_addr(), "client-e2e", "shared-token", Role::Diag);

        let cancel = CancellationToken::new();
        let (car_tx, mut car_rx) = mpsc::unbounded_channel();
        let (diag_tx, mut diag_rx) = mpsc::unbounded_channel();

        let diag_cancel = cancel.clone();
        let diag_task = tokio::spawn(serve_diag(
            local_listener,
            diag_session,
            diag_cancel,
            diag_tx,
        ));
        let car_cancel = cancel.clone();
        let car_task = tokio::spawn(run_car(car_session, false, None, car_cancel, car_tx));

        let mut tester = TcpStream::connect(local_address)
            .await
            .expect("connect local Diagnostic client");
        tester
            .write_all(b"echo through the relay")
            .await
            .expect("write payload");

        let mut echo = vec![0_u8; b"echo through the relay".len()];
        timeout(Duration::from_secs(10), tester.read_exact(&mut echo))
            .await
            .expect("echo timed out")
            .expect("read echo");
        assert_eq!(echo, b"echo through the relay");

        drop(tester);

        timeout(Duration::from_secs(10), car_task)
            .await
            .expect("car task timed out")
            .expect("car task panicked");
        timeout(Duration::from_secs(10), diag_task)
            .await
            .expect("diag task timed out")
            .expect("diag task panicked");

        assert!(drain(&mut car_rx).contains(&NetEvent::Status(ConnectionStatus::Connected)));
        assert!(drain(&mut diag_rx).contains(&NetEvent::Status(ConnectionStatus::Connected)));

        relay.shutdown().await;
        let _ = vehicle_task.await;
    }
}
