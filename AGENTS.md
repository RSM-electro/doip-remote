# doip-remote — Agent Context

Universal remote DoIP (ISO 13400) tunnel for automotive diagnostics. Written in Rust.

This file is the persistent project memory for AI agents. Read it before making
changes. Update the **Current Status** block at the end of every working day,
and record important architecture decisions as they are made.

## Current Status (обновляй этот блок каждый день)

- **Date:** 2026-12-17
- **Version:** workspace version is `0.2.0`; the TUI header reads
  `env!("CARGO_PKG_VERSION")` (`v0.2.0`) and startup logs `DoIP Remote v0.2.0`.
- **Phase:** The Car no longer has a hardcoded vehicle IP. Target selection is
  explicit `--vehicle-ip`/`DOIP_VEHICLE_IP` first, then 40-byte DoIP Vehicle
  Announcement discovery on UDP `13400` (latest announced source IPv4), then a
  clear configuration error. Car dial failures log OS error details, local source
  IP and failure classification; relay handshake and vehicle connect timeouts are
  separate (10 s each) and name the timed-out phase; `DOIP_CAR_BIND_IP` optionally
  pins the outgoing vehicle socket; structured `close_reason_v1` frames propagate
  Car failure reasons to Diag. TLS/encryption is still the next backend milestone.
- **Done (2026-12-17):** vehicle discovery and dial diagnostics task, 8 stages
  with per-stage commits logged in `CHECKPOINTS.md`. Removed `169.254.19.22`
  from runtime source/help/docs; added UDP `13400` Vehicle Announcement parser
  (source IPv4, VIN, logical address, EID/MAC), dial diagnostics and
  classification, split handshake/vehicle timeouts with phase logs,
  `DOIP_CAR_BIND_IP`, and `CloseReason` (`0x03`, `close_reason_v1`) propagation
  Car→Diag. `cargo test --workspace`: 119 tests pass (58 client, 17 core, 24
  protocol, 1 + 4 server unit, 14 relay, 1 doctest); clippy (`-D warnings`) and
  fmt are clean.
