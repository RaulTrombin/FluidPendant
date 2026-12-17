# ADR 5 — Three-button UX grammar

Status: accepted (2026-12-16)

The same grammar on every screen (enforced in `app::update`):

| Gesture | Meaning |
|---|---|
| A short | select / confirm / open |
| **A hold** | the confirm gesture for dangerous actions (1.5 s; 2 s to start a job), with a filling ring. Releasing early cancels. |
| B short | next item / next page |
| B long (0.7 s) | back (cancels jog) |
| PWR short | **feed hold** while the machine moves (any screen, even dimmed or under a banner); otherwise toggles screen dim |
| PWR long (2 s) | "Power off?" prompt (then hold A), **only while the machine is not moving**: while it moves, PWR press-down is already a feed hold. The 6 s hardware cut stays as the last resort. |
| A-menu → **Power off** | the same prompt, available at any time. This is how to switch the pendant off **during a job without pausing it**; nothing is sent to the controller and the SD job keeps running. |

Other rules:
- A press that wakes a dimmed screen is swallowed, so waking never acts. PWR is the exception: the feed hold still happens.
- Toasts never capture input.
- Banners (alarm, job done/failed) close on A/B. A on an alarm banner opens the Unlock confirm, which still needs the hold.
