//! Rendering of the [`app::Model`] onto a 135×240 RGB565 portrait display.
//!
//! [`render`] draws one complete frame and reports whether the screen is
//! animating (the UI task then redraws at ~30 fps; otherwise only on model
//! changes). The firmware flushes only the strips whose pixels changed.
#![no_std]

pub mod fb;
pub mod theme;
pub mod widgets;

use app::{
    DashPage, JOG_ITEMS, JogItem, MENU, MenuItem, Model, Overlay, ProvisionStage, SETTINGS, Screen, Session,
    SettingItem, Wifi, machine_label,
    records::{DIM_TIMEOUTS_S, Rotation},
    rtttl,
};
use core::fmt::Write;
use embedded_graphics::{
    pixelcolor::Rgb565,
    prelude::*,
    primitives::{Circle, Line, PrimitiveStyle},
    text::Alignment,
};
use fluidnc_proto::{
    eta::{Estimate, fmt_elapsed, fmt_remaining},
    files::fmt_size,
    job::FailReason,
    jog,
    line::{alarm_text, error_text},
    status::State,
};
use heapless::String;
#[allow(unused_imports)] // needed on no_std targets (host std has inherent f32 math)
use micromath::F32Ext;
use theme::{BIG, BODY, H, HEADER_H, HINT_H, MID, PAD, ROW_H, SMALL, Theme, W, state_colors};
use widgets::*;

/// Device facts the model does not hold.
#[derive(Clone, Debug, Default)]
pub struct SysInfo {
    pub version: &'static str,
    pub mac: [u8; 6],
    pub heap_free: u32,
    pub heap_min: u32,
}

type S32 = String<32>;

fn fmt<const N: usize>(args: core::fmt::Arguments) -> String<N> {
    let mut s = String::new();
    let _ = s.write_fmt(args);
    s
}

/// Draw a full frame. Returns `true` while an animation needs more frames.
pub fn render<D: DrawTarget<Color = Rgb565>>(d: &mut D, m: &Model, sys: &SysInfo, now: u64) -> bool {
    let _ = d.clear(Theme::BG);
    let mut anim = match &m.screen {
        Screen::Boot { since } => boot(d, sys, now.saturating_sub(*since)),
        Screen::FactoryHold { since } => factory_hold(d, now.saturating_sub(*since)),
        Screen::FactoryConfirm { released, .. } => factory_confirm(d, *released),
        Screen::Provision(stage) => provision(d, stage, now),
        Screen::WifiConnecting => wifi_connecting(d, m, now),
        Screen::Discovery { sel } => discovery(d, m, *sel, now),
        Screen::NoMachines { sel } => no_machines(d, m, *sel),
        Screen::Dashboard { page } => dashboard(d, m, *page, now),
        Screen::Menu { sel } => menu(d, m, *sel),
        Screen::Confirm { what, hold_since, .. } => confirm(d, m, what, *hold_since, now),
        Screen::Files { path, offset, total, sel, loading, entries } => {
            files(d, m, path, *offset, *total, *sel, *loading, entries, now)
        }
        Screen::Jog { sel, step, feed, last_jog, tilt_armed } => {
            jog_screen(d, m, *sel, *step, *feed, last_jog.is_some(), *tilt_armed)
        }
        Screen::Overrides { sel } => overrides(d, m, *sel),
        Screen::Macros { sel } => macros(d, m, *sel),
        Screen::Settings { sel } => settings(d, m, *sel),
        Screen::About => about(d, m, sys),
    };
    if let Some(o) = &m.overlay {
        anim |= overlay(d, m, o, now);
    }
    anim
}

// ------------------------------------------------------------------ chrome

fn header<D: DrawTarget<Color = Rgb565>>(d: &mut D, m: &Model, title: &str) {
    fill(d, rect(0, 0, W as u32, HEADER_H as u32), Theme::PANEL);
    let rssi = match m.wifi {
        Wifi::Connected { rssi, .. } => Some(rssi),
        _ => None,
    };
    wifi_bars(d, 2, 2, rssi);
    text_fit(d, title, 17, 2, W - 17 - 26, SMALL, Theme::FG);
    battery(d, W - 22, 1, m.battery.map(|b| b.0), m.battery.is_some_and(|b| b.1));
}

fn machine_title(m: &Model) -> String<24> {
    match &m.current {
        Some(a) => app::fluidnc_proto::trunc(&machine_label(a)),
        None => app::fluidnc_proto::trunc("FluidPendant"),
    }
}

// ------------------------------------------------------------------ boot

