//! Job lifecycle detection from status reports and lines.
//!
//! Rules (spec §3.5):
//! - **Done**: Run → Idle while a file was streaming, and either the last `SD:`
//!   was ≥ 99 % or the SD field disappeared, with no alarm and no error.
//! - **Failed**: an alarm, or an `error:` line, during the job, or the job ending
//!   in Alarm.

use crate::{
    PathBuf,
    status::{MachineStatus, State},
};

#[derive(Clone, Debug, PartialEq)]
pub enum JobEvent {
    Started { file: PathBuf, resumed: bool },
    Done { file: PathBuf, elapsed_ms: u64 },
    Failed { file: PathBuf, elapsed_ms: u64, reason: FailReason },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum FailReason {
    Alarm(u16),
    Error(u16),
    /// Ended in Alarm state without an `ALARM:` line seen (e.g. after reconnect).
    AlarmState,
}

#[derive(Clone, Debug, Default)]
enum Phase {
    #[default]
    NoJob,
    Running {
        file: PathBuf,
        start_ms: u64,
        last_pct: f32,
        fail: Option<FailReason>,
    },
}

#[derive(Clone, Debug, Default)]
pub struct JobTracker {
    phase: Phase,
    connected_once: bool,
}

impl JobTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn running(&self) -> bool {
        matches!(self.phase, Phase::Running { .. })
    }

    pub fn file(&self) -> Option<&str> {
        match &self.phase {
            Phase::Running { file, .. } => Some(file.as_str()),
            Phase::NoJob => None,
        }
    }

    pub fn start_ms(&self) -> Option<u64> {
        match &self.phase {
            Phase::Running { start_ms, .. } => Some(*start_ms),
            Phase::NoJob => None,
        }
    }

    /// The connection was re-established: forget the "first report" flag so a
    /// job already running is reported as resumed.
    pub fn on_reconnect(&mut self) {
        self.connected_once = false;
    }

    /// Feed `ALARM:n` / `error:n` lines.
    pub fn on_alarm(&mut self, code: u16) {
        if let Phase::Running { fail, .. } = &mut self.phase {
            fail.get_or_insert(FailReason::Alarm(code));
        }
    }
    pub fn on_error(&mut self, code: u16) {
        if let Phase::Running { fail, .. } = &mut self.phase {
            fail.get_or_insert(FailReason::Error(code));
        }
    }

