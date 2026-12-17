//! Classify one line received from the telnet stream.

/// A classified line. Borrowed slices point into the input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line<'a> {
    Ok,
    Error(u16),
    Alarm(u16),
    /// `<...>` status report (parse with [`crate::status::parse`]).
    Status(&'a str),
    /// `Grbl 3.7 [FluidNC v3.7.8 (wifi) '$' for help]`, the startup banner.
    Banner(Banner<'a>),
    /// `[MSG:...]`; the level prefix (`INFO: ` etc.) is split off when present.
    Msg {
        level: MsgLevel,
        text: &'a str,
    },
    /// `[JSON:...]` chunk (also `[MSG:JSON:...]`); concatenate until `ok`.
    Json(&'a str),
    /// `[VER:3.7 FluidNC v3.7.8 (esp32-wifi) :name]` from `$I`.
    Ver(Banner<'a>),
    /// `[FILE: name|SIZE:123]` or `[DIR:name]` from `$SD/List`.
    FileEntry(&'a str),
    /// `[GC:G0 G54 ...]` parser state.
    GcState(&'a str),
    /// Any other bracketed message `[OPT:..]`, `[/sd Free:..]` etc.
    Bracket(&'a str),
    Empty,
    Other(&'a str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum MsgLevel {
    None,
    Error,
    Warn,
    Info,
    Debug,
    Verbose,
}

/// Identity extracted from the banner or `$I`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Banner<'a> {
    /// `v3.7.8` / `v4.1.1-pre3` (without trailing build info).
    pub version: &'a str,
    /// Text in parentheses, e.g. `wifi` or `esp32-wifi`.
    pub variant: &'a str,
    /// Machine name: `$I` text after the last ` :` (may be empty).
    pub name: &'a str,
}

impl Banner<'_> {
    /// `(major, minor, patch)` from the version string.
    pub fn version_tuple(&self) -> Option<(u16, u16, u16)> {
        let v = self.version.trim_start_matches(['v', 'V']);
        let v = v.split(['-', ' ']).next()?;
        let mut it = v.split('.').map(|p| p.parse::<u16>().ok());
        Some((it.next()??, it.next().flatten().unwrap_or(0), it.next().flatten().unwrap_or(0)))
    }

    /// FluidNC >= 3.7 (the minimum we support).
    pub fn supported(&self) -> bool {
        self.version_tuple().is_some_and(|v| v >= (3, 7, 0))
    }
}

/// Find `FluidNC <version> (<variant>)` inside `s`.
pub fn find_fluidnc(s: &str) -> Option<Banner<'_>> {
    let i = s.find("FluidNC")?;
    let rest = s[i + 7..].trim_start();
    let version = rest.split([' ', ']']).next().unwrap_or("");
    let variant = rest.find('(').and_then(|a| rest[a + 1..].find(')').map(|b| &rest[a + 1..a + 1 + b])).unwrap_or("");
    let name = s.rsplit_once(" :").map(|(_, n)| n.trim_end_matches(']').trim()).unwrap_or("");
    Some(Banner { version, variant, name })
}

pub fn classify(line: &str) -> Line<'_> {
    let l = line.trim_end_matches(['\r', '\n']).trim();
    if l.is_empty() {
        return Line::Empty;
    }
    if l == "ok" {
        return Line::Ok;
    }
    if let Some(c) = l.strip_prefix("error:") {
        return Line::Error(c.trim().parse().unwrap_or(0));
    }
    if let Some(c) = l.strip_prefix("ALARM:") {
        return Line::Alarm(c.trim().parse().unwrap_or(0));
    }
    if l.starts_with('<') && l.ends_with('>') {
        return Line::Status(l);
    }
    if l.starts_with("Grbl ") {
        if let Some(b) = find_fluidnc(l) {
            return Line::Banner(b);
        }
        return Line::Other(l);
    }
    if let Some(inner) = l.strip_prefix('[').map(|s| s.strip_suffix(']').unwrap_or(s)) {
        if let Some(m) = inner.strip_prefix("MSG:") {
            if let Some(j) = m.strip_prefix("JSON:") {
                return Line::Json(j);
            }
            let (level, text) = split_level(m);
            return Line::Msg { level, text };
        }
        if let Some(j) = inner.strip_prefix("JSON:") {
            return Line::Json(j);
        }
        if let Some(v) = inner.strip_prefix("VER:") {
            if let Some(b) = find_fluidnc(v) {
                return Line::Ver(b);
            }
            return Line::Bracket(inner);
        }
        if inner.starts_with("FILE:") || inner.starts_with("DIR:") {
            return Line::FileEntry(inner);
        }
        if let Some(g) = inner.strip_prefix("GC:") {
            return Line::GcState(g);
        }
        return Line::Bracket(inner);
    }
    Line::Other(l)
}

fn split_level(m: &str) -> (MsgLevel, &str) {
    for (p, lv) in [
        ("ERR: ", MsgLevel::Error),
        ("ERROR: ", MsgLevel::Error),
        ("WARN: ", MsgLevel::Warn),
        ("INFO: ", MsgLevel::Info),
        ("DBG: ", MsgLevel::Debug),
        ("DEBUG: ", MsgLevel::Debug),
        ("VRB: ", MsgLevel::Verbose),
    ] {
        if let Some(t) = m.strip_prefix(p) {
            return (lv, t);
        }
    }
    (MsgLevel::None, m)
}

/// Human text for common Grbl/FluidNC alarm codes.
pub const fn alarm_text(code: u16) -> &'static str {
    match code {
        1 => "Hard limit",
        2 => "Soft limit",
        3 => "Abort during cycle",
        4 => "Probe fail (initial)",
        5 => "Probe fail (contact)",
        6 => "Homing fail: reset",
        7 => "Homing fail: door",
        8 => "Homing fail: pull-off",
        9 => "Homing fail: approach",
        10 => "Spindle control",
        11 => "Homing required",
        12 => "Limit switch active",
        13 => "Homing ambiguous",
        14 => "Homing failed",
        _ => "Alarm",
    }
}

/// Human text for common error codes.
pub const fn error_text(code: u16) -> &'static str {
    match code {
        1 => "Expected command letter",
        2 => "Bad number format",
        3 => "Invalid $ statement",
        5 => "Homing not enabled",
        8 => "Not idle",
        9 => "Locked (alarm/jog)",
        15 => "Travel exceeded",
        16 => "Invalid jog command",
        20 => "Unsupported command",
        22 => "Undefined feed rate",
        24 => "Axis words conflict",
        33 => "Invalid target",
        60 => "SD failed to mount",
        61 => "SD failed to read",
        62 => "SD failed to open dir",
        63 => "SD dir not found",
        64 => "SD file empty",
        65 => "SD file not found",
        66 => "SD failed to open file",
        67 => "SD busy",
        79 => "Auth failed",
        152 => "Config error",
        _ => "Error",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basics() {
        assert_eq!(classify("ok\r\n"), Line::Ok);
        assert_eq!(classify("error:9"), Line::Error(9));
        assert_eq!(classify("ALARM:2"), Line::Alarm(2));
        assert_eq!(classify("   "), Line::Empty);
        assert!(matches!(classify("<Idle|MPos:0,0,0|FS:0,0>"), Line::Status(_)));
    }

    #[test]
    fn banner_v4() {
        let Line::Banner(b) = classify("Grbl 4.0 [FluidNC v4.1.1 (esp32-wifi) '$' for help]") else { panic!() };
        assert_eq!(b.version, "v4.1.1");
        assert_eq!(b.variant, "esp32-wifi");
        assert_eq!(b.version_tuple(), Some((4, 1, 1)));
        assert!(b.supported());
    }

    #[test]
    fn banner_v37_and_old() {
        let Line::Banner(b) = classify("Grbl 3.7 [FluidNC v3.7.8 (wifi) '$' for help]") else { panic!() };
        assert_eq!(b.version_tuple(), Some((3, 7, 8)));
        assert!(b.supported());
        let Line::Banner(b) = classify("Grbl 3.4 [FluidNC v3.4.2 (wifi) '$' for help]") else { panic!() };
        assert!(!b.supported());
        // Plain Grbl is not FluidNC.
        assert!(matches!(classify("Grbl 1.1h ['$' for help]"), Line::Other(_)));
    }

    #[test]
    fn ver_line() {
        let Line::Ver(b) = classify("[VER:4.0 FluidNC v4.1.1 (esp32-wifi) :Laser 400]") else { panic!() };
        assert_eq!(b.version, "v4.1.1");
        assert_eq!(b.name, "Laser 400");
        let Line::Ver(b) = classify("[VER:3.7 FluidNC v3.7.8-pre1 (wifi) :]") else { panic!() };
        assert_eq!(b.version_tuple(), Some((3, 7, 8)));
        assert_eq!(b.name, "");
    }

    #[test]
    fn msgs() {
        assert_eq!(
            classify("[MSG:INFO: Connecting to STA SSID:shop]"),
            Line::Msg { level: MsgLevel::Info, text: "Connecting to STA SSID:shop" }
        );
        assert_eq!(classify("[MSG:Reset to continue]"), Line::Msg { level: MsgLevel::None, text: "Reset to continue" });
        assert_eq!(classify("[MSG:ERR: Soft limit]"), Line::Msg { level: MsgLevel::Error, text: "Soft limit" });
        assert_eq!(classify("[JSON:{\"files\":[]}]"), Line::Json("{\"files\":[]}"));
        assert_eq!(classify("[MSG:JSON:{\"a\":1}]"), Line::Json("{\"a\":1}"));
    }

    #[test]
    fn files_and_misc() {
        assert_eq!(classify("[FILE: job.gcode|SIZE:1234]"), Line::FileEntry("FILE: job.gcode|SIZE:1234"));
        assert_eq!(classify("[DIR:sub]"), Line::FileEntry("DIR:sub"));
        assert_eq!(
            classify("[GC:G0 G54 G17 G21 G90 G94 M5 M9 T0 F0 S0]"),
            Line::GcState("G0 G54 G17 G21 G90 G94 M5 M9 T0 F0 S0")
        );
        assert!(matches!(classify("[/sd Free:7.20 GB Used:12.00 MB Total:7.21 GB]"), Line::Bracket(_)));
    }
}