- **Done:** Stage 6/6 — `--mock` mode and final verification. The client is now a
  ratatui dashboard with a menu, dot-aligned status panel, scrolling log console,
  background driver installation, UAC gate and a cleanup modal. `inquire` is gone.
  Follow-up: the key-hint row is now readable (bold yellow keys, cyan actions),
  and `--mock` no longer fakes the connection: the status stays `Disconnected`
  until a real relay session starts.
  UI polish: white bold header, strictly red `[MISSING]`/`[DISCONNECTED]`
  statuses, a `Log File` status row, a bold red `[!]` admin warning marker, and
  a green session-code popup after the Car action.
  Lifecycle: the menu has "4. Uninstall drivers and logs" and "5. Exit"; cleanup
  swaps the file writer for a sink, deletes `doip-remote.log` without Windows
  lock errors and keeps the app running with refreshed statuses.
  **Log location (2026-11-24):** `doip-remote.log` is always created on the
  user's Desktop (`USERPROFILE` on Windows, `HOME` on Linux), falling back to the
  home directory when `Desktop` does not exist. The exact resolved path is logged
  at startup and cleanup deletes that same resolved path.
  **Stage 1 (2026-11-24):** all UI strings translated to English; numeric
  hotkeys `1-5` select and trigger menu items immediately; menu shows numbered
  labels; top hint bar includes `[1-5] - select`.
  **Stage 2 (2026-11-24):** Windows release builds embed a UAC manifest requiring
  admin (`requireAdministrator`, `uiAccess="false"`) via `embed-resource` with
  `.manifest_required()` on Windows hosts (debug omits manifest so tests can run
  without elevation); cleanup confirmation modal uses `Enter` to confirm and
  `Esc` to cancel (no `Y/N`), and `Esc` in modals only closes the modal.
  **Stage 3 (2026-11-24):** cleanup cancels the network `CancellationToken`
  (disconnecting sockets), removes drivers/log, switches logging to a no-op file
  sink, refreshes Npcap/Loopback/Log File to `[MISSING]` and Connection to
  `[DISCONNECTED]`, sets `is_cleaned_up`, disables menu items 1-4 (DarkGray,
  inputs ignored), and leaves only `5. Exit` active.
  **Task 1 (2026-11-24):** exiting while `ConnectionStatus::Connected` shows a
  confirmation modal `[!] Active session. Disconnect and exit? (Enter/Esc)`;
  `Enter` disconnects and exits, `Esc` cancels. Exiting when disconnected/cleaned
  up is immediate.
  **Task 2 (2026-11-24):** cleanup is panic-safe (`catch_unwind`) and never exits;
  sequence: cancel `CancellationToken`, remove Npcap/Loopback, swap file logger to
  sink/drop guard/delete log, force driver/log status refresh, set `is_cleaned_up`
  and lock menu 1-4 (DarkGray, inputs ignored), only `5. Exit` active.
  **Cleanup-crash root cause (2026-11-24, reproduced on Windows 11):** `panic.log`
  hook was added, but repro showed **no panic**. Sending `4` + `Enter` kept the app
  alive; sending `4` + `Enter` + `Enter` made it exit with code 0. Cause: cleanup
  moved `menu_index` to `5. Exit`, so a repeated/auto-repeated Enter immediately
  activated Exit. Fix: leave the selection on the disabled cleanup item after
  cleanup; repeated Enter is ignored, only numeric `5` (or explicit navigation to
  Exit) quits.
  **Hidden-console root cause (2026-11-24, the real "app closes" symptom):** the
  process was often still alive while the window disappeared. The leftover
  elevated process had a hidden console titled
  `Administrator: NPFInstall for Npcap 1.80`, proving that `NPFInstall.exe`
  hijacked the shared console, changed its title and hid it. All driver helper
  commands now run with `CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP` and null
  stdio, so they cannot touch the TUI console. After cleanup the app calls
  `ShowWindow(SW_RESTORE)`, restores the title `DoIP Remote`, re-enables raw mode,
  re-enters the alternate screen and redraws. Post-cleanup `Esc`/`q` are ignored;
  only `5. Exit` or `Ctrl+C` leaves. `cleanup-trace.log` (next to the exe) records
  cleanup steps, console restoration and explicit exit reasons. Scripted release
  run: `4` + `Enter`, repeated `Enter` and `Esc` keep the process and console
  visible; `5` + `Enter` exits with code 0; no `panic.log`. The user then manually
  re-tested the elevated build and confirmed the cleanup screen stays open.
  Shutdown: `net::NetworkService` owns a cancellation token and a join set; every
  exit path cancels it and waits for tasks to drop their sockets.
  Drivers & extras: Npcap is uninstalled via `NPFInstall.exe -n -u` (with a
  stale-file fallback); the Loopback
  adapter is created by first registering a root-enumerated `ROOT\NET\<n>`
  devnode with HardwareID `*MSLOOP` (SetupAPI) and then calling
  `newdev!UpdateDriverForPlugAndPlayDevicesW` with `%SystemRoot%\INF\netloop.inf`
  and removed with `SetupDiRemoveDevice`; the Car code is copied to the clipboard
  on `Enter`; the header shows the
  package version (`v0.1.0`).
  **Windows 11 fix (2026-11-23):** the previous code called
  `UpdateDriverForPlugAndPlayDevicesW` without creating a device, so setupapi
  reported `Unable to find any matching devices` / `0xE000020B`. The fix creates
  the devnode first (next free `ROOT\NET` instance), reuses an existing
  `*MSLOOP` node, and logs SetupAPI HRESULTs in the UI. Runtime-verified on
  Windows 11: `ROOT\NET\0001` = Microsoft KM-TEST Loopback Adapter, visible in
  `Get-NetAdapter`, UI status `Loopback [OK]`, setupapi section ends with
  `Exit status: SUCCESS`.
  Icon/manifest: `crates/doip-client/build.rs` converts `icon.png` into a
  multi-size, PNG-compressed `.ico` (16/32/48/64/128/256), writes a Windows
  manifest requiring administrator privileges, and links both through
  `embed-resource` for Windows targets; the UAC manifest is embedded in release
  builds (`.manifest_required()` on Windows hosts) and omitted in debug builds so
  test binaries can run without elevation.
  **Server checkpoint 1 (2026-11-25):** added `crates/doip-protocol` with the
  versioned relay handshake (`Hello` → `Waiting`/`Paired`/`Error`), `u32`-BE
  length-prefixed JSON control frames capped at 16 KiB, field validation and
  async read/write helpers. `Role` now serializes as `car`/`diag`. 9 protocol
  tests + 17 core tests pass.
  **Server checkpoint 2 (2026-11-25):** added `crates/doip-server` (library +
  binary) with a Tokio accept loop, handshake timeout, session registry,
  token/role checks, pending TTL and pending-session cap, `Waiting`/`Paired`/
  `Error` responses, raw `copy_bidirectional` tunnels, cancellable graceful
  shutdown and CLI flags. 12 integration tests over real loopback TCP cover
  forwarding, 1 MiB payloads, session isolation, wrong token, duplicate role,
  malformed/oversized frames, handshake and pending timeouts, disconnect
  propagation, shutdown and the pending-session cap.
  **Server checkpoint 3 (2026-11-25):** deployed `doip-server` to
  `176.53.237.193`. Installed Debian `build-essential` + rustup 1.100, built the
  release binary, installed `/usr/local/bin/doip-server`, created the system user
  `doip`, and enabled `doip-server.service` (plaintext `0.0.0.0:13500`,
  `Restart=on-failure`, systemd hardening). A public smoke test from the
  workstation paired a session, forwarded 27 bytes both ways and rejected a
  wrong token with `token_mismatch`; the service is `active` and `enabled`.
  Deployment artifacts: `deploy/doip-server.service`, `deploy/README.md`.
  **Client checkpoint 1 (2026-11-25):** integrated the relay into `doip-client`.
  `net::NetworkService` now owns real Car/Diag tasks: both connect to the relay
  with the v1 handshake, wait for `Waiting` → `Paired`, and then bridge raw bytes
  with `copy_bidirectional`. Car dials `vehicle_ip:doip_port` (default
  `127.0.0.1:13400`, `--vehicle`/`DOIP_VEHICLE`); Diag binds a local listener
  (default `127.0.0.1:13400`, `--diag-listen`/`DOIP_DIAG_LISTEN`) before pairing
  and serves the first local diagnostic connection. Relay defaults to
  `176.53.237.193:13500` (`--relay`/`DOIP_RELAY`); `--help`/`--version` were
  added. `ConnectionStatus` gained `Connecting` (`[CONNECTING]`, yellow) and the
  exit confirmation now triggers on any active session, not only `Connected`.
  Network tasks report status/end events to the UI loop; cleanup and exit cancel
  them. 42 client tests pass, including a loopback end-to-end test (real
  `doip-server` + echo vehicle + Car/Diag tasks). The real client binaries were
  also driven through PTYs against both a local relay and the public
  `176.53.237.193:13500`; a 30-byte payload echoed both ways.
  **Server verification (2026-11-26):** the existing rendezvous relay was
  re-verified without changes. `cargo build -p doip-server` is clean and the
  targeted `pairs_and_forwards_bytes_both_ways` integration test passes. A
  standalone two-client run against `127.0.0.1:15600` with the same session
  id/token received `waiting` → `paired` on both sockets and exchanged 9 bytes
  each way; the log showed `paired session` and
  `tunnel closed ... car_to_diag=9 diag_to_car=9`. The production protocol stays
  the shared length-prefixed JSON handshake (`doip-protocol`); it was **not**
  downgraded to first-line `DT1-` + `Arc<Mutex<HashMap>>`.
  **VPS deployment (2026-11-26):** rebuilt `doip-server` natively on the Linux
  workstation (`cargo build --release -p doip-server`), copied it with `scp` to
  `/root/doip-server`, installed it atomically to `/usr/local/bin/doip-server`
  (`install -m 0755 … .new` then `mv`), and restarted the existing
  `doip-server.service`. The binary requires at most `GLIBC_2.34` (checked with
  `objdump -T`); the VPS runs Debian 13.7 with glibc `2.41`, so it is compatible.
  Local and remote SHA-256 match:
  `a4a19b181ba41212840f39fc9d06461d77f839b06e2333d9e8771795b37c304b`.
  The service is `active`/`enabled` (PID 18094) and listens on `0.0.0.0:13500`;
  `ufw` still allows only `22/tcp` and `13500/tcp` (IPv4 + IPv6). A public
  pairing test from the workstation (`deploy-verify-1795684067`) received
  `waiting` → `paired` on both sockets and exchanged 10 bytes (`car→diag`) and
  11 bytes (`diag→car`); the journal logged `paired session` and
  `tunnel closed … car_to_diag=10 diag_to_car=11 elapsed_ms=15`.
  The `doip-relay` SSH alias is **not** configured on this workstation, so the
  commands use `root@176.53.237.193` directly. A second `nohup` instance was
  deliberately avoided because it would collide with the systemd unit on port
  `13500`; the binary accepts `--listen`, not `--port`.
  **Client relay finalized (2026-11-26):** the plaintext relay path is complete
  for the VPS test. The client parses `DT1-...`, uses the relay address embedded
  in the code (Car default `176.53.237.193:13500`), sends the v1 JSON `hello`
  and waits for `waiting` → `paired`. `ConnectionStatus` gained a distinct
  `Waiting` state (`[WAITING]`, yellow) between `Connecting` and `Connected`;
  `connect_relay` emits it on the server's `waiting` reply. A new
  `--hold` / `DOIP_HOLD=1` test mode pairs with the relay and keeps the socket
  open without dialing a vehicle or binding `127.0.0.1:13400` (the Diag skips
  its local listener entirely), so Car and Diag can run on one Windows machine
  without the default-port collision. Hold mode is connectivity-only: it reads
  and discards bytes and is **not** a DoIP tunnel. Verified against the live
  relay: two native clients driven through PTYs paired in session
  `b84615fd-74ed-498a-9c5d-fa1ce48c0e24` (Car saw `waiting for the peer`, both
  logged `Relay paired session`), the server logged `paired session`, and the
  tunnel stayed open 5.4 s until Ctrl+C.
  **Windows build (2026-11-26):** `cargo build --release --target
  x86_64-pc-windows-gnu -p doip-client` produces
  `target/x86_64-pc-windows-gnu/release/doip-client.exe` (PE32+ x86-64, 13 MB)
  with the icon/manifest `.rsrc` embedded. No passwordless root was available on
  this host, so the MinGW-w64 toolchain (binutils 2.47, GCC 16.2, CRT/headers/
  winpthreads 14.0.0) was downloaded from an Arch mirror and extracted to
  `~/.local/mingw`; the target is installed and the toolchain must be on `PATH`
  (`export PATH="$HOME/.local/mingw/usr/bin:$PATH"`).
  **Plaintext L4 proxy (2026-11-27):** finalized the real proxy for ZDS testing.
  The Car pairs, immediately reports `[CONNECTED ✓]`, then dials the vehicle
  (`--vehicle-ip`/`DOIP_VEHICLE_IP`, no built-in default; `--vehicle` kept as an
  alias) and runs `copy_bidirectional` between the vehicle and the relay. The Diag binds
  `127.0.0.1:13400` (`--diag-listen`, a bare IP defaults to port `13400`), pairs,
  reports `[CONNECTED ✓]`, and forwards the first ZDS/local connection with
  `copy_bidirectional`. There is **no post-pair timeout**: the only bounds are
  the 10 s connect/handshake timeouts and the 330 s pre-pair wait; once paired,
  the tunnel stays open until the user exits or a socket closes. When the proxy
  drops (ZDS closed, cable pulled, vehicle gone) the task logs the reason, the UI
  returns to red `[DISCONNECTED]`, `session_active` clears, and the menu is usable
  again — the app never crashes. The CLI now logs the effective vehicle target
  and Diag listener at startup. `--vehicle-ip`/`DOIP_VEHICLE_IP` and
  `--diag-listen`/`DOIP_DIAG_LISTEN` are verified by 45 client tests.
  End-to-end proof with the real binaries: local `doip-server` on
  `127.0.0.1:13500`, Diag on `127.0.0.1:13400`, Car dialing a mock vehicle on
  `127.0.0.1:13401`, and a simulated ZDS; both payloads echoed back
  (`ZDS-routing-activation-request` and a second payload after a 12 s idle
  period), 63 bytes each way, and both apps stayed alive after ZDS closed. The
  relay logged `paired session` and
  `tunnel closed … car_to_diag=63 diag_to_car=63 elapsed_ms=12210`.
  **Vehicle Ethernet discovery (2026-11-29):** captured 15 s on the Intel
  I219-LM `Ethernet` adapter (`169.254.52.60/16`) with `pktmon`. The vehicle at
  `169.254.114.164` sent 16 identical DoIP vehicle announcements, one per second,
  as UDP broadcasts to `255.255.255.255:13400` (source and destination port
  `13400`). DoIP v2 (`0x02/0xFD`), payload type `0x0004`, payload length 32:
  VIN `L6T795ND0TN246438`, logical address `0x1001`, EID
  `5A:45:45:00:00:02` (same as the source MAC), GID `00:00:00:00:00:01`,
  further action `0x00` (no response required). No ARP, no TCP SYN and no other
  Ethernet traffic from the car in the capture.
  **UDP discovery forwarding (2026-11-30):** implemented the interim L4 hack.
  Both clients advertise `tunnel_frames_v1` in `Hello.caps`; the relay echoes the
  other peer's capabilities in `Paired.peer_caps`, and only when **both** peers
  advertise it does the post-pair stream switch to `TunnelMessage` frames
  (`Data` / `UdpBroadcast`). The Car binds `0.0.0.0:13400`, captures the vehicle's
  broadcasts, and forwards the payload over the tunnel; the Diag replays it to
  `255.255.255.255:13400` with `SO_BROADCAST` from an ephemeral source port. The
  replay starts as soon as the relay pairs, before ZDS connects. Old clients or
  an old relay fall back to the original raw byte stream, so the TCP proxy stays
  compatible. 103 workspace tests pass; UDP is disabled in test builds to avoid
  binding port `13400` or looping broadcasts when both roles share a host.
  **Firewall rule lifecycle (2026-11-30):** Windows Firewall blocks inbound UDP
  `13400` by default, which silently drops the vehicle announcements. The client
  now manages an inbound allow rule named `DoIP Remote UDP 13400` (UDP, local
  port `13400`, Domain + Private + Public) through the `windows_firewall` crate.
  `drivers::install_all_blocking` calls `firewall::ensure_rule_exists()` after
  Npcap and Loopback are in place — including the "both drivers already
  installed" path — and `drivers::remove_all()` calls `firewall::remove_rule()`
  even when a driver uninstall fails. The rule is idempotent, so pressing
  `1. Install Drivers` again repairs a missing rule. Non-Windows builds use
  no-op stubs (`ensure`/`remove` return `Ok(())`, `rule_exists` is `false`). The
  status panel gained a `Firewall` row (green `[OK]` / red `[MISSING]`), and
  `drivers_ready()` now requires the rule too, so a missing rule re-enables the
  install action. Logs: `[INFO] Firewall rule ensured for UDP 13400` and
  `[INFO] Firewall rule removed`.
