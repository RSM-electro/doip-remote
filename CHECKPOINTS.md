# Checkpoints — vehicle target discovery and dial diagnostics

Resume protocol: read this file top-to-bottom, find the last entry. If its status is
`in_progress`, finish its "Next action" first; if `done`, continue with the next stage.

## Stage 1 — Locate wrong/hardcoded IPs + plan

- **Status:** done
- **Timestamp:** 2026-12-17T19:48:38+03:00
- **Commit:** 76978541029e170451b47d14afde66243c33a2f6
- **Summary:** Audited all `169.254.19.22` and vehicle/link-local literals; wrote
  findings and the 8-stage plan. `cargo check --workspace` and
  `cargo test --workspace` pass (105 tests). No source edits.

### Audit findings (pre-edit)

`169.254.19.22` (wrong hardcoded target):

- `crates/doip-client/src/main.rs:39-41` — runtime `DEFAULT_VEHICLE_IP`.
- `crates/doip-client/src/main.rs:52` — help text default.
- `crates/doip-client/src/main.rs:1102-1107` — unit tests for address parsing.
- `README.md:13` — status doc.
- `AGENTS.md:187,270,344,394,589` — defaults/usage docs.

Other vehicle/link-local literals:

- `crates/doip-client/src/udp.rs:78,81` — `169.254.114.164` in unit tests (example only).
- `AGENTS.md:207,208,403,407,410` — historical capture records (not runtime).

Other private IPs are test examples only (`crates/doip-client/src/main.rs` tests,
`crates/doip-core/src/code.rs` tests); no runtime vehicle IPs in configs.

### Plan

| Stage | Checkpoint | Scope |
| --- | --- | --- |
| 1 | Audit + plan | Report IP occurrences; write plan to log (no source edits) |
| 2 | Target selection | Remove hardcoded default; explicit CLI/config/env `DOIP_VEHICLE_IP` > discovery > clear error; update help/docs; tests for priority |
| 3 | Vehicle discovery | UDP `0.0.0.0:13400` with broadcast/reuse; parse 40-byte DoIP Vehicle Announcement (`0x02 0xFD`); log IP + MAC; use latest discovered target; preserve UDP forwarding |
| 4 | Dial diagnostics | Log `ErrorKind`, `last_os_error()`, local source IP; classify timeout/refused/unreachable |
| 5 | Timeout split | Separate `RELAY_HANDSHAKE_TIMEOUT` and `VEHICLE_CONNECT_TIMEOUT` (10 s); log timed-out phase |
| 6 | Bind IP | `DOIP_CAR_BIND_IP` IPv4 binds outgoing socket before connect; log bound address |
| 7 | Close reason | Structured close reason propagated Car→Diag over framed tunnel control frame; Diag logs reason |
| 8 | Test coverage | Error classification, bind-IP parsing, announcement parsing, target priority, close-reason serde |

## Stage 2 — Remove hardcoded target IP and implement selection priority

- **Status:** done
- **Timestamp:** 2026-12-17T19:50:24+03:00
- **Commit:** 7dd85d2b9cb68e844e662afbb5a1e21da0f15d58
- **Summary:** Removed `DEFAULT_VEHICLE_IP` and the hardcoded `169.254.19.22` from
  runtime source/help/docs; added `select_vehicle_target` priority (explicit >
  discovered > error mentioning `DOIP_VEHICLE_IP`/`--vehicle-ip`); startup and
  session logs state the explicit target or auto-discovery; updated README/AGENTS
  and unit tests. `cargo check --workspace` and workspace tests pass (51 client,
  107 total).

## Stage 3 — Vehicle Announcement discovery on UDP 13400