fn boot<D: DrawTarget<Color = Rgb565>>(d: &mut D, sys: &SysInfo, t: u64) -> bool {
    // A laser dot traces the outline of a square while the beam "cuts" it.
    let p = (t as f32 / app::BOOT_ANIM_MS as f32).min(1.0);
    let (cx, cy, s) = (W / 2, 92, 70);
    let corners =
        [(cx - s / 2, cy - s / 2), (cx + s / 2, cy - s / 2), (cx + s / 2, cy + s / 2), (cx - s / 2, cy + s / 2)];
    let total = p * 4.0;
    for i in 0..4 {
        let (a, b) = (corners[i], corners[(i + 1) % 4]);
        let seg = (total - i as f32).clamp(0.0, 1.0);
        if seg <= 0.0 {
            break;
        }
        let e = (a.0 + ((b.0 - a.0) as f32 * seg) as i32, a.1 + ((b.1 - a.1) as f32 * seg) as i32);
        let _ = Line::new(Point::new(a.0, a.1), Point::new(e.0, e.1))
            .into_styled(PrimitiveStyle::with_stroke(Theme::ACCENT, 3))
            .draw(d);
        if seg < 1.0 {
            let _ = Circle::with_center(Point::new(e.0, e.1), 9)
                .into_styled(PrimitiveStyle::with_fill(Theme::LASER))
                .draw(d);
        }
    }
    let fade = if p > 0.5 { Theme::FG } else { Theme::DIM };
    text(d, "Fluid", W / 2, 150, BIG, fade, Alignment::Center);
    text(d, "Pendant", W / 2, 172, BIG, Theme::ACCENT, Alignment::Center);
    text(d, sys.version, W / 2, 205, SMALL, Theme::DIM, Alignment::Center);
    true
}

fn factory_hold<D: DrawTarget<Color = Rgb565>>(d: &mut D, t: u64) -> bool {
    let f = t as f32 / app::FACTORY_HOLD_MS as f32;
    ring(d, Point::new(W / 2, 80), 90, f, Theme::BAD, 8);
    let secs: String<4> = fmt(format_args!("{}", (app::FACTORY_HOLD_MS.saturating_sub(t) / 1000) + 1));
    text(d, &secs, W / 2, 70, BIG, Theme::FG, Alignment::Center);
    wrap_centered(d, "Keep holding to factory reset", 140, BODY, Theme::FG);
    wrap_centered(d, "Release A to boot normally", 190, SMALL, Theme::DIM);
    true
}

fn factory_confirm<D: DrawTarget<Color = Rgb565>>(d: &mut D, released: bool) -> bool {
    ring(d, Point::new(W / 2, 80), 90, 1.0, Theme::BAD, 8);
    text(d, "!", W / 2, 70, BIG, Theme::BAD, Alignment::Center);
    let msg = if released { "Press B to ERASE all settings" } else { "Release A, then press B to confirm" };
    wrap_centered(d, msg, 140, BODY, Theme::FG);
    wrap_centered(d, "Wi-Fi, machines and settings will be wiped", 185, SMALL, Theme::DIM);
    hint(d, "wait 5s to cancel");
    false
}

// ------------------------------------------------------------------ network

fn provision<D: DrawTarget<Color = Rgb565>>(d: &mut D, st: &ProvisionStage, now: u64) -> bool {
    fill(d, rect(0, 0, W as u32, HEADER_H as u32), Theme::PANEL);
    text(d, "Wi-Fi setup", W / 2, 2, SMALL, Theme::ACCENT, Alignment::Center);
    match st {
        ProvisionStage::Starting => {
            spinner(d, Point::new(W / 2, 110), now);
            text(d, "Starting AP...", W / 2, 150, BODY, Theme::FG, Alignment::Center);
            true
        }
        ProvisionStage::WaitJoin { ssid, password } => {
            text(d, "1. Scan to join", W / 2, 18, BODY, Theme::FG, Alignment::Center);
            let wifi: String<96> = fmt(format_args!("WIFI:T:WPA;S:{};P:{};;", ssid, password));
            let h = qr(d, &wifi, 34, 127);
            let y = 34 + h + 6;
            text(d, "SSID", PAD, y, SMALL, Theme::DIM, Alignment::Left);
            text_fit(d, ssid, PAD, y + 11, W - 2 * PAD, BODY, Theme::FG);
            text(d, "Password", PAD, y + 28, SMALL, Theme::DIM, Alignment::Left);
            text(d, password, PAD, y + 39, MID, Theme::ACCENT, Alignment::Left);
            false
        }
        ProvisionStage::Joined { .. } => {
            text(d, "2. Open browser", W / 2, 18, BODY, Theme::FG, Alignment::Center);
            let h = qr(d, "http://192.168.4.1/", 34, 127);
            text(d, "192.168.4.1", W / 2, 34 + h + 8, MID, Theme::ACCENT, Alignment::Center);
            wrap_centered(d, "The setup page may open by itself", 34 + h + 32, SMALL, Theme::DIM);
            false
        }
        ProvisionStage::Testing { target } => {
            spinner(d, Point::new(W / 2, 100), now);
            text(d, "Testing", W / 2, 140, BODY, Theme::FG, Alignment::Center);
            text_fit(d, target, PAD, 160, W - 2 * PAD, BODY, Theme::ACCENT);
            true
        }
        ProvisionStage::Failed { target } => {
            text(d, "X", W / 2, 80, BIG, Theme::BAD, Alignment::Center);
            text(d, "Could not join", W / 2, 110, BODY, Theme::FG, Alignment::Center);
            text_fit(d, target, PAD, 130, W - 2 * PAD, BODY, Theme::ACCENT);
            wrap_centered(d, "Check the password in the browser and try again", 155, SMALL, Theme::DIM);
            false
        }
    }
}