- **Next Step:** Deploy the updated `doip-server` to the VPS, then test real ZDS
  discovery. The new capability exchange needs the new server: an old relay omits
  `Paired.peer_caps`, so the clients log the raw-tunnel fallback and keep UDP
  forwarding off. The Car-side firewall rule is now created/removed with the
  driver lifecycle, so inbound UDP `13400` should work after menu `1`. Optional hardening before TLS: accept a new ZDS connection
  after the first one closes without restarting the session (currently one tunnel
  serves one local DoIP connection) and auto-detect the vehicle IP from the
  captured announcements. If ZDS still does not list the car, check the replayed
  announcement's source IP (it is the Diag host, while the local proxy listens on
  `127.0.0.1:13400`) and consider a loopback replay or `--diag-listen 0.0.0.0`.
  Then TLS at the relay, followed by X25519 + ChaCha20-Poly1305 as decided. The
  remaining Windows 11 checklist items are non-blocking.
- **Repo state:** branch `main`; recent commits include Stage 1-3 UX hardening,
  `feat(ui): add confirmation modal for active session exit`,
  `fix(lifecycle): definitively resolve cleanup crash and implement strict menu blocking`,
  the `panic.log` diagnostics commit, the strict post-cleanup lifecycle fix
  (console isolation, quit fence, hidden-window restoration), the plaintext
  relay protocol, server and deployment checkpoints, client relay integration,
  and the native VPS binary redeploy, and the finalized client relay + Windows
  `windows-gnu` build, the plaintext L4 proxy for ZDS testing, the vehicle
  Ethernet discovery capture, UDP broadcast forwarding for ZDS discovery, and
  the Windows Firewall rule lifecycle.

## Architecture

- **Current focus:** plaintext L4 tunnel works end-to-end. The next backend
  milestone is transport security (TLS at the relay) and then end-to-end
  encryption; client UX hardening continues alongside.
- **Topology:** `Car (Windows) <-> Relay Server (Linux) <-> Diag (Windows)`.
- **Data path (implemented):** the Car connects to the relay, waits for the
  Diag, then dials the vehicle (`--vehicle-ip`/`DOIP_VEHICLE_IP`, otherwise
  discovered via UDP 13400) and forwards raw bytes with `copy_bidirectional`. The Diag connects to the
  same session using a `DT1-...` code, listens on `127.0.0.1:13400`, waits for
  ZDS, and forwards that connection with `copy_bidirectional`. One relay session
  serves one DoIP TCP connection; there is no idle timeout after pairing.
- **L2/L4:** **L4 (proxy) is implemented**. **L2** (Npcap + KM-TEST Loopback) on
  Windows is still planned; the client checks and installs the prerequisites but
  does not capture packets yet.
- **Crypto (planned):** X25519 key agreement + ChaCha20-Poly1305 AEAD. Not
  implemented yet; `token` and `key` in session codes are currently random
  placeholders, not negotiated secrets.
- **UI:** ratatui dashboard (crossterm backend); no WebView2, no `inquire`.
- **Shutdown:** a `tokio_util::sync::CancellationToken`, owned by
  `net::NetworkService` together with a `JoinSet`, stops every network task.
  Finish diagnostics, `Esc`, `q` and `Ctrl+C` cancel the token; shutdown waits up
  to 3 s, aborts stragglers, drops listeners (releasing their ports) and shuts
  down accepted streams.
- **Roles:** `Car` (agent next to the vehicle) and `Diag` (remote technician).

## Workspace layout

```
doip-remote/
├── crates/
│   ├── doip-core/     # SessionCode, Role, errors, session-code tests
│   ├── doip-protocol/ # Relay handshake messages, validation and framing
│   ├── doip-server/   # Plaintext relay (binary + testable library)
│   └── doip-client/   # Interactive ratatui client (binary)
│       ├── build.rs   # PNG -> multi-size ICO + Windows resource linking
│       ├── icon.png   # Source application icon (1254×1254 PNG)
│       └── src/
│           ├── main.rs        # Event loop, menu actions, install events
│           ├── app.rs         # App state, menu items, focus, scroll
│           ├── ui.rs          # ratatui layout, status rows, modals
│           ├── tui.rs         # Terminal init/restore, panic hook, key reader
│           ├── logging.rs     # File + in-memory log layers
│           ├── net.rs         # Cancellation token, network tasks, shutdown
│           └── drivers/       # Npcap/Loopback detection, installation and firewall
├── deploy/           # systemd unit and deployment notes
├── .github/workflows/ # CI: build + test on Ubuntu and Windows
├── Cargo.toml         # Cargo workspace
├── Cargo.lock         # Committed for reproducible application builds
├── rust-toolchain.toml
├── AGENTS.md          # This file
└── README.md
```

Next: integrate the relay into `doip-client`; see the Current Status block.

## Session code format (implemented)

