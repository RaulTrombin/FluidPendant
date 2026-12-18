# FluidPendant

[![CI](https://github.com/RaulTrombin/FluidPendant/actions/workflows/ci.yml/badge.svg)](https://github.com/RaulTrombin/FluidPendant/actions/workflows/ci.yml)

A pocket network remote for [FluidNC](https://github.com/bdring/FluidNC) CNC and laser controllers, running on the **M5StickC Plus2**. Written in Rust on [Ariel OS](https://github.com/ariel-os/ariel-os) (Embassy).

![FluidPendant screens](docs/images/screens.png)

It finds FluidNC controllers on your Wi‑Fi and shows live status. While a job runs you see its progress, elapsed time and an estimate of the time left, and a tune plays when it finishes. From the pendant you can start SD-card jobs, jog, home, unlock, adjust overrides and run macros. Every action that can move the machine needs a confirm gesture, and **PWR is a panic stop on every screen** (feed hold, or a reset while homing).

> **⚠️ Safety.** This remote controls machines that can injure people and start fires: lasers, spindles, moving gantries. It is new software and has been tested on one machine. Keep the controller's own emergency stop within reach, never leave a running machine unattended, and read [the safety model](docs/adr/0006-safety-model.md) before use. No warranty: see the licence.

## Features

- **Wi‑Fi setup from a phone.** The pendant starts a WPA2 hotspot with a new random password, shows QR codes to join it and to open the setup page, and runs a captive portal. Your network is tested before it is saved. Static IP, a device name and manual controller addresses are optional.
- **Discovery.** Saved machines first, then mDNS (`fluidnc.local` and `_http._tcp`), then a /24 sweep as a fallback. It connects automatically if it finds exactly one machine.
- **Dashboard.**
  - Colour-coded state (Idle, Run, Hold, Jog, Alarm, Door, Home).
  - Job file name, progress bar, elapsed time, and an estimate of the time left based on how fast `SD:%` advances, with time in Hold excluded.
  - Work and machine positions, feed, spindle/laser power, overrides, Wi‑Fi signal and battery.
- **Job finished:** a banner with the total time, a selectable completion tune, LED flashes, and the screen wakes up. Alarms and errors get a full-screen banner and a distinct sound.
- **SD browser.** Folders come first and pages are bounded in memory. Starting a job takes a 2 s hold, and only when the machine is Idle.
- **Control.**
  - Jog: 0.1/1/10/50 mm steps at selectable feeds. The jog is cancelled after 1 s without input or when you leave the screen.
  - Home, unlock, feed hold/resume, soft reset, go to XY zero, overrides and macros.
  - Optional tilt-jog that moves only while A is held (a dead-man switch).
- **Safety rules live in the pure state machine** and every one has a test. Manual control can never send M3/M4/S, and nothing is resent after a reconnect. See [ADR 6](docs/adr/0006-safety-model.md).

## Hardware

| | |
|---|---|
| Pendant | M5StickC Plus2 (ESP32‑PICO‑V3‑02, 8 MB flash, 135×240 ST7789V2) |
| Controller | FluidNC ≥ 3.7 with Wi‑Fi. Tested with an MKS DLC32 v2.1 on **FluidNC v4.1.1** (CO2 laser) |

Pin map, power behaviour and quirks found on real hardware: [docs/hardware.md](docs/hardware.md).

## Buttons

| | |
|---|---|
| **A** | select / confirm · **hold A** to confirm dangerous actions |
| **B** | next · **hold B** back |
| **PWR** | **feed hold while the machine moves** (any screen; **reset** while homing, since FluidNC ignores feed hold there); otherwise dims the screen · hold 2 s: power-off prompt |
| A‑menu → **Power off** | switch the pendant off during a job without pausing it |
| Factory reset | hold **A** while powering on for 5 s, release, press **B** |

## Flashing a release

You don't need a Rust toolchain for this. Each [release](https://github.com/RaulTrombin/FluidPendant/releases/latest) has these files:

| File | What it is |
|---|---|
| `fluidpendant-m5stickc-plus2-vX.Y.Z-full.bin` | bootloader, partition table and app in one image. **Flash at `0x0`.** Use this one. |
| `fluidpendant-m5stickc-plus2-vX.Y.Z-app.bin` | app only, flashed at `0x10000`, for upgrading a pendant that already runs FluidPendant |
| `fluidpendant-m5stickc-plus2-vX.Y.Z.elf` | ELF with symbols, for `espflash` and `tools/devctl.py` log decoding |
| `partitions.csv`, `SHA256SUMS` | the partition table and checksums |

Connect the M5StickC Plus2 with a USB‑C **data** cable. Then use one of these three options.

**Option 1: in the browser** (Chrome or Edge on any OS)

1. Open the [Espressif web flasher](https://espressif.github.io/esptool-js/), click **Connect** and pick the pendant's serial port.
2. Set **Flash Address** to `0x0`, choose the `…-full.bin` file and click **Program**.
3. When it finishes, press the PWR button or unplug and replug the pendant.

**Option 2: esptool** (`pip install esptool`)

```sh
esptool --chip esp32 --port /dev/ttyACM0 write-flash 0x0 fluidpendant-m5stickc-plus2-vX.Y.Z-full.bin
```

On Windows, use the COM port instead (e.g. `COM5`). esptool versions before 5 spell the commands `esptool.py` and `write_flash`.

**Option 3: espflash** (`cargo install espflash`)

```sh
espflash flash --chip esp32 --flash-size 8mb --partition-table partitions.csv fluidpendant-m5stickc-plus2-vX.Y.Z.elf
```

Notes:

- The full image ends after the app, so the saved settings in the `fpstore` partition (`0x400000`) survive an upgrade. To start clean, erase first with `esptool --chip esp32 erase-flash`, or do a factory reset on the pendant (see [Buttons](#buttons)).
- If the port doesn't show up on Linux, add yourself to the `dialout` group (`sudo usermod -aG dialout $USER`, then log in again).
- On first boot the pendant starts its Wi‑Fi setup hotspot. Scan the QR code on its screen with your phone.

To make a release: push a `vX.Y.Z` tag. The [Release workflow](.github/workflows/release.yml) builds the firmware and publishes the files above, with the notes taken from that version's section in [CHANGELOG.md](CHANGELOG.md). For a tag that already exists, run the workflow by hand and pass the tag.

## Building from source

Linux host, the M5StickC Plus2 connected over USB.

```sh
tools/setup.sh          # once: espup (Xtensa Rust 1.95.0.0), laze, espflash, defmt-print, pyserial
tools/fetch-imports.sh  # once: pinned Ariel OS checkout into build/imports (laze would do it too)
tools/flash.sh 30       # build, flash and show 30 s of decoded log
```

- Set `FLUIDPENDANT_PORT` if the board is not `/dev/ttyACM0`.
- Always flash with `--partition-table firmware/partitions.csv`, as `tools/flash.sh` does. The settings live in the `fpstore` partition.
- Xtensa Rust is pinned to **1.95.0.0**. 1.100 builds firmware that hangs at boot on this chip ([ADR 1](docs/adr/0001-ariel-os-on-classic-esp32.md)).

## Development

Most of the code is hardware-free and tested on the host:

```sh
cargo test                                          # all host tests
cargo run -p ui --example snapshots                 # render every screen to target/snapshots/*.png
tools/fake-fluidnc/fake_fluidnc.py                  # emulated FluidNC: telnet :2424, HTTP :8088
cargo run -p sim -- --keys "w3000 a b a s"          # real app + session + UI against the fake; screenshots in target/sim/
```

On the device, `tools/devctl.py` uses the firmware's USB debug console. It decodes the log, injects button presses (`a`/`b`/`p`, `A`/`B`/`P` for long presses) and rebuilds **screenshots of the real screen**. `espflash monitor` cannot attach to this board.

### Layout

```
crates/fluidnc-proto  status/line/file-list parsers, jog safety, ETA, job tracker   (no_std)
crates/app            Elm-style state machine: update(model, event, now) -> effects (no_std)
crates/session        sans-IO telnet session core                                  (no_std)
crates/portal         captive portal: DHCP, DNS, HTTP, setup page                  (no_std)
crates/ui             screens and widgets (embedded-graphics)                      (no_std)
firmware/             Ariel OS binary: thin hardware tasks (display, input, Wi-Fi, …)
tools/                setup/flash scripts, devctl, fake-fluidnc, host simulator
docs/                 hardware notes, protocol notes, architecture decision records
```

Architecture and decisions: [docs/adr/](docs/adr/). Start with [ADR 7](docs/adr/0007-testability-split.md) for the crate split and the memory budget.

## Status

Version **0.1.0**, the first version.

- **Verified on the device:** Wi‑Fi provisioning from a phone, discovery of a real DLC32 (about 5 s), the live session and dashboard, and powering off mid-job.
- **Run on a real machine** (DLC32, FluidNC v4.1.1, laser tube supply off): unlock, homing, jog and the jog dead-man, PWR stop during jog, job and homing, go to XY zero, overrides, SD job start with hold and resume, soft reset and tilt-jog. Results and findings: [docs/real-machine-test.md](docs/real-machine-test.md).
- **Not yet exercised on a real machine:** macros (none configured on the test machine).
- **Battery life:** first run 1 h 21 min, a rough lower bound (full charge not confirmed, mixed connected/link-lost profile). See [docs/real-machine-test.md](docs/real-machine-test.md#battery-run-1-2026-12-17); a clean run is tracked in #13.

See [CHANGELOG.md](CHANGELOG.md).

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md).

## Licence

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option. The completion tunes are original compositions.
