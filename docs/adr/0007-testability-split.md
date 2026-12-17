# ADR 7 — Testability split and memory budget

Status: accepted (2026-12-16)

## Crates

| Crate | Kind | Tests |
|---|---|---|
| `fluidnc-proto` | `no_std` protocol: status, lines, listings, jog safety, ETA, job tracker | 40 unit + 8 property tests (proptest, 4000 cases each) |
| `app` | `no_std` Elm-style state machine (`update(model, event, now) -> effects`), records, RTTTL | 37 scenario tests |
| `session` | `no_std` sans-IO telnet session core | 12 tests incl. two-pass paging, fallback, no-resend |
| `portal` | `no_std` DHCP/DNS/HTTP/form for the captive portal | 14 tests |
| `ui` | `no_std` embedded-graphics screens; windowed frame buffer | 2 tests + `cargo run -p ui --example snapshots` (PNG of every screen) |
| `tools/sim` | host binary: app + session + ui against `tools/fake-fluidnc` over TCP | scripted end-to-end runs (PNG screenshots, command log) |
| `firmware` | thin hardware tasks only | on-device via `tools/devctl.py` (USB debug console: inject buttons, take screenshots) |

Run all host tests with `cargo test` from the workspace root.

## Memory budget (ESP32, 520 KB SRAM, no PSRAM in Ariel OS)

- DRAM2 (~96 KB, reclaimed after boot): Ariel's heap for esp-radio. Measured free heap: ~44–46 KB connected, lowest seen 28 KB during discovery. Long-lived socket buffers (session 2.8 KB, discovery 5 KB) and the boxed sweep futures live here.
- Static DRAM:
  - 32 KB ISR stack (esp-radio);
  - **24 KB executor stack**: measured peak ≈ 18.5 KB with Wi‑Fi + discovery. 16 KB overflowed and crashed right after Wi‑Fi setup;
  - a **one-third-screen frame buffer** (21.6 KB). The UI renders each frame in 3 passes of 80 rows and flushes only the 8-row strips that changed.
- The executor stack is painted at boot and the app task logs `stats: executor stack headroom …` every 30 s.
- Large futures and buffers must go to the heap (`Box::pin`, `Box::leak(vec![..])`). An inline array of 16 futures overflowed the stack before running, because the poll frame reserves the temporary. `ConstStaticCell` is needed for big statics.
