//! Status report parsing: `<Run|MPos:1,2,3|FS:500,0|Ov:100,100,100|SD:45.20,/sd/job.gcode>`.
//!
//! [`parse`] turns one report into a [`StatusReport`] (only the fields present).
//! [`MachineStatus`] merges successive reports, because FluidNC sends `WCO` and
//! `Ov` only every few reports, and derives work position.

use crate::{MAX_AXES, PathBuf, trunc};
use heapless::Vec;

pub type Axes = Vec<f32, MAX_AXES>;

/// Machine state as reported in the first field.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum State {
    Idle,
    Run,
    /// `Hold:0` (complete) / `Hold:1` (decelerating).
    Hold(u8),
    Jog,
    Home,
    Alarm,
    /// `Door:0..3`.
    Door(u8),
    Check,
    Sleep,
    Starting,
    #[default]
    Unknown,
}

impl State {
    pub fn parse(s: &str) -> State {
        let (name, sub) = match s.split_once(':') {
            Some((n, v)) => (n, v.parse::<u8>().unwrap_or(0)),
            None => (s, 0),
        };
        match name {
            "Idle" => State::Idle,
            "Run" => State::Run,
            "Hold" => State::Hold(sub),
            "Jog" => State::Jog,
            "Home" => State::Home,
            "Alarm" => State::Alarm,
            "Door" => State::Door(sub),
            "Check" => State::Check,
            "Sleep" => State::Sleep,
            "Starting" => State::Starting,
            _ => State::Unknown,
        }
    }

    /// Short label for the UI badge.
    pub const fn label(self) -> &'static str {
        match self {
            State::Idle => "Idle",
            State::Run => "Run",
            State::Hold(_) => "Hold",
            State::Jog => "Jog",
            State::Home => "Home",
            State::Alarm => "Alarm",
            State::Door(_) => "Door",
            State::Check => "Check",
            State::Sleep => "Sleep",
            State::Starting => "Start",
            State::Unknown => "?",
        }
    }

    /// Time in this state does not count toward job progress rate.
    pub const fn is_paused(self) -> bool {
        matches!(self, State::Hold(_) | State::Door(_))
    }

    /// Motion is happening (or may resume) — used by the panic button.
    pub const fn is_moving(self) -> bool {
        matches!(self, State::Run | State::Jog | State::Home)
    }
}

/// `SD:<percent>,<file>` job progress.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct SdProgress {
    /// 0..=100. `None` for the initial `SD: ` field (file opened, nothing read yet).
    pub percent: Option<f32>,
    pub file: PathBuf,
}

/// One parsed status report. Fields absent in the report are `None`.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct StatusReport {
    pub state: State,
    pub mpos: Option<Axes>,
    pub wpos: Option<Axes>,
    pub wco: Option<Axes>,
    /// Feed rate (`FS:` first value or `F:`).
    pub feed: Option<f32>,
    /// Spindle speed / laser power (`FS:` second value).
    pub spindle: Option<f32>,
    /// Feed, rapid, spindle overrides in percent.
    pub ov: Option<[u16; 3]>,
    pub sd: Option<SdProgress>,
    /// Planner blocks free, rx bytes free.
    pub buf: Option<(u16, u16)>,
    pub line: Option<u32>,
    pub pins: Option<heapless::String<16>>,
    /// Accessory flags from `A:` (S/C spindle, F flood, M mist). `Some("")` if
    /// overrides were reported without `A:` (i.e. everything off).
    pub accessories: Option<heapless::String<4>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ParseError {
    NotAReport,
    BadField,
}

fn parse_axes(s: &str) -> Result<Axes, ParseError> {
    let mut v = Axes::new();
    for p in s.split(',') {
        let f: f32 = p.trim().parse().map_err(|_| ParseError::BadField)?;
        if !f.is_finite() {
            return Err(ParseError::BadField);
        }
        v.push(f).map_err(|_| ParseError::BadField)?;
    }
    Ok(v)
}

fn parse_f(s: &str) -> Result<f32, ParseError> {
    let f: f32 = s.trim().parse().map_err(|_| ParseError::BadField)?;
    if f.is_finite() { Ok(f) } else { Err(ParseError::BadField) }
}

