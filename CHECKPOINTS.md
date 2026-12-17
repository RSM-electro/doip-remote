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

- **Status:** in_progress
- **Timestamp:** 2026-12-17T19:51:53+03:00
- **What changes:** Bind UDP `0.0.0.0:13400` with reuse/broadcast; parse 40-byte
  DoIP Vehicle Announcements (`0x02 0xFD`, type `0x0004`) and extract source IPv4,
  VIN, logical address and EID/MAC; wait for an announcement when no explicit
  target is configured, log IP+MAC, use latest source; reuse the bound socket for
  existing UDP forwarding. Add socket2 dependency (already in lockfile).
- **Next action:** edit `udp.rs`, `net.rs`, `Cargo.toml`; run client tests;
  commit Stage 3.