    /// Feed every merged status. Returns at most one event.
    pub fn on_status(&mut self, t_ms: u64, m: &MachineStatus) -> Option<JobEvent> {
        let first = !self.connected_once;
        self.connected_once = true;
        match &mut self.phase {
            Phase::NoJob => {
                let sd = m.sd.as_ref()?;
                if matches!(m.state, State::Alarm) {
                    return None;
                }
                self.phase = Phase::Running {
                    file: sd.file.clone(),
                    start_ms: t_ms,
                    last_pct: sd.percent.unwrap_or(0.0),
                    fail: None,
                };
                Some(JobEvent::Started { file: sd.file.clone(), resumed: first && sd.percent.unwrap_or(0.0) > 0.0 })
            }
            Phase::Running { file, start_ms, last_pct, fail } => {
                if let Some(sd) = &m.sd {
                    if file.is_empty() && !sd.file.is_empty() {
                        *file = sd.file.clone();
                    }
                    if let Some(p) = sd.percent {
                        *last_pct = p;
                    }
                }
                if m.state == State::Alarm && fail.is_none() {
                    *fail = Some(FailReason::AlarmState);
                }
                let ended = m.sd.is_none() && !matches!(m.state, State::Run | State::Hold(_) | State::Door(_));
                if !ended {
                    return None;
                }
                let elapsed_ms = t_ms.saturating_sub(*start_ms);
                let file = core::mem::take(file);
                let ev = match fail.take() {
                    Some(reason) => JobEvent::Failed { file, elapsed_ms, reason },
                    None => JobEvent::Done { file, elapsed_ms },
                };
                self.phase = Phase::NoJob;
                Some(ev)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status::{MachineStatus, parse};

    fn feed(j: &mut JobTracker, m: &mut MachineStatus, t: u64, line: &str) -> Option<JobEvent> {
        m.update(&parse(line).unwrap());
        j.on_status(t, m)
    }

    #[test]
    fn normal_job() {
        let (mut j, mut m) = (JobTracker::new(), MachineStatus::new());
        assert_eq!(feed(&mut j, &mut m, 0, "<Idle|MPos:0,0,0|FS:0,0>"), None);
        let ev = feed(&mut j, &mut m, 1000, "<Run|MPos:0,0,0|FS:0,0|SD:0.00,/sd/a.nc>");
        assert!(matches!(ev, Some(JobEvent::Started { resumed: false, .. })));
        assert_eq!(feed(&mut j, &mut m, 5000, "<Run|MPos:1,0,0|FS:100,0|SD:50.00,/sd/a.nc>"), None);
        assert_eq!(feed(&mut j, &mut m, 6000, "<Hold:0|MPos:1,0,0|FS:0,0|SD:60.00,/sd/a.nc>"), None);
        assert_eq!(feed(&mut j, &mut m, 9000, "<Run|MPos:1,0,0|FS:100,0|SD:99.90,/sd/a.nc>"), None);
        let ev = feed(&mut j, &mut m, 10_000, "<Idle|MPos:0,0,0|FS:0,0>");
        assert_eq!(ev, Some(JobEvent::Done { file: crate::trunc("/sd/a.nc"), elapsed_ms: 9000 }));
        assert!(!j.running());
    }

    #[test]
    fn alarm_fails_job() {
        let (mut j, mut m) = (JobTracker::new(), MachineStatus::new());
        feed(&mut j, &mut m, 0, "<Run|MPos:0,0,0|FS:0,0|SD:10.00,/sd/a.nc>");
        j.on_alarm(2);
        let ev = feed(&mut j, &mut m, 500, "<Alarm|MPos:0,0,0|FS:0,0>");
        assert!(matches!(ev, Some(JobEvent::Failed { reason: FailReason::Alarm(2), .. })));
    }

    #[test]
    fn error_line_fails_job() {
        let (mut j, mut m) = (JobTracker::new(), MachineStatus::new());
        feed(&mut j, &mut m, 0, "<Run|MPos:0,0,0|FS:0,0|SD:10.00,/sd/a.nc>");
        j.on_error(20);
        let ev = feed(&mut j, &mut m, 500, "<Idle|MPos:0,0,0|FS:0,0>");
        assert!(matches!(ev, Some(JobEvent::Failed { reason: FailReason::Error(20), .. })));
    }

    #[test]
    fn hold_without_sd_is_not_end() {
        let (mut j, mut m) = (JobTracker::new(), MachineStatus::new());
        feed(&mut j, &mut m, 0, "<Run|MPos:0,0,0|FS:0,0|SD:10.00,/sd/a.nc>");
        assert_eq!(feed(&mut j, &mut m, 100, "<Hold:1|MPos:0,0,0|FS:0,0>"), None);
        assert!(j.running());
    }

    #[test]
    fn resumed_after_reconnect() {
        let (mut j, mut m) = (JobTracker::new(), MachineStatus::new());
        let ev = feed(&mut j, &mut m, 0, "<Run|MPos:0,0,0|FS:0,0|SD:42.00,/sd/a.nc>");
        assert!(matches!(ev, Some(JobEvent::Started { resumed: true, .. })));
    }

    #[test]
    fn file_name_filled_after_open() {
        let (mut j, mut m) = (JobTracker::new(), MachineStatus::new());
        feed(&mut j, &mut m, 0, "<Run|MPos:0,0,0|FS:0,0|SD: >");
        feed(&mut j, &mut m, 250, "<Run|MPos:0,0,0|FS:0,0|SD:0.10,/sd/b.nc>");
        assert_eq!(j.file(), Some("/sd/b.nc"));
    }
}
