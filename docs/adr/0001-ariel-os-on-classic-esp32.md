# ADR 1 — Ariel OS on classic ESP32 (M5StickC Plus2)

Status: **accepted** (2026-12-16)

## Context

Checked against Ariel OS `v0.6.0` (pinned in `laze-project.yml`; `main` @ `8436cbc` was also reviewed). It uses esp-hal 1.0 / esp-radio 0.17 from Ariel's esp-hal fork.

| Area | Ariel OS status for classic ESP32 | Consequence |
|---|---|---|
| MCU context | `esp32` context exists (`xtensa-esp32-none-elf`) | used |
| Chip `ESP32-PICO-V3-02` | not defined | local context `esp32-pico-v3-02` (8 MiB NVM) + builder `m5stickc-plus2` in our `laze-project.yml`. **No upstream patch needed.** |
| Board (SBD) | SBD files cannot be defined out of tree; `ariel-os-boards` has no fallback, so unknown boards fail to compile (`ariel_os_boards::init` missing) | builder adds `--cfg context="espressif-esp32-devkitc"` to reuse that board's empty generated module (no-op `init`, unused `button0` group). The pin map lives in `firmware/src/board.rs`. A small upstream patch (a fallback `init`) would remove this hack. |
| GPIO / I²C / logging | supported | used |
| SPI | "needs testing" | the display driver works (Phase 1) |
| Wi‑Fi | STA only, credentials baked in at build time, connection task private | **bypassed** (below) |
| Storage | not supported on any ESP | **bypassed**: `esp-storage` + `sequential-storage` on our own flash region (ADR 3) |
| PSRAM | not supported | strip framebuffers in internal SRAM |

## Decision — option A: Ariel OS runtime, radio driven by the app

- Laze module `radio-esp-raw` (ours) selects `alloc`, sets the ISR stack (32 KiB) and heap size that esp-radio needs, and enables the firmware's `radio` feature.
- That feature turns on the internal `ariel-os-esp/_radio-esp` feature. It registers Ariel's scheduler, semaphore, timer and queue implementations with `esp-radio-rtos-driver`, **without** `wifi-esp`/`network`, so Ariel creates no Wi‑Fi controller or network stack.
- The app takes the `WIFI` peripheral through `define_peripherals!` and calls `esp_radio::wifi::new` itself. It owns station, AP and AP+STA configuration at runtime and runs its own `embassy-net` stacks.
- **Verified on the device**: AP+STA started, the SoftAP beaconed, and the scan returned the nearby networks.

Risk: `_radio-esp` is an internal, underscore-prefixed feature, so an Ariel upgrade may rename it. The pinned tag covers this; re-check on every upgrade.

## Toolchain finding

**Xtensa Rust 1.100.0.0** (espup's default in Dec 2026) builds images that hang before `main` on this chip. Even a bare esp-hal 1.0 or 1.1 hello world hangs, and the RTC watchdog resets it about every 7 s. **1.90 and 1.95 work.** The toolchain is pinned to **1.95.0.0**, the version Ariel's CI uses, in `tools/setup.sh`.

`espflash monitor` cannot attach on this board (it fails with "Failed to connect to on-device flash"). `tools/monitor.py` resets the chip via DTR/RTS and decodes defmt with `defmt-print` instead.
