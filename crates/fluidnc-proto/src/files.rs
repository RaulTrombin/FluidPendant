//! File listings from FluidNC, parsed with bounded memory and paging.
//!
//! Sources, in order of preference:
//! 1. HTTP `GET /upload?path=/dir/` → `{"files":[{"name":..,"size":..},..],"path":..}`
//! 2. Telnet `$Files/ListGCode=/dir/` → the same JSON in `[JSON:...]` chunks.
//! 3. Telnet `$SD/List` → recursive `[DIR:name]` / `[FILE: name|SIZE:n]`, where
//!    extra leading spaces give the depth.
//!
//! [`Listing`] keeps one page of `N` entries, with folders first. When the
//! whole directory fits, one pass is enough. Otherwise [`Listing::finish`]
//! asks for a second pass, which now knows the folder count.

use crate::{Name, PathBuf, trunc};
use heapless::Vec;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    pub name: Name,
    /// `None` for directories.
    pub size: Option<u64>,
}

impl FileEntry {
    pub fn is_dir(&self) -> bool {
        self.size.is_none()
    }
}

/// Result of [`Listing::finish`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finish {
    Done,
    /// The listing overflowed the page: run the listing again with
    /// [`Listing::second_pass`].
    NeedsSecondPass,
}

/// One page of a directory listing (folders first).
#[derive(Clone, Debug)]
pub struct Listing<const N: usize> {
    pub entries: Vec<FileEntry, N>,
    /// Index of the first entry of this page within the whole sorted listing.
    pub offset: u16,
    /// Totals (valid after `finish`).
    pub dirs: u16,
    pub files: u16,
    known_dirs: Option<u16>,
    overflow: bool,
    seen_dirs: u16,
    seen_files: u16,
}

impl<const N: usize> Listing<N> {
    pub fn new(offset: u16) -> Self {
        Self {
            entries: Vec::new(),
            offset,
            dirs: 0,
            files: 0,
            known_dirs: None,
            overflow: false,
            seen_dirs: 0,
            seen_files: 0,
        }
    }

    /// Restart for a second pass now that the folder count is known.
    pub fn second_pass(&mut self) {
        let d = self.dirs;
        *self = Self::new(self.offset);
        self.known_dirs = Some(d);
    }

    pub fn total(&self) -> u16 {
        self.dirs + self.files
    }

    /// Feed one entry in source order.
    pub fn push(&mut self, e: FileEntry) {
        let is_dir = e.is_dir();
        let idx_in_kind = if is_dir { self.seen_dirs } else { self.seen_files };
        if is_dir {
            self.seen_dirs += 1;
        } else {
            self.seen_files += 1;
        }
        match self.known_dirs {
            Some(d) => {
                let global = if is_dir { idx_in_kind } else { d + idx_in_kind };
                if global >= self.offset && global < self.offset + N as u16 {
                    let _ = self.entries.push(e);
                }
            }
            None => {
                if !self.overflow && self.entries.push(e).is_err() {
                    self.overflow = true;
                }
            }
        }
    }

    pub fn finish(&mut self) -> Finish {
        self.dirs = self.seen_dirs;
        self.files = self.seen_files;
        match self.known_dirs {
            Some(_) => {
                // Pushed in source order: move dirs first (stable).
                stable_dirs_first(&mut self.entries);
                Finish::Done
            }
            None if self.overflow => Finish::NeedsSecondPass,
            None => {
                stable_dirs_first(&mut self.entries);
                // Apply the window to the full (single-pass) list.
                let off = (self.offset as usize).min(self.entries.len());
                if off > 0 {
                    let rest: Vec<FileEntry, N> = self.entries[off..].iter().cloned().collect();
                    self.entries = rest;
                }
                Finish::Done
            }
        }
    }
}

fn stable_dirs_first<const N: usize>(v: &mut Vec<FileEntry, N>) {
    // Insertion sort by key (dir=0, file=1): stable, no allocation, N is small.
    for i in 1..v.len() {
        let mut j = i;
        while j > 0 && v[j - 1].size.is_some() && v[j].size.is_none() {
            v.swap(j - 1, j);
            j -= 1;
        }
    }
}

/// Hidden or metadata entries we never show.
pub fn is_hidden(name: &str) -> bool {
    name.starts_with('.') || name == "System Volume Information"
}

