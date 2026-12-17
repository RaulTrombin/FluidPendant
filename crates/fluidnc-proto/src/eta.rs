//! Remaining-time estimate from the rate at which `SD:%` advances.
//!
//! FluidNC reports no ETA. The progress percentage is byte-based, so it moves
//! in steps and is noisy at short intervals. Progress is sampled over windows
//! of at least [`WINDOW_MS`] of *active* time (Hold/Door excluded) and
//! smoothed with an EWMA. The first window is seeded from the overall average.

use core::fmt::Write;
use heapless::String;

use crate::status::State;

pub const WINDOW_MS: u64 = 5_000;
pub const MAX_WINDOW_MS: u64 = 60_000;
pub const ALPHA: f32 = 0.3;
/// No estimate before this much progress …
pub const MIN_PROGRESS_PCT: f32 = 3.0;
/// … or this much active time, whichever comes first.
pub const MIN_ACTIVE_MS: u64 = 30_000;

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Estimate {
    Estimating,
    /// Remaining seconds.
    Remaining(u32),
}

#[derive(Clone, Debug, Default)]
pub struct EtaEstimator {
    last_t: Option<u64>,
    start_pct: Option<f32>,
    active_ms: u64,
    win_ms: u64,
    win_start_pct: f32,
    rate: Option<f32>, // %/s
    pct: f32,
}

impl EtaEstimator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Active (non-paused) job time so far.
    pub fn active_ms(&self) -> u64 {
        self.active_ms
    }

    pub fn rate_pct_per_s(&self) -> Option<f32> {
        self.rate
    }

    /// Feed one status sample.
    pub fn update(&mut self, t_ms: u64, pct: Option<f32>, state: State) {
        let Some(pct) = pct else {
            self.last_t = Some(t_ms);
            return;
        };
        let dt = self.last_t.map_or(0, |l| t_ms.saturating_sub(l));
        self.last_t = Some(t_ms);
        if self.start_pct.is_none() {
            self.start_pct = Some(pct);
            self.win_start_pct = pct;
            self.pct = pct;
            return;
        }
        if state.is_paused() {
            // Time in Hold/Door is not active time. Progress cannot move either.
            self.pct = pct;
            return;
        }
        self.active_ms += dt;
        self.win_ms += dt;
        self.pct = pct;
        // Close a window only once progress has moved (or after a long stall), so
        // byte-quantised progress steps do not alias against the window length.
        if self.win_ms >= WINDOW_MS && (pct > self.win_start_pct || self.win_ms >= MAX_WINDOW_MS) {
            let sample = (pct - self.win_start_pct).max(0.0) / (self.win_ms as f32 / 1000.0);
            self.rate = Some(match self.rate {
                None => {
                    // Seed with the overall average: steadier than one window.
                    let total = pct - self.start_pct.unwrap_or(pct);
                    if self.active_ms > 0 { (total.max(0.0)) / (self.active_ms as f32 / 1000.0) } else { sample }
                }
                Some(r) => ALPHA * sample + (1.0 - ALPHA) * r,
            });
            self.win_ms = 0;
            self.win_start_pct = pct;
        }
    }

    pub fn estimate(&self) -> Estimate {
        let progressed = self.pct - self.start_pct.unwrap_or(self.pct);
        let ready = progressed >= MIN_PROGRESS_PCT || self.active_ms >= MIN_ACTIVE_MS;
        match self.rate {
            Some(r) if ready && r > 1e-4 => {
                let secs = ((100.0 - self.pct).max(0.0) / r).min(359_999.0);
                Estimate::Remaining(secs as u32)
            }
            _ => Estimate::Estimating,
        }
    }
}

/// `~45s`, `~12m`, `~1h05m`.
pub fn fmt_remaining(secs: u32) -> String<12> {
    let mut s = String::new();
    let _ = if secs < 60 {
        write!(s, "~{}s", secs.max(1))
    } else if secs < 3600 {
        write!(s, "~{}m", (secs + 30) / 60)
    } else {
        let m = (secs + 30) / 60;
        write!(s, "~{}h{:02}m", m / 60, m % 60)
    };
    s
}

/// `4:05`, `1:02:03`.
pub fn fmt_elapsed(secs: u32) -> String<12> {
    let mut s = String::new();
    let (h, m, sec) = (secs / 3600, (secs / 60) % 60, secs % 60);
    let _ = if h > 0 { write!(s, "{}:{:02}:{:02}", h, m, sec) } else { write!(s, "{}:{:02}", m, sec) };
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(e: &mut EtaEstimator, from_ms: u64, to_ms: u64, pct_at: impl Fn(u64) -> f32, st: State) {
        let mut t = from_ms;
        while t <= to_ms {
            e.update(t, Some(pct_at(t)), st);
            t += 250;
        }
    }

    #[test]
    fn steady_job() {
        // 0.1 %/s => 1000 s total.
        let mut e = EtaEstimator::new();
        run(&mut e, 0, 20_000, |t| t as f32 / 10_000.0, State::Run);
        assert_eq!(e.estimate(), Estimate::Estimating); // 2 %, 20 s
        run(&mut e, 20_250, 40_000, |t| t as f32 / 10_000.0, State::Run);
        let Estimate::Remaining(r) = e.estimate() else { panic!() };
        assert!((r as i64 - 960).abs() < 20, "{r}");
    }

    #[test]
    fn quantised_progress() {
        // Progress only moves in 0.5 % steps (big lines), true rate 0.05 %/s.
        let mut e = EtaEstimator::new();
        run(&mut e, 0, 120_000, |t| ((t as f32 / 20_000.0) * 2.0).floor() / 2.0, State::Run);
        let Estimate::Remaining(r) = e.estimate() else { panic!() };
        // true remaining = (100-3)/0.05 = 1940 s
        assert!((r as i64 - 1940).abs() < 250, "{r}");
    }

    #[test]
    fn hold_time_ignored() {
        let mut e = EtaEstimator::new();
        run(&mut e, 0, 60_000, |t| t as f32 / 10_000.0, State::Run); // 6 %
        let Estimate::Remaining(before) = e.estimate() else { panic!() };
        let active = e.active_ms();
        // 10 minutes in Hold, no progress.
        run(&mut e, 60_250, 660_000, |_| 6.0, State::Hold(0));
        assert_eq!(e.active_ms(), active);
        let Estimate::Remaining(after) = e.estimate() else { panic!() };
        assert_eq!(before, after);
        // Resume: rate stays ~0.1 %/s (the hold did not count as slow progress).
        run(&mut e, 660_250, 700_000, |t| 6.0 + (t - 660_000) as f32 / 10_000.0, State::Run);
        let r = e.rate_pct_per_s().unwrap();
        assert!((r - 0.1).abs() < 0.02, "{r}");
    }

    #[test]
    fn early_large_progress_makes_ready() {
        let mut e = EtaEstimator::new();
        run(&mut e, 0, 6_000, |t| t as f32 / 1_000.0, State::Run); // 6 % in 6 s
        assert!(matches!(e.estimate(), Estimate::Remaining(_)));
    }

    #[test]
    fn formatting() {
        assert_eq!(fmt_remaining(5).as_str(), "~5s");
        assert_eq!(fmt_remaining(12 * 60 + 10).as_str(), "~12m");
        assert_eq!(fmt_remaining(3600 + 5 * 60).as_str(), "~1h05m");
        assert_eq!(fmt_elapsed(245).as_str(), "4:05");
        assert_eq!(fmt_elapsed(3723).as_str(), "1:02:03");
    }
}
