# ADR 2 — Telnet as the primary channel

Status: accepted (2026-12-16)

**Decision.** The session uses the raw telnet stream (TCP 23) for status, commands, realtime bytes and file listings (`$Files/ListGCode`, falling back to `$SD/List`). HTTP is used only for the cheap "online" probe of known machines (a TCP connect to port 80). WebSockets are not used.

**Why.**
- Telnet is identical across FluidNC ≥ 3.7. WebSocket ports and paths differ between WebUI v2 (port 81) and v3 (`/ws`).
- Realtime bytes (`!`, `~`, `0x18`, `0x85`, overrides) work directly on telnet, and the panic button depends on them.
- One socket, one parser (`fluidnc-proto`) and one sans-IO core (`crates/session`) keep the code small and testable.

**Consequences.**
- FluidNC v4 allows 2 telnet clients (`MAX_TLNT_CLIENTS`) according to its source; a real v4.1.1 build accepted at least 4 (see `docs/protocol-notes.md`). A refusal or immediate close within 1.5 s of connecting, before identification, is reported as **busy**. A later close is reported as **link lost**.
- Listings over telnet arrive as `[JSON:...]` chunks of ~120 chars. The parser streams them with bounded memory and supports paging (two passes when a folder exceeds one page). The HTTP JSON format is also parsed (`JsonFilesScanner`) for future use.