- Prefix: `DT1-`.
- Payload: URL-safe Base64 **without padding** of compact JSON.
- Short JSON keys:

| Key | Field        | Notes                                      |
| --- | ------------ | ------------------------------------------ |
| `r` | `role`       | `car` or `diag`                            |
| `s` | `server`     | Relay address, e.g. `diag.example.com:13500` |
| `n` | `session_id` | Unique session identifier                  |
| `t` | `token`      | Session token (placeholder for now)        |
| `k` | `key`        | Session key (placeholder for now)          |
| `l` | `bridge`     | Bridge mode flag                           |
| `p` | `doip_port`  | DoIP port, default `13400`                 |
| `v` | `vehicle_ip` | Optional; omitted when unknown             |

- `SessionCode::new(role, server, vehicle_ip)` generates UUID-based identifiers,
  `bridge = true`, `doip_port = 13400`.
- `generate()` is infallible; `parse()` returns `doip_core::Error`.
- Parser ignores whitespace anywhere, so codes pasted from wrapped terminal
  output work. Missing `l`/`p`/`v` use defaults. Required fields must be
  non-empty; port `0` is rejected.
- The Car puts the relay address into `server` (`--relay`, default
  `176.53.237.193:13500`) and, when explicitly configured, the vehicle address
  into `vehicle_ip`/`doip_port` (`--vehicle-ip`/`DOIP_VEHICLE_IP`, otherwise
  omitted and discovered via UDP 13400); the Diag parses `server` from
  the code and ignores the vehicle fields. The `role` field records the creator
  (Car), so the Diag still claims `diag` in its own `Hello`.
- The Diag listener defaults to `127.0.0.1:13400`; `doip_port` in the code is the
  **vehicle** port used by the Car, not the local listener.

## Relay protocol (plaintext, v1)

Implemented in `crates/doip-protocol`; shared by `doip-client` and
`doip-server`.

- Handshake only: `u32` big-endian length + compact JSON. Maximum frame 16 KiB.
  The body is read only after the length check, so oversized frames are rejected
  without allocation.
- Client: `{"type":"hello","v":1,"session":"…","token":"…","role":"car|diag","client":"…","caps":["tunnel_frames_v1","close_reason_v1"]}`.
  `session` is required (≤128 bytes), `token` required (≤256 bytes), `client`
  optional (≤64 bytes), `caps` optional (≤8 names of ≤32 bytes). Version must be
  `1`; missing fields keep old clients compatible.
- Server: `waiting`, `paired`, or `error` with a snake_case `code`
  (`bad_frame`, `unsupported_version`, `invalid_hello`, `token_mismatch`,
  `role_taken`, `too_many_sessions`, `pending_timeout`, `handshake_timeout`,
  `server_shutdown`). `paired` includes `peer_caps`, the capabilities advertised
  by the other peer.
- After `paired`, the connection carries raw bytes unless **both** peers
  advertised `tunnel_frames_v1`; in that case both use `TunnelMessage` frames:
  `u8 kind` (`0x01` data, `0x02` UDP broadcast, `0x03` structured close reason)
  + `u32` big-endian payload length + payload (1..=1 MiB). A `0x03` payload is
  JSON `{"reason":"vehicle_unreachable","detail":"..."}`; the Car only sends it
  when the Diag also advertised `close_reason_v1`, and the Diag logs the reason
  instead of a bare EOF. Kind-1/kind-2 framing and relay transparency are
  unchanged.
- Tests: 24 unit tests in `doip-protocol` cover handshake round-trips, JSON
  shape, role serialization, validation, legacy compatibility, tunnel framing,
  clean EOF, unknown/oversized/empty frames, and close-reason JSON round-trips.
- Server rules (`crates/doip-server`): one Car + one Diag per session, matching
  token, duplicate role/token rejected, 10 s handshake timeout, 300 s pending
  TTL, 1024 pending sessions by default, 1 s control-write timeout.
- Tunnel: `tokio::io::copy_bidirectional` with `TCP_NODELAY`, graceful
  cancellation and byte counters in the log.
- CLI: `--listen` (default `0.0.0.0:13500`), `--handshake-timeout`,
  `--pending-timeout`, `--max-pending`; `RUST_LOG` controls log level.
- Deployed relay: `176.53.237.193:13500` (plaintext), systemd unit
  `doip-server.service`, binary `/usr/local/bin/doip-server`, user `doip`.
- 14 integration tests in `doip-server/tests/relay.rs` use real loopback TCP and
  cover forwarding, 1 MiB payloads, isolation, errors, shutdown and capability
  relay/legacy fallback.
- Client rules (`crates/doip-client/src/net.rs`): relay handshake timeout 10 s,
  pairing wait 330 s (server expires at 300 s), vehicle discovery/connect timeout
  10 s; timeout logs name the phase. Local listener binds before pairing. Without
  an explicit target the Car parses 40-byte DoIP Vehicle Announcements on UDP
  13400 and uses the latest source IPv4; dial failures log `ErrorKind`,
  `last_os_error()`, local source IP and timeout/refused/unreachable
  classification. The Car dials the vehicle after `Paired`; the Diag serves one
  local connection per session. Status events: `Connecting` → `Connected` →
  `Disconnected`; task completion sends `NetEvent::Finished`.
- Client CLI: `--relay`, `--vehicle-ip` (alias `--vehicle`), `--diag-listen`,
  `--hold`, `--mock`; matching `DOIP_RELAY`, `DOIP_VEHICLE_IP` (alias
  `DOIP_VEHICLE`), `DOIP_DIAG_LISTEN`, `DOIP_HOLD` environment variables.
  `DOIP_CAR_BIND_IP=<local IPv4>` optionally binds the Car's outgoing vehicle
  socket to that local address before connecting (logged as the bound address);
  invalid values are warned about and ignored.
  `--vehicle-ip`/`DOIP_VEHICLE_IP` has no hardcoded default: when unset the Car
  discovers the vehicle from DoIP Vehicle Announcements on UDP 13400 (or fails
  with instructions to set `DOIP_VEHICLE_IP`); `--diag-listen` defaults to
  `127.0.0.1:13400` and accepts a bare IP.

## Vehicle Ethernet discovery (2026-11-29)

Captured on the Car laptop with the Ethernet cable connected to a Zeekr vehicle
and no ZDS running.

- **Adapter:** `Ethernet` (Intel I219-LM), ifIndex 10, 100 Mbps, MAC
  `98:FA:9B:4F:4A:40`, IPv4 `169.254.52.60/16` (link-local, no DHCP).
- **Capture command:** `pktmon start --etw --comp nics --capture --pkt-size 1500
  -f C:\temp\car_capture.etl`, 15 s, then `pktmon stop` and
  `pktmon etl2pcap C:\temp\car_capture.etl -o C:\temp\car_capture.pcapng`.
- **Vehicle address:** `169.254.114.164` (link-local), source MAC
  `5A:45:45:00:00:02`.
- **Traffic:** 16 identical UDP broadcasts, exactly one per second, from
  `169.254.114.164:13400` to `255.255.255.255:13400`. The Ethernet destination is
  `FF:FF:FF:FF:FF:FF`. No ARP, no TCP SYN, and no other Ethernet frames from the
  car were observed.
- **DoIP header:** version `0x02`, inverse `0xFD`, payload type `0x0004`
  (vehicle announcement / identification response), payload length `0x20` (32).
- **Decoded payload (32 bytes):**
  - VIN: `L6T795ND0TN246438`
  - Logical address: `0x1001`
  - EID: `5A:45:45:00:00:02` (matches the source MAC)
  - GID: `00:00:00:00:00:01`
  - Further action: `0x00` (no further action required)
- **Hex:** `02 fd 00 04 00 00 00 20` +
  `4c 36 54 37 39 35 4e 44 30 54 4e 32 34 36 34 33 38` +
  `10 01` + `5a 45 45 00 00 02` + `00 00 00 00 00 01` + `00`.
- **Implication:** the announcement is unsolicited and the vehicle does not
  expect a response to it. A diagnostic client can still open TCP 13400 to the
  vehicle for routing activation, but that is a separate flow. The relay is
  currently a TCP-only L4 pipe, so it cannot carry this UDP broadcast; to make
  remote discovery work, the Car side must replay the announcement (or synthesize
  an equivalent one with the same VIN/EID/GID/logical address) toward the Diag
  side.