/// Parse a status report line, with or without the surrounding `<>`.
///
/// Unknown fields are ignored (forward compatibility). A malformed known field
/// is an error, so garbage never turns into a believable position.
pub fn parse(line: &str) -> Result<StatusReport, ParseError> {
    let line = line.trim();
    let inner = line.strip_prefix('<').and_then(|l| l.strip_suffix('>')).ok_or(ParseError::NotAReport)?;
    let mut fields = inner.split('|');
    let state_s = fields.next().ok_or(ParseError::NotAReport)?;
    let state = State::parse(state_s);
    if state == State::Unknown {
        return Err(ParseError::NotAReport);
    }
    let mut r = StatusReport { state, ..Default::default() };
    for f in fields {
        let Some((key, val)) = f.split_once(':') else { continue };
        match key {
            "MPos" => r.mpos = Some(parse_axes(val)?),
            "WPos" => r.wpos = Some(parse_axes(val)?),
            "WCO" => r.wco = Some(parse_axes(val)?),
            "FS" => {
                let (a, b) = val.split_once(',').ok_or(ParseError::BadField)?;
                r.feed = Some(parse_f(a)?);
                r.spindle = Some(parse_f(b)?);
            }
            "F" => r.feed = Some(parse_f(val)?),
            "Ov" => {
                let mut it = val.split(',').map(|p| p.trim().parse::<u16>());
                let mut ov = [0u16; 3];
                for o in ov.iter_mut() {
                    *o = it.next().ok_or(ParseError::BadField)?.map_err(|_| ParseError::BadField)?;
                }
                r.ov = Some(ov);
                if r.accessories.is_none() {
                    r.accessories = Some(heapless::String::new());
                }
            }
            "A" => r.accessories = Some(trunc(val)),
            "SD" => {
                // "SD: " right after opening, else "SD:45.20,/sd/file.gcode".
                // File names may contain commas: split on the first one only.
                let v = val.trim_start();
                r.sd = Some(match v.split_once(',') {
                    Some((pct, file)) => {
                        SdProgress { percent: Some(parse_f(pct)?.clamp(0.0, 100.0)), file: trunc(file) }
                    }
                    None if v.is_empty() => SdProgress::default(),
                    None => SdProgress { percent: Some(parse_f(v)?.clamp(0.0, 100.0)), file: PathBuf::new() },
                });
            }
            "Bf" => {
                let (a, b) = val.split_once(',').ok_or(ParseError::BadField)?;
                r.buf =
                    Some((a.parse().map_err(|_| ParseError::BadField)?, b.parse().map_err(|_| ParseError::BadField)?));
            }
            "Ln" => r.line = Some(val.parse().map_err(|_| ParseError::BadField)?),
            "Pn" => r.pins = Some(trunc(val)),
            _ => {}
        }
    }
    Ok(r)
}

/// Accumulated machine status built from successive reports.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct MachineStatus {
    pub state: State,
    pub mpos: Axes,
    pub wpos: Axes,
    pub wco: Axes,
    pub feed: f32,
    pub spindle: f32,
    pub ov: [u16; 3],
    pub sd: Option<SdProgress>,
    pub pins: heapless::String<16>,
    pub accessories: heapless::String<4>,
    /// Number of reports merged so far.
    pub reports: u32,
}

impl MachineStatus {
    pub fn new() -> Self {
        Self { ov: [100, 100, 100], ..Default::default() }
    }

    /// Merge a report. `SD` and `Pn` are per-report (absence means "none").
    pub fn update(&mut self, r: &StatusReport) {
        self.state = r.state;
        if let Some(w) = &r.wco {
            self.wco = w.clone();
        }
        match (&r.mpos, &r.wpos) {
            (Some(m), _) => {
                self.mpos = m.clone();
                self.wpos = sub(m, &self.wco);
            }
            (None, Some(w)) => {
                self.wpos = w.clone();
                self.mpos = add(w, &self.wco);
            }
            _ => {}
        }
        if let Some(f) = r.feed {
            self.feed = f;
        }
        if let Some(s) = r.spindle {
            self.spindle = s;
        }
        if let Some(o) = r.ov {
            self.ov = o;
        }
        if let Some(a) = &r.accessories {
            self.accessories = a.clone();
        }
        self.sd = r.sd.clone();
        self.pins = r.pins.clone().unwrap_or_default();
        self.reports = self.reports.wrapping_add(1);
    }

    pub fn axis(&self, i: usize, work: bool) -> Option<f32> {
        if work { self.wpos.get(i).copied() } else { self.mpos.get(i).copied() }
    }
}

