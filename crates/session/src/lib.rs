//! Sans-IO FluidNC telnet session: bytes in, writes + app events out.
//!
//! The firmware owns the TCP socket and realtime bytes. It calls
//! [`Core::on_connect`], [`Core::on_bytes`] and [`Core::tick`], writes every
//! [`Out::Write`], forwards every [`Out::Event`] to the app, and closes the
//! socket on [`Out::Close`]. The host simulator does the same over std TCP.
//!
//! Commands are strictly one at a time: each waits for `ok`/`error:` (or a
//! 5 s timeout) before the next one is sent. Realtime bytes never go through
//! here; the firmware writes them straight to the socket.
#![no_std]

use app::{Event, PAGE};
use fluidnc_proto::{
    PathBuf,
    files::{Finish, JsonFilesScanner, Listing, SdListWalker},
    line::{Line, MsgLevel, classify},
    status::{self, MachineStatus},
    trunc,
};
use heapless::{Deque, String};

/// No bytes for this long ⇒ the link is dead (status polling keeps it busy).
pub const WATCHDOG_MS: u64 = 3_000;
pub const POLL_MS: u64 = 250;
pub const CMD_TIMEOUT_MS: u64 = 5_000;
pub const IDENTIFY_TIMEOUT_MS: u64 = 4_000;
/// A connection closed this soon after opening (before identification)
/// means the controller refused us (telnet client limit).
pub const BUSY_WINDOW_MS: u64 = 1_500;

#[derive(Debug, PartialEq)]
pub enum Out {
    Write(String<80>),
    Event(Event),
    Close,
}

#[derive(Clone, Debug, PartialEq)]
enum Op {
    Identify,
    ReportInterval,
    MacroProbe(u8),
    User(String<64>),
    List { path: PathBuf, offset: u16, second: bool, sdlist: bool },
}

/// Why the link closed (decided by the firmware from socket state + this).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseReason {
    Watchdog,
    NotFluidNc,
}

pub struct Core {
    rx: String<512>,
    overflow: bool,
    status: MachineStatus,
    queue: Deque<Op, 8>,
    current: Option<(Op, u64)>,
    connected_at: u64,
    last_rx: u64,
    last_poll: u64,
    last_status: u64,
    auto_report: bool,
    identified: bool,
    version: String<16>,
    name: String<24>,
    macros: u8,
    listing: Option<Listing<PAGE>>,
    json: JsonFilesScanner,
    walker: Option<SdListWalker>,
    pub close_reason: Option<CloseReason>,
}

impl Default for Core {
    fn default() -> Self {
        Self::new()
    }
}

impl Core {
    pub fn new() -> Self {
        Self {
            rx: String::new(),
            overflow: false,
            status: MachineStatus::new(),
            queue: Deque::new(),
            current: None,
            connected_at: 0,
            last_rx: 0,
            last_poll: 0,
            last_status: 0,
            auto_report: false,
            identified: false,
            version: String::new(),
            name: String::new(),
            macros: 0,
            listing: None,
            json: JsonFilesScanner::new(),
            walker: None,
            close_reason: None,
        }
    }

    pub fn identified(&self) -> bool {
        self.identified
    }

    /// A fresh TCP connection is up. Nothing from a previous connection is
    /// carried over: queued commands are dropped and never resent.
    pub fn on_connect(&mut self, now: u64, out: &mut impl FnMut(Out)) {
        *self = Self::new();
        self.connected_at = now;
        self.last_rx = now;
        self.last_poll = now;
        // No leading newline: FluidNC answers an empty line with its own `ok`,
        // which would be taken as the end of `$I` before `[VER:` arrives
        // (seen on a real DLC32 with FluidNC v4.1.1).
        self.enqueue(Op::Identify);
        self.pump(now, out);
    }

    /// The socket closed: was it a refusal (busy) rather than a drop?
    pub fn refused(&self, now: u64) -> bool {
        !self.identified && now.saturating_sub(self.connected_at) < BUSY_WINDOW_MS
    }

    /// Queue a manual command line (already safety-checked by the app).
    pub fn send_line(&mut self, line: &str, now: u64, out: &mut impl FnMut(Out)) {
        self.enqueue(Op::User(trunc(line)));
        self.pump(now, out);
    }

    /// Request one page of a directory listing.
    pub fn list(&mut self, path: &str, offset: u16, now: u64, out: &mut impl FnMut(Out)) {
        // Only the newest listing request matters.
        let mut kept: Deque<Op, 8> = Deque::new();
        while let Some(op) = self.queue.pop_front() {
            if !matches!(op, Op::List { .. }) {
                let _ = kept.push_back(op);
            }
        }
        self.queue = kept;
        self.enqueue(Op::List { path: trunc(path), offset, second: false, sdlist: false });
        self.pump(now, out);
    }