- **Reproduction:** capture with elevated `pktmon`; inspect with
  `pktmon etl2txt <etl> --out <txt> --brief`, or convert to pcapng with
  `pktmon etl2pcap`. `tshark` is not installed on this host, so the capture was
  parsed with a small standalone Rust pcapng parser compiled in `C:\temp`.

## UDP discovery forwarding (2026-11-30)

Interim L4 workaround so ZDS can see the vehicle without an L2/Npcap bridge.

- **Capability negotiation:** both clients send `caps: ["tunnel_frames_v1"]` in
  `Hello`. The relay replies with `Paired { session, peer_caps }` carrying the
  other peer's list. Framing is used only when both sides advertise it; otherwise
  the original raw byte stream is kept, so old clients and the deployed old
  relay still work (just without UDP forwarding).
- **Frames:** `u8 kind` + `u32` BE payload length + payload. `0x01` = DoIP TCP
  bytes, `0x02` = captured UDP announcement. Payloads are 1..=1 MiB.
- **Car:** after pairing, binds `0.0.0.0:13400` (UDP) and forwards every datagram
  whose source port is `13400` as `UdpBroadcast`. Filtering on the source port
  also ignores our own replayed broadcast (ephemeral source port) and prevents a
  feedback loop when both roles run on one host. A bind failure is logged as a
  warning and does not kill the TCP tunnel.
- **Diag:** creates a UDP socket with `SO_BROADCAST` and replays every received
  announcement to `255.255.255.255:13400`. The replay socket uses an ephemeral
  source port because ZDS normally owns UDP `13400`; destination port and payload
  are what matter for discovery. The relay reader starts **before**
  `listener.accept()`, so announcements are replayed even while ZDS has not
  connected yet.
- **Logs:** the UI shows
  `Captured vehicle UDP DoIP announcement.` and
  `Replayed vehicle UDP DoIP announcement to 255.255.255.255:13400.` with byte
  counts and source address.
- **Tests:** test builds compile with `UDP_DISCOVERY_ENABLED = false` to avoid
  binding port `13400` or creating a broadcast loop. A framed end-to-end test
  still runs Car/Diag through a real local `doip-server` with an echo vehicle;
  UDP helper tests cover payload replay over loopback.
- **Deployment:** the VPS relay must be rebuilt after this change. With the old
  server the clients log `Peer uses the raw tunnel; UDP discovery forwarding is
  disabled for this session.` and behave exactly like before.
- **Source-IP caveat:** the replayed datagram's source IP is the Diag host's
  address, not the vehicle's. If ZDS uses the announcement source as the TCP
  target, either point ZDS at `127.0.0.1:13400` (the default listener) or run
  `--diag-listen 0.0.0.0` so the host address is reachable. A loopback copy of
  the announcement is the next fallback if discovery still fails.
- **Firewall caveat:** the Car receives inbound UDP on `13400`, so Windows
  Firewall must allow `doip-client.exe` (or UDP `13400`) on the Ethernet profile.
  This is now automated: menu `1` ensures the `DoIP Remote UDP 13400` rule and
  cleanup removes it. If the log still shows the listener but no `Captured …`
  lines, verify the `Firewall [OK]` row, then confirm the cable/adapter still
  sees the vehicle broadcast with `pktmon`.

## Current TUI behavior

- **Layout:** header (`=== DoIP Remote ===` plus key hints), middle row split
  70/30 into the menu and the dot-aligned status panel, bottom `[ LOGS ]`
  console. Modals are drawn on top. The header title is **white and bold**;
  the package version (`v0.1.0`) is shown in the top-right corner.
- **Key hints:** built from the `HOTKEYS` table in `ui.rs` and rendered as
  `[key] - action • ...`; key caps are bold yellow, separators and action
  descriptions are cyan. Includes `[1-5] - select`.
- **Startup driver check** (before the first frame):
  - Windows: Npcap is detected via
    `%SystemRoot%\System32\Npcap\wpcap.dll`; Loopback is detected by searching
    adapter name/description for `Loopback`/`KM-TEST` via `Get-NetAdapter`
    (`netsh` fallback). Admin rights are probed with `net session`.
  - Linux/non-Windows: stub returning `false`/`false`; admin is `false`.
- **Status panel:** `Admin Rights`, `Npcap`, `Loopback` and `Firewall` (green
  `[OK]` / red `[MISSING]` — a missing value is **never** green), `Log File`
  (green `[EXISTS]` / red `[MISSING]`, based on `doip-remote.log`), and
  `Connection` (red `[DISCONNECTED]`, yellow `[CONNECTING]` during the TCP
  connect/handshake, yellow `[WAITING]` while the relay waits for the peer,
  green `[CONNECTED ✓]` as soon as the relay is paired and the L4 proxy is
  running). `Firewall` tracks the inbound UDP `13400` rule.
- **Menu:** `1. Install Drivers` / `2. I am near the car (Car)` /
  `3. I am a diagnostician (Diag)` / `4. Uninstall drivers and logs` (red) /
  `5. Exit`.
- **Navigation:** `1-5` select and trigger menu items immediately; `↑`/`↓` move
  (or scroll logs), `Enter` activates, `Tab` toggles menu/log focus,
  `PageUp`/`PageDown` scroll the log panel, `Ctrl+C` quits. `Esc` closes a
  popup; in the menu it quits.
- **Logs:** written to `doip-remote.log` on the user's Desktop
  (`[USERPROFILE]\Desktop\doip-remote.log` on Windows, `$HOME/Desktop/...` on
  Linux; falls back to `[home]/doip-remote.log` when `Desktop` is missing) and
  mirrored into the panel by a custom `tracing` layer (ring buffer, 1000 lines). Levels are
  colour-coded; admin warnings start with a bold red `[!]` marker. The file layer
  is reloadable: cleanup disables it while the in-memory mirror keeps working.
  A panic hook writes panic message, location and forced backtrace to
  `panic.log` next to the executable (gitignored via `*.log` and explicit entry).
  A separate `cleanup-trace.log` survives log deletion and records cleanup steps,
  console restoration and explicit exit reasons.
- **Install (Windows):** a background task streams the Npcap 1.80 download with
  percentage progress in the log, runs the installer **without** `/S`, then
  installs the KM-TEST Loopback adapter. That step first ensures a devnode with
  HardwareID `*MSLOOP` exists: an existing one is reused, otherwise the next
  free `ROOT\NET\<n>` instance is created with
  `SetupDiCreateDeviceInfoW` + `SetupDiSetDeviceRegistryPropertyW(SPDRP_HARDWAREID)`
  + `SetupDiCallClassInstaller(DIF_REGISTERDEVICE)`. Only then
  `newdev.dll!UpdateDriverForPlugAndPlayDevicesW` binds the dynamically resolved
  `%SystemRoot%\INF\netloop.inf` (flags
  `INSTALLFLAG_FORCE | INSTALLFLAG_NONINTERACTIVE`); the reboot flag and any
  SetupAPI HRESULT are logged. The menu is locked meanwhile and statuses refresh
  afterwards. After the drivers are in place (or were already installed), the
  inbound UDP `13400` firewall rule is created and the `Firewall` row turns
  green. Without admin rights the action only logs an instruction to restart as
  Administrator.
- **Car:** generates a `DT1-...` code with the configured relay address,
  immediately starts the Car network session (relay pairing, vehicle dial-out,
  bridge), logs the code and opens a popup where it is rendered in green. `Enter`
  copies it to the system clipboard and logs `[INFO] Code copied to clipboard!`;
  `Esc` closes the popup. A second session is refused while one is active.
- **Diag:** opens a popup; typed/pasted code is parsed on `Enter`. The relay
  address comes from the code; the client starts the Diag session, which binds
  `127.0.0.1:13400` (or `--diag-listen`) before pairing and serves the first
  local diagnostic connection.
