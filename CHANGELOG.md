# Changelog

## Unreleased

Found while testing on the real laser (DLC32, FluidNC v4.1.1); see `docs/real-machine-test.md`.

- **Safety:** PWR during homing now sends a soft reset. FluidNC ignores feed hold while homing, so PWR used to show "FEED HOLD" while the machine kept moving.
- The SD browser showed "Empty" on FluidNC v4.1.1, which sends the `$Files/ListGCode` JSON bare and wrapped every 100 characters. The session now reads that form too.
- `tools/devctl.py`: `?Text` guard tokens stop a key sequence unless the pendant is on the expected screen.
- `tools/battery-watch.sh`: logs how long the pendant stays reachable on battery.

## 0.1.0 — 2026-12-16

First version.

- M5StickC Plus2 firmware on Ariel OS v0.6.0. It drives esp-radio directly for runtime Wi‑Fi (station, SoftAP, and AP+STA for testing a network).
- Wi‑Fi provisioning: random-password WPA2 hotspot, QR codes, a captive portal (DHCP, DNS, gzipped setup page). The network is tested before it is saved.
- Discovery: saved machines, then mDNS (`fluidnc.local` and `_http._tcp`), then an ARP-paced /24 sweep as a fallback.
- Telnet session: realtime bytes go ahead of queued lines, auto-reports with polling as the fallback, reconnect with backoff, and nothing is resent after a drop.
- Dashboard with progress, an ETA estimate, positions and overrides. Job-done and job-failed detection with an RTTTL tune and LED flashes.
- SD browser with paging, and job start behind a 2 s hold.
- Jog with a dead-man cancel, home, unlock, overrides, macros, feed hold/resume, soft reset, go to XY zero, optional tilt-jog.
- Settings: brightness, screen timeout, sound and volume, completion tune, rotation, Wi‑Fi setup, forget machines, about, power off. Power off is also in the main menu, for switching off during a job without pausing it.
- Host-tested crates (`fluidnc-proto`, `app`, `session`, `portal`, `ui`), `fake-fluidnc`, a host simulator, and a device debug console with screenshots.

Fixes found on hardware and documented in `docs/hardware.md`:
- Xtensa Rust 1.100 builds images that hang at boot, so 1.95 is pinned;
- the backlight needs a low PWM frequency;
- the executor stack needed to grow to 24 KiB;
- Wi‑Fi modem power-save broke receive;
- smoltcp's ARP rate limit slowed the sweep;
- FluidNC answers an empty line with its own `ok`, which ended `$I` early.