fn spinner<D: DrawTarget<Color = Rgb565>>(d: &mut D, c: Point, now: u64) {
    let a = (now % 1200) as f32 / 1200.0 * core::f32::consts::TAU;
    for i in 0..8 {
        let ang = a + i as f32 * core::f32::consts::TAU / 8.0;
        let p = c + Point::new((ang.cos() * 18.0) as i32, (ang.sin() * 18.0) as i32);
        let shade = if i == 7 {
            Theme::ACCENT
        } else if i >= 5 {
            Theme::DIM
        } else {
            Theme::PANEL
        };
        let _ = Circle::with_center(p, 6).into_styled(PrimitiveStyle::with_fill(shade)).draw(d);
    }
}

fn wifi_connecting<D: DrawTarget<Color = Rgb565>>(d: &mut D, m: &Model, now: u64) -> bool {
    header(d, m, "Wi-Fi");
    spinner(d, Point::new(W / 2, 100), now);
    text(d, "Connecting", W / 2, 140, BODY, Theme::FG, Alignment::Center);
    if let Wifi::Connecting { attempt } | Wifi::Failed { attempts: attempt } = m.wifi
        && attempt > 0
    {
        let s: S32 = fmt(format_args!("attempt {}/{}", attempt + 1, app::WIFI_MAX_FAILS));
        text(d, &s, W / 2, 158, SMALL, Theme::DIM, Alignment::Center);
    }
    hint(d, "hold B: Wi-Fi setup");
    true
}

fn ip_str(ip: [u8; 4]) -> S32 {
    fmt(format_args!("{}.{}.{}.{}", ip[0], ip[1], ip[2], ip[3]))
}

fn discovery<D: DrawTarget<Color = Rgb565>>(d: &mut D, m: &Model, sel: usize, now: u64) -> bool {
    header(d, m, "Machines");
    // Radar
    let c = Point::new(W / 2, 62);
    for r in [30u32, 60, 90] {
        let _ = Circle::with_center(c, r).into_styled(PrimitiveStyle::with_stroke(Theme::PANEL, 1)).draw(d);
    }
    if m.scanning {
        let a = (now % 2000) as f32 / 2000.0 * core::f32::consts::TAU;
        for k in 0..6 {
            let ang = a - k as f32 * 0.09;
            let shade = if k == 0 { Theme::OK } else { theme::rgb(20, 90 - k as u8 * 12, 40) };
            let e = c + Point::new((ang.cos() * 44.0) as i32, (ang.sin() * 44.0) as i32);
            let _ = Line::new(c, e).into_styled(PrimitiveStyle::with_stroke(shade, 2)).draw(d);
        }
    }
    for (i, mach) in m.machines.iter().enumerate() {
        let ang = (mach.addr.ip[3] as f32) * 0.7 + i as f32;
        let r = 18.0 + (mach.addr.ip[3] % 24) as f32;
        let p = c + Point::new((ang.cos() * r) as i32, (ang.sin() * r) as i32);
        let col = if mach.online { Theme::ACCENT } else { Theme::DIM };
        let _ = Circle::with_center(p, 7).into_styled(PrimitiveStyle::with_fill(col)).draw(d);
    }
    let ip = match m.wifi {
        Wifi::Connected { ip, .. } => ip_str(ip),
        _ => app::fluidnc_proto::trunc("-"),
    };
    text(d, &ip, W / 2, 110, SMALL, Theme::DIM, Alignment::Center);
    let found = m.machines.iter().filter(|x| x.online).count();
    let s: S32 = match (m.scanning, m.scan) {
        (true, Some((a, b))) if b > 0 => fmt(format_args!("{} found  {}%", found, a as u32 * 100 / b as u32)),
        (true, _) => fmt(format_args!("{} found  scanning", found)),
        (false, _) => fmt(format_args!("{} found", found)),
    };
    text(d, &s, W / 2, 122, SMALL, Theme::FG, Alignment::Center);
    let top = 136;
    let rows = ((H - HINT_H - top) / ROW_H) as usize;
    let win = window(sel, m.machines.len(), rows);
    for (row_i, i) in win.clone().enumerate() {
        let x = &m.machines[i];
        let label = machine_label(&x.addr);
        // Short version ("4.1") keeps room for a full IP address.
        let short = x.addr.version.trim_start_matches('v');
        let short = short.match_indices('.').nth(1).map_or(short, |(i, _)| &short[..i]);
        let v: String<12> = if x.online { app::fluidnc_proto::trunc(short) } else { app::fluidnc_proto::trunc("off") };
        row(d, top + row_i as i32 * ROW_H, &label, Some(&v), i == sel, if x.online { Theme::FG } else { Theme::DIM });
    }
    scrollbar(d, top, rows as i32 * ROW_H, win.start, rows, m.machines.len());
    hint(d, if m.machines.is_empty() { "hold B: rescan" } else { "A connect B next" });
    m.scanning
}

fn no_machines<D: DrawTarget<Color = Rgb565>>(d: &mut D, m: &Model, sel: usize) -> bool {
    header(d, m, "Machines");
    text(d, "No FluidNC", W / 2, 50, MID, Theme::FG, Alignment::Center);
    text(d, "found", W / 2, 68, MID, Theme::FG, Alignment::Center);
    wrap_centered(d, "Is the controller on and on the same Wi-Fi?", 96, SMALL, Theme::DIM);
    row(d, 150, "Rescan", None, sel == 0, Theme::FG);
    row(d, 150 + ROW_H, "Wi-Fi setup", None, sel == 1, Theme::FG);
    hint(d, "A select B next");
    false
}