    fn enqueue(&mut self, op: Op) {
        if self.queue.push_back(op).is_err() {
            // Full: drop the oldest user line rather than block.
            let _ = self.queue.pop_front();
        }
    }

    fn pump(&mut self, now: u64, out: &mut impl FnMut(Out)) {
        if self.current.is_some() {
            return;
        }
        let Some(op) = self.queue.pop_front() else { return };
        let mut cmd: String<80> = String::new();
        match &op {
            Op::Identify => {
                let _ = cmd.push_str(fluidnc_proto::jog::IDENTIFY);
            }
            Op::ReportInterval => {
                let _ = cmd.push_str(fluidnc_proto::jog::REPORT_INTERVAL);
            }
            Op::MacroProbe(n) => {
                use core::fmt::Write;
                let _ = write!(cmd, "$/macros/macro{}", n);
            }
            Op::User(l) => {
                let _ = cmd.push_str(l);
            }
            Op::List { path, offset, second, sdlist } => {
                if !*second {
                    self.listing = Some(Listing::new(*offset));
                }
                self.json = JsonFilesScanner::new();
                self.walker = None;
                if *sdlist {
                    self.walker = Some(SdListWalker::new(path));
                    let _ = cmd.push_str("$SD/List");
                } else if let Ok(c) = fluidnc_proto::jog::list_gcode(path) {
                    let _ = cmd.push_str(&c);
                }
            }
        }
        let _ = cmd.push('\n');
        out(Out::Write(cmd));
        self.current = Some((op, now));
    }

    /// Periodic housekeeping (call every ~50–100 ms).
    pub fn tick(&mut self, now: u64, out: &mut impl FnMut(Out)) {
        if now.saturating_sub(self.last_rx) > WATCHDOG_MS {
            self.close_reason = Some(CloseReason::Watchdog);
            out(Out::Close);
            return;
        }
        if !self.identified && now.saturating_sub(self.connected_at) > IDENTIFY_TIMEOUT_MS {
            self.close_reason = Some(CloseReason::NotFluidNc);
            out(Out::Close);
            return;
        }
        // Poll status unless auto-reports arrive regularly.
        let stale = now.saturating_sub(self.last_status) > 4 * POLL_MS;
        if (!self.auto_report || stale) && now.saturating_sub(self.last_poll) >= POLL_MS {
            self.last_poll = now;
            let mut q: String<80> = String::new();
            let _ = q.push('?');
            out(Out::Write(q));
        }
        if let Some((op, t)) = &self.current
            && now.saturating_sub(*t) > CMD_TIMEOUT_MS
        {
            let op = op.clone();
            self.finish(op, false, 0, now, out);
        }
    }

    pub fn on_bytes(&mut self, data: &[u8], now: u64, out: &mut impl FnMut(Out)) {
        self.last_rx = now;
        for &b in data {
            match b {
                b'\n' | b'\r' => {
                    if self.overflow {
                        self.overflow = false;
                        self.rx.clear();
                        continue;
                    }
                    if !self.rx.is_empty() {
                        let line = core::mem::take(&mut self.rx);
                        self.on_line(&line, now, out);
                    }
                }
                // Drop telnet negotiation and other control bytes.
                0..=8 | 11..=12 | 14..=31 | 0x7f..=0xff => {}
                c => {
                    if self.rx.push(c as char).is_err() {
                        self.overflow = true;
                    }
                }
            }
        }
    }

    /// FluidNC v4 telnet sends the `$Files/ListGCode` JSON bare, hard-wrapped
    /// every 100 characters (no `[JSON:...]` wrapper). While such a listing is
    /// in flight, every line that is not a protocol line is a JSON chunk.
    fn bare_json_chunk(&self, line: &str) -> bool {
        if !matches!(self.current, Some((Op::List { sdlist: false, .. }, _))) {
            return false;
        }
        let l = line.trim();
        let bracket_msg = l.strip_prefix('[').and_then(|r| r.chars().next()).is_some_and(|c| c.is_ascii_uppercase());
        !(l.is_empty()
            || l == "ok"
            || l.starts_with("error:")
            || l.starts_with("ALARM:")
            || l.starts_with("Grbl ")
            || (l.starts_with('<') && l.ends_with('>'))
            || bracket_msg)
    }