- **Hold mode (`--hold`, `DOIP_HOLD=1`):** connectivity test without a vehicle or
  local proxy. The Car pairs with the relay and keeps the socket open instead of
  dialing the vehicle; the Diag pairs and skips the local listener entirely. Both
  show `[WAITING]` → `[CONNECTED ✓]` and log `Relay paired session`. Bytes are
  read and discarded; use `Ctrl+C`/menu 5 to end the session. This is the
  recommended way to test two instances on one Windows machine, because the
  normal roles both use `127.0.0.1:13400`.
- **Uninstall drivers and logs:** opens a confirmation popup (`Enter` confirms,
  `Esc` cancels; `Esc` only closes the modal). Confirmed cleanup is panic-safe
  (`catch_unwind`) and never exits/quits. Sequence: (1) cancel `CancellationToken`
  to disconnect sockets, (2) remove Npcap/Loopback and the `DoIP Remote UDP
  13400` firewall rule using console-isolated child processes (the firewall
  removal is attempted even if a driver uninstall fails), (3) swap file logger
  to a no-op sink, drop the old appender guard,
  delete `doip-remote.log`, log `[INFO] Logging disabled, log file deleted`,
  (4) force driver/log status refresh, (5) re-show/re-title the console, re-enable
  raw mode and redraw, (6) set `is_cleaned_up=true`. Menu items 1-4 render
  DarkGray and inputs/hotkeys are ignored; only `5. Exit` remains active.
  Post-cleanup `Esc`/`q` are ignored and a stray `should_quit` without
  `exit_requested` is cleared. Statuses refresh to `Npcap [MISSING]` /
  `Loopback [MISSING]` / `Firewall [MISSING]` / `Log File [MISSING]` /
  `Connection [DISCONNECTED]`.
  Later tracing calls continue through the in-memory UI layer and a kept-alive
  no-op file writer.
- **Exit:** if a session is starting or connected (`session_active`), shows a
  confirmation modal `[!] Active session. Disconnect and exit? (Enter/Esc)`;
  `Enter` cancels the network token, shuts down sockets, and exits, `Esc`
  cancels. If disconnected, exits immediately. After cleanup only `5. Exit` or
  `Ctrl+C` exits; `Esc`/`q` are ignored. All exit paths cancel the network token
  and wait for socket shutdown before process end.
- **`--mock`:** forces admin rights and both driver statuses green so the
  dashboard can be previewed on Linux. The network status is deliberately not
  faked; it only turns green for a real session.
- Networking is **real** on all platforms (the relay is plaintext); driver
  detection, Npcap installation/uninstallation and Loopback creation are real
  only on Windows. Loopback creation was runtime-tested on Windows 11; the other
  Windows paths were compile-checked.

## Windows end-to-end test (plaintext relay)

### Real ZDS L4 proxy test (two machines)

Vehicle side (Car):

1. Copy `doip-client.exe` to the vehicle laptop and open `cmd.exe`.
2. Run `doip-client.exe --vehicle-ip <vehicle-ip>:13400` (or set
   `DOIP_VEHICLE_IP`; leave it unset to use UDP discovery; use the actual
   vehicle/DoIP address if it differs) and press `2`.
3. Press `Enter` on the green popup to copy the `DT1-...` code and send it to the
   technician. The panel goes `[CONNECTING]` → `[WAITING]` → `[CONNECTED ✓]`
   once the Diag pairs; the log shows `Dialing vehicle …` and
   `Tunnel established: vehicle … <-> relay`.

Technician side (Diag):

4. Run `doip-client.exe --diag-listen 127.0.0.1:13400`, press `3`, paste the
   code, press `Enter`.
5. The panel shows `[CONNECTED ✓]` as soon as the relay is paired, and the log
   shows `Relay paired. Waiting for ZDS/local diagnostic client on 127.0.0.1:13400...`.
6. Point ZDS at `127.0.0.1:13400`. The log shows
   `Diagnostic client connected from …` and
   `Tunnel established: relay <-> local client …`; bytes now flow both ways
   until ZDS or the vehicle closes the connection. There is no idle timeout.
7. When the connection drops, both apps log `Tunnel closed.` (or the failure
   reason), the panel turns red `[DISCONNECTED]`, and the menu is usable again.
   Start a new Car session for another run (one session = one DoIP TCP
   connection).

### Connectivity-only test (one machine)

The `windows-gnu` `.exe` needs no administrator rights and no drivers for a
relay connectivity test. On the Windows machine:

1. Copy `doip-client.exe` (13 MB) to a folder, open `cmd.exe` or Windows
   Terminal there.
2. Start the Car in hold mode: `doip-client.exe --hold`, press `2`.
   The green popup shows a `DT1-...` code; press `Enter` to copy it (or select
   and copy it from the log). The status panel goes `[CONNECTING]` →
   `[WAITING]`.
3. Start a second instance: `doip-client.exe --hold`, press `3`, paste the code,
   press `Enter`.
4. Both panels switch to `[CONNECTED ✓]` and the logs show
   `Relay accepted session …` / `Relay paired session …`. The relay journal
   (`journalctl -u doip-server -n 20 --no-pager`) shows `paired session`.
5. `Ctrl+C` (or menu `5. Exit`) closes the socket; the server logs
   `tunnel closed … car_to_diag=0 diag_to_car=0`.

Without `--hold`, both roles use `127.0.0.1:13400` on one machine: the Car dials
the vehicle there and the Diag binds the same port, so the second instance fails
to bind. `--hold` is the supported way to verify pairing to the VPS from one PC.

Windows may show a SmartScreen prompt because the binary is unsigned; choose
"More info" → "Run anyway". Outbound TCP to `13500` is allowed by default, and
no inbound firewall rule is needed.

## Commands

```sh
cd doip-remote
source "$HOME/.cargo/env"   # if cargo is not on PATH
cargo build --workspace
cargo test --workspace
cargo test -p doip-protocol
cargo test -p doip-server
cargo run -p doip-server -- --listen 127.0.0.1:13500
cargo run -p doip-client -- --help
cargo run -p doip-client -- --relay 127.0.0.1:13500 --vehicle-ip 127.0.0.1:13400
cargo run -p doip-client -- --relay 127.0.0.1:13500   # Diag mode (menu 3)
# deployment (see deploy/README.md)
rsync -az --exclude target --exclude .git ./ root@176.53.237.193:/opt/doip-remote/src/
# fast path: build locally, copy the binary, restart the unit
cargo build --release -p doip-server
scp target/release/doip-server root@176.53.237.193:/root/doip-server
ssh root@176.53.237.193 'install -m 0755 /root/doip-server /usr/local/bin/doip-server.new && mv /usr/local/bin/doip-server.new /usr/local/bin/doip-server && systemctl restart doip-server'
cargo run -p doip-client -- --mock   # preview with admin/drivers emulated
cargo run -p doip-client -- --hold   # pair with the relay only (test mode)
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check

# Windows release binary (needs x86_64-pc-windows-gnu + MinGW on PATH)
export PATH="$HOME/.local/mingw/usr/bin:$PATH"
cargo build --release --target x86_64-pc-windows-gnu -p doip-client
# -> target/x86_64-pc-windows-gnu/release/doip-client.exe

# Windows cfg compile check from Linux (no linker needed)
rustup target add x86_64-pc-windows-msvc
cargo check -p doip-client --target x86_64-pc-windows-msvc
cargo clippy -p doip-client --all-targets --target x86_64-pc-windows-msvc -- -D warnings
```

## Last verification (2026-11-26)

- `cargo build --release` — OK.
- `cargo test --workspace` — 29 `doip-client` + 17 `doip-core` tests + 1 doctest,
  all passing.
- Protocol checkpoint (2026-11-25): `cargo test -p doip-protocol -p doip-core`
  — 9 protocol + 17 core tests pass; `cargo clippy -p doip-protocol -p doip-core
  --all-targets -- -D warnings` — clean.
- Server checkpoint (2026-11-25): `cargo test -p doip-server` — 12 integration
  tests + 4 CLI tests + 1 config test pass; `cargo test --workspace` all green;
  `cargo clippy --workspace --all-targets -- -D warnings` clean. Windows target:
  `cargo check`/`clippy -p doip-server --target x86_64-pc-windows-msvc` clean.
