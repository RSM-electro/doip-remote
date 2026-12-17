# Checkpoints — vehicle target discovery and dial diagnostics

Resume protocol: read this file top-to-bottom, find the last entry. If its status is
`in_progress`, finish its "Next action" first; if `done`, continue with the next stage.

## Stage 1 — Locate wrong/hardcoded IPs + plan

- **Status:** in_progress
- **Timestamp:** 2026-12-17T19:48:38+03:00
- **What changes:** Audit only (`169.254.19.22` and other hardcoded vehicle/link-local
  IPs across Rust sources, configs, docs, tests, TUI strings); record findings and
  the stage→checkpoint plan in this file. No source edits in this stage.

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

- **Next action:** record Stage 1 as done and commit the audit/plan; then start Stage 2.