// ------------------------------------------------------------------ dashboard

fn dashboard<D: DrawTarget<Color = Rgb565>>(d: &mut D, m: &Model, page: DashPage, now: u64) -> bool {
    header(d, m, &machine_title(m));
    let st = if m.have_status { m.status.state } else { State::Unknown };
    // Connection banner replaces the badge while not connected.
    let (label, bg, fg): (&str, Rgb565, Rgb565) = match m.session {
        Session::Connected if m.have_status => {
            let (b, f) = state_colors(st);
            (st.label(), b, f)
        }
        Session::Connected | Session::Connecting => ("Connecting", Theme::PANEL, Theme::FG),
        Session::Lost => ("LINK LOST", Theme::BAD, Rgb565::WHITE),
        Session::Busy => ("BUSY", Theme::WARN, Rgb565::BLACK),
        Session::None => ("Offline", Theme::PANEL, Theme::DIM),
    };
    let blink = matches!(m.session, Session::Lost) && (now / 500).is_multiple_of(2);
    badge(d, rect(PAD, HEADER_H + 4, (W - 2 * PAD) as u32, 28), label, if blink { Theme::PANEL } else { bg }, fg, MID);
    let y0 = HEADER_H + 38;
    match page {
        DashPage::Job => dash_job(d, m, y0),
        DashPage::Position => dash_pos(d, m, y0),
        DashPage::Overrides => dash_ov(d, m, y0),
    }
    // Page dots
    for (i, p) in [DashPage::Job, DashPage::Position, DashPage::Overrides].iter().enumerate() {
        let c = if *p == page { Theme::ACCENT } else { Theme::PANEL };
        let _ = Circle::with_center(Point::new(W / 2 - 10 + i as i32 * 10, H - HINT_H - 7), 5)
            .into_styled(PrimitiveStyle::with_fill(c))
            .draw(d);
    }
    hint(d, "A menu B page");
    matches!(m.session, Session::Lost | Session::Connecting)
}

fn dash_job<D: DrawTarget<Color = Rgb565>>(d: &mut D, m: &Model, y: i32) {
    match &m.job {
        Some(j) => {
            let name = j.file.rsplit('/').next().unwrap_or(&j.file);
            text_fit(d, name, PAD, y, W - 2 * PAD, BODY, Theme::FG);
            let pct: String<8> = fmt(format_args!("{:.1}%", j.percent));
            text(d, &pct, W / 2, y + 20, BIG, Theme::ACCENT, Alignment::Center);
            progress(d, rect(PAD, y + 44, (W - 2 * PAD) as u32, 10), j.percent, Theme::ACCENT);
            text(d, "elapsed", PAD, y + 62, SMALL, Theme::DIM, Alignment::Left);
            text(d, &fmt_elapsed(j.elapsed_s), PAD, y + 73, MID, Theme::FG, Alignment::Left);
            text(d, "left", W - PAD, y + 62, SMALL, Theme::DIM, Alignment::Right);
            let left: String<12> = match j.estimate {
                Some(Estimate::Remaining(s)) => fmt_remaining(s),
                _ => app::fluidnc_proto::trunc("estim..."),
            };
            text(d, &left, W - PAD, y + 73, MID, Theme::FG, Alignment::Right);
        }
        None => {
            text(d, "No job running", W / 2, y + 8, BODY, Theme::DIM, Alignment::Center);
            if let Some(msg) = &m.last_msg {
                wrap_centered(d, msg, y + 30, SMALL, Theme::DIM);
            }
        }
    }
    // Feed / power line
    let yy = y + 100;
    let fs: S32 = fmt(format_args!("F{:.0}", m.status.feed));
    text(d, &fs, PAD, yy, BODY, Theme::FG, Alignment::Left);
    let sp: S32 = fmt(format_args!("S{:.0}", m.status.spindle));
    let laser_on = m.status.spindle > 0.0 && m.status.accessories.contains(['S', 'C']);
    text(d, &sp, W - PAD, yy, BODY, if laser_on { Theme::LASER } else { Theme::FG }, Alignment::Right);
    pos_compact(d, m, yy + 18);
}

fn pos_compact<D: DrawTarget<Color = Rgb565>>(d: &mut D, m: &Model, y: i32) {
    for (i, a) in ["X", "Y", "Z"].iter().enumerate() {
        let v = m.status.axis(i, true).unwrap_or(0.0);
        let s: S32 = fmt(format_args!("{}{:>8.2}", a, v));
        text(d, &s, PAD, y + i as i32 * 12, SMALL, Theme::DIM, Alignment::Left);
    }
}

fn dash_pos<D: DrawTarget<Color = Rgb565>>(d: &mut D, m: &Model, y: i32) {
    text(d, "WORK", W - PAD, y, SMALL, Theme::DIM, Alignment::Right);
    for (i, a) in ["X", "Y", "Z"].iter().enumerate() {
        let yy = y + 12 + i as i32 * 30;
        text(d, a, PAD, yy, BIG, Theme::ACCENT, Alignment::Left);
        let v: S32 = fmt(format_args!("{:.2}", m.status.axis(i, true).unwrap_or(0.0)));
        text(d, &v, W - PAD, yy, BIG, Theme::FG, Alignment::Right);
        let mv: S32 = fmt(format_args!("M {:.2}", m.status.axis(i, false).unwrap_or(0.0)));
        text(d, &mv, W - PAD, yy + 19, SMALL, Theme::DIM, Alignment::Right);
    }
    let fs: S32 = fmt(format_args!("F{:.0}  S{:.0}", m.status.feed, m.status.spindle));
    text(d, &fs, W / 2, y + 108, BODY, Theme::FG, Alignment::Center);
}