    fn on_line(&mut self, line: &str, now: u64, out: &mut impl FnMut(Out)) {
        if self.bare_json_chunk(line) {
            // Untrimmed: a wrap can fall on a space inside a file name.
            if let Some(l) = self.listing.as_mut() {
                self.json.feed(line, |e| l.push(e));
            }
            return;
        }
        match classify(line) {
            Line::Status(s) => {
                if let Ok(r) = status::parse(s) {
                    self.status.update(&r);
                    self.last_status = now;
                    if self.identified {
                        out(Out::Event(Event::Status(self.status.clone())));
                    }
                }
            }
            Line::Banner(b) | Line::Ver(b) => {
                if b.supported() || b.version_tuple().is_none() {
                    self.version = trunc(b.version);
                    if !b.name.is_empty() {
                        self.name = trunc(b.name);
                    }
                }
            }
            Line::Ok => self.complete(true, 0, now, out),
            Line::Error(code) => {
                let user = matches!(self.current, Some((Op::User(_), _)));
                if self.current.is_none() || user {
                    // Errors from a running job, or from our own command.
                    out(Out::Event(Event::Error(code)));
                }
                self.complete(false, code, now, out);
            }
            Line::Alarm(code) => out(Out::Event(Event::Alarm(code))),
            Line::Msg { level, text } => {
                // `$I` reports the machine name as `[MSG:Machine: <name>]`
                // (the `[VER:..:name]` field is often empty).
                if let Some(n) = text.trim().strip_prefix("Machine:") {
                    if self.name.is_empty() && !n.trim().is_empty() {
                        self.name = trunc(n.trim());
                    }
                    return;
                }
                // Routine confirmations are not worth showing on the dashboard.
                if text.contains("auto report interval") || text.starts_with("Mode=") || text.starts_with(" Mode=") {
                    return;
                }
                if matches!(level, MsgLevel::None | MsgLevel::Info | MsgLevel::Warn | MsgLevel::Error) {
                    out(Out::Event(Event::Msg(trunc(text))));
                }
            }
            Line::Json(chunk) => {
                if let (Some((Op::List { .. }, _)), Some(l)) = (&self.current, self.listing.as_mut()) {
                    self.json.feed(chunk, |e| l.push(e));
                }
            }
            Line::FileEntry(inner) => {
                if let (Some(w), Some(l)) = (self.walker.as_mut(), self.listing.as_mut())
                    && let Some(e) = w.feed(inner)
                {
                    l.push(e);
                }
            }
            Line::Other(o) => {
                // `$/macros/macroN=...` answers.
                if let Some(rest) = o.strip_prefix("$/macros/macro")
                    && let Some((n, v)) = rest.split_once('=')
                    && let Ok(n) = n.trim().parse::<u8>()
                    && n < 4
                    && !v.trim().is_empty()
                {
                    self.macros |= 1 << n;
                }
            }
            _ => {}
        }
    }

    fn complete(&mut self, ok: bool, code: u16, now: u64, out: &mut impl FnMut(Out)) {
        if let Some((op, _)) = self.current.clone() {
            self.finish(op, ok, code, now, out);
        }
    }

    fn finish(&mut self, op: Op, ok: bool, _code: u16, now: u64, out: &mut impl FnMut(Out)) {
        self.current = None;
        match op {
            Op::Identify => {
                if self.version.is_empty() {
                    self.close_reason = Some(CloseReason::NotFluidNc);
                    out(Out::Close);
                    return;
                }
                self.identified = true;
                out(Out::Event(Event::SessionConnected { version: self.version.clone(), name: self.name.clone() }));
                self.enqueue(Op::ReportInterval);
                for n in 0..4 {
                    self.enqueue(Op::MacroProbe(n));
                }
            }
            Op::ReportInterval => self.auto_report = ok,
            Op::MacroProbe(n) => {
                if n == 3 {
                    out(Out::Event(Event::MacrosAvailable(self.macros)));
                }
            }
            Op::User(_) => {}
            Op::List { path, offset, second, sdlist } => {
                if !ok && !sdlist && !second {
                    // Older firmware: fall back to the recursive $SD/List.
                    self.enqueue_front(Op::List { path, offset, second: false, sdlist: true });
                } else if !ok {
                    self.listing = None;
                    out(Out::Event(Event::FileListError));
                } else if let Some(mut l) = self.listing.take() {
                    match l.finish() {
                        Finish::NeedsSecondPass => {
                            l.second_pass();
                            self.listing = Some(l);
                            self.enqueue_front(Op::List { path, offset, second: true, sdlist });
                        }
                        Finish::Done => out(Out::Event(Event::FileListing {
                            path,
                            offset: l.offset,
                            total: l.total(),
                            entries: l.entries,
                        })),
                    }
                }
            }
        }
        self.pump(now, out);
    }

    fn enqueue_front(&mut self, op: Op) {
        if self.queue.push_front(op).is_err() {
            let _ = self.queue.pop_back();
        }
    }
}
