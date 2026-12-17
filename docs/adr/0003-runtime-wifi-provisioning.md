# ADR 3 — Runtime Wi‑Fi provisioning

Status: accepted (2026-12-16)

## Context

Ariel OS's `wifi-esp` reads the SSID and password at **build time** (`CONFIG_WIFI_NETWORK`). It supports station mode only, and its connection task is private (ADR 1). The pendant must get credentials from a phone at runtime, keep them in flash, and offer a SoftAP plus captive portal.

## Decision

- The firmware **does not select `wifi-esp`/`network`**. The `radio-esp-raw` laze module enables only Ariel's esp-radio scheduler glue (`ariel-os-esp/_radio-esp`), plus the alloc/heap and ISR stack sizes esp-radio needs.
- `net.rs` owns the `WifiController` and creates **two embassy-net stacks**: STA (DHCP or static, set per connection with `set_config_v4`) and AP (static 192.168.4.1/24).
- Credentials (`WifiCreds`: SSID, password, optional static IP) are a postcard record in our own `fpstore` partition (ADR 1 / storage). The app task reads them at boot and hands them to the net task in `NetCmd::Connect`. They never appear in logs: `NetCmd` has a hand-written `defmt::Format`.
- **Provisioning**:
  1. Scan in plain STA mode, because scanning with the AP up hops channels.
  2. Start the WPA2 SoftAP `FluidPendant-XXXX` (last two MAC bytes) with a **fresh random 8-character password** (no look-alike characters) on every entry. It is never stored.
  3. Run the portal services on the AP stack: our own DHCP server (esp-radio has none; it also sends RFC 8910 option 114), catch-all DNS, and an HTTP server for a single gzipped page (≤ 20 KB, checked at build time) plus `/scan`, `/status` and `POST /connect`. OS probe URLs get a 302 to `/`.
  4. On submit, the net task switches to **AP+STA** (`ModeConfig::AccessPointStation`) and tries the network (20 s join + 15 s DHCP). The result is shown in the browser (polling `/status`) and on the stick.
  5. **Only on success** does the app persist the credentials (plus the optional device name and manual FluidNC hosts). The AP stays up 6 s longer so the browser can read "ok", then the device reconnects in plain STA mode.
- STA reconnects with exponential backoff (2–30 s). Before the first success, each failure is reported, and the app opens setup after 3.

## Consequences

- AP+STA changes require stop/start of the controller, so a phone on the AP drops for about a second while the test begins. Phones rejoin on their own and the page keeps polling.
- The DHCP/DNS/HTTP/form logic lives in the host-tested `portal` crate. The radio-facing code is thin.
- The 32 KB ISR stack and the ~96 KB Wi‑Fi heap (in the reclaimed DRAM2 region) dominate RAM, so the UI renders in two half-screen passes (ADR 7).