fn dash_ov<D: DrawTarget<Color = Rgb565>>(d: &mut D, m: &Model, y: i32) {
    let names = ["Feed", "Rapid", "Power"];
    for (i, n) in names.iter().enumerate() {
        let yy = y + i as i32 * 36;
        text(d, n, PAD, yy, BODY, Theme::FG, Alignment::Left);
        let v = m.status.ov[i];
        let s: String<8> = fmt(format_args!("{}%", v));
        let c = if v == 100 { Theme::FG } else { Theme::WARN };
        text(d, &s, W - PAD, yy, BODY, c, Alignment::Right);
        progress(d, rect(PAD, yy + 16, (W - 2 * PAD) as u32, 8), v as f32 / 2.0, c);
    }
}

// ------------------------------------------------------------------ menus

fn menu_label(m: &Model, it: MenuItem) -> &'static str {
    match it {
        MenuItem::Files => "SD files",
        MenuItem::Jog => "Jog",
        MenuItem::Overrides => "Overrides",
        MenuItem::HoldResume => {
            if m.status.state.is_paused() {
                "Resume"
            } else {
                "Feed hold"
            }
        }
        MenuItem::Home => "Home ($H)",
        MenuItem::Unlock => "Unlock ($X)",
        MenuItem::GoToZero => "Go to XY zero",
        MenuItem::SoftReset => "Soft reset",
        MenuItem::Macros => "Macros",
        MenuItem::Settings => "Settings",
        MenuItem::PowerOff => "Power off",
        MenuItem::Back => "Back",
    }
}

fn list_screen<'a, D: DrawTarget<Color = Rgb565>>(
    d: &mut D,
    sel: usize,
    items: impl ExactSizeIterator<Item = (&'a str, Option<String<16>>, Rgb565)> + Clone,
) {
    let top = HEADER_H + 2;
    let rows = ((H - HINT_H - top) / ROW_H) as usize;
    let len = items.len();
    let win = window(sel, len, rows);
    for (row_i, (i, (label, val, col))) in items.enumerate().skip(win.start).take(win.len()).enumerate() {
        row(d, top + row_i as i32 * ROW_H, label, val.as_deref(), i == sel, col);
    }
    scrollbar(d, top, rows as i32 * ROW_H, win.start, rows, len);
}

fn menu<D: DrawTarget<Color = Rgb565>>(d: &mut D, m: &Model, sel: usize) -> bool {
    header(d, m, "Menu");
    let st = m.status.state;
    let items = MENU.iter().map(|it| {
        let enabled = match it {
            MenuItem::Home => matches!(st, State::Idle | State::Alarm),
            MenuItem::Unlock => st == State::Alarm,
            MenuItem::GoToZero => st == State::Idle,
            MenuItem::Jog => matches!(st, State::Idle | State::Jog),
            MenuItem::Macros => m.macros > 0,
            _ => true,
        } && (m.connected() || matches!(it, MenuItem::Settings | MenuItem::Back));
        (menu_label(m, *it), None, if enabled { Theme::FG } else { Theme::DIM })
    });
    list_screen(d, sel, items);
    hint(d, "A select B next");
    false
}

fn confirm<D: DrawTarget<Color = Rgb565>>(
    d: &mut D,
    m: &Model,
    what: &app::Confirmable,
    hold: Option<u64>,
    now: u64,
) -> bool {
    use app::Confirmable as C;
    header(d, m, &machine_title(m));
    let (title, detail, danger): (&str, String<48>, bool) = match what {
        C::Home => ("Home machine?", app::fluidnc_proto::trunc("All axes will move to their switches"), true),
        C::Unlock => ("Unlock?", app::fluidnc_proto::trunc("Clears the alarm. Position may be unknown"), true),
        C::GoToZero => ("Go to XY zero?", app::fluidnc_proto::trunc("Rapid move to work X0 Y0"), true),
        C::SoftReset => ("Soft reset?", app::fluidnc_proto::trunc("Stops everything immediately"), true),
        C::StartJob { path, size } => {
            let name = path.rsplit('/').next().unwrap_or(path);
            ("Start job?", fmt(format_args!("{} ({})", name, fmt_size(*size))), true)
        }
        C::RunMacro(n) => ("Run macro?", fmt(format_args!("Macro {}", n)), true),
        C::ForgetMachines => ("Forget machines?", app::fluidnc_proto::trunc("Clears the saved list"), false),
        C::WifiSetup => ("Wi-Fi setup?", app::fluidnc_proto::trunc("Starts the setup hotspot"), false),
        C::PowerOff => ("Power off?", String::new(), false),
    };
    panel(d, HEADER_H + 8, 196, if danger { Theme::WARN } else { Theme::ACCENT });
    text(d, title, W / 2, HEADER_H + 16, BODY, Theme::FG, Alignment::Center);
    wrap_in(d, &detail, HEADER_H + 36, W - 24, SMALL, Theme::DIM);
    if let C::StartJob { .. } = what {
        let st = m.status.state;
        let (b, f) = state_colors(st);
        badge(d, rect(30, HEADER_H + 72, 75, 18), st.label(), b, f, SMALL);
    }
    // Integer maths + black_box: Xtensa LLVM cannot lower a float constant
    // table that the optimiser otherwise builds from the two hold durations.
    let hold_ms = core::hint::black_box(what.hold_ms()) as u32;
    let permille = hold.map_or(0, |t| (now.saturating_sub(t) as u32).min(hold_ms) * 1000 / hold_ms.max(1));
    ring(d, Point::new(W / 2, 150), 64, permille as f32 / 1000.0, Theme::ACCENT, 7);
    text(d, "A", W / 2, 142, MID, Theme::FG, Alignment::Center);
    let secs: String<24> = if hold_ms.is_multiple_of(1000) {
        fmt(format_args!("Hold A {}s", hold_ms / 1000))
    } else {
        fmt(format_args!("Hold A {}.{}s", hold_ms / 1000, (hold_ms % 1000) / 100))
    };
    text(d, &secs, W / 2, 188, SMALL, Theme::FG, Alignment::Center);
    hint(d, "B cancel");
    hold.is_some()
}

