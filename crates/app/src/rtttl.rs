//! RTTTL (Ring Tone Text Transfer Language) parser and the built-in tunes.
//! The tunes are original compositions written for this project.

/// Built-in completion tunes: (display name, rtttl).
pub const TUNES: [(&str, &str); 4] = [
    ("Chime", "chime:d=8,o=6,b=140:c,e,g,2c7"),
    ("Fanfare", "fanfare:d=16,o=5,b=160:g,p,g,p,g,4c6,8p,8a#,4c6"),
    ("Ladder", "ladder:d=16,o=5,b=200:c,d,e,f,g,a,b,c6,d6,e6,4g6"),
    ("Beeps", "beeps:d=8,o=6,b=120:a,p,a,p,2a"),
];

/// Short UI sounds and alerts (not user-selectable).
pub const ERROR_TUNE: &str = "err:d=8,o=5,b=180:c6,p,g,p,4c";
pub const ALARM_TUNE: &str = "alarm:d=16,o=6,b=200:a,p,e,p,a,p,e,p";
pub const CLICK: &str = "click:d=32,o=7,b=240:c";
pub const CONFIRM: &str = "ok:d=16,o=6,b=200:e,g";

/// One note: frequency in Hz (0 = rest) and duration in ms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Note {
    pub hz: u16,
    pub ms: u16,
}

/// Iterator over the notes of an RTTTL string. Malformed notes are skipped.
pub struct Rtttl<'a> {
    notes: core::str::Split<'a, char>,
    d: u16,
    o: u8,
    whole_ms: u32,
}

pub fn parse(s: &str) -> Rtttl<'_> {
    let mut parts = s.splitn(3, ':');
    let _name = parts.next();
    let defaults = parts.next().unwrap_or("");
    let notes = parts.next().unwrap_or("");
    let (mut d, mut o, mut b) = (4u16, 6u8, 63u32);
    for kv in defaults.split(',') {
        if let Some((k, v)) = kv.trim().split_once('=') {
            match k.trim() {
                "d" => d = v.trim().parse().unwrap_or(4),
                "o" => o = v.trim().parse().unwrap_or(6),
                "b" => b = v.trim().parse().unwrap_or(63),
                _ => {}
            }
        }
    }
    Rtttl { notes: notes.split(','), d: d.max(1), o, whole_ms: 4 * 60_000 / b.max(1) }
}

// Frequencies of octave 4 (C4..B4), Hz * 100 for precision.
const BASE: [u32; 12] = [26163, 27718, 29366, 31113, 32963, 34923, 36999, 39200, 41530, 44000, 46616, 49388];

impl Iterator for Rtttl<'_> {
    type Item = Note;
    fn next(&mut self) -> Option<Note> {
        loop {
            let tok = self.notes.next()?.trim();
            if tok.is_empty() {
                continue;
            }
            if let Some(n) = self.note(tok) {
                return Some(n);
            }
        }
    }
}

impl Rtttl<'_> {
    fn note(&self, t: &str) -> Option<Note> {
        let b = t.as_bytes();
        let mut i = 0;
        let mut dur = 0u16;
        while i < b.len() && b[i].is_ascii_digit() {
            dur = dur * 10 + (b[i] - b'0') as u16;
            i += 1;
        }
        let dur = if dur == 0 { self.d } else { dur };
        let letter = *b.get(i)?;
        i += 1;
        let mut semi: i32 = match letter.to_ascii_lowercase() {
            b'c' => 0,
            b'd' => 2,
            b'e' => 4,
            b'f' => 5,
            b'g' => 7,
            b'a' => 9,
            b'b' | b'h' => 11,
            b'p' => -1,
            _ => return None,
        };
        if b.get(i) == Some(&b'#') {
            semi += 1;
            i += 1;
        }
        let mut dotted = false;
        if b.get(i) == Some(&b'.') {
            dotted = true;
            i += 1;
        }
        let mut oct = self.o;
        if let Some(c) = b.get(i).filter(|c| c.is_ascii_digit()) {
            oct = c - b'0';
            i += 1;
        }
        if b.get(i) == Some(&b'.') {
            dotted = true;
        }
        let mut ms = self.whole_ms / dur as u32;
        if dotted {
            ms += ms / 2;
        }
        let hz = if semi < 0 {
            0
        } else {
            let (s, o) = if semi == 12 { (0usize, oct + 1) } else { (semi as usize, oct) };
            let f = BASE[s] as u64;
            let f = if o >= 4 { f << (o - 4) } else { f >> (4 - o) };
            (f / 100) as u16
        };
        Some(Note { hz, ms: ms.min(u16::MAX as u32) as u16 })
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    #[test]
    fn parse_basic() {
        let n: Vec<Note> = parse("t:d=4,o=5,b=120:c,8e6,p,2a#.").collect();
        // whole note at 120 bpm = 2000 ms.
        assert_eq!(n[0], Note { hz: 523, ms: 500 });
        assert_eq!(n[1], Note { hz: 1318, ms: 250 });
        assert_eq!(n[2], Note { hz: 0, ms: 500 });
        assert_eq!(n[3], Note { hz: 932, ms: 1500 });
    }

    #[test]
    fn all_builtin_tunes_parse() {
        for (_, t) in TUNES.iter().chain(&[("", ERROR_TUNE), ("", ALARM_TUNE), ("", CLICK), ("", CONFIRM)]) {
            let notes: Vec<Note> = parse(t).collect();
            assert!(!notes.is_empty());
            let total: u32 = notes.iter().map(|n| n.ms as u32).sum();
            assert!(total < 4000, "{t} too long: {total}");
            assert!(notes.iter().all(|n| n.hz == 0 || (200..8000).contains(&n.hz)));
        }
    }

    #[test]
    fn garbage_skipped() {
        let n: Vec<Note> = parse("x:d=4,o=5,b=100:zz,c,,%,d").collect();
        assert_eq!(n.len(), 2);
        assert_eq!(parse("nonsense").count(), 0);
    }
}