- Deployment checkpoint (2026-11-25): `doip-server` is `active` and `enabled` on
  `doip-relay` (`176.53.237.193:13500`). Public smoke test: Car/Diag paired, a
  27-byte payload round-tripped both ways, and a wrong token returned
  `token_mismatch`. Journal shows `paired session` and
  `tunnel closed ... car_to_diag=27 diag_to_car=27`.
- Client checkpoint (2026-11-25): `cargo test -p doip-client` — 42 tests pass,
  including `net::tests::car_and_diag_forward_bytes_through_the_relay`, which
  runs real Car/Diag tasks against a loopback `doip-server` and an echo vehicle.
  `cargo test --workspace` all green; `cargo clippy --workspace --all-targets --
  -D warnings` and `cargo fmt --all --check` clean. Windows target
  `cargo check`/`clippy -p doip-client --target x86_64-pc-windows-msvc` clean
  (only the expected `llvm-rc` warning).
- Public client E2E (2026-11-25): both real `doip-client` binaries were driven
  through PTYs (Car menu 2, Diag menu 3) against `176.53.237.193:13500`; a
  30-byte payload echoed from a local vehicle simulator. Relay journal:
  `paired session ...` and
  `tunnel closed ... car_to_diag=30 diag_to_car=30 elapsed_ms=215`.
- Server rendezvous re-verification (2026-11-26): `cargo build -p doip-server`
  clean; `pairs_and_forwards_bytes_both_ways` passes; a standalone script
  against a local `doip-server` paired two sockets with the same session id and
  exchanged 9 bytes in each direction (`car_to_diag=9 diag_to_car=9`). No
  protocol rewrite was needed.
- VPS binary redeploy (2026-11-26): native `cargo build --release -p doip-server`
  succeeded in 21.5 s; the binary is 2.6 MB and needs at most `GLIBC_2.34`
  (VPS glibc `2.41`). `scp` + atomic `install` + `systemctl restart` left the
  service `active`/`enabled` on PID 18094, listening on `0.0.0.0:13500`.
  SHA-256 matched locally and remotely
  (`a4a19b181ba41212840f39fc9d06461d77f839b06e2333d9e8771795b37c304b`). Public
  pairing test `deploy-verify-1795684067`: `waiting` → `paired`, 10 bytes
  `car→diag`, 11 bytes `diag→car`, `elapsed_ms=15`. `ufw status numbered` shows
  only `22/tcp` and `13500/tcp` for IPv4 and IPv6.
- Client relay finalization (2026-11-26): `cargo test -p doip-client` — 43 tests
  pass, including the new `hold_mode_pairs_and_keeps_the_relay_socket_open`
  (real loopback `doip-server`, `[WAITING]` → `[CONNECTED]`, socket stays open
  until cancellation). `cargo clippy -p doip-client --all-targets -- -D warnings`
  and `cargo fmt --all --check` clean.
- Live hold-mode E2E (2026-11-26): two native clients under PTYs with `--hold`
  against `176.53.237.193:13500` paired session
  `b84615fd-74ed-498a-9c5d-fa1ce48c0e24`; the Car logged `waiting for the peer`
  and both logged `Relay paired session`. Server journal:
  `paired session` then `tunnel closed ... car_to_diag=0 diag_to_car=0
  elapsed_ms=5413` after Ctrl+C.
- Windows cross-build (2026-11-26): `cargo build --release --target
  x86_64-pc-windows-gnu -p doip-client` — OK in 1m02s;
  `target/x86_64-pc-windows-gnu/release/doip-client.exe` is a 13 MB PE32+ x86-64
  console executable with a `.rsrc` section (icon + manifest). Not
  runtime-tested: this host has neither Windows nor Wine.
- L4 proxy E2E (2026-11-27): local `doip-server` on `127.0.0.1:13500`, the real
  `doip-client` binaries under PTYs (Diag on `127.0.0.1:13400`, Car with
  `--vehicle-ip 127.0.0.1:13401`), a mock echo vehicle and a simulated ZDS. Two
  payloads were echoed end-to-end; the second was sent after a 12 s idle period,
  proving there is no post-pair timeout. Both apps stayed alive after ZDS closed
  and logged `Tunnel closed.`; the relay logged `paired session` and
  `tunnel closed … car_to_diag=63 diag_to_car=63 elapsed_ms=12210`. 45 client
  tests, the full workspace suite, `cargo clippy --workspace --all-targets --
  -D warnings` and `cargo fmt --all --check` are clean. The refreshed
  `windows-gnu` `.exe` (13 MB, sha256
  `67cfd1bceaf164c4b6225395f7cb806a8bdc8a54e1b2bf0a5325793b0bc6de2f`) includes
  the L4 proxy.
- `cargo fmt --all --check` and
  `cargo clippy --workspace --all-targets -- -D warnings` — clean.
- Windows target code: `cargo check`/`clippy` for
  `x86_64-pc-windows-msvc` — clean (compile only, not runtime-tested), including
  `newdev!UpdateDriverForPlugAndPlayDevicesW` and `arboard`.
- Icon build: `build.rs` produced a valid 151552-byte ICO with six
  PNG-compressed entries (16/32/48/64/128/256) in `OUT_DIR`; the Windows check
  only warns about the missing `llvm-rc` on Linux, as designed.
- Linux PTY runs — OK: non-admin dashboard with red statuses and bold red `[!]`,
  `Log File [EXISTS]`, white bold header with `v0.1.0`, green Car-code popup,
  clipboard copy on `Enter` (`Code copied to clipboard!`), separate cleanup/exit
  entries, cleanup deletes the log while the app stays alive, graceful Ctrl+C
  shutdown (`Сетевые задачи остановлены, сокеты закрыты`).
- Windows 11 (elevated) runtime run of the rebuilt `doip-client.exe`: pressed
  Enter on "Install Drivers"; log showed devnode creation, INF binding and
  `Loopback [OK]`. `Get-NetAdapter` listed `Ethernet 3` /
  `Microsoft KM-TEST Loopback Adapter`, PnP showed `ROOT\NET\0001`, and
  `setupapi.dev.log` ended the section with `Exit status: SUCCESS`.
- Windows 11 (elevated) cleanup run: pressed "Удалить драйверы и логи" and
  confirmed `Y`. Log showed
  `[OK] Loopback adapter removed successfully (ROOT\NET\0001).`; `Get-NetAdapter`
  and `Get-PnpDevice` no longer listed the adapter, and the stale Npcap files
  were removed. A second install→cleanup cycle reproduced the result with
  statuses re-probed to `[НЕТ]`/`[НЕТ]`. Screenshot:
  `%TEMP%\opencode\doip_cleanup_screen.png`.
- Windows 11 lifecycle check: after cleanup the process remained running
  (`exited=False` 8s later), `Log File` disappeared on disk, and the app
  continued accepting input until an explicit quit. Cleanup never sets
  `should_quit`, cancels the token, or shuts down the tokio runtime.
- The embedded icon on real Windows 11 is **not yet visually confirmed**.
- UDP forwarding (2026-11-30, Windows host): `cargo test --workspace` — 103 tests
  pass (47 client, 17 core, 19 protocol, 1 + 4 server unit, 14 relay, 1 doctest);
  `cargo clippy --workspace --all-targets -- -D warnings` and
  `cargo fmt --all --check` are clean; `cargo build --workspace --release` is OK.
  Runtime verification against the Zeekr is still pending, and the public relay
  must be rebuilt/deployed so the clients negotiate `tunnel_frames_v1`.
- Firewall rule lifecycle (2026-11-30): `cargo test --workspace` — 107 tests pass
  (51 client, 17 core, 19 protocol, 1 + 4 server unit, 14 relay, 1 doctest);
  `cargo clippy --workspace --all-targets -- -D warnings` and
  `cargo fmt --all --check` are clean. Windows compile checks with the new
  dependency: `cargo check` and `cargo clippy -p doip-client --all-targets
  --target x86_64-pc-windows-msvc -- -D warnings` are clean (only the expected
  `llvm-rc` warning). The refreshed `windows-gnu` `.exe` (14 MB, sha256
  `29fa650c9e928311ebb061f79d4f09f2fb1d669680f573ac71d178e2b64b0778`) includes
  the firewall lifecycle. The rule was not runtime-tested on Windows from this
  host (no Windows/Wine); it requires the elevated build.
