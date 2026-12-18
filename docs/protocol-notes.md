# FluidNC protocol notes

Taken from the FluidNC **v4.1.1** source (`Report.cpp`, `FileCommands.cpp`, `JSONEncoder.cpp`, `WebUI/*`). The parsers live in `crates/fluidnc-proto`; `tools/fake-fluidnc` emits the same formats.

Real captures from the DLC32 (2026-12-17) are in the session tests, and the full run is in [real-machine-test.md](real-machine-test.md). Add new captures to the tests the same way (read-only `?`, `$I` and listing commands are fine to run at any time).

## Telnet (TCP 23)

- Banner on connect: `Grbl 4.0 [FluidNC v4.1.1 (esp32-wifi) '$' for help]`. The text comes from the setting `Start/Message`, default `Grbl \V [FluidNC \B (\X) \H]`, so users can change it. **Identify with `$I` as well**, not the banner alone.
- `$I` → `[VER:4.0 FluidNC v4.1.1 (esp32-wifi) :<machine name>]`, `[OPT:...]`, then `ok`.
- `MAX_TLNT_CLIENTS = 2` in the v4 source, but a DLC32 on v4.1.1 accepted the pendant plus three more telnet clients at once (2026-12-17). The pendant still treats a refused or immediately closed socket as "busy".
- Status: `<State|MPos:x,y,z|Bf:..|Ln:..|FS:feed,spindle|Pn:..|WCO:..|Ov:f,r,s|A:SCFM|SD:pct,path>`
  - State: `Idle Run Hold:0/1 Jog Home Alarm Check Door:0-3 Sleep Starting`. A jog cancel during Hold reports `Jog`.
  - `WCO` appears every 10 reports when idle and every 30 when busy, and `Ov` likewise. The parser caches both (`MachineStatus`).
  - `A:` appears only after `Ov` and only when something is on. An `Ov` without `A` means everything is off.
  - Job progress is `SD:45.20,/sd/job.gcode` (2 decimals, byte based). Right after the file opens it is `SD: ` with no percent and no path. Macro jobs use the same field.
- `$Report/Interval=<ms>` turns on auto reports per channel. On older builds it returns `error:` and we fall back to polling `?` every 250 ms.
- Errors are `error:N`, alarms `ALARM:N`, messages `[MSG:<LEVEL>: text]` with level `ERR/WARN/INFO/DBG/VRB`. JSON output is wrapped in `[JSON:...]` (or `[MSG:JSON:...]`) lines of at most ~120 chars each; concatenate them until `ok`.

## File listings

| Source | Format | Notes |
|---|---|---|
| `GET /upload?path=/dir` (HTTP 80) | `{"files":[{"name","shortname","size","datetime"}],"path","total","used","occupation","status"}` | `size` = `-1` for directories. Older WebUIs send `"1.20 KB"` strings, which are parsed too. Preferred source. |
| `$Files/ListGCode=/dir` | `{"files":[{"name","size"}],"path"[,"error"]}`, either in `[JSON:...]` chunks or (v4.1.1 telnet, seen on a DLC32) **bare, hard-wrapped every 100 characters with CRLF**, splitting keys and names mid-word. Sizes are strings, `"-1"` for directories | not recursive; hides dotfiles; filters to G-code extensions. The session feeds every non-protocol line to the JSON scanner while a listing is in flight |
| `$SD/List` | `[DIR:` + depth spaces + name `]`, `[FILE: ` + depth spaces + name `|SIZE:n]`, then `[/sd Free:.. Used:.. Total:..]` | **recursive**: slow on big cards (FluidNC feeds the watchdog per entry). Last resort; `SdListWalker` filters one directory out of it. |

`$SD/Run=/path` runs a file from the SD card; paths are relative to `/sd`.

## HTTP

- `GET /command?plain=<urlencoded>` runs one command; replies with the output text.
- mDNS: hostname `<Hostname>.local` (default `fluidnc`), service `_http._tcp`.

## Realtime bytes

`?` status, `!` hold, `~` resume, `0x18` reset, `0x84` door, `0x85` jog cancel, `0x90–0x94` feed ov, `0x95–0x97` rapid ov, `0x99–0x9D` spindle ov, `0x9E` spindle stop.

## Observed on the real machine (DLC32, FluidNC v4.1.1, 2026-12-16)

- **No banner on telnet connect.** Identification must use `$I`.
- **An empty line gets its own `ok`.** Sending `"\n$I\n"` returns `ok` before `[VER:...]`, so a one-command-at-a-time client must not send the leading newline.
- The `$I` name field is empty (`[VER:4.1 FluidNC v4.1.1 (esp32-wifi) :]`). The name comes in `[MSG:Machine: CO2 Laser 400x400]`. Extra lines `[CLUSTER:16]` and `[MSG:Mode=STA:...]` follow.
- **mDNS:** the controller answers an A query for `fluidnc.local` (legacy unicast, QU) but **does not answer `_http._tcp` PTR queries**. Discovery asks for both.
- Status: `<Idle|MPos:0.000,0.000,0.000|FS:0,0|Ov:100,100,100>` (Ov in every report while idle).
