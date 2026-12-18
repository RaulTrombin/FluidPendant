# Real-machine test and battery measurement

Plan and results for the two open items in the README status: running the control features on the real laser, and measuring battery life.

The machine is the 40 W-class CO2 laser on an MKS DLC32 v2.1 running FluidNC v4.1.1 ([ADR 6](adr/0006-safety-model.md)).

## Ground rules

- The owner is at the machine for every step from phase B on, with a hand near the controller's e-stop.
- **The laser tube supply is switched off (or the laser-enable key is off) for the whole test.** Nothing the pendant sends from manual control can fire the laser, but a test job could.
- The bed is clear, the lid is closed, and the gantry is roughly in the middle of the travel before the first jog.
- The pendant is driven from the host through `tools/devctl.py`, and every key sent is logged. The owner can also press the pendant buttons directly. **PWR always means feed hold.**
- Each motion step is announced before its key is sent. If anything looks wrong, stop with PWR or the e-stop and note the step.

## Phase A: read-only (no motion)

| # | Step | Pass when |
|---|---|---|
| A1 | Controller on; pendant discovers and connects | Dashboard shows Idle (or Alarm), machine name, positions |
| A2 | Dashboard values | WPos/MPos, feed and overrides match the FluidNC web UI |
| A3 | SD browser | Lists the card; folders first; paging works; B‑hold goes back |
| A4 | Macro list | Shows the controller's macros (do not run any) |
| A5 | Disconnect the controller's Wi‑Fi or power it off for 10 s, then restore | "Link lost" is shown, reconnects, **nothing is resent** (check the FluidNC log) |
| A6 | Second telnet client (FluidNC web UI's terminal + another) | Third client is reported as **busy** |

## Phase B: motion with the laser off

| # | Step | Pass when |
|---|---|---|
| B1 | Unlock (`$X`) from Alarm, with hold‑A | Confirm screen appears; short A does nothing; hold completes → Idle |
| B2 | Home (`$H`) with hold‑A | Machine homes; dashboard shows Home then Idle. **PWR during homing** on a second run → feed hold |
| B3 | Jog X+ 1 mm at 300, then X−, Y+, Y− | Moves exactly 1 mm each; MPos updates |
| B4 | Jog 10 mm at 1000; press PWR mid-move | Stops immediately (feed hold + jog cancel) |
| B5 | Start a 50 mm jog, then leave the jog screen | Jog is cancelled (`0x85`) |
| B6 | Jog, then stop touching buttons | Motion stops ≤ 1 s after the last input |
| B7 | Tilt‑jog (if enabled): tilt without A, then with A held | Moves only while A is held |
| B8 | Go to XY zero with hold‑A | Moves to work X0 Y0 only; Z unchanged |
| B9 | Overrides: feed +10 %, −10 %, reset during a jog or test job | Override values on the dashboard match the web UI |
| B10 | Start a small test job (laser off, e.g. a 20 mm square at low power) with 2 s hold, only when Idle | Starts; progress, elapsed and ETA move; job-done banner and tune at the end |
| B11 | During B10: PWR, then resume from the menu | Hold, then resumes from the same point |
| B12 | During B10: A‑menu → Power off | Pendant switches off; **job keeps running** |
| B13 | Soft reset with hold‑A (machine Idle) | Controller resets; pendant shows Alarm or Idle and recovers |
| B14 | Run one harmless macro (owner picks) with hold‑A | Runs; nothing else sent |

## Battery life

The pendant has no serial link on battery, so the host watches it over Wi‑Fi instead: every 30 s `tools/battery-watch.sh` tries a TCP connect to port 80 (the pendant does not answer ICMP ping; "connection refused" means alive). With `PENDANT_MAC` set it follows the pendant to a new DHCP address. When it stops answering for 5 minutes, it has died.

1. Charge to full (the battery icon stops showing charging), note the brightness and screen-timeout settings.
2. Unplug USB at a known time, leave it connected to the controller on the dashboard (the normal use case).
3. Run `PENDANT_MAC=<mac> tools/battery-watch.sh <pendant-ip>` on the host until the pendant stops answering.
4. Record two runs if possible: screen always on (worst case), and the default timeout.

## Results

### Phase A, 2026-12-17 (pendant on 0.1.0 + the listing fix below)

| # | Result | Notes |
|---|---|---|
| A1 | pass | mDNS found FluidNC v4.1.1 in 5–6 s; connected automatically. When the controller was off at boot, the pendant stayed on "No FluidNC found" and needed a manual Rescan once it came up. |
| A2 | pass | Idle, MPos 0/0/0, F0 S0, overrides 100 % match `?` from the host. |
| A3 | **fail → fixed** | Showed "Empty" on a card with 4 files and a folder. FluidNC v4.1.1 sends the `$Files/ListGCode` JSON bare and hard-wrapped every 100 chars; the session dropped those lines and `ok` ended the listing as empty. Fixed in `session` (test `listing_via_bare_wrapped_json_fluidnc_v4` from the captured reply). After the fix: folder first, sizes right, folders with spaces open, hold‑B goes back. |
| A4 | pass | All four macro slots are empty in the controller config; "Macros" is greyed out. B14 is skipped. |
| A5 | pass (partial) | Controller power-cycled while connected: the pendant went back to discovery, found it again and reconnected on its own; controller came back Idle at 0/0/0. The "link lost" screen and the absence of resent lines were not observed directly (the log was not being captured during the drop, and effects are debug-level). Nothing was queued at the time. |
| A6 | not reproducible | v4.1.1 accepted the pendant + 3 host telnet clients, so "busy" could not be triggered. Once, with 2 host clients plus a stale pendant socket after a reset, discovery listed the saved machine as "off" and started the /24 sweep; it did not happen again. |

### Phase B, 2026-12-17 (laser tube supply off, owner at the machine)

Driven through `devctl.py` with `?Screen` guards (added for this run) so that no hold gesture is sent unless the pendant is on the expected confirm screen. Controller position logged from the host with `?` every 0.4 s.

| # | Result | Notes |
|---|---|---|
| B1 | pass | From ALARM:6 (after the PWR reset below): A on the alarm banner opens the Unlock confirm; a short A does nothing; hold‑A sends `$X` → `Caution: Unlocked`, Idle, no motion. |
| B2 | pass | Short A on the confirm screen does nothing; hold‑A homes: `[MSG:Homed:XY]`, MPos X0 Y400 (X homes negative, Y positive). Pendant shows Home, then Idle and "Homed:XY". |
| B2 PWR | **fail (controller)** | PWR during homing sends `!`, and FluidNC answers `Feedhold ignored while homing; use Reset instead`. Homing completed normally. The pendant showed a "FEED HOLD" toast while the machine kept moving. Fixed: PWR now sends a soft reset (`0x18`) while the state is Home (ADR 6 updated, test `pwr_while_homing_is_soft_reset_on_every_screen`). **Verified on the machine:** homing from X50 Y350, PWR ~1 s in → `ALARM:6` (Homing Fail Reset), motion stopped at X26.4 Y373.6, pendant session survived the reset and showed the ALARM 6 banner. Re-homed afterwards. |
| B3 | pass | 1 mm at F300: X+ X− Z− Y− Y+ each moved exactly 1.000 mm. A Y+ at the +400 limit was clipped by FluidNC to 400.006 (soft limits). An unplanned Z+ 1 mm (operator miscount) was undone with Z−. |
| B4 | pass | 10 mm X+ at F1000, PWR ~0.3 s in: stopped at 3.5 mm, controller back to Idle (not stuck in Hold). |
| B5 | pass* | 50 mm X+ at F1000, long‑B ~0.3 s in: stopped after 20 mm. *Long‑B registers at ~1 s, the same time as the dead-man, so this run can't tell which of the two cancelled the jog. |
| B6 | pass | 50 mm X+ at F1000, no input: stopped after 20.5 mm (~1.2 s = 1 s dead-man + deceleration). |
| B7 | pass | Confirmed by the owner by hand: with tilt‑jog enabled, tilting moves the machine only while A is held. |
| B8 | pass | Work zero G54 = MPos 0,0. Run with rapid override 25 % (from B9): Y 400 → 0 at FS 4500 (= 25 % of 18000), X and Z unchanged, Idle at 0,0,0. |
| B9 | pass | Feed +10/+10/−10/reset, rapid 25 %, power +10/reset: controller ends at `Ov:100,25,100`. The pendant's overrides screen showed Power 110 % right after the reset (stale until the next `Ov:` report, which FluidNC sends only every few status reports). |
| B10 | pass | `fluidburn.gcode` (286 B, S850, M8) started only after the guarded 2 s hold; ran and finished Idle at its last point. `SD:` stayed at 98.95 % for the whole job: the file fits in FluidNC's read buffer, so progress/ETA cannot move on tiny files. The owner saw the job-done banner and heard the completion tune. |
| B11 | pass | PWR during the opening rapid → `Hold:0`, stationary 5 s; menu → "Feed hold" item sends `~` → `Restoring spindle`, job continued and completed. Resume is a single short press and restores S850 immediately (standard Grbl behaviour). |
| B12 | not repeated | Power-off mid-job was already verified on the device for 0.1.0 (README status). |
| B13 | pass | Menu → Soft reset with hold‑A, machine Idle: FluidNC banner, still Idle at the same position, overrides back to 100 %; pendant stayed connected. |
| B14 | skipped | No macros configured. |

UX finding: the jog dead-man counts from the last button press, so a single step that takes more than 1 s never completes (50 mm at F300/F1000/F3000, 10 mm at F300). Only short steps are honoured as labelled.

Other observations:

- A dimmed screen swallows the first press (by design), and a screenshot taken while dimmed can show a stale frame. Send a wake press first when driving the pendant with `devctl.py`.
- Executor stack headroom read 528 B (+~5 KiB unpainted) at the start and **176 B** after the homing reset, alarm banner, overrides and job (same firmware session). The real margin is probably ~5 KiB more, but this needs a look before release.
- `devctl.py` screenshots are unreliable: some frames lose data (magenta fill) and some requests produce no `SHOT` frame at all. The controller's own status reports were used as the record instead.

### Battery, run 1, 2026-12-17

**1 h 21 min** on battery: unplugged at 16:28:34, last reply at 17:50:29, and the owner confirmed the pendant was off with a flat battery.

Read it as a rough lower bound, not a clean figure:

- The pendant had been on USB all session, but a full charge at the start was not confirmed.
- Mixed profile: about 28 min connected on the dashboard. Then the controller was switched off, and about 12 min followed on LINK LOST with reconnect retries. The controller came back at a new DHCP address, which the pendant could not follow (#19), so the pendant was power-cycled. About 40 min connected followed.
- During the LINK LOST period the pendant also left Wi‑Fi and rejoined with a new address (#18). The first version of the watch script took that for a dead battery at 28 min; it now follows the pendant by MAC.
- Brightness and screen timeout were left at their current settings (not recorded).

Run 2 should start from a confirmed full charge, keep the controller on throughout, and record the display settings (#13).