fn sub(a: &Axes, b: &Axes) -> Axes {
    a.iter().enumerate().map(|(i, v)| v - b.get(i).copied().unwrap_or(0.0)).collect()
}
fn add(a: &Axes, b: &Axes) -> Axes {
    a.iter().enumerate().map(|(i, v)| v + b.get(i).copied().unwrap_or(0.0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Lines in the exact formats emitted by FluidNC v4.1.1 Report.cpp / InputFile.cpp.
    const IDLE: &str = "<Idle|MPos:0.000,0.000,0.000|FS:0,0|WCO:-12.500,-3.000,0.000>";
    const RUN: &str = "<Run|MPos:120.512,80.250,0.000|FS:3000,450|Ov:100,100,100|A:S|SD:45.20,/sd/job.gcode>";
    const HOLD: &str = "<Hold:0|MPos:10.000,20.000,0.000|FS:0,0|SD:51.00,/sd/My Job, v2.nc>";

    #[test]
    fn idle_with_wco() {
        let r = parse(IDLE).unwrap();
        assert_eq!(r.state, State::Idle);
        assert_eq!(r.mpos.as_deref(), Some(&[0.0, 0.0, 0.0][..]));
        assert_eq!(r.wco.as_deref(), Some(&[-12.5, -3.0, 0.0][..]));
        assert_eq!((r.feed, r.spindle), (Some(0.0), Some(0.0)));
        assert!(r.sd.is_none());
    }

    #[test]
    fn run_with_sd() {
        let r = parse(RUN).unwrap();
        assert_eq!(r.state, State::Run);
        assert_eq!(r.ov, Some([100, 100, 100]));
        assert_eq!(r.accessories.as_deref(), Some("S"));
        let sd = r.sd.unwrap();
        assert_eq!(sd.percent, Some(45.2));
        assert_eq!(sd.file.as_str(), "/sd/job.gcode");
    }

    #[test]
    fn hold_substate_and_comma_in_file() {
        let r = parse(HOLD).unwrap();
        assert_eq!(r.state, State::Hold(0));
        assert_eq!(r.sd.unwrap().file.as_str(), "/sd/My Job, v2.nc");
    }

    #[test]
    fn sd_just_opened() {
        let r = parse("<Run|MPos:0,0,0|FS:0,0|SD: >").unwrap();
        assert_eq!(r.sd, Some(SdProgress::default()));
    }

    #[test]
    fn states() {
        for (s, st) in [
            ("Door:1", State::Door(1)),
            ("Alarm", State::Alarm),
            ("Home", State::Home),
            ("Jog", State::Jog),
            ("Sleep", State::Sleep),
            ("Check", State::Check),
            ("Hold:1", State::Hold(1)),
        ] {
            let line = alloc_line(s);
            assert_eq!(parse(&line).unwrap().state, st, "{s}");
        }
    }

    fn alloc_line(s: &str) -> heapless::String<64> {
        let mut l = heapless::String::new();
        l.push('<').unwrap();
        l.push_str(s).unwrap();
        l.push_str("|MPos:0,0,0|FS:0,0>").unwrap();
        l
    }

    #[test]
    fn wpos_and_pins_and_buffers() {
        let r = parse("<Idle|WPos:1.000,2.000,3.000,4.000|Bf:15,128|Ln:42|Pn:XYP|F:1000>").unwrap();
        assert_eq!(r.wpos.unwrap().len(), 4);
        assert_eq!(r.buf, Some((15, 128)));
        assert_eq!(r.line, Some(42));
        assert_eq!(r.pins.as_deref(), Some("XYP"));
        assert_eq!(r.feed, Some(1000.0));
    }

    #[test]
    fn rejects_garbage() {
        assert_eq!(parse("ok"), Err(ParseError::NotAReport));
        assert_eq!(parse("<Bogus|MPos:0,0,0>"), Err(ParseError::NotAReport));
        assert_eq!(parse("<Idle|MPos:0,abc,0>"), Err(ParseError::BadField));
        assert_eq!(parse("<Idle|MPos:0,NaN,0>"), Err(ParseError::BadField));
        assert_eq!(parse("<Idle|MPos:1,2,3,4,5,6,7>"), Err(ParseError::BadField));
        assert_eq!(parse("<Idle|Ov:100,100>"), Err(ParseError::BadField));
    }

    #[test]
    fn unknown_fields_ignored() {
        let r = parse("<Idle|MPos:0,0,0|FS:0,0|Heap:12345|ISRs:7|Foo>").unwrap();
        assert_eq!(r.state, State::Idle);
    }

    #[test]
    fn machine_status_merges_wco() {
        let mut m = MachineStatus::new();
        m.update(&parse(IDLE).unwrap());
        assert_eq!(m.wpos.as_slice(), &[12.5, 3.0, 0.0]);
        // Next report has no WCO: the cached one still applies.
        m.update(&parse("<Jog|MPos:13.500,3.000,0.000|FS:1000,0>").unwrap());
        assert_eq!(m.wpos.as_slice(), &[26.0, 6.0, 0.0]);
        assert_eq!(m.state, State::Jog);
        assert_eq!(m.ov, [100, 100, 100]);
        // WPos-only reports derive MPos.
        m.update(&parse("<Idle|WPos:1,1,1|FS:0,0>").unwrap());
        assert_eq!(m.mpos.as_slice(), &[-11.5, -2.0, 1.0]);
    }

    #[test]
    fn sd_cleared_when_absent() {
        let mut m = MachineStatus::new();
        m.update(&parse(RUN).unwrap());
        assert!(m.sd.is_some());
        m.update(&parse(IDLE).unwrap());
        assert!(m.sd.is_none());
    }

    #[test]
    fn accessories_cleared_by_ov_without_a() {
        let mut m = MachineStatus::new();
        m.update(&parse(RUN).unwrap());
        assert_eq!(m.accessories.as_str(), "S");
        m.update(&parse("<Idle|MPos:0,0,0|FS:0,0|Ov:100,100,100>").unwrap());
        assert_eq!(m.accessories.as_str(), "");
    }
}
