//! FluidPendant application state machine — pure, `no_std`, hardware-free.
//!
//! Elm style: [`update`]`(&mut Model, Event, now_ms) -> Effects`. The firmware
//! feeds events from its tasks (input, network, session, power) and executes
//! the returned [`Effect`]s; the UI task renders the [`Model`].
//!
//! Button grammar (ADR 5), identical on every screen:
//! - **A** short: select / confirm. A *hold* is the confirm gesture for
//!   dangerous actions.
//! - **B** short: next item. **B long**: back.
//! - **PWR** short: *feed hold* whenever a machine is moving (panic button,
//!   overrides everything); otherwise wakes or dims the screen. **PWR long**:
//!   "Power off?" prompt.
#![no_std]

pub mod records;
pub mod rtttl;

use fluidnc_proto::{
    Name, PathBuf,
    eta::{Estimate, EtaEstimator},
    files::FileEntry,
    job::{FailReason, JobEvent, JobTracker},
    jog::{self, Axis},
    realtime::{self, Override, OverrideStep},
    status::{MachineStatus, State},
    trunc,
};
use heapless::{String, Vec};
use records::{DIM_TIMEOUTS_S, KnownMachines, MachineAddr, Settings, WifiCreds};

pub use fluidnc_proto;

// ---------------------------------------------------------------- timings

pub const BOOT_ANIM_MS: u64 = 2_500;
pub const FACTORY_HOLD_MS: u64 = 5_000;
pub const FACTORY_CONFIRM_TIMEOUT_MS: u64 = 5_000;
pub const CONFIRM_HOLD_MS: u64 = 1_500;
pub const START_JOB_HOLD_MS: u64 = 2_000;
pub const CONFIRM_TIMEOUT_MS: u64 = 10_000;
pub const JOG_IDLE_CANCEL_MS: u64 = 1_000;
pub const WIFI_MAX_FAILS: u8 = 3;
pub const PAGE: usize = 8;
pub const MAX_MACHINES: usize = 8;
/// Backlight goes fully off this long after dimming.
pub const OFF_AFTER_DIM_MS: u64 = 30_000;

// ---------------------------------------------------------------- inputs

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Button {
    A,
    B,
    Pwr,
}

/// Debounced button events from the input task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Press {
    /// Pressed (edge). Used for hold gestures.
    Down,
    /// Released before the long threshold.
    Short,
    /// Still held at the long threshold (700 ms; 2 s for PWR). Fires once.
    Long,
    /// Released (after Short or Long).
    Up,
}

// ---------------------------------------------------------------- network

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Wifi {
    #[default]
    Off,
    Connecting {
        attempt: u8,
    },
    Connected {
        ip: [u8; 4],
        rssi: i8,
    },
    Failed {
        attempts: u8,
    },
    /// Provisioning SoftAP running.
    Ap,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProvisionStage {
    Starting,
    /// Waiting for a phone to join the SoftAP.
    WaitJoin {
        ssid: String<32>,
        password: String<16>,
    },
    /// Phone joined: show the portal URL.
    Joined {
        ssid: String<32>,
    },
    Testing {
        target: String<32>,
    },
    Failed {
        target: String<32>,
    },
}

/// A machine shown in lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Machine {
    pub addr: MachineAddr,
    pub online: bool,
    pub known: bool,
}

// ---------------------------------------------------------------- events

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Storage loaded (first event).
    Boot {
        settings: Settings,
        has_creds: bool,
        known: KnownMachines,
        factory_hold: bool,
    },
    Input(Button, Press),
    /// Periodic tick (~10 Hz) for timeouts and hold gestures.
    Tick,
    // network
    WifiConnecting {
        attempt: u8,
    },
    WifiConnected {
        ip: [u8; 4],
        rssi: i8,
    },
    WifiRssi(i8),
    WifiFailed {
        attempts: u8,
    },
    WifiLost,
    ApStarted {
        ssid: String<32>,
        password: String<16>,
    },
    ApClientJoined,
    ProvisionTesting {
        ssid: String<32>,
    },
    /// `creds` is `Some` only after a successful test connection. The device
    /// name and manual FluidNC hosts come from the same form.
    ProvisionResult {
        creds: Option<WifiCreds>,
        device_name: String<24>,
        hosts: Vec<MachineAddr, 4>,
    },
    // discovery
    DiscoveryProgress {
        scanned: u16,
        total: u16,
    },
    MachineFound(MachineAddr),
    MachineProbe {
        ip: [u8; 4],
        online: bool,
    },
    DiscoveryDone,
    // session
    SessionConnected {
        version: String<16>,
        name: String<24>,
    },
    SessionBusy,
    SessionLost,
    Status(MachineStatus),
    Alarm(u16),
    Error(u16),
    Msg(String<48>),
    FileListing {
        path: PathBuf,
        offset: u16,
        total: u16,
        entries: Vec<FileEntry, PAGE>,
    },
    FileListError,
    /// Bitmask of configured macros (`macro0`..`macro3`).
    MacrosAvailable(u8),
    // power
    Battery {
        percent: u8,
        charging: bool,
    },
    /// IMU tilt in degrees (only sent while tilt jog is armed).
    Tilt {
        x: i8,
        y: i8,
    },
    Rotated {
        flipped: bool,
    },
}

// ---------------------------------------------------------------- effects

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Sound {
    Click,
    Confirm,
    Error,
    Alarm,
    /// Completion tune by index in [`rtttl::TUNES`].
    Done(u8),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    ConnectWifi,
    StartProvisioning,
    StopProvisioning,
    StartDiscovery,
    /// Probe these known machines for the list's "online" dot.
    Connect(MachineAddr),
    Disconnect,
    /// Realtime byte, sent ahead of any queued line.
    Realtime(u8),
    /// One command line (already safety-checked for manual commands).
    Send(String<64>),
    ListFiles {
        path: PathBuf,
        offset: u16,
    },
    Play(Sound),
    /// LED flash pattern: count of flashes.
    Led(u8),
    /// 0 = off, 1..=5 levels.
    Backlight(u8),
    SaveSettings(Settings),
    SaveWifi(WifiCreds),
    SaveKnown(KnownMachines),
    FactoryReset,
    PowerOff,
    SetRotation(records::Rotation),
    ArmTilt(bool),
}

pub type Effects = Vec<Effect, 8>;

