# ADR 4 — ETA from the progress rate

Status: accepted (2026-12-16)

**Decision.** Remaining time is estimated from how fast `SD:<percent>` advances (`fluidnc_proto::eta`):
- A sample is taken once at least 5 s of *active* time has passed **and** the percentage has moved (or after 60 s), so byte-quantised steps do not alias against the sampling window.
- The samples are smoothed with an EWMA (α = 0.3), seeded from the overall average.
- Time in Hold or Door is excluded.
- "estimating…" is shown until 3 % progress or 30 s of active time, and the value is displayed as `~12m`.

**Alternative rejected.** Parsing the G-code to predict run time would mean downloading the whole file over the network into a 520 KB-RAM device, then modelling acceleration, arcs and laser power ramps.

**Trade-off.** `SD:%` is byte based, so the estimate is wrong while the job's "density" changes: a fast rapid-heavy header and a slow engraving body give an early estimate that is too optimistic. It converges as the job progresses. Tests cover steady, quantised and hold-interrupted jobs.