- Vehicle discovery and dial diagnostics (2026-12-17): `cargo test --workspace`
  — 119 tests pass (58 client, 17 core, 24 protocol, 1 + 4 server unit, 14
  relay, 1 doctest); `cargo check --workspace --all-targets`,
  `cargo clippy --workspace --all-targets -- -D warnings` and
  `cargo fmt --all --check` are clean. Stage commits: `7697854` (audit),
  `7dd85d2` (target selection), `d35517e` (UDP discovery), `b2f88c2` (dial
  diagnostics), `6fdc713` (timeout split), `6386ff8` (`DOIP_CAR_BIND_IP`),
  `26de468` (close reason), plus the Stage 8 test commit.

## Environment notes

- Rust was missing on this machine and was installed via rustup:
  **stable 1.100.0**, profile `minimal`, in `~/.cargo`.
- PATH may not include `~/.cargo/bin`; run `source "$HOME/.cargo/env"` first.
- `rustfmt` and `clippy` were added with `rustup component add rustfmt clippy`.
- The `x86_64-pc-windows-msvc` target is installed for cross-compile checks;
  there is no Windows runtime on this Linux machine.
- Workspace `rust-version` is `1.89`; CI uses the stable channel.
- `reqwest` is a Windows-only target dependency; Linux builds do not compile it.
  Driver installation requires administrator rights on Windows.
- Windows-only crates: `windows 0.62` (newdev API), `windows_firewall 0.8`
  (inbound UDP `13400` rule) and `arboard 3.7` (clipboard, also cross-platform).
  `tokio-util 0.7` provides `CancellationToken`.
- Build dependencies (`crates/doip-client`): `embed-resource 3.0` and
  `image 0.25` (PNG only). `build.rs` generates the `.ico` itself, so no manual
  conversion is needed.
- `rc`/`windres` is not on the default `PATH`, so a Windows cross-build without
  the MinGW toolchain emits
  `embed-resource: compilation not attempted: missing compiler: llvm-rc` as a
  warning and skips the icon. With `~/.local/mingw/usr/bin` on `PATH`, its
  `x86_64-w64-mingw32-windres` compiles and links the resource automatically; a
  resource compilation failure there is a hard error.
- TUI stack: `ratatui 0.26` + `crossterm 0.27`; logs use `tracing-appender 0.2`.
  `inquire` was removed in stage 1.
- Relay host: `176.53.237.193` (`root` SSH key already installed), Debian 13,
  hostname `doip-relay`, 2 vCPU / 3.8 GiB RAM / 2.4 GiB free. `ufw` is active and
  allows `22/tcp` and `13500/tcp`. Rust 1.100 (rustup, minimal profile),
  `build-essential`, git and rsync are installed. The service runs as the system
  user `doip` from `/usr/local/bin/doip-server`; source mirror is
  `/opt/doip-remote/src`.
- The `doip-relay` SSH alias is not configured on this workstation; use
  `root@176.53.237.193` (the key is already installed). The VPS runs Debian 13.7,
  hostname `doip-relay`, glibc `2.41`, which runs binaries built here against
  glibc `2.44` as long as they need at most `GLIBC_2.34`.
- Windows cross-build: the `x86_64-pc-windows-gnu` target is installed and a
  MinGW-w64 toolchain (binutils 2.47, GCC 16.2.0, CRT/headers/winpthreads 14.0.0)
  is extracted to `~/.local/mingw` from Arch packages (no root needed). Add it
  to `PATH` before building:
  `export PATH="$HOME/.local/mingw/usr/bin:$PATH"`. Its `windres` embeds the
  icon and UAC manifest into the `.exe`.
- The relay is plaintext-only for now (no TLS, no end-to-end encryption), so it
  is for development/staging. Do not expose real vehicle traffic yet.

## Conventions

- Edition 2021; stable Rust; `Cargo.lock` is committed.
- `doip-core` has `#![forbid(unsafe_code)]` and `#![warn(missing_docs)]`; keep
  public APIs documented. Isolate any unavoidable `unsafe` in the L2/driver
  layer later, never in the protocol core.
- UI strings are English; code, comments, README and commit messages are English.
- Add unit tests for every parsing/state-machine change.
- Do not commit `/target`, `.env`, credentials, tokens or generated keys.
- Before committing: fmt, clippy with `-D warnings`, workspace tests.

## Windows 11 validation checklist

These items remain open but are **non-blocking** for relay development. Validate
the client and its driver flow on real Windows 11:

- [x] `cargo build --release` and `cargo test --workspace` on Windows 11.
- [ ] Confirm the built `.exe` shows the custom icon in Explorer and on the
      taskbar (the resource is embedded by `build.rs` on Windows).
- [ ] Confirm the dashboard renders correctly in Windows Terminal (colours,
      borders, Cyrillic, `✓`).
- [ ] Run as a normal user without Npcap/Loopback: confirm the red admin status,
      red driver statuses and the admin warning on Install.
- [x] Install drivers from the menu as administrator (Npcap was already
      installed, so only the Loopback path ran; UAC elevation was approved).
- [x] Confirm the SetupAPI result and devnode creation appear in the log panel
      and in `doip-remote.log`.
- [x] Confirm Npcap appears at `%SystemRoot%\System32\Npcap\wpcap.dll`.
- [x] Confirm the KM-TEST adapter appears and is found by `Get-NetAdapter`
      (`ROOT\NET\0001`, `Ethernet 3`).
- [x] Confirm the status turns green after installation without a restart
      (`Loopback [OK]`).
- [ ] Confirm the Car popup copies the code on `Enter` (clipboard contains a
      `DT1-...` string and the log says `Code copied to clipboard!`).
- [ ] Confirm `v0.1.0` appears in the header's top-right corner.
- [x] Confirm "Delete drivers and logs" runs `NPFInstall.exe -n -u`, removes the
      KM-TEST adapter, clears both statuses and deletes the log without a
      sharing violation (`ROOT\NET\0001` and `wpcap.dll` both gone afterwards).
- [ ] Check detection on a localized Windows install (`Get-NetAdapter`/`netsh`
      output may be localized; adapter names/markers should still match).
- [ ] Test failure paths: declined UAC, canceled Npcap wizard, missing
      `netloop.inf`, download error, cleanup `Y/N` and log deletion.
- [ ] Confirm Ctrl+C and window close restore the console (no broken prompt).
- [ ] Validate the Car/Diag relay flow on real Windows 11 (driver checks,
      `127.0.0.1:13400` listener, clipboard code, Ctrl+C shutdown).

## Relay design decisions

Still open:

- [x] Wire framing: `u32` BE length-prefixed JSON for the handshake; raw bytes
      after pairing.
- [x] Handshake/authentication: `session_id` + `token`, one Car and one Diag per
      session, duplicate role and token mismatch rejected.
- [x] Pending-session expiry (300 s TTL) and a pending-session cap (1024).
      Reconnect/rate-limit policy is still open.
- [x] Relay address configuration: `--relay`/`DOIP_RELAY` (default
      `176.53.237.193:13500`), embedded in the session code by the Car.
- [ ] TLS termination at the relay and certificate strategy.
- [ ] Where X25519 + ChaCha20-Poly1305 fits: end-to-end or relay-terminated?
- [x] L4 proxy semantics: one relay session per DoIP TCP connection; raw bytes,
      no DoIP parsing, Diag local listener on 13400.
- [ ] L2 data path later: Npcap capture + KM-TEST Loopback integration.

## How to resume

1. Read this **Current Status** block and the server/client checkpoints.
2. `git log --oneline -5` and `git status` in `doip-remote`.
3. Run `cargo test --workspace` to confirm the baseline.
4. Continue with the next milestone in the **Current Status** block (TLS and
   encryption, or client hardening). The Windows 11 checklist is non-blocking.
   Update this file, then commit.