- **Status:** done
- **Timestamp:** 2026-12-17T19:51:53+03:00
- **Commit:** d35517e8c6048be7c58379b1f7f8d7bdeb3cbd02
- **Summary:** Added socket2-backed capture bind (`0.0.0.0:13400`, reuse,
  `SO_BROADCAST`), 40-byte Vehicle Announcement parser (source IPv4, VIN,
  logical address, EID/MAC), announcement wait when no explicit target, latest-IP
  logging, and socket reuse for UDP forwarding. Client tests 53 pass, workspace
  tests 109 pass, clippy clean.

## Stage 4 — Car dial diagnostics

- **Status:** done
- **Timestamp:** 2026-12-17T19:53:15+03:00
- **Commit:** b2f88c2bc429b70a48c5f543ebfdf4cb2661fcf5
- **Summary:** Added `DialFailureClass` mapping from `ErrorKind` and raw OS
  codes; vehicle dial logs `ErrorKind`, raw OS code, `last_os_error()`,
  local source IP (probe on failure, `local_addr()` on success) and
  classification; dial errors include the classification. Client tests 54 pass,
  clippy clean.

## Stage 5 — Split vehicle connect vs relay handshake timeouts

- **Status:** done
- **Timestamp:** 2026-12-17T19:54:16+03:00
- **Commit:** 6fdc71304925f5edbd1cb743725729aefe3c06b6
- **Summary:** Renamed relay connect budget to `RELAY_HANDSHAKE_TIMEOUT` (10 s),
  kept `VEHICLE_CONNECT_TIMEOUT` (10 s) separate, added `TimeoutPhase` with
  explicit `phase=` warning logs; timeout errors name the phase (relay handshake
  connect/Hello, pair wait, vehicle discovery/connect). Client tests 55 pass,
  clippy clean.

## Stage 6 — Optional `DOIP_CAR_BIND_IP` local bind

- **Status:** done
- **Timestamp:** 2026-12-17T19:55:20+03:00
- **Commit:** 6386ff86e13c8b1d0ec23cd9cb122e664606c761
- **Summary:** Added `DOIP_CAR_BIND_IP` IPv4 parser/config plumbing; when set,
  Car binds a `TcpSocket` before connect, logs the bound address, and uses the
  bound IP for failure source-IP probing; default path unchanged. Added parsing
  test and docs. Client tests 56 pass, clippy clean.

## Stage 7 — Structured close reason Car → Diag

- **Status:** done
- **Timestamp:** 2026-12-17T19:56:52+03:00
- **Commit:** 26de468985311bbf1c52cce3e59f1d410b4bf4d2
- **Summary:** Added `CAP_CLOSE_REASON` (`close_reason_v1`), tunnel kind `0x03`
  with JSON `CloseReason`, advertised by both clients. Car sends
  `vehicle_unreachable`/`vehicle_not_configured` + detail on target/dial failure
  when the peer advertised both caps; Diag logs `reason`/`detail` on tunnel close;
  kind-1/2 framing and relay transparency unchanged. Workspace tests pass (56
  client + existing suites), clippy clean.

## Stage 8 — Unit tests for diagnostics, discovery, selection and close reason

- **Status:** done
- **Timestamp:** 2026-12-17T19:58:26+03:00
- **Commit:** 8eb25aebf99605fe60706395b4f7c40bcbf3d8fa
- **Summary:** Added 5 protocol tests (compact JSON serialize, deserialize, kind
  `0x03` tunnel round-trip, JSON payload framing, invalid JSON rejection) and 2
  Car close-reason tests (configuration/unreachable mapping, end-to-end
  `run_car` sends a `vehicle_not_configured` frame). Confirmed existing coverage
  for dial-failure classification, `DOIP_CAR_BIND_IP` parsing, 40-byte Vehicle
  Announcement parsing, target selection priority and timeout phases. Updated
  AGENTS current status/test counts. `cargo check --workspace --all-targets`,
  `cargo test --workspace` (119 tests: 58 client, 17 core, 24 protocol, 1 + 4
  server unit, 14 relay, 1 doctest), clippy (`-D warnings`) and fmt are clean.
- **Next action:** none — all 8 stages complete; review and push manually.
