# ADR 6 — Safety model

Status: accepted (2026-12-16). The machine is a 40 W-class CO2 laser: every rule below is enforced in the pure `app` crate and covered by host tests.

| Rule | Implementation | Test |
|---|---|---|
| PWR stops the machine whenever it is moving (Run/Jog/Home), on any screen, dimmed or not, under overlays: feed hold in Run/Jog, **soft reset in Home** | first check in `input()`. `Effect::Realtime(0x21)` goes through its own channel straight to the socket, ahead of queued lines; in Jog, `0x85` follows. During homing it sends `0x18` instead, because FluidNC ignores feed hold there (`Feedhold ignored while homing; use Reset instead`, seen on the real machine 2026-12-17); homing is aborted into Alarm and the toast says RESET | `pwr_is_feed_hold_on_every_screen_while_running`, `pwr_in_jog_also_cancels_jog`, `pwr_while_homing_is_soft_reset_on_every_screen` |
| Confirm gesture for start job, home, soft reset, unlock, go-to-zero (and macros) | `Screen::Confirm` + hold-A timer; state rechecked **when the hold completes**, so a state change during the hold refuses | `home_needs_hold_confirm`, `job_start_refused_when_not_idle`, `soft_reset_and_unlock_and_zero` |
| Job start only in Idle; jog only in Idle/Jog | `Confirmable::allowed`, `jog_allowed` | `jog_refused_unless_idle_or_jog` |
| Never M3/M4/S from manual control | every manual line passes `jog::check_manual`, which rejects M3/M4/M7/M8/M62+, any S word, `$SD/Run`, and newlines; builders only produce `$J=G91 …`, `$H`, `$X`, `G90 G0 X0 Y0`, `$Macros/Run=n` | `manual_control_never_sends_spindle_on` (walks every menu item), property tests in `fluidnc-proto` |
| Jog dead-man: `0x85` when leaving the screen or after 1 s without input; tilt-jog only while A is held | `tick()` and `jog_input()`; tilt events are ignored unless armed | `jog_sends_and_cancels_after_idle_and_on_leave`, `tilt_jog_is_dead_man` |
| Connection drop is shown, and nothing is resent | session `Core::on_connect` resets the queue; the firmware drains the realtime/command queues on every drop; jog/confirm screens close on `SessionLost` | `disconnect_shows_lost_and_never_resends`, `reconnect_drops_queued_commands` |
| Power off needs prompt + hold | `Overlay::PowerOffPrompt` | `power_off_needs_prompt_and_hold` |
| Powering off mid-job must not disturb the job | the PWR panic stays instant on press-down (decided 2026-12-16 over "feed hold on release", which would add latency and make a panicked long press power off instead of stopping). Mid-job power off is the A-menu item, which emits only `PowerOff` | `power_off_from_menu_mid_job_sends_nothing_to_machine` |

**Why "go to zero" moves only X/Y.** A laser's Z zero is not a safe travel height, and a blind Z move on a mill could crash. `G90 G0 X0 Y0` is the least surprising "return".

**Testing on the real machine.** Development used `tools/fake-fluidnc` (which flags every motion line in its log) and the host simulator `tools/sim`. Homing, jog and the PWR stop were then run on the real laser with the tube supply off; see `docs/real-machine-test.md`.