#[allow(clippy::too_many_arguments)]
fn files<D: DrawTarget<Color = Rgb565>>(
    d: &mut D,
    m: &Model,
    path: &str,
    offset: u16,
    total: u16,
    sel: usize,
    loading: bool,
    entries: &[fluidnc_proto::files::FileEntry],
    now: u64,
) -> bool {
    header(d, m, path);
    if loading {
        spinner(d, Point::new(W / 2, 110), now);
        text(d, "Loading", W / 2, 140, BODY, Theme::DIM, Alignment::Center);
        hint(d, "hold B: up");
        return true;
    }
    if entries.is_empty() {
        text(d, "Empty", W / 2, 100, BODY, Theme::DIM, Alignment::Center);
    }
    let top = HEADER_H + 2;
    for (i, e) in entries.iter().enumerate() {
        let y = top + i as i32 * (ROW_H + 6);
        let selected = i == sel;
        let (bg, fg) = if selected { (Theme::SEL_BG, Theme::SEL_FG) } else { (Theme::BG, Theme::FG) };
        fill(d, rect(0, y, W as u32, (ROW_H + 6) as u32), bg);
        let icon = if e.is_dir() { "/" } else { " " };
        text(d, icon, 2, y + 3, BODY, if selected { fg } else { Theme::ACCENT }, Alignment::Left);
        text_fit(d, &e.name, 11, y + 3, W - 14, BODY, fg);
        if let Some(sz) = e.size {
            text(d, &fmt_size(sz), W - PAD, y + 14, SMALL, if selected { fg } else { Theme::DIM }, Alignment::Right);
        }
    }
    if total as usize > entries.len() {
        let s: S32 = fmt(format_args!("{}-{} of {}", offset + 1, offset as usize + entries.len(), total));
        text(d, &s, W / 2, H - HINT_H - 12, SMALL, Theme::DIM, Alignment::Center);
    }
    hint(d, "A open B next");
    false
}

fn jog_screen<D: DrawTarget<Color = Rgb565>>(
    d: &mut D,
    m: &Model,
    sel: usize,
    step: usize,
    feed: usize,
    moving: bool,
    tilt: bool,
) -> bool {
    header(d, m, "Jog");
    let st = m.status.state;
    let (b, f) = state_colors(st);
    badge(d, rect(PAD, HEADER_H + 3, 60, 16), st.label(), b, f, SMALL);
    let pos: S32 =
        fmt(format_args!("{:.1} {:.1}", m.status.axis(0, true).unwrap_or(0.0), m.status.axis(1, true).unwrap_or(0.0)));
    text(d, &pos, W - PAD, HEADER_H + 6, SMALL, Theme::FG, Alignment::Right);
    // 3x2 grid of axis buttons
    let gy = HEADER_H + 24;
    for (i, it) in JOG_ITEMS.iter().enumerate().take(6) {
        let JogItem::Move(axis, pos) = it else { continue };
        let (cx, cy) = ((i % 2) as i32 * 64 + 4, gy + (i / 2) as i32 * 30);
        let label: String<4> = fmt(format_args!("{}{}", axis.letter(), if *pos { "+" } else { "-" }));
        let (bg, fg) = if i == sel { (Theme::SEL_BG, Theme::SEL_FG) } else { (Theme::PANEL, Theme::FG) };
        badge(d, rect(cx, cy, 63, 26), &label, bg, fg, MID);
    }
    let sy = gy + 94;
    let step_s: String<12> = fmt(format_args!("{} mm", jog::STEPS_MM[step]));
    let feed_s: String<12> = fmt(format_args!("F{}", jog::FEEDS[feed]));
    row(d, sy, "Step", Some(&step_s), sel == 6, Theme::FG);
    row(d, sy + ROW_H, "Feed", Some(&feed_s), sel == 7, Theme::FG);
    let tilt_v = if !m.settings.tilt_jog {
        "off"
    } else if tilt {
        "ARMED"
    } else {
        "hold A"
    };
    row(d, sy + 2 * ROW_H, "Tilt", Some(tilt_v), sel == 8, if tilt { Theme::LASER } else { Theme::FG });
    if moving || tilt {
        text(d, "MOVING", W / 2, sy + 3 * ROW_H + 2, SMALL, Theme::WARN, Alignment::Center);
    }
    hint(d, "A jog B next");
    false
}