/// Parse a `$SD/List` entry (`FILE: name|SIZE:n` or `DIR:name`, brackets stripped).
/// Returns (depth, entry).
pub fn parse_sd_list_entry(inner: &str) -> Option<(usize, FileEntry)> {
    if let Some(rest) = inner.strip_prefix("DIR:") {
        let name = rest.trim_start_matches(' ');
        let depth = rest.len() - name.len();
        return Some((depth, FileEntry { name: trunc(name.trim_end()), size: None }));
    }
    let rest = inner.strip_prefix("FILE:")?;
    let rest = rest.strip_prefix(' ').unwrap_or(rest); // the format's own space
    let (name_part, size) = match rest.rsplit_once("|SIZE:") {
        Some((n, s)) => (n, s.trim().parse::<u64>().ok()?),
        None => (rest, 0),
    };
    let name = name_part.trim_start_matches(' ');
    let depth = name_part.len() - name.len();
    // Some builds print a full path ("/sd/job.nc"): keep only the file name.
    let name = name.rsplit('/').next().unwrap_or(name);
    Some((depth, FileEntry { name: trunc(name.trim_end()), size: Some(size) }))
}

/// Walks a recursive `$SD/List` and yields only the entries directly inside `dir`
/// (`/`-separated, relative to the SD root, e.g. `""` or `"jobs/2024"`).
pub struct SdListWalker {
    dir: PathBuf,
    stack: Vec<Name, 8>,
}

impl SdListWalker {
    pub fn new(dir: &str) -> Self {
        Self { dir: trunc(dir.trim_matches('/')), stack: Vec::new() }
    }

    /// Feed one `[FILE...]`/`[DIR...]` inner text; returns the entry if it is
    /// directly inside the wanted directory.
    pub fn feed(&mut self, inner: &str) -> Option<FileEntry> {
        let (depth, e) = parse_sd_list_entry(inner)?;
        self.stack.truncate(depth);
        if self.stack.len() != depth {
            return None; // inconsistent depth
        }
        let parent_matches = {
            let mut want = self.dir.split('/').filter(|s| !s.is_empty());
            let mut have = self.stack.iter();
            loop {
                match (want.next(), have.next()) {
                    (None, None) => break true,
                    (Some(a), Some(b)) if a == b.as_str() => continue,
                    _ => break false,
                }
            }
        };
        if e.is_dir() {
            let _ = self.stack.push(e.name.clone());
        }
        (parent_matches && !is_hidden(&e.name)).then_some(e)
    }
}

/// Streaming scanner for FluidNC file-list JSON. Feed bytes (they may be split
/// anywhere); each completed `{"name":..,"size":..}` object in the `files`
/// array is returned through the callback. Memory is bounded: name ≤ 64 chars.
#[derive(Default)]
pub struct JsonFilesScanner {
    st: JState,
    depth: u8,
    in_files: bool,
    key: heapless::String<16>,
    buf: heapless::String<64>,
    esc: bool,
    cur_name: Option<Name>,
    cur_size: Option<i64>,
    cur_size_str: heapless::String<24>,
    last_key_is_files: bool,
    pub path: PathBuf,
    pub error: Option<heapless::String<32>>,
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
enum JState {
    #[default]
    Ws,
    Key,
    AfterKey,
    StrVal,
    NumVal,
    LitVal,
}

impl JsonFilesScanner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, data: &str, mut on_entry: impl FnMut(FileEntry)) {
        for c in data.chars() {
            self.step(c, &mut on_entry);
        }
    }

    fn value_done(&mut self, on_entry: &mut impl FnMut(FileEntry)) {
        let _ = on_entry;
        let key = self.key.clone();
        match (self.depth, key.as_str()) {
            (3, "name") => self.cur_name = Some(trunc(&self.buf)),
            (3, "size") => {
                self.cur_size = self.buf.trim().parse::<i64>().ok().or_else(|| parse_human_size(&self.buf));
                self.cur_size_str = trunc(&self.buf);
            }
            (1, "path") => self.path = trunc(&self.buf),
            (1, "error") => self.error = Some(trunc(&self.buf)),
            _ => {}
        }
        self.buf.clear();
        self.st = JState::Ws;
    }

    fn step(&mut self, c: char, on_entry: &mut impl FnMut(FileEntry)) {
        match self.st {
            JState::Key | JState::StrVal => {
                if self.esc {
                    self.esc = false;
                    let ch = match c {
                        'n' => '\n',
                        't' => '\t',
                        other => other,
                    };
                    let _ = if self.st == JState::Key { self.key.push(ch) } else { self.buf.push(ch) };
                } else if c == '\\' {
                    self.esc = true;
                } else if c == '"' {
                    if self.st == JState::Key {
                        self.st = JState::AfterKey;
                    } else {
                        self.value_done(on_entry);
                    }
                } else {
                    let _ = if self.st == JState::Key { self.key.push(c) } else { self.buf.push(c) };
                }
            }
            JState::NumVal | JState::LitVal => {
                if c == ',' || c == '}' || c == ']' || c.is_whitespace() {
                    self.value_done(on_entry);
                    self.step(c, on_entry);
                } else {
                    let _ = self.buf.push(c);
                }
            }
            JState::AfterKey => {
                if c == ':' {
                    self.st = JState::Ws;
                    self.last_key_is_files = self.depth == 1 && self.key == "files";
                }
            }
            JState::Ws => match c {
                '{' => {
                    self.depth += 1;
                    if self.depth == 3 && self.in_files {
                        self.cur_name = None;
                        self.cur_size = None;
                    }
                    self.key.clear();
                }
                '}' => {
                    if self.depth == 3
                        && self.in_files
                        && let Some(name) = self.cur_name.take()
                    {
                        let size = match self.cur_size.take() {
                            Some(s) if s < 0 => None,
                            Some(s) => Some(s as u64),
                            None => Some(0),
                        };
                        if !is_hidden(&name) {
                            on_entry(FileEntry { name, size });
                        }
                    }
                    self.depth = self.depth.saturating_sub(1);
                }
                '[' => {
                    self.depth += 1;
                    if self.last_key_is_files {
                        self.in_files = true;
                    }
                    self.last_key_is_files = false;
                }
                ']' => {
                    if self.depth == 2 {
                        self.in_files = false;
                    }
                    self.depth = self.depth.saturating_sub(1);
                }
                '"' => {
                    // Inside an object, a string after '{' or ',' is a key;
                    // after ':' it is a value. Track with `key` emptiness.
                    if self.expect_key() {
                        self.key.clear();
                        self.st = JState::Key;
                    } else {
                        self.buf.clear();
                        self.st = JState::StrVal;
                    }
                }
                ',' => {
                    self.key.clear();
                    self.last_key_is_files = false;
                }
                ':' => {}
                c if c.is_whitespace() => {}
                c => {
                    self.buf.clear();
                    let _ = self.buf.push(c);
                    self.st = if c == '-' || c.is_ascii_digit() { JState::NumVal } else { JState::LitVal };
                }
            },
        }
    }

    fn expect_key(&self) -> bool {
        // A key is expected when no key is pending (cleared after '{' and ',').
        self.key.is_empty()
    }
}