// ---------------------------------------------------------------- screens

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum DashPage {
    Job,
    Position,
    Overrides,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum MenuItem {
    Files,
    Jog,
    Overrides,
    HoldResume,
    Home,
    Unlock,
    GoToZero,
    SoftReset,
    Macros,
    Settings,
    /// Power the pendant off without touching the machine (a running job
    /// continues). PWR itself stays an instant feed hold while moving.
    PowerOff,
    Back,
}

pub const MENU: [MenuItem; 12] = [
    MenuItem::Files,
    MenuItem::HoldResume,
    MenuItem::PowerOff,
    MenuItem::Jog,
    MenuItem::Overrides,
    MenuItem::Home,
    MenuItem::Unlock,
    MenuItem::GoToZero,
    MenuItem::SoftReset,
    MenuItem::Macros,
    MenuItem::Settings,
    MenuItem::Back,
];

/// Actions that need the hold-A confirm gesture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Confirmable {
    Home,
    Unlock,
    GoToZero,
    SoftReset,
    StartJob { path: PathBuf, size: u64 },
    RunMacro(u8),
    ForgetMachines,
    WifiSetup,
    PowerOff,
}

impl Confirmable {
    pub fn hold_ms(&self) -> u64 {
        match self {
            Confirmable::StartJob { .. } => START_JOB_HOLD_MS,
            _ => CONFIRM_HOLD_MS,
        }
    }
    /// Needs a connected machine in one of these states.
    fn allowed(&self, st: State) -> bool {
        match self {
            Confirmable::Home => matches!(st, State::Idle | State::Alarm),
            Confirmable::Unlock => matches!(st, State::Alarm),
            Confirmable::GoToZero | Confirmable::StartJob { .. } | Confirmable::RunMacro(_) => st == State::Idle,
            Confirmable::SoftReset => true,
            Confirmable::ForgetMachines | Confirmable::WifiSetup | Confirmable::PowerOff => true,
        }
    }
    fn needs_machine(&self) -> bool {
        !matches!(self, Confirmable::ForgetMachines | Confirmable::WifiSetup | Confirmable::PowerOff)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum JogItem {
    Move(Axis, bool),
    Step,
    Feed,
    Tilt,
}

pub const JOG_ITEMS: [JogItem; 9] = [
    JogItem::Move(Axis::X, true),
    JogItem::Move(Axis::X, false),
    JogItem::Move(Axis::Y, true),
    JogItem::Move(Axis::Y, false),
    JogItem::Move(Axis::Z, true),
    JogItem::Move(Axis::Z, false),
    JogItem::Step,
    JogItem::Feed,
    JogItem::Tilt,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum SettingItem {
    Brightness,
    Timeout,
    Sound,
    Volume,
    Tune,
    Rotation,
    TiltJog,
    WifiSetup,
    Forget,
    About,
    PowerOff,
    Back,
}

pub const SETTINGS: [SettingItem; 12] = [
    SettingItem::Brightness,
    SettingItem::Timeout,
    SettingItem::Sound,
    SettingItem::Volume,
    SettingItem::Tune,
    SettingItem::Rotation,
    SettingItem::TiltJog,
    SettingItem::WifiSetup,
    SettingItem::Forget,
    SettingItem::About,
    SettingItem::PowerOff,
    SettingItem::Back,
];

#[derive(Clone, Debug, PartialEq)]
pub enum Screen {
    Boot {
        since: u64,
    },
    /// A held at boot: ring fills over 5 s.
    FactoryHold {
        since: u64,
    },
    /// Ring full: release A, then press B.
    FactoryConfirm {
        released: bool,
        deadline: u64,
    },
    Provision(ProvisionStage),
    WifiConnecting,
    Discovery {
        sel: usize,
    },
    /// No machine found.
    NoMachines {
        sel: usize,
    },
    Dashboard {
        page: DashPage,
    },
    Menu {
        sel: usize,
    },
    Confirm {
        what: Confirmable,
        hold_since: Option<u64>,
        deadline: u64,
        back: ScreenBack,
    },
    Files {
        path: PathBuf,
        offset: u16,
        total: u16,
        sel: usize,
        loading: bool,
        entries: Vec<FileEntry, PAGE>,
    },
    Jog {
        sel: usize,
        step: usize,
        feed: usize,
        last_jog: Option<u64>,
        tilt_armed: bool,
    },
    Overrides {
        sel: usize,
    },
    Macros {
        sel: usize,
    },
    Settings {
        sel: usize,
    },
    About,
}

/// Where a confirm dialog returns to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ScreenBack {
    Dashboard,
    Menu,
    Files,
    Settings,
    Macros,
}

/// Full-screen banners drawn over the current screen.
#[derive(Clone, Debug, PartialEq)]
pub enum Overlay {
    Alarm(u16),
    Error(u16),
    JobDone { file: PathBuf, secs: u32 },
    JobFailed { file: PathBuf, reason: FailReason },
    PowerOffPrompt { hold_since: Option<u64> },
    Toast { text: String<32>, until: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Session {
    #[default]
    None,
    Connecting,
    Connected,
    /// Lost: the firmware reconnects with backoff; nothing is resent.
    Lost,
    Busy,
}

/// Job progress view.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct JobView {
    pub file: PathBuf,
    pub percent: f32,
    pub elapsed_s: u32,
    pub estimate: Option<Estimate>,
}

// ---------------------------------------------------------------- model

#[derive(Clone, Debug)]
pub struct Model {
    pub screen: Screen,
    pub overlay: Option<Overlay>,
    pub settings: Settings,
    pub known: KnownMachines,
    pub machines: Vec<Machine, MAX_MACHINES>,
    pub wifi: Wifi,
    pub wifi_fails: u8,
    pub has_creds: bool,
    pub scan: Option<(u16, u16)>,
    pub scanning: bool,
    pub user_touched_list: bool,
    pub current: Option<MachineAddr>,
    pub session: Session,
    pub status: MachineStatus,
    pub have_status: bool,
    pub job: Option<JobView>,
    /// Bitmask of configured macros.
    pub macros: u8,
    pub battery: Option<(u8, bool)>,
    pub last_msg: Option<String<48>>,
    pub flipped: bool,
    // power / backlight
    pub last_input: u64,
    pub dim: u8, // 0 = awake, 1 = dimmed, 2 = off
    pub now: u64,
    tracker: JobTracker,
    eta: EtaEstimator,
    pwr_down: bool,
    /// A press that woke the screen: ignore its Short/Long/Up.
    swallow: Option<Button>,
}

impl Default for Model {
    fn default() -> Self {
        Self::new()
    }
}

impl Model {
    pub fn new() -> Self {
        Self {
            screen: Screen::Boot { since: 0 },
            overlay: None,
            settings: Settings::default(),
            known: KnownMachines::new(),
            machines: Vec::new(),
            wifi: Wifi::Off,
            wifi_fails: 0,
            has_creds: false,
            scan: None,
            scanning: false,
            user_touched_list: false,
            current: None,
            session: Session::None,
            status: MachineStatus::new(),
            have_status: false,
            job: None,
            macros: 0,
            battery: None,
            last_msg: None,
            flipped: false,
            last_input: 0,
            dim: 0,
            now: 0,
            tracker: JobTracker::new(),
            eta: EtaEstimator::new(),
            pwr_down: false,
            swallow: None,
        }
    }

    /// The machine is (or may be) moving: PWR becomes feed hold.
    pub fn machine_moving(&self) -> bool {
        self.session == Session::Connected && self.have_status && self.status.state.is_moving()
    }

    pub fn connected(&self) -> bool {
        self.session == Session::Connected
    }

    fn state(&self) -> State {
        if self.connected() && self.have_status { self.status.state } else { State::Unknown }
    }

    pub fn dim_timeout_ms(&self) -> Option<u64> {
        let s = DIM_TIMEOUTS_S[(self.settings.dim_timeout as usize).min(DIM_TIMEOUTS_S.len() - 1)];
        (s > 0).then_some(s as u64 * 1000)
    }
}

// ---------------------------------------------------------------- update

/// Advance the model. Returns the side effects to execute, in order.
pub fn update(m: &mut Model, ev: Event, now: u64) -> Effects {
    m.now = now;
    let mut fx = Effects::new();
    match ev {
        Event::Input(b, p) => input(m, b, p, now, &mut fx),
        Event::Tick => tick(m, now, &mut fx),
        other => external(m, other, now, &mut fx),
    }
    fx
}

fn push(fx: &mut Effects, e: Effect) {
    // Capacity 8 is ample; never drop a safety-relevant realtime byte: it is
    // always pushed first by the callers.
    let _ = fx.push(e);
}

fn play(m: &Model, fx: &mut Effects, s: Sound) {
    if m.settings.sound {
        push(fx, Effect::Play(s));
    }
}

fn wake(m: &mut Model, now: u64, fx: &mut Effects) {
    m.last_input = now;
    if m.dim != 0 {
        m.dim = 0;
        push(fx, Effect::Backlight(m.settings.brightness));
    }
}

fn toast(m: &mut Model, text: &str, now: u64) {
    m.overlay = Some(Overlay::Toast { text: trunc(text), until: now + 1_500 });
}

// ---------------------------------------------------------------- input

fn input(m: &mut Model, b: Button, p: Press, now: u64, fx: &mut Effects) {
    // 1. The panic button: works on every screen, dimmed or not, overlay or not.
    if b == Button::Pwr && p == Press::Down {
        m.pwr_down = true;
        if m.machine_moving() {
            // FluidNC ignores feed hold while homing ("use Reset instead"),
            // so the only way to stop a homing cycle is a soft reset. It
            // aborts homing into Alarm; the user re-homes afterwards.
            let homing = m.state() == State::Home;
            if homing {
                push(fx, Effect::Realtime(realtime::SOFT_RESET));
            } else {
                push(fx, Effect::Realtime(realtime::FEED_HOLD));
                if matches!(m.screen, Screen::Jog { .. }) {
                    push(fx, Effect::Realtime(realtime::JOG_CANCEL));
                }
            }
            play(m, fx, Sound::Click);
            wake(m, now, fx);
            toast(m, if homing { "RESET" } else { "FEED HOLD" }, now);
            return;
        }
    }
    if b == Button::Pwr && p == Press::Up {
        m.pwr_down = false;
    }

    // 2. A dimmed screen only wakes up (except the PWR panic above); the rest
    //    of that press (Short/Long/Up) is swallowed.
    if m.swallow == Some(b) {
        if p == Press::Up {
            m.swallow = None;
        }
        return;
    }
    if m.dim != 0 {
        wake(m, now, fx);
        if p == Press::Down {
            m.swallow = Some(b);
        }
        return;
    }
    m.last_input = now;

    // 3. PWR long: power-off prompt. PWR short (not moving): dim the screen.
    if b == Button::Pwr {
        match p {
            Press::Long => {
                m.overlay = Some(Overlay::PowerOffPrompt { hold_since: None });
            }
            Press::Short if m.overlay.is_none() => {
                m.dim = 1;
                push(fx, Effect::Backlight(1));
            }
            _ => {}
        }
        return;
    }

    // 4. Overlays take input first (toasts are informational only).
    if matches!(m.overlay, Some(Overlay::Toast { .. })) {
        m.overlay = None;
    }
    if let Some(ov) = m.overlay.clone() {
        overlay_input(m, ov, b, p, now, fx);
        return;
    }

    // 5. Screens.
    let long_b = b == Button::B && p == Press::Long;
    let short_a = b == Button::A && p == Press::Short;
    let short_b = b == Button::B && p == Press::Short;
    match m.screen.clone() {
        Screen::Boot { .. } | Screen::WifiConnecting => {
            // Long B during Wi-Fi connect: jump to setup.
            if long_b && matches!(m.screen, Screen::WifiConnecting) {
                start_provisioning(m, fx);
            }
        }
        Screen::FactoryHold { .. } => {
            if b == Button::A && matches!(p, Press::Up | Press::Short) {
                // Released early: continue normal boot.
                after_boot(m, fx);
            }
        }
        Screen::FactoryConfirm { released, deadline } => {
            if b == Button::A && matches!(p, Press::Up | Press::Short) {
                m.screen = Screen::FactoryConfirm { released: true, deadline };
            } else if b == Button::B && released && matches!(p, Press::Short | Press::Long) {
                push(fx, Effect::FactoryReset);
            }
        }
        Screen::Provision(stage) => {
            if long_b && m.has_creds && !matches!(stage, ProvisionStage::Testing { .. }) {
                // Leave setup and retry the stored network.
                push(fx, Effect::StopProvisioning);
                m.wifi_fails = 0;
                m.screen = Screen::WifiConnecting;
                push(fx, Effect::ConnectWifi);
            }
        }
        Screen::Discovery { sel } => {
            let n = m.machines.len();
            if short_b && n > 0 {
                m.user_touched_list = true;
                m.screen = Screen::Discovery { sel: (sel + 1) % n };
            } else if short_a && n > 0 {
                let a = m.machines[sel.min(n - 1)].addr.clone();
                connect(m, a, fx);
            } else if long_b {
                push(fx, Effect::StartDiscovery);
                m.scanning = true;
                m.machines.retain(|x| x.known);
            }
        }
        Screen::NoMachines { sel } => {
            if short_b {
                m.screen = Screen::NoMachines { sel: (sel + 1) % 2 };
            } else if short_a {
                if sel == 0 {
                    start_discovery(m, fx);
                } else {
                    start_provisioning(m, fx);
                }
            }
        }
        Screen::Dashboard { page } => {
            if short_b {
                m.screen = Screen::Dashboard {
                    page: match page {
                        DashPage::Job => DashPage::Position,
                        DashPage::Position => DashPage::Overrides,
                        DashPage::Overrides => DashPage::Job,
                    },
                };
            } else if short_a {
                m.screen = Screen::Menu { sel: 0 };
            } else if long_b {
                push(fx, Effect::Disconnect);
                m.session = Session::None;
                m.current = None;
                m.have_status = false;
                m.job = None;
                start_discovery(m, fx);
            }
        }
        Screen::Menu { sel } => {
            if short_b {
                m.screen = Screen::Menu { sel: (sel + 1) % MENU.len() };
            } else if long_b {
                m.screen = Screen::Dashboard { page: DashPage::Job };
            } else if short_a {
                menu_select(m, MENU[sel], now, fx);
            }
        }
        Screen::Confirm { what, hold_since: _, deadline, back } => {
            if b == Button::A && p == Press::Down {
                m.screen = Screen::Confirm { what, hold_since: Some(now), deadline, back };
            } else if b == Button::A && matches!(p, Press::Up | Press::Short) {
                // Released before the hold completed: stay, reset progress.
                m.screen = Screen::Confirm { what, hold_since: None, deadline, back };
            } else if b == Button::B && matches!(p, Press::Short | Press::Long) {
                go_back(m, back);
            }
        }
        Screen::Files { path, offset, total, sel, loading, entries } => {
            files_input(m, b, p, path, offset, total, sel, loading, entries, now, fx)
        }
        Screen::Jog { sel, step, feed, last_jog, tilt_armed } => {
            jog_input(m, b, p, sel, step, feed, last_jog, tilt_armed, now, fx)
        }
        Screen::Overrides { sel } => {
            // Items: Feed+10 Feed-10 FeedReset Rapid100 Rapid50 Rapid25 Pwr+10 Pwr-10 PwrReset Back
            const OV: [Option<(Override, OverrideStep)>; 10] = [
                Some((Override::Feed, OverrideStep::Plus10)),
                Some((Override::Feed, OverrideStep::Minus10)),
                Some((Override::Feed, OverrideStep::Reset)),
                Some((Override::Rapid, OverrideStep::Reset)),
                Some((Override::Rapid, OverrideStep::Minus10)),
                Some((Override::Rapid, OverrideStep::Minus1)),
                Some((Override::Spindle, OverrideStep::Plus10)),
                Some((Override::Spindle, OverrideStep::Minus10)),
                Some((Override::Spindle, OverrideStep::Reset)),
                None,
            ];
            if short_b {
                m.screen = Screen::Overrides { sel: (sel + 1) % OV.len() };
            } else if long_b {
                m.screen = Screen::Menu { sel: menu_index(MenuItem::Overrides) };
            } else if short_a {
                match OV[sel] {
                    Some((o, s)) if m.connected() => {
                        push(fx, Effect::Realtime(realtime::override_byte(o, s)));
                        play(m, fx, Sound::Click);
                    }
                    Some(_) => toast(m, "Not connected", now),
                    None => m.screen = Screen::Menu { sel: menu_index(MenuItem::Overrides) },
                }
            }
        }
        Screen::Macros { sel } => {
            let list = macro_list(m.macros);
            let n = list.len() + 1; // + Back
            if short_b {
                m.screen = Screen::Macros { sel: (sel + 1) % n };
            } else if long_b || (short_a && sel + 1 == n) {
                m.screen = Screen::Menu { sel: menu_index(MenuItem::Macros) };
            } else if short_a {
                ask_confirm(m, Confirmable::RunMacro(list[sel]), ScreenBack::Macros, now);
            }
        }
        Screen::Settings { sel } => {
            if short_b {
                m.screen = Screen::Settings { sel: (sel + 1) % SETTINGS.len() };
            } else if long_b {
                leave_settings(m);
            } else if short_a {
                settings_select(m, SETTINGS[sel], now, fx);
            }
        }
        Screen::About => {
            if short_a || short_b || long_b {
                m.screen =
                    Screen::Settings { sel: SETTINGS.iter().position(|s| *s == SettingItem::About).unwrap_or(0) };
            }
        }
    }
}

/// Position of `item` in [`MENU`] (so back-navigation survives reordering).
pub fn menu_index(item: MenuItem) -> usize {
    MENU.iter().position(|m| *m == item).unwrap_or(0)
}

/// Configured macro numbers from the bitmask.
pub fn macro_list(mask: u8) -> Vec<u8, 4> {
    (0..4u8).filter(|i| mask & (1 << i) != 0).collect()
}

fn leave_settings(m: &mut Model) {
    m.screen = if m.current.is_some() {
        Screen::Menu { sel: menu_index(MenuItem::Settings) }
    } else {
        Screen::Discovery { sel: 0 }
    };
}

fn go_back(m: &mut Model, back: ScreenBack) {
    m.screen = match back {
        ScreenBack::Dashboard => Screen::Dashboard { page: DashPage::Job },
        ScreenBack::Menu => Screen::Menu { sel: 0 },
        ScreenBack::Settings => Screen::Settings { sel: 0 },
        ScreenBack::Macros => Screen::Macros { sel: 0 },
        ScreenBack::Files => Screen::Dashboard { page: DashPage::Job },
    };
}

fn overlay_input(m: &mut Model, ov: Overlay, b: Button, p: Press, now: u64, fx: &mut Effects) {
    match ov {
        Overlay::PowerOffPrompt { .. } => match (b, p) {
            (Button::A, Press::Down) => m.overlay = Some(Overlay::PowerOffPrompt { hold_since: Some(now) }),
            (Button::A, Press::Up | Press::Short) => m.overlay = Some(Overlay::PowerOffPrompt { hold_since: None }),
            (Button::B, Press::Short | Press::Long) => m.overlay = None,
            _ => {}
        },
        Overlay::Alarm(_) => {
            if matches!(p, Press::Short) {
                m.overlay = None;
                if b == Button::A && m.connected() && m.status.state == State::Alarm {
                    // A on an alarm banner offers unlock (still needs the hold).
                    ask_confirm(m, Confirmable::Unlock, ScreenBack::Dashboard, now);
                }
            }
        }
        _ => {
            if matches!(p, Press::Short | Press::Long) {
                m.overlay = None;
                let _ = fx;
            }
        }
    }
}

fn ask_confirm(m: &mut Model, what: Confirmable, back: ScreenBack, now: u64) {
    m.screen = Screen::Confirm { what, hold_since: None, deadline: now + CONFIRM_TIMEOUT_MS, back };
}

fn menu_select(m: &mut Model, item: MenuItem, now: u64, fx: &mut Effects) {
    let back = ScreenBack::Menu;
    match item {
        MenuItem::Files => open_files(m, trunc("/"), 0, fx),
        MenuItem::Jog => {
            if !m.connected() {
                return toast(m, "Not connected", now);
            }
            m.screen = Screen::Jog { sel: 0, step: 1, feed: 2, last_jog: None, tilt_armed: false };
        }
        MenuItem::Overrides => m.screen = Screen::Overrides { sel: 0 },
        MenuItem::HoldResume => {
            if !m.connected() {
                return toast(m, "Not connected", now);
            }
            let byte = if m.status.state.is_paused() { realtime::CYCLE_START } else { realtime::FEED_HOLD };
            push(fx, Effect::Realtime(byte));
            play(m, fx, Sound::Click);
            m.screen = Screen::Dashboard { page: DashPage::Job };
        }
        MenuItem::Home => ask_confirm(m, Confirmable::Home, back, now),
        MenuItem::Unlock => ask_confirm(m, Confirmable::Unlock, back, now),
        MenuItem::GoToZero => ask_confirm(m, Confirmable::GoToZero, back, now),
        MenuItem::SoftReset => ask_confirm(m, Confirmable::SoftReset, back, now),
        MenuItem::Macros => {
            if m.macros == 0 {
                return toast(m, "No macros", now);
            }
            m.screen = Screen::Macros { sel: 0 }
        }
        MenuItem::Settings => m.screen = Screen::Settings { sel: 0 },
        // Prompt + hold A, exactly like PWR long; nothing is sent to the machine.
        MenuItem::PowerOff => m.overlay = Some(Overlay::PowerOffPrompt { hold_since: None }),
        MenuItem::Back => m.screen = Screen::Dashboard { page: DashPage::Job },
    }
}

fn settings_select(m: &mut Model, item: SettingItem, now: u64, fx: &mut Effects) {
    let s = &mut m.settings;
    let mut changed = true;
    match item {
        SettingItem::Brightness => {
            s.brightness = s.brightness % 5 + 1;
            push(fx, Effect::Backlight(s.brightness));
        }
        SettingItem::Timeout => s.dim_timeout = (s.dim_timeout + 1) % DIM_TIMEOUTS_S.len() as u8,
        SettingItem::Sound => s.sound = !s.sound,
        SettingItem::Volume => s.volume = s.volume % 3 + 1,
        SettingItem::Tune => {
            s.tune = (s.tune + 1) % rtttl::TUNES.len() as u8;
            let t = s.tune;
            play(m, fx, Sound::Done(t));
        }
        SettingItem::Rotation => {
            s.rotation = match s.rotation {
                records::Rotation::Auto => records::Rotation::Normal,
                records::Rotation::Normal => records::Rotation::Flipped,
                records::Rotation::Flipped => records::Rotation::Auto,
            };
            push(fx, Effect::SetRotation(m.settings.rotation));
        }
        SettingItem::TiltJog => s.tilt_jog = !s.tilt_jog,
        SettingItem::WifiSetup => {
            changed = false;
            ask_confirm(m, Confirmable::WifiSetup, ScreenBack::Settings, now);
        }
        SettingItem::Forget => {
            changed = false;
            ask_confirm(m, Confirmable::ForgetMachines, ScreenBack::Settings, now);
        }
        SettingItem::About => {
            changed = false;
            m.screen = Screen::About;
        }
        SettingItem::PowerOff => {
            changed = false;
            m.overlay = Some(Overlay::PowerOffPrompt { hold_since: None });
        }
        SettingItem::Back => {
            changed = false;
            leave_settings(m);
        }
    }
    if changed {
        push(fx, Effect::SaveSettings(m.settings.clone()));
    }
}

#[allow(clippy::too_many_arguments)]
fn files_input(
    m: &mut Model,
    b: Button,
    p: Press,
    path: PathBuf,
    offset: u16,
    total: u16,
    sel: usize,
    loading: bool,
    entries: Vec<FileEntry, PAGE>,
    now: u64,
    fx: &mut Effects,
) {
    let long_b = b == Button::B && p == Press::Long;
    if long_b {
        if path.as_str() == "/" || path.is_empty() {
            m.screen = Screen::Menu { sel: 0 };
        } else {
            open_files(m, fluidnc_proto::files::parent(&path), 0, fx);
        }
        return;
    }
    if loading || p != Press::Short {
        return;
    }
    let n = entries.len();
    match b {
        Button::B => {
            if n == 0 {
                return;
            }
            if sel + 1 < n {
                m.screen = Screen::Files { path, offset, total, sel: sel + 1, loading, entries };
            } else if (offset as usize + n) < total as usize {
                // Next page.
                let off = offset + n as u16;
                push(fx, Effect::ListFiles { path: path.clone(), offset: off });
                m.screen = Screen::Files { path, offset: off, total, sel: 0, loading: true, entries: Vec::new() };
            } else if offset > 0 {
                push(fx, Effect::ListFiles { path: path.clone(), offset: 0 });
                m.screen = Screen::Files { path, offset: 0, total, sel: 0, loading: true, entries: Vec::new() };
            } else {
                m.screen = Screen::Files { path, offset, total, sel: 0, loading, entries };
            }
        }
        Button::A => {
            let Some(e) = entries.get(sel).cloned() else { return };
            let full = fluidnc_proto::files::join(&path, &e.name);
            match e.size {
                None => open_files(m, full, 0, fx),
                Some(size) => {
                    if m.state() != State::Idle {
                        play(m, fx, Sound::Error);
                        return toast(m, "Machine not Idle", now);
                    }
                    ask_confirm(m, Confirmable::StartJob { path: full, size }, ScreenBack::Files, now);
                }
            }
        }
        Button::Pwr => {}
    }
}

fn open_files(m: &mut Model, path: PathBuf, offset: u16, fx: &mut Effects) {
    if !m.connected() {
        return toast(m, "Not connected", m.now);
    }
    push(fx, Effect::ListFiles { path: path.clone(), offset });
    m.screen = Screen::Files { path, offset, total: 0, sel: 0, loading: true, entries: Vec::new() };
}

#[allow(clippy::too_many_arguments)]
fn jog_input(
    m: &mut Model,
    b: Button,
    p: Press,
    sel: usize,
    step: usize,
    feed: usize,
    last_jog: Option<u64>,
    tilt_armed: bool,
    now: u64,
    fx: &mut Effects,
) {
    let item = JOG_ITEMS[sel];
    // Leaving the screen always cancels any jog in flight.
    if b == Button::B && p == Press::Long {
        push(fx, Effect::Realtime(realtime::JOG_CANCEL));
        if tilt_armed {
            push(fx, Effect::ArmTilt(false));
        }
        m.screen = Screen::Menu { sel: menu_index(MenuItem::Jog) };
        return;
    }
    // Tilt dead-man: hold A on the Tilt item.
    if item == JogItem::Tilt && b == Button::A {
        match p {
            Press::Down if m.settings.tilt_jog && jog_allowed(m) => {
                push(fx, Effect::ArmTilt(true));
                m.screen = Screen::Jog { sel, step, feed, last_jog, tilt_armed: true };
            }
            Press::Down if !m.settings.tilt_jog => toast(m, "Enable in Settings", now),
            Press::Up | Press::Short if tilt_armed => {
                push(fx, Effect::Realtime(realtime::JOG_CANCEL));
                push(fx, Effect::ArmTilt(false));
                m.screen = Screen::Jog { sel, step, feed, last_jog: None, tilt_armed: false };
            }
            _ => {}
        }
        return;
    }
    if p != Press::Short {
        return;
    }
    match b {
        Button::B => {
            m.screen = Screen::Jog { sel: (sel + 1) % JOG_ITEMS.len(), step, feed, last_jog, tilt_armed };
        }
        Button::A => match item {
            JogItem::Move(axis, positive) => {
                if !jog_allowed(m) {
                    play(m, fx, Sound::Error);
                    return toast(m, "Jog: Idle only", now);
                }
                let d = jog::STEPS_MM[step] * if positive { 1.0 } else { -1.0 };
                if let Ok(cmd) = jog::jog(axis, d, jog::FEEDS[feed])
                    && jog::check_manual(&cmd).is_ok()
                {
                    push(fx, Effect::Send(cmd));
                    m.screen = Screen::Jog { sel, step, feed, last_jog: Some(now), tilt_armed };
                }
            }
            JogItem::Step => {
                m.screen = Screen::Jog { sel, step: (step + 1) % jog::STEPS_MM.len(), feed, last_jog, tilt_armed }
            }
            JogItem::Feed => {
                m.screen = Screen::Jog { sel, step, feed: (feed + 1) % jog::FEEDS.len(), last_jog, tilt_armed }
            }
            JogItem::Tilt => {}
        },
        Button::Pwr => {}
    }
}

fn jog_allowed(m: &Model) -> bool {
    m.connected() && matches!(m.state(), State::Idle | State::Jog)
}

// ---------------------------------------------------------------- tick

fn tick(m: &mut Model, now: u64, fx: &mut Effects) {
    match m.screen.clone() {
        Screen::Boot { since } if now.saturating_sub(since) >= BOOT_ANIM_MS => after_boot(m, fx),
        Screen::FactoryHold { since } if now.saturating_sub(since) >= FACTORY_HOLD_MS => {
            m.screen = Screen::FactoryConfirm { released: false, deadline: now + FACTORY_CONFIRM_TIMEOUT_MS };
            play(m, fx, Sound::Confirm);
        }
        Screen::FactoryConfirm { deadline, .. } if now >= deadline => after_boot(m, fx),
        Screen::Confirm { what, hold_since, deadline, back } => {
            if let Some(t) = hold_since {
                if now.saturating_sub(t) >= what.hold_ms() {
                    confirmed(m, what, back, now, fx);
                }
            } else if now >= deadline {
                go_back(m, back);
            }
        }
        Screen::Jog { sel, step, feed, last_jog: Some(t), tilt_armed } if !tilt_armed => {
            // Dead-man for button jogs: 1 s without input stops motion.
            if now.saturating_sub(t) >= JOG_IDLE_CANCEL_MS {
                push(fx, Effect::Realtime(realtime::JOG_CANCEL));
                m.screen = Screen::Jog { sel, step, feed, last_jog: None, tilt_armed };
            }
        }
        _ => {}
    }
    match m.overlay.clone() {
        Some(Overlay::PowerOffPrompt { hold_since: Some(t) }) if now.saturating_sub(t) >= CONFIRM_HOLD_MS => {
            push(fx, Effect::PowerOff);
        }
        Some(Overlay::Toast { until, .. }) if now >= until => m.overlay = None,
        _ => {}
    }
    // Backlight: never dim while the job-done/alarm banner is up.
    if let Some(t) = m.dim_timeout_ms() {
        let idle = now.saturating_sub(m.last_input);
        // Never dim while a banner needs reading, or on screens the user must
        // read without pressing anything (setup QR codes, boot, factory reset).
        let pinned = matches!(m.overlay, Some(Overlay::Alarm(_) | Overlay::JobDone { .. } | Overlay::JobFailed { .. }))
            || matches!(
                m.screen,
                Screen::Boot { .. } | Screen::FactoryHold { .. } | Screen::FactoryConfirm { .. } | Screen::Provision(_)
            );
        if !pinned {
            if m.dim == 0 && idle >= t {
                m.dim = 1;
                push(fx, Effect::Backlight(1));
            } else if m.dim == 1 && idle >= t + OFF_AFTER_DIM_MS && !m.machine_moving() && m.connected() {
                m.dim = 2;
                push(fx, Effect::Backlight(0));
            }
        }
    }
    // Job timer for the UI.
    if let (Some(j), Some(start)) = (m.job.as_mut(), m.tracker.start_ms()) {
        j.elapsed_s = (now.saturating_sub(start) / 1000) as u32;
    }
}

fn confirmed(m: &mut Model, what: Confirmable, back: ScreenBack, now: u64, fx: &mut Effects) {
    if what.needs_machine() && (!m.connected() || !what.allowed(m.state())) {
        play(m, fx, Sound::Error);
        go_back(m, back);
        return toast(m, "Not allowed now", now);
    }
    play(m, fx, Sound::Confirm);
    let dash = Screen::Dashboard { page: DashPage::Job };
    match what {
        Confirmable::Home => {
            push(fx, Effect::Send(trunc(jog::HOME)));
            m.screen = dash;
        }
        Confirmable::Unlock => {
            push(fx, Effect::Send(trunc(jog::UNLOCK)));
            m.screen = dash;
        }
        Confirmable::GoToZero => {
            push(fx, Effect::Send(trunc(jog::GO_TO_XY_ZERO)));
            m.screen = dash;
        }
        Confirmable::SoftReset => {
            push(fx, Effect::Realtime(realtime::SOFT_RESET));
            m.screen = dash;
        }
        Confirmable::StartJob { path, .. } => {
            if let Ok(c) = jog::sd_run(&path) {
                push(fx, Effect::Send(c));
            }
            m.screen = dash;
        }
        Confirmable::RunMacro(n) => {
            push(fx, Effect::Send(jog::macro_run(n)));
            m.screen = dash;
        }
        Confirmable::ForgetMachines => {
            m.known = KnownMachines::new();
            m.machines.retain(|x| !x.known || m.current.as_ref().is_some_and(|c| c.same_endpoint(&x.addr)));
            push(fx, Effect::SaveKnown(m.known.clone()));
            m.screen = Screen::Settings { sel: 0 };
            toast(m, "Machines forgotten", now);
        }
        Confirmable::WifiSetup => {
            if m.current.is_some() {
                push(fx, Effect::Disconnect);
                m.current = None;
                m.session = Session::None;
            }
            start_provisioning(m, fx);
        }
        Confirmable::PowerOff => push(fx, Effect::PowerOff),
    }
}

// ---------------------------------------------------------------- flows

fn after_boot(m: &mut Model, fx: &mut Effects) {
    if m.has_creds {
        m.screen = Screen::WifiConnecting;
        push(fx, Effect::ConnectWifi);
    } else {
        start_provisioning(m, fx);
    }
}

fn start_provisioning(m: &mut Model, fx: &mut Effects) {
    m.screen = Screen::Provision(ProvisionStage::Starting);
    m.wifi = Wifi::Ap;
    push(fx, Effect::StartProvisioning);
}

fn start_discovery(m: &mut Model, fx: &mut Effects) {
    m.machines.clear();
    for k in &m.known.list {
        let _ = m.machines.push(Machine { addr: k.clone(), online: false, known: true });
    }
    m.scanning = true;
    m.scan = None;
    m.user_touched_list = false;
    m.screen = Screen::Discovery { sel: 0 };
    push(fx, Effect::StartDiscovery);
}

fn connect(m: &mut Model, addr: MachineAddr, fx: &mut Effects) {
    m.current = Some(addr.clone());
    m.session = Session::Connecting;
    m.have_status = false;
    m.status = MachineStatus::new();
    m.tracker = JobTracker::new();
    m.eta.reset();
    m.job = None;
    m.macros = 0;
    m.screen = Screen::Dashboard { page: DashPage::Job };
    push(fx, Effect::Connect(addr));
}

// ---------------------------------------------------------------- external events

fn external(m: &mut Model, ev: Event, now: u64, fx: &mut Effects) {
    match ev {
        Event::Boot { settings, has_creds, known, factory_hold } => {
            m.settings = settings;
            m.has_creds = has_creds;
            m.known = known;
            m.last_input = now;
            push(fx, Effect::Backlight(m.settings.brightness));
            push(fx, Effect::SetRotation(m.settings.rotation));
            m.screen = if factory_hold { Screen::FactoryHold { since: now } } else { Screen::Boot { since: now } };
        }
        Event::WifiConnecting { attempt } => m.wifi = Wifi::Connecting { attempt },
        Event::WifiConnected { ip, rssi } => {
            m.wifi = Wifi::Connected { ip, rssi };
            m.wifi_fails = 0;
            if matches!(m.screen, Screen::WifiConnecting) {
                start_discovery(m, fx);
            }
        }
        Event::WifiRssi(r) => {
            if let Wifi::Connected { rssi, .. } = &mut m.wifi {
                *rssi = r;
            }
        }
        Event::WifiFailed { attempts } => {
            m.wifi = Wifi::Failed { attempts };
            m.wifi_fails = attempts;
            if attempts >= WIFI_MAX_FAILS && matches!(m.screen, Screen::WifiConnecting) {
                start_provisioning(m, fx);
            }
        }
        Event::WifiLost => {
            m.wifi = Wifi::Connecting { attempt: 0 };
            if m.current.is_some() {
                m.session = Session::Lost;
            }
        }
        Event::ApStarted { ssid, password } => {
            m.screen = Screen::Provision(ProvisionStage::WaitJoin { ssid, password });
        }
        Event::ApClientJoined => {
            if let Screen::Provision(ProvisionStage::WaitJoin { ssid, .. }) = &m.screen {
                m.screen = Screen::Provision(ProvisionStage::Joined { ssid: ssid.clone() });
            }
        }
        Event::ProvisionTesting { ssid } => m.screen = Screen::Provision(ProvisionStage::Testing { target: ssid }),
        Event::ProvisionResult { creds, device_name, hosts } => match creds {
            Some(c) => {
                m.has_creds = true;
                push(fx, Effect::SaveWifi(c));
                if !device_name.is_empty() && device_name != m.settings.device_name {
                    m.settings.device_name = device_name;
                    push(fx, Effect::SaveSettings(m.settings.clone()));
                }
                if !hosts.is_empty() {
                    for h in hosts.iter().rev() {
                        m.known.touch(h);
                    }
                    push(fx, Effect::SaveKnown(m.known.clone()));
                }
                push(fx, Effect::StopProvisioning);
                play(m, fx, Sound::Confirm);
                m.wifi_fails = 0;
                m.screen = Screen::WifiConnecting;
                push(fx, Effect::ConnectWifi);
            }
            None => {
                let t = match &m.screen {
                    Screen::Provision(ProvisionStage::Testing { target }) => target.clone(),
                    _ => String::new(),
                };
                play(m, fx, Sound::Error);
                m.screen = Screen::Provision(ProvisionStage::Failed { target: t });
            }
        },
        Event::DiscoveryProgress { scanned, total } => m.scan = Some((scanned, total)),
        Event::MachineFound(a) => {
            if let Some(x) = m.machines.iter_mut().find(|x| x.addr.same_endpoint(&a)) {
                x.addr = a;
                x.online = true;
            } else {
                let _ = m.machines.push(Machine { addr: a, online: true, known: false });
            }
        }
        Event::MachineProbe { ip, online } => {
            for x in m.machines.iter_mut().filter(|x| x.addr.ip == ip) {
                x.online = online;
            }
        }
        Event::DiscoveryDone => {
            m.scanning = false;
            if let Screen::Discovery { .. } = m.screen {
                let mut online = m.machines.iter().filter(|x| x.online);
                let first = online.next().map(|x| x.addr.clone());
                let more = online.next().is_some();
                match (first, more) {
                    (None, _) => m.screen = Screen::NoMachines { sel: 0 },
                    (Some(a), false) if !m.user_touched_list => connect(m, a, fx),
                    _ => {}
                }
            }
        }
        Event::SessionConnected { version, name } => {
            m.session = Session::Connected;
            m.tracker.on_reconnect();
            if let Some(cur) = m.current.as_mut() {
                cur.version = version;
                if !name.is_empty() {
                    cur.name = name;
                }
                m.known.touch(cur);
                push(fx, Effect::SaveKnown(m.known.clone()));
            }
        }
        Event::SessionBusy => {
            m.session = Session::Busy;
            play(m, fx, Sound::Error);
        }
        Event::SessionLost => {
            if m.current.is_some() {
                m.session = Session::Lost;
                m.have_status = false;
                // Any jog in flight is the controller's problem now; we never
                // resend motion after reconnecting. Leave jog/confirm screens.
                if matches!(m.screen, Screen::Jog { .. } | Screen::Confirm { .. }) {
                    m.screen = Screen::Dashboard { page: DashPage::Job };
                }
                play(m, fx, Sound::Error);
            }
        }
        Event::Status(st) => on_status(m, st, now, fx),
        Event::Alarm(code) => {
            m.tracker.on_alarm(code);
            m.overlay = Some(Overlay::Alarm(code));
            play(m, fx, Sound::Alarm);
            push(fx, Effect::Led(3));
            wake(m, now, fx);
        }
        Event::Error(code) => {
            m.tracker.on_error(code);
            if !matches!(m.overlay, Some(Overlay::Alarm(_))) {
                m.overlay = Some(Overlay::Error(code));
            }
            play(m, fx, Sound::Error);
        }
        Event::Msg(t) => m.last_msg = Some(t),
        Event::FileListing { path, offset, total, entries } => {
            if let Screen::Files { path: p, .. } = &m.screen
                && *p == path
            {
                m.screen = Screen::Files { path, offset, total, sel: 0, loading: false, entries };
            }
        }
        Event::FileListError => {
            if let Screen::Files { path, offset, total, sel, .. } = m.screen.clone() {
                m.screen = Screen::Files { path, offset, total, sel, loading: false, entries: Vec::new() };
                toast(m, "List failed", now);
            }
        }
        Event::MacrosAvailable(n) => m.macros = n,
        Event::Battery { percent, charging } => m.battery = Some((percent, charging)),
        Event::Tilt { x, y } => {
            if let Screen::Jog { sel, step, feed, tilt_armed: true, .. } = m.screen {
                if !jog_allowed(m) {
                    return;
                }
                // Dead zone ±8°, then speed proportional to tilt (max 2000 mm/min).
                let f = |d: i8| -> f32 {
                    let a = d.unsigned_abs() as f32;
                    if a < 8.0 { 0.0 } else { (a - 8.0).min(30.0) / 30.0 * d.signum() as f32 }
                };
                let (fx_, fy) = (f(x), f(-y));
                if fx_ == 0.0 && fy == 0.0 {
                    return;
                }
                let feed_mm_min = 2000.0 * fx_.abs().max(fy.abs());
                // Distance for ~150 ms of motion keeps the planner shallow.
                let dist = feed_mm_min / 60.0 * 0.15;
                let norm = fx_.abs().max(fy.abs()); // max-norm: no libm needed
                if let Ok(cmd) = jog::jog_xy(dist * fx_ / norm, dist * fy / norm, feed_mm_min.max(60.0) as u32)
                    && jog::check_manual(&cmd).is_ok()
                {
                    push(fx, Effect::Send(cmd));
                    m.screen = Screen::Jog { sel, step, feed, last_jog: Some(now), tilt_armed: true };
                }
            }
        }
        Event::Rotated { flipped } => m.flipped = flipped,
        Event::Input(..) | Event::Tick => {}
    }
}

fn on_status(m: &mut Model, st: MachineStatus, now: u64, fx: &mut Effects) {
    if m.session != Session::Connected {
        m.session = Session::Connected;
    }
    let prev = m.status.state;
    m.status = st;
    m.have_status = true;
    let pct = m.status.sd.as_ref().and_then(|s| s.percent);
    if let Some(ev) = m.tracker.on_status(now, &m.status) {
        match ev {
            JobEvent::Started { file, .. } => {
                m.eta.reset();
                m.job = Some(JobView { file, percent: pct.unwrap_or(0.0), elapsed_s: 0, estimate: None });
            }
            JobEvent::Done { file, elapsed_ms } => {
                m.job = None;
                m.overlay = Some(Overlay::JobDone { file, secs: (elapsed_ms / 1000) as u32 });
                let t = m.settings.tune;
                play(m, fx, Sound::Done(t));
                push(fx, Effect::Led(5));
                wake(m, now, fx);
            }
            JobEvent::Failed { file, reason, .. } => {
                m.job = None;
                if !matches!(m.overlay, Some(Overlay::Alarm(_))) {
                    m.overlay = Some(Overlay::JobFailed { file, reason });
                }
                play(m, fx, Sound::Error);
                push(fx, Effect::Led(2));
                wake(m, now, fx);
            }
        }
    }
    if m.tracker.running() {
        m.eta.update(now, pct, m.status.state);
        if let Some(j) = m.job.as_mut() {
            if let Some(f) = m.tracker.file()
                && j.file.as_str() != f
            {
                j.file = trunc(f);
            }
            if let Some(p) = pct {
                j.percent = p;
            }
            j.estimate = Some(m.eta.estimate());
        }
    }
    // Entering Alarm without an ALARM: line (e.g. connected to an alarmed machine).
    if prev != State::Alarm && m.status.state == State::Alarm && m.overlay.is_none() && prev != State::Unknown {
        m.overlay = Some(Overlay::Alarm(0));
    }
}

/// Display name for a machine.
pub fn machine_label(a: &MachineAddr) -> Name {
    use core::fmt::Write;
    if !a.name.is_empty() {
        return trunc(&a.name);
    }
    let mut s = Name::new();
    let _ = write!(s, "{}.{}.{}.{}", a.ip[0], a.ip[1], a.ip[2], a.ip[3]);
    s
}

#[cfg(test)]
mod tests;