fn overrides<D: DrawTarget<Color = Rgb565>>(d: &mut D, m: &Model, sel: usize) -> bool {
    header(d, m, "Overrides");
    let ov = m.status.ov;
    let v = |i: usize| -> Option<String<16>> { Some(fmt(format_args!("{}%", ov[i]))) };
    let items = [
        ("Feed +10", v(0), Theme::FG),
        ("Feed -10", v(0), Theme::FG),
        ("Feed 100%", v(0), Theme::FG),
        ("Rapid 100%", v(1), Theme::FG),
        ("Rapid 50%", v(1), Theme::FG),
        ("Rapid 25%", v(1), Theme::FG),
        ("Power +10", v(2), Theme::FG),
        ("Power -10", v(2), Theme::FG),
        ("Power 100%", v(2), Theme::FG),
        ("Back", None, Theme::FG),
    ];
    list_screen(d, sel, items.into_iter());
    hint(d, "A apply B next");
    false
}

fn macros<D: DrawTarget<Color = Rgb565>>(d: &mut D, m: &Model, sel: usize) -> bool {
    header(d, m, "Macros");
    let labels: heapless::Vec<String<12>, 10> =
        app::macro_list(m.macros).iter().map(|i| fmt(format_args!("Macro {}", i))).collect();
    let items = labels.iter().map(|l| (l.as_str(), None, Theme::FG)).chain(core::iter::once(("Back", None, Theme::FG)));
    let items: heapless::Vec<(&str, Option<String<16>>, Rgb565), 11> = items.collect();
    list_screen(d, sel, items.iter().cloned());
    hint(d, "A run B next");
    false
}

fn settings<D: DrawTarget<Color = Rgb565>>(d: &mut D, m: &Model, sel: usize) -> bool {
    header(d, m, "Settings");
    let s = &m.settings;
    let items = SETTINGS.iter().map(|it| {
        let (l, v): (&str, Option<String<16>>) = match it {
            SettingItem::Brightness => ("Brightness", Some(fmt(format_args!("{}/5", s.brightness)))),
            SettingItem::Timeout => (
                "Screen off",
                Some(match DIM_TIMEOUTS_S[s.dim_timeout as usize % DIM_TIMEOUTS_S.len()] {
                    0 => app::fluidnc_proto::trunc("never"),
                    t if t < 60 => fmt(format_args!("{}s", t)),
                    t => fmt(format_args!("{}m", t / 60)),
                }),
            ),
            SettingItem::Sound => ("Sound", Some(app::fluidnc_proto::trunc(if s.sound { "on" } else { "off" }))),
            SettingItem::Volume => ("Volume", Some(fmt(format_args!("{}/3", s.volume)))),
            SettingItem::Tune => {
                ("Done tune", Some(app::fluidnc_proto::trunc(rtttl::TUNES[s.tune as usize % rtttl::TUNES.len()].0)))
            }
            SettingItem::Rotation => (
                "Rotation",
                Some(app::fluidnc_proto::trunc(match s.rotation {
                    Rotation::Auto => "auto",
                    Rotation::Normal => "0",
                    Rotation::Flipped => "180",
                })),
            ),
            SettingItem::TiltJog => {
                ("Tilt jog", Some(app::fluidnc_proto::trunc(if s.tilt_jog { "on" } else { "off" })))
            }
            SettingItem::WifiSetup => ("Wi-Fi setup", None),
            SettingItem::Forget => ("Forget machines", None),
            SettingItem::About => ("About", None),
            SettingItem::PowerOff => ("Power off", None),
            SettingItem::Back => ("Back", None),
        };
        (l, v, Theme::FG)
    });
    list_screen(d, sel, items);
    hint(d, "A change B next");
    false
}

fn about<D: DrawTarget<Color = Rgb565>>(d: &mut D, m: &Model, sys: &SysInfo) -> bool {
    header(d, m, "About");
    let mut y = HEADER_H + 6;
    let mut kv = |d: &mut D, k: &str, v: &str| {
        text(d, k, PAD, y, SMALL, Theme::DIM, Alignment::Left);
        text_fit(d, v, PAD, y + 10, W - 2 * PAD, BODY, Theme::FG);
        y += 28;
    };
    kv(d, "Firmware", sys.version);
    let ip = match m.wifi {
        Wifi::Connected { ip, .. } => ip_str(ip),
        Wifi::Ap => app::fluidnc_proto::trunc("192.168.4.1 (AP)"),
        _ => app::fluidnc_proto::trunc("-"),
    };
    kv(d, "IP", &ip);
    let mac: S32 = fmt(format_args!(
        "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
        sys.mac[0], sys.mac[1], sys.mac[2], sys.mac[3], sys.mac[4], sys.mac[5]
    ));
    kv(d, "MAC", &mac);
    let heap: S32 = fmt(format_args!("{}K (min {}K)", sys.heap_free / 1024, sys.heap_min / 1024));
    kv(d, "Free heap", &heap);
    let mach: S32 = match &m.current {
        Some(a) => fmt(format_args!("{} {}", ip_str(a.ip), a.version)),
        None => app::fluidnc_proto::trunc("-"),
    };
    kv(d, "Machine", &mach);
    hint(d, "any key: back");
    false
}