/// Parse sizes like `"1.20 KB"`, `"512 B"`, `"3.4 MB"` (older WebUI JSON).
pub fn parse_human_size(s: &str) -> Option<i64> {
    let s = s.trim();
    let (num, unit) = s.split_once(' ').unwrap_or((s, "B"));
    let n: f32 = num.parse().ok()?;
    let mul: f32 = match unit.trim() {
        "B" => 1.0,
        "KB" => 1024.0,
        "MB" => 1024.0 * 1024.0,
        "GB" => 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((n * mul) as i64)
}

/// Format a byte count for the UI: `512B`, `1.2K`, `34K`, `5.6M`.
pub fn fmt_size(bytes: u64) -> heapless::String<8> {
    use core::fmt::Write;
    let mut s = heapless::String::new();
    let _ = if bytes < 1024 {
        write!(s, "{}B", bytes)
    } else if bytes < 10 * 1024 {
        write!(s, "{:.1}K", bytes as f32 / 1024.0)
    } else if bytes < 1024 * 1024 {
        write!(s, "{}K", bytes / 1024)
    } else if bytes < 10 * 1024 * 1024 {
        write!(s, "{:.1}M", bytes as f32 / 1048576.0)
    } else {
        write!(s, "{}M", bytes / 1048576)
    };
    s
}

/// Join a directory and a name into an SD path for `$SD/Run=`.
pub fn join(dir: &str, name: &str) -> PathBuf {
    let mut p = PathBuf::new();
    let d = dir.trim_end_matches('/');
    let _ = p.push_str(if d.is_empty() { "" } else { d });
    let _ = p.push('/');
    let _ = p.push_str(name);
    p
}

/// Parent directory of `dir` (`/a/b` → `/a`, `/a` → `/`).
pub fn parent(dir: &str) -> PathBuf {
    let d = dir.trim_end_matches('/');
    match d.rfind('/') {
        Some(0) | None => trunc("/"),
        Some(i) => trunc(&d[..i]),
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec as SVec;

    fn f(n: &str, s: u64) -> FileEntry {
        FileEntry { name: trunc(n), size: Some(s) }
    }
    fn d(n: &str) -> FileEntry {
        FileEntry { name: trunc(n), size: None }
    }

    #[test]
    fn sd_list_entries() {
        assert_eq!(parse_sd_list_entry("FILE: job.gcode|SIZE:1234"), Some((0, f("job.gcode", 1234))));
        assert_eq!(parse_sd_list_entry("FILE:   deep.nc|SIZE:5"), Some((2, f("deep.nc", 5))));
        assert_eq!(parse_sd_list_entry("DIR:jobs"), Some((0, d("jobs"))));
        assert_eq!(parse_sd_list_entry("DIR: sub"), Some((1, d("sub"))));
        assert_eq!(parse_sd_list_entry("FILE:/sd/a b.nc|SIZE:7"), Some((0, f("a b.nc", 7))));
        assert_eq!(parse_sd_list_entry("FILE: x|SIZE:abc"), None);
    }

    #[test]
    fn walker_selects_one_dir() {
        // Exactly as FluidNC v4 listFilesystem() prints a recursive walk.
        let lines = [
            "DIR:jobs",
            "FILE:  a.nc|SIZE:10",
            "DIR: old",
            "FILE:   b.nc|SIZE:20",
            "FILE:  c.nc|SIZE:30",
            "FILE: root.nc|SIZE:40",
            "DIR:.Spotlight-V100",
        ];
        let got = |dir: &str| -> SVec<FileEntry> {
            let mut w = SdListWalker::new(dir);
            lines.iter().filter_map(|l| w.feed(l)).collect()
        };
        assert_eq!(got("/"), [d("jobs"), f("root.nc", 40)]);
        assert_eq!(got("/jobs"), [f("a.nc", 10), d("old"), f("c.nc", 30)]);
        assert_eq!(got("jobs/old"), [f("b.nc", 20)]);
    }

    #[test]
    fn json_v4_upload_listing() {
        // FluidNC v4 WebUIServer chunked file list (sizes are integers, -1 = dir).
        let j = r#"{"files":[{"name":"job.gcode","shortname":"job.gcode","size":123456,"datetime":""},{"name":"sub","shortname":"sub","size":-1,"datetime":""},{"name":"we\"ird.nc","shortname":"x","size":5,"datetime":""}],"path":"/","total":"7.21 GB","used":"12.00 MB","occupation":0,"status":"Ok"}"#;
        let mut s = JsonFilesScanner::new();
        let mut out = SVec::new();
        // Feed in awkward chunks to test split handling.
        for chunk in j.as_bytes().chunks(7) {
            s.feed(core::str::from_utf8(chunk).unwrap(), |e| out.push(e));
        }
        assert_eq!(out, [f("job.gcode", 123456), d("sub"), f("we\"ird.nc", 5)]);
        assert_eq!(s.path.as_str(), "/");
    }

    #[test]
    fn json_listgcode_with_error_and_old_sizes() {
        let j = r#"{"files":[{"name":"a.nc","size":"1.50 KB"},{"name":".hidden","size":3}],"path":"/x","error":"Bad path"}"#;
        let mut s = JsonFilesScanner::new();
        let mut out = SVec::new();
        s.feed(j, |e| out.push(e));
        assert_eq!(out, [f("a.nc", 1536)]);
        assert_eq!(s.error.as_deref(), Some("Bad path"));
    }

    #[test]
    fn paging_single_pass() {
        let mut l: Listing<8> = Listing::new(1);
        for e in [f("a", 1), d("D1"), f("b", 2), d("D2")] {
            l.push(e);
        }
        assert_eq!(l.finish(), Finish::Done);
        assert_eq!((l.dirs, l.files), (2, 2));
        assert_eq!(l.entries.as_slice(), [d("D2"), f("a", 1), f("b", 2)]);
    }

    #[test]
    fn paging_two_pass_keeps_dirs_first() {
        let src = [f("a", 1), f("b", 2), d("D1"), f("c", 3), d("D2"), f("e", 4), f("g", 5)];
        // Sorted view: D1 D2 a b c e g.  Page size 3.
        for (offset, want) in [(0u16, [d("D1"), d("D2"), f("a", 1)]), (3, [f("b", 2), f("c", 3), f("e", 4)])] {
            let mut l: Listing<3> = Listing::new(offset);
            src.iter().cloned().for_each(|e| l.push(e));
            assert_eq!(l.finish(), Finish::NeedsSecondPass);
            l.second_pass();
            src.iter().cloned().for_each(|e| l.push(e));
            assert_eq!(l.finish(), Finish::Done);
            assert_eq!(l.entries.as_slice(), want);
            assert_eq!(l.total(), 7);
        }
    }

    #[test]
    fn sizes_and_paths() {
        assert_eq!(fmt_size(512).as_str(), "512B");
        assert_eq!(fmt_size(1536).as_str(), "1.5K");
        assert_eq!(fmt_size(123456).as_str(), "120K");
        assert_eq!(fmt_size(5_000_000).as_str(), "4.8M");
        assert_eq!(join("/", "a.nc").as_str(), "/a.nc");
        assert_eq!(join("/jobs/", "a.nc").as_str(), "/jobs/a.nc");
        assert_eq!(parent("/jobs/old").as_str(), "/jobs");
        assert_eq!(parent("/jobs").as_str(), "/");
        assert_eq!(parse_human_size("2 MB"), Some(2 * 1024 * 1024));
    }
}
