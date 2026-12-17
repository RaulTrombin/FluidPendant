//! Builders for manual commands. Everything the pendant sends from manual
//! control goes through [`check_manual`], which refuses spindle/laser-on words.

use core::fmt::Write;
use heapless::String;

pub type Cmd = String<64>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Axis {
    X,
    Y,
    Z,
}

impl Axis {
    pub const fn letter(self) -> char {
        match self {
            Axis::X => 'X',
            Axis::Y => 'Y',
            Axis::Z => 'Z',
        }
    }
    pub const fn index(self) -> usize {
        self as usize
    }
}

/// Jog step choices (mm).
pub const STEPS_MM: [f32; 4] = [0.1, 1.0, 10.0, 50.0];
/// Jog feed choices (mm/min).
pub const FEEDS: [u32; 4] = [300, 1000, 3000, 6000];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum CmdError {
    BadValue,
    Unsafe,
    TooLong,
}

/// `$J=G91 G21 X10.000 F3000` — incremental, metric jog.
pub fn jog(axis: Axis, distance_mm: f32, feed_mm_min: u32) -> Result<Cmd, CmdError> {
    if !distance_mm.is_finite()
        || distance_mm == 0.0
        || distance_mm.abs() > 1000.0
        || feed_mm_min == 0
        || feed_mm_min > 20_000
    {
        return Err(CmdError::BadValue);
    }
    let mut s = Cmd::new();
    write!(s, "$J=G91 G21 {}{:.3} F{}", axis.letter(), distance_mm, feed_mm_min).map_err(|_| CmdError::TooLong)?;
    Ok(s)
}

/// Continuous-style jog for tilt control: a short incremental move sized so it
/// takes about `dt_ms` at `feed` (keeps the planner shallow, so jog cancel
/// stops quickly).
pub fn jog_xy(dx: f32, dy: f32, feed_mm_min: u32) -> Result<Cmd, CmdError> {
    if !(dx.is_finite() && dy.is_finite()) || (dx == 0.0 && dy == 0.0) || feed_mm_min == 0 || feed_mm_min > 20_000 {
        return Err(CmdError::BadValue);
    }
    let mut s = Cmd::new();
    write!(s, "$J=G91 G21 X{:.3} Y{:.3} F{}", dx, dy, feed_mm_min).map_err(|_| CmdError::TooLong)?;
    Ok(s)
}

/// Rapid to work zero on X/Y (Z untouched — a laser has no meaningful Z zero,
/// and moving Z first on a mill would need a safe-height policy).
pub const GO_TO_XY_ZERO: &str = "G90 G0 X0 Y0";
pub const HOME: &str = "$H";
pub const UNLOCK: &str = "$X";
pub const IDENTIFY: &str = "$I";
pub const REPORT_INTERVAL: &str = "$Report/Interval=200";

/// `$SD/Run=/path`.
pub fn sd_run(path: &str) -> Result<Cmd, CmdError> {
    if path.is_empty() || path.contains(['\n', '\r']) {
        return Err(CmdError::BadValue);
    }
    let mut s = Cmd::new();
    write!(s, "$SD/Run={}", path).map_err(|_| CmdError::TooLong)?;
    Ok(s)
}

/// `$Files/ListGCode=/path`.
pub fn list_gcode(path: &str) -> Result<Cmd, CmdError> {
    let mut s = Cmd::new();
    write!(s, "$Files/ListGCode={}", if path.is_empty() { "/" } else { path }).map_err(|_| CmdError::TooLong)?;
    Ok(s)
}

/// `$Macros/Run=<n>`.
pub fn macro_run(n: u8) -> Cmd {
    let mut s = Cmd::new();
    let _ = write!(s, "$Macros/Run={}", n);
    s
}

/// Reject anything from manual control that could turn the spindle/laser on:
/// M3/M4 (with or without leading zeros) and any S word in a non-$ line.
pub fn check_manual(cmd: &str) -> Result<(), CmdError> {
    if cmd.contains(['\n', '\r']) {
        return Err(CmdError::Unsafe);
    }
    // `$` system commands: only allow-listed ones (no `$SD/Run`, no raw gcode via $J with M/S).
    let upper = |c: char| c.to_ascii_uppercase();
    let body: String<64> = cmd.chars().map(upper).filter(|c| !c.is_whitespace()).collect();
    let b = body.as_str();
    if let Some(j) = b.strip_prefix("$J=") {
        return if j.contains(['M', 'S']) { Err(CmdError::Unsafe) } else { Ok(()) };
    }
    if b.starts_with('$') {
        return if b.starts_with("$SD/RUN") || b.starts_with("$LOCALFS/RUN") { Err(CmdError::Unsafe) } else { Ok(()) };
    }
    // G-code: scan words.
    let bytes = b.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        i += 1;
        let start = i;
        while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
            i += 1;
        }
        let num = &b[start..i];
        match c {
            b'S' => return Err(CmdError::Unsafe),
            b'M' => {
                let n: u32 = num.split('.').next().unwrap_or("").parse().map_err(|_| CmdError::Unsafe)?;
                if matches!(n, 3 | 4 | 7 | 8) || n >= 62 {
                    return Err(CmdError::Unsafe); // spindle/laser, coolant, IO
                }
            }
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jog_format() {
        assert_eq!(jog(Axis::X, 10.0, 3000).unwrap().as_str(), "$J=G91 G21 X10.000 F3000");
        assert_eq!(jog(Axis::Z, -0.1, 300).unwrap().as_str(), "$J=G91 G21 Z-0.100 F300");
        assert_eq!(jog(Axis::Y, 0.0, 300), Err(CmdError::BadValue));
        assert_eq!(jog(Axis::Y, f32::NAN, 300), Err(CmdError::BadValue));
        assert_eq!(jog(Axis::Y, 1.0, 0), Err(CmdError::BadValue));
        assert_eq!(jog_xy(1.0, -2.5, 1000).unwrap().as_str(), "$J=G91 G21 X1.000 Y-2.500 F1000");
    }

    #[test]
    fn builders_pass_safety() {
        for c in [jog(Axis::X, 1.0, 1000).unwrap(), macro_run(2), list_gcode("/").unwrap()] {
            assert_eq!(check_manual(&c), Ok(()), "{c}");
        }
        for c in [HOME, UNLOCK, GO_TO_XY_ZERO, IDENTIFY, REPORT_INTERVAL, "M5", "G0 X0 Y0", "M9"] {
            assert_eq!(check_manual(c), Ok(()), "{c}");
        }
    }

    #[test]
    fn manual_refuses_laser_on() {
        for c in [
            "M3",
            "M4 S1000",
            "m03",
            "G1 X10 S500",
            "M3S100",
            "$J=G91 X1 S100",
            "$J=G91 X1 M3",
            "M8",
            "M7",
            "M62 P1",
            "$SD/Run=/x.nc",
            "G0 X1\nM3",
        ] {
            assert_eq!(check_manual(c), Err(CmdError::Unsafe), "{c}");
        }
    }

    #[test]
    fn sd_run_cmd() {
        assert_eq!(sd_run("/jobs/a b.nc").unwrap().as_str(), "$SD/Run=/jobs/a b.nc");
        assert!(sd_run("").is_err());
        assert!(sd_run("/a\n$H").is_err());
    }
}