// ------------------------------------------------------------------ overlays

fn overlay<D: DrawTarget<Color = Rgb565>>(d: &mut D, m: &Model, o: &Overlay, now: u64) -> bool {
    match o {
        Overlay::Alarm(code) => {
            let flash = (now / 400).is_multiple_of(2);
            fill(d, rect(0, 0, W as u32, H as u32), if flash { Theme::BAD } else { theme::rgb(120, 10, 10) });
            text(d, "ALARM", W / 2, 40, BIG, Rgb565::WHITE, Alignment::Center);
            if *code > 0 {
                let c: String<8> = fmt(format_args!("{}", code));
                text(d, &c, W / 2, 70, BIG, Rgb565::WHITE, Alignment::Center);
            }
            wrap_centered(d, if *code > 0 { alarm_text(*code) } else { "Machine in alarm" }, 105, BODY, Rgb565::WHITE);
            let hintline = if m.status.state == State::Alarm { "A unlock  B close" } else { "A/B close" };
            text(d, hintline, W / 2, H - 20, SMALL, Rgb565::WHITE, Alignment::Center);
            true
        }
        Overlay::Error(code) => {
            panel(d, 60, 110, Theme::BAD);
            let c: String<16> = fmt(format_args!("error:{}", code));
            text(d, &c, W / 2, 72, MID, Theme::BAD, Alignment::Center);
            wrap_in(d, error_text(*code), 100, W - 24, BODY, Theme::FG);
            text(d, "A/B close", W / 2, 150, SMALL, Theme::DIM, Alignment::Center);
            false
        }
        Overlay::JobDone { file, secs } => {
            fill(d, rect(0, 0, W as u32, H as u32), theme::rgb(10, 70, 30));
            ring(d, Point::new(W / 2, 70), 80, 1.0, Theme::OK, 6);
            // check mark
            let _ = Line::new(Point::new(W / 2 - 18, 70), Point::new(W / 2 - 4, 84))
                .into_styled(PrimitiveStyle::with_stroke(Theme::OK, 6))
                .draw(d);
            let _ = Line::new(Point::new(W / 2 - 4, 84), Point::new(W / 2 + 20, 56))
                .into_styled(PrimitiveStyle::with_stroke(Theme::OK, 6))
                .draw(d);
            text(d, "Job done", W / 2, 122, BIG, Rgb565::WHITE, Alignment::Center);
            let name = file.rsplit('/').next().unwrap_or(file);
            text_fit(d, name, PAD, 150, W - 2 * PAD, BODY, Rgb565::WHITE);
            text(d, &fmt_elapsed(*secs), W / 2, 172, BIG, Theme::OK, Alignment::Center);
            text(d, "A/B close", W / 2, H - 20, SMALL, Rgb565::WHITE, Alignment::Center);
            false
        }
        Overlay::JobFailed { file, reason } => {
            fill(d, rect(0, 0, W as u32, H as u32), theme::rgb(90, 20, 10));
            text(d, "Job stopped", W / 2, 50, MID, Rgb565::WHITE, Alignment::Center);
            let name = file.rsplit('/').next().unwrap_or(file);
            text_fit(d, name, PAD, 80, W - 2 * PAD, BODY, Rgb565::WHITE);
            let r: String<40> = match reason {
                FailReason::Alarm(c) => fmt(format_args!("ALARM:{} {}", c, alarm_text(*c))),
                FailReason::Error(c) => fmt(format_args!("error:{} {}", c, error_text(*c))),
                FailReason::AlarmState => app::fluidnc_proto::trunc("Machine in alarm"),
            };
            wrap_centered(d, &r, 110, BODY, Theme::WARN);
            text(d, "A/B close", W / 2, H - 20, SMALL, Rgb565::WHITE, Alignment::Center);
            false
        }
        Overlay::PowerOffPrompt { hold_since } => {
            panel(d, 40, 160, Theme::ACCENT);
            text(d, "Power off?", W / 2, 52, MID, Theme::FG, Alignment::Center);
            let frac = hold_since.map_or(0.0, |t| now.saturating_sub(t) as f32 / app::CONFIRM_HOLD_MS as f32);
            ring(d, Point::new(W / 2, 115), 60, frac, Theme::ACCENT, 6);
            text(d, "A", W / 2, 108, MID, Theme::FG, Alignment::Center);
            text(d, "Hold A  /  B cancel", W / 2, 160, SMALL, Theme::DIM, Alignment::Center);
            if m.job.is_some() {
                text(d, "Job keeps running", W / 2, 178, SMALL, Theme::OK, Alignment::Center);
            } else if m.machine_moving() {
                text(d, "Machine is moving!", W / 2, 178, SMALL, Theme::WARN, Alignment::Center);
            }
            hold_since.is_some()
        }
        Overlay::Toast { text: t, .. } => {
            fill(d, rect(8, H / 2 - 14, (W - 16) as u32, 28), Theme::FG);
            text(d, t, W / 2, H / 2 - 7, BODY, Theme::BG, Alignment::Center);
            true
        }
    }
}
