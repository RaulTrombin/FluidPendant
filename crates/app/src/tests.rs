extern crate std;
use super::*;
use fluidnc_proto::status::parse;
use std::vec::Vec as SVec;

struct H {
    m: Model,
    t: u64,
}

impl H {
    fn new() -> Self {
        H { m: Model::new(), t: 0 }
    }
    fn ev(&mut self, e: Event) -> SVec<Effect> {
        update(&mut self.m, e, self.t).into_iter().collect()
    }
    fn at(&mut self, dt: u64, e: Event) -> SVec<Effect> {
        self.t += dt;
        self.ev(e)
    }
    fn press(&mut self, b: Button, p: Press) -> SVec<Effect> {
        self.at(10, Event::Input(b, p))
    }
    fn short(&mut self, b: Button) -> SVec<Effect> {
        self.press(b, Press::Down);
        self.press(b, Press::Short)
    }
    fn long_b(&mut self) -> SVec<Effect> {
        self.press(Button::B, Press::Down);
        self.press(Button::B, Press::Long)
    }
    /// Advance time with ticks every 100 ms, collecting effects.
    fn run(&mut self, ms: u64) -> SVec<Effect> {
        let mut out = SVec::new();
        for _ in 0..ms / 100 {
            out.extend(self.at(100, Event::Tick));
        }
        out
    }
    fn status(&mut self, line: &str) -> SVec<Effect> {
        let mut s = self.m.status.clone();
        s.update(&parse(line).unwrap());
        self.at(250, Event::Status(s))
    }
    /// Boot with creds, Wi-Fi up, one machine found and connected, Idle.
    fn connected() -> Self {
        let mut h = H::new();
        h.ev(Event::Boot {
            settings: Settings::default(),
            has_creds: true,
            known: KnownMachines::new(),
            factory_hold: false,
        });
        h.run(BOOT_ANIM_MS);
        h.ev(Event::WifiConnected { ip: [192, 168, 1, 9], rssi: -60 });
        h.ev(Event::MachineFound(MachineAddr::new([192, 168, 1, 50])));
        let fx = h.ev(Event::DiscoveryDone);
        assert!(fx.iter().any(|e| matches!(e, Effect::Connect(_))));
        h.ev(Event::SessionConnected { version: trunc("v4.1.1"), name: trunc("Laser") });
        h.status("<Idle|MPos:0,0,0|FS:0,0>");
        h
    }
}

fn has(fx: &[Effect], e: &Effect) -> bool {
    fx.contains(e)
}

fn sends(fx: &[Effect]) -> SVec<std::string::String> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Send(s) => Some(std::string::String::from(s.as_str())),
            _ => None,
        })
        .collect()
}

const HOLD: Effect = Effect::Realtime(realtime::FEED_HOLD);
const JOG_CANCEL: Effect = Effect::Realtime(realtime::JOG_CANCEL);

// ------------------------------------------------------------ boot / setup

#[test]
fn boot_without_creds_starts_provisioning() {
    let mut h = H::new();
    h.ev(Event::Boot {
        settings: Settings::default(),
        has_creds: false,
        known: KnownMachines::new(),
        factory_hold: false,
    });
    let fx = h.run(BOOT_ANIM_MS);
    assert!(has(&fx, &Effect::StartProvisioning));
    h.ev(Event::ApStarted { ssid: trunc("FluidPendant-1A2B"), password: trunc("k3x9pq2m") });
    assert!(matches!(h.m.screen, Screen::Provision(ProvisionStage::WaitJoin { .. })));
    h.ev(Event::ApClientJoined);
    assert!(matches!(h.m.screen, Screen::Provision(ProvisionStage::Joined { .. })));
    h.ev(Event::ProvisionTesting { ssid: trunc("shop") });
    let fx = h.ev(Event::ProvisionResult { creds: None, device_name: trunc(""), hosts: heapless::Vec::new() });
    assert!(matches!(h.m.screen, Screen::Provision(ProvisionStage::Failed { .. })));
    assert!(!fx.iter().any(|e| matches!(e, Effect::SaveWifi(_))), "never save failed creds");
    let creds = WifiCreds { version: 1, ssid: trunc("shop"), password: trunc("pw"), static_ip: None };
    let mut hosts = heapless::Vec::new();
    hosts.push(MachineAddr::new([10, 0, 0, 7])).unwrap();
    let fx = h.ev(Event::ProvisionResult { creds: Some(creds.clone()), device_name: trunc("shop-pendant"), hosts });
    assert!(has(&fx, &Effect::SaveWifi(creds)));
    assert!(fx.iter().any(|e| matches!(e, Effect::SaveSettings(s) if s.device_name.as_str() == "shop-pendant")));
    assert!(fx.iter().any(|e| matches!(e, Effect::SaveKnown(k) if k.list[0].ip == [10, 0, 0, 7])));
    assert!(has(&fx, &Effect::StopProvisioning));
    assert!(has(&fx, &Effect::ConnectWifi));
}

#[test]
fn wifi_failures_fall_back_to_setup() {
    let mut h = H::new();
    h.ev(Event::Boot {
        settings: Settings::default(),
        has_creds: true,
        known: KnownMachines::new(),
        factory_hold: false,
    });
    h.run(BOOT_ANIM_MS);
    assert_eq!(h.m.screen, Screen::WifiConnecting);
    h.ev(Event::WifiFailed { attempts: 2 });
    assert_eq!(h.m.screen, Screen::WifiConnecting);
    let fx = h.ev(Event::WifiFailed { attempts: 3 });
    assert!(has(&fx, &Effect::StartProvisioning));
}

#[test]
fn factory_reset_full_gesture() {
    let mut h = H::new();
    h.ev(Event::Boot {
        settings: Settings::default(),
        has_creds: true,
        known: KnownMachines::new(),
        factory_hold: true,
    });
    h.run(FACTORY_HOLD_MS);
    assert!(matches!(h.m.screen, Screen::FactoryConfirm { released: false, .. }));
    // B before releasing A does nothing.
    assert!(!has(&h.short(Button::B), &Effect::FactoryReset));
    h.press(Button::A, Press::Up);
    let fx = h.short(Button::B);
    assert!(has(&fx, &Effect::FactoryReset));
}

#[test]
fn factory_reset_released_early_boots_normally() {
    let mut h = H::new();
    h.ev(Event::Boot {
        settings: Settings::default(),
        has_creds: true,
        known: KnownMachines::new(),
        factory_hold: true,
    });
    h.run(2_000);
    let fx = h.press(Button::A, Press::Up);
    assert!(has(&fx, &Effect::ConnectWifi));
    assert!(!fx.contains(&Effect::FactoryReset));
}

#[test]
fn factory_confirm_times_out() {
    let mut h = H::new();
    h.ev(Event::Boot {
        settings: Settings::default(),
        has_creds: true,
        known: KnownMachines::new(),
        factory_hold: true,
    });
    h.run(FACTORY_HOLD_MS);
    h.press(Button::A, Press::Up);
    let fx = h.run(FACTORY_CONFIRM_TIMEOUT_MS + 200);
    assert!(has(&fx, &Effect::ConnectWifi));
    assert!(!has(&h.short(Button::B), &Effect::FactoryReset));
}

// ------------------------------------------------------------ discovery

#[test]
fn discovery_list_and_select() {
    let mut h = H::new();
    h.ev(Event::Boot {
        settings: Settings::default(),
        has_creds: true,
        known: KnownMachines::new(),
        factory_hold: false,
    });
    h.run(BOOT_ANIM_MS);
    h.ev(Event::WifiConnected { ip: [10, 0, 0, 2], rssi: -50 });
    h.ev(Event::MachineFound(MachineAddr::new([10, 0, 0, 5])));
    h.ev(Event::MachineFound(MachineAddr::new([10, 0, 0, 6])));
    let fx = h.ev(Event::DiscoveryDone);
    assert!(!fx.iter().any(|e| matches!(e, Effect::Connect(_))), "two machines: no auto-connect");
    h.short(Button::B);
    let fx = h.short(Button::A);
    assert!(has(&fx, &Effect::Connect(MachineAddr::new([10, 0, 0, 6]))));
}

#[test]
fn discovery_none_offers_rescan_or_setup() {
    let mut h = H::new();
    h.ev(Event::Boot {
        settings: Settings::default(),
        has_creds: true,
        known: KnownMachines::new(),
        factory_hold: false,
    });
    h.run(BOOT_ANIM_MS);
    h.ev(Event::WifiConnected { ip: [10, 0, 0, 2], rssi: -50 });
    h.ev(Event::DiscoveryDone);
    assert!(matches!(h.m.screen, Screen::NoMachines { .. }));
    assert!(has(&h.short(Button::A), &Effect::StartDiscovery));
    h.ev(Event::DiscoveryDone);
    h.short(Button::B);
    assert!(has(&h.short(Button::A), &Effect::StartProvisioning));
}

#[test]
fn connect_saves_known_machine() {
    let h = H::connected();
    assert_eq!(h.m.known.list.len(), 1);
    assert_eq!(h.m.known.list[0].name.as_str(), "Laser");
}

// ------------------------------------------------------------ panic button

#[test]
fn pwr_is_feed_hold_on_every_screen_while_running() {
    let mut h = H::connected();
    h.status("<Run|MPos:1,1,0|FS:3000,500|SD:10.00,/sd/a.nc>");
    // Dashboard, menu, settings, files, dimmed, overlay: always first effect.
    let screens = [
        Screen::Dashboard { page: DashPage::Position },
        Screen::Menu { sel: 3 },
        Screen::Settings { sel: 0 },
        Screen::About,
        Screen::Discovery { sel: 0 },
    ];
    for s in screens {
        h.m.screen = s.clone();
        let fx = h.press(Button::Pwr, Press::Down);
        assert_eq!(fx.first(), Some(&HOLD), "screen {s:?}");
        h.press(Button::Pwr, Press::Short);
        h.press(Button::Pwr, Press::Up);
    }
    // Dimmed: still holds (and wakes).
    h.m.dim = 2;
    let fx = h.press(Button::Pwr, Press::Down);
    assert_eq!(fx.first(), Some(&HOLD));
    // Overlay up: still holds.
    h.m.overlay = Some(Overlay::JobFailed { file: trunc("x"), reason: FailReason::AlarmState });
    let fx = h.press(Button::Pwr, Press::Down);
    assert_eq!(fx.first(), Some(&HOLD));
}

#[test]
fn pwr_while_homing_is_soft_reset_on_every_screen() {
    // FluidNC: "Feedhold ignored while homing; use Reset instead" (seen on a
    // DLC32 with v4.1.1), so PWR must reset, not hold, during homing.
    let mut h = H::connected();
    h.status("<Home|MPos:38.15,402.08,0|FS:1500,0>");
    let screens = [
        Screen::Dashboard { page: DashPage::Job },
        Screen::Menu { sel: 5 },
        Screen::Jog { sel: 0, step: 1, feed: 1, last_jog: None, tilt_armed: false },
        Screen::Settings { sel: 0 },
    ];
    for s in screens {
        h.m.screen = s.clone();
        let fx = h.press(Button::Pwr, Press::Down);
        assert_eq!(fx.first(), Some(&Effect::Realtime(realtime::SOFT_RESET)), "screen {s:?}");
        assert!(!fx.contains(&HOLD), "no feed hold while homing: {s:?}");
        h.press(Button::Pwr, Press::Short);
        h.press(Button::Pwr, Press::Up);
    }
    // Dimmed: still resets.
    h.m.dim = 2;
    let fx = h.press(Button::Pwr, Press::Down);
    assert_eq!(fx.first(), Some(&Effect::Realtime(realtime::SOFT_RESET)));
}

#[test]
fn pwr_in_jog_also_cancels_jog() {
    let mut h = H::connected();
    h.m.screen = Screen::Jog { sel: 0, step: 1, feed: 1, last_jog: None, tilt_armed: false };
    h.short(Button::A); // jog X+
    h.status("<Jog|MPos:0.5,0,0|FS:1000,0>");
    let fx = h.press(Button::Pwr, Press::Down);
    assert_eq!(&fx[..2], &[HOLD, JOG_CANCEL]);
}

#[test]
fn pwr_short_when_idle_dims_not_holds() {
    let mut h = H::connected();
    let mut fx = h.press(Button::Pwr, Press::Down);
    fx.extend(h.press(Button::Pwr, Press::Short));
    assert!(!has(&fx, &HOLD));
    assert!(has(&fx, &Effect::Backlight(1)));
}

#[test]
fn power_off_needs_prompt_and_hold() {
    let mut h = H::connected();
    h.press(Button::Pwr, Press::Down);
    h.press(Button::Pwr, Press::Long);
    assert!(matches!(h.m.overlay, Some(Overlay::PowerOffPrompt { .. })));
    // Tap A: not enough.
    h.short(Button::A);
    assert!(!h.run(3000).contains(&Effect::PowerOff));
    h.press(Button::A, Press::Down);
    assert!(h.run(CONFIRM_HOLD_MS + 100).contains(&Effect::PowerOff));
}

// ------------------------------------------------------------ confirms

fn open_menu_item(h: &mut H, item: MenuItem) {
    h.m.screen = Screen::Menu { sel: MENU.iter().position(|x| *x == item).unwrap() };
    h.short(Button::A);
}

#[test]
fn home_needs_hold_confirm() {
    let mut h = H::connected();
    open_menu_item(&mut h, MenuItem::Home);
    assert!(matches!(h.m.screen, Screen::Confirm { what: Confirmable::Home, .. }));
    // A tap does nothing.
    let fx = h.short(Button::A);
    assert!(sends(&fx).is_empty());
    // Hold A, release early: nothing.
    h.press(Button::A, Press::Down);
    let fx = h.run(1000);
    h.press(Button::A, Press::Up);
    assert!(sends(&fx).is_empty());
    // Full hold: $H.
    h.press(Button::A, Press::Down);
    let fx = h.run(CONFIRM_HOLD_MS + 100);
    assert_eq!(sends(&fx), ["$H"]);
}

#[test]
fn confirm_times_out_and_b_cancels() {
    let mut h = H::connected();
    open_menu_item(&mut h, MenuItem::SoftReset);
    h.run(CONFIRM_TIMEOUT_MS + 100);
    assert!(matches!(h.m.screen, Screen::Menu { .. }));
    open_menu_item(&mut h, MenuItem::GoToZero);
    h.short(Button::B);
    assert!(matches!(h.m.screen, Screen::Menu { .. }));
}

#[test]
fn soft_reset_and_unlock_and_zero() {
    let mut h = H::connected();
    open_menu_item(&mut h, MenuItem::SoftReset);
    h.press(Button::A, Press::Down);
    let fx = h.run(CONFIRM_HOLD_MS + 100);
    assert!(has(&fx, &Effect::Realtime(realtime::SOFT_RESET)));

    h.status("<Alarm|MPos:0,0,0|FS:0,0>");
    h.m.overlay = None;
    open_menu_item(&mut h, MenuItem::Unlock);
    h.press(Button::A, Press::Down);
    assert_eq!(sends(&h.run(CONFIRM_HOLD_MS + 100)), ["$X"]);

    // Go-to-zero is refused in Alarm even after the hold.
    open_menu_item(&mut h, MenuItem::GoToZero);
    h.press(Button::A, Press::Down);
    assert!(sends(&h.run(CONFIRM_HOLD_MS + 100)).is_empty());
    h.status("<Idle|MPos:0,0,0|FS:0,0>");
    open_menu_item(&mut h, MenuItem::GoToZero);
    h.press(Button::A, Press::Down);
    assert_eq!(sends(&h.run(CONFIRM_HOLD_MS + 100)), ["G90 G0 X0 Y0"]);
}

// ------------------------------------------------------------ files / job start

fn listing(h: &mut H, path: &str, entries: &[(&str, Option<u64>)], total: u16, offset: u16) {
    let e = entries.iter().map(|(n, s)| FileEntry { name: trunc(n), size: *s }).collect();
    h.ev(Event::FileListing { path: trunc(path), offset, total, entries: e });
}

#[test]
fn files_browse_and_start_job_with_2s_hold() {
    let mut h = H::connected();
    open_menu_item(&mut h, MenuItem::Files);
    listing(&mut h, "/", &[("jobs", None), ("a.nc", Some(100))], 2, 0);
    // Open the folder.
    let fx = h.short(Button::A);
    assert!(has(&fx, &Effect::ListFiles { path: trunc("/jobs"), offset: 0 }));
    listing(&mut h, "/jobs", &[("b.nc", Some(5))], 1, 0);
    // Long B: up a level.
    let fx = h.long_b();
    assert!(has(&fx, &Effect::ListFiles { path: trunc("/"), offset: 0 }));
    listing(&mut h, "/", &[("jobs", None), ("a.nc", Some(100))], 2, 0);
    h.short(Button::B);
    h.short(Button::A);
    assert!(matches!(h.m.screen, Screen::Confirm { what: Confirmable::StartJob { .. }, .. }));
    h.press(Button::A, Press::Down);
    assert!(sends(&h.run(1_500)).is_empty(), "2 s hold for job start");
    assert_eq!(sends(&h.run(600)), ["$SD/Run=/a.nc"]);
}

#[test]
fn job_start_refused_when_not_idle() {
    let mut h = H::connected();
    open_menu_item(&mut h, MenuItem::Files);
    listing(&mut h, "/", &[("a.nc", Some(100))], 1, 0);
    h.status("<Alarm|MPos:0,0,0|FS:0,0>");
    h.m.overlay = None;
    h.short(Button::A);
    assert!(matches!(h.m.screen, Screen::Files { .. }));
    // State changes during the hold: refused at completion.
    h.status("<Idle|MPos:0,0,0|FS:0,0>");
    h.short(Button::A);
    h.press(Button::A, Press::Down);
    h.run(1000);
    h.status("<Jog|MPos:0,0,0|FS:0,0>");
    assert!(sends(&h.run(1500)).is_empty());
}

#[test]
fn files_paging() {
    let mut h = H::connected();
    open_menu_item(&mut h, MenuItem::Files);
    let page: SVec<(std::string::String, Option<u64>)> = (0..PAGE).map(|i| (std::format!("f{i}"), Some(1))).collect();
    let refs: SVec<(&str, Option<u64>)> = page.iter().map(|(n, s)| (n.as_str(), *s)).collect();
    listing(&mut h, "/", &refs, 20, 0);
    for _ in 0..PAGE - 1 {
        h.short(Button::B);
    }
    let fx = h.short(Button::B);
    assert!(has(&fx, &Effect::ListFiles { path: trunc("/"), offset: PAGE as u16 }));
}

// ------------------------------------------------------------ jog

#[test]
fn jog_sends_and_cancels_after_idle_and_on_leave() {
    let mut h = H::connected();
    open_menu_item(&mut h, MenuItem::Jog);
    let fx = h.short(Button::A);
    assert_eq!(sends(&fx), ["$J=G91 G21 X1.000 F3000"]);
    let fx = h.run(1_100);
    assert!(has(&fx, &JOG_CANCEL), "1 s without input cancels");
    h.short(Button::A);
    let fx = h.long_b();
    assert_eq!(fx.first(), Some(&JOG_CANCEL), "leaving cancels");
}

#[test]
fn jog_step_and_feed_cycle() {
    let mut h = H::connected();
    open_menu_item(&mut h, MenuItem::Jog);
    for _ in 0..6 {
        h.short(Button::B);
    } // Step
    h.short(Button::A); // 1 -> 10 mm
    h.short(Button::B); // Feed
    h.short(Button::A); // 3000 -> 6000
    for _ in 0..2 {
        h.short(Button::B);
    } // Tilt, then wrap to X+
    assert_eq!(sends(&h.short(Button::A)), ["$J=G91 G21 X10.000 F6000"]);
    h.short(Button::B); // X-
    assert_eq!(sends(&h.short(Button::A)), ["$J=G91 G21 X-10.000 F6000"]);
}

#[test]
fn jog_refused_unless_idle_or_jog() {
    let mut h = H::connected();
    open_menu_item(&mut h, MenuItem::Jog);
    h.status("<Run|MPos:0,0,0|FS:0,0|SD:1.00,/sd/a.nc>");
    assert!(sends(&h.short(Button::A)).is_empty());
    h.status("<Alarm|MPos:0,0,0|FS:0,0>");
    h.m.overlay = None;
    assert!(sends(&h.short(Button::A)).is_empty());
}

#[test]
fn tilt_jog_is_dead_man() {
    let mut h = H::connected();
    h.m.settings.tilt_jog = true;
    open_menu_item(&mut h, MenuItem::Jog);
    for _ in 0..8 {
        h.short(Button::B);
    }
    let fx = h.press(Button::A, Press::Down);
    assert!(has(&fx, &Effect::ArmTilt(true)));
    let fx = h.at(50, Event::Tilt { x: 20, y: 0 });
    assert_eq!(sends(&fx).len(), 1);
    assert!(sends(&fx)[0].starts_with("$J=G91 G21 X"));
    // Small tilt: dead zone.
    assert!(sends(&h.at(50, Event::Tilt { x: 3, y: -4 })).is_empty());
    let fx = h.press(Button::A, Press::Up);
    assert_eq!(&fx[..2], &[JOG_CANCEL, Effect::ArmTilt(false)]);
    // Disarmed: tilt is ignored.
    assert!(sends(&h.at(50, Event::Tilt { x: 30, y: 30 })).is_empty());
}

#[test]
fn manual_control_never_sends_spindle_on() {
    // Exhaustively walk every menu/jog/override item with A presses and
    // check no Send ever contains M3/M4/S.
    let mut h = H::connected();
    let mut all = SVec::new();
    for item in MENU {
        for sel in 0..12 {
            h.m.overlay = None;
            h.status("<Idle|MPos:0,0,0|FS:0,0>");
            open_menu_item(&mut h, item);
            match h.m.screen {
                Screen::Jog { .. } => {
                    h.m.screen =
                        Screen::Jog { sel: sel % JOG_ITEMS.len(), step: 3, feed: 3, last_jog: None, tilt_armed: false };
                    all.extend(h.short(Button::A));
                }
                Screen::Overrides { .. } => {
                    h.m.screen = Screen::Overrides { sel: sel % 10 };
                    all.extend(h.short(Button::A));
                }
                Screen::Confirm { .. } => {
                    h.press(Button::A, Press::Down);
                    all.extend(h.run(2_100));
                }
                _ => {}
            }
        }
    }
    for s in sends(&all) {
        assert!(fluidnc_proto::jog::check_manual(&s).is_ok(), "{s}");
        assert!(!s.contains("M3") && !s.contains("M4") && !s.contains('S'), "{s}");
    }
}

// ------------------------------------------------------------ job lifecycle

#[test]
fn job_done_plays_tune_wakes_and_flashes() {
    let mut h = H::connected();
    h.m.settings.tune = 2;
    h.status("<Run|MPos:0,0,0|FS:0,0|SD:0.00,/sd/a.nc>");
    for i in 1..=100 {
        h.status(&std::format!("<Run|MPos:0,0,0|FS:1000,300|SD:{}.00,/sd/a.nc>", i.min(99)));
    }
    assert!(h.m.job.as_ref().is_some_and(|j| matches!(j.estimate, Some(Estimate::Remaining(_)))));
    h.m.dim = 2;
    let fx = h.status("<Idle|MPos:0,0,0|FS:0,0>");
    assert!(has(&fx, &Effect::Play(Sound::Done(2))));
    assert!(has(&fx, &Effect::Led(5)));
    assert!(has(&fx, &Effect::Backlight(h.m.settings.brightness)));
    assert!(matches!(h.m.overlay, Some(Overlay::JobDone { .. })));
    // Banner does not dim away.
    let fx = h.run(120_000);
    assert!(!fx.iter().any(|e| matches!(e, Effect::Backlight(0 | 1))));
}

#[test]
fn muted_job_done_is_silent() {
    let mut h = H::connected();
    h.m.settings.sound = false;
    h.status("<Run|MPos:0,0,0|FS:0,0|SD:50.00,/sd/a.nc>");
    h.status("<Run|MPos:0,0,0|FS:0,0|SD:99.50,/sd/a.nc>");
    let fx = h.status("<Idle|MPos:0,0,0|FS:0,0>");
    assert!(!fx.iter().any(|e| matches!(e, Effect::Play(_))));
    assert!(has(&fx, &Effect::Led(5)));
}

#[test]
fn alarm_during_job_is_failure_with_error_tune() {
    let mut h = H::connected();
    h.status("<Run|MPos:0,0,0|FS:0,0|SD:30.00,/sd/a.nc>");
    let fx = h.at(10, Event::Alarm(2));
    assert!(has(&fx, &Effect::Play(Sound::Alarm)));
    assert!(matches!(h.m.overlay, Some(Overlay::Alarm(2))));
    let fx = h.status("<Alarm|MPos:0,0,0|FS:0,0>");
    assert!(has(&fx, &Effect::Play(Sound::Error)));
    assert!(!fx.iter().any(|e| matches!(e, Effect::Play(Sound::Done(_)))));
}

#[test]
fn disconnect_shows_lost_and_never_resends() {
    let mut h = H::connected();
    open_menu_item(&mut h, MenuItem::Jog);
    h.short(Button::A);
    let fx = h.at(100, Event::SessionLost);
    assert!(sends(&fx).is_empty());
    assert_eq!(h.m.session, Session::Lost);
    assert!(matches!(h.m.screen, Screen::Dashboard { .. }));
    let fx = h.at(3000, Event::SessionConnected { version: trunc("v4.1.1"), name: trunc("") });
    assert!(sends(&fx).is_empty(), "nothing resent after reconnect");
    assert!(!h.m.machine_moving());
}

#[test]
fn dims_then_turns_off_and_any_key_wakes_without_acting() {
    let mut h = H::connected();
    let fx = h.run(31_000);
    assert!(has(&fx, &Effect::Backlight(1)));
    let fx = h.run(OFF_AFTER_DIM_MS);
    assert!(has(&fx, &Effect::Backlight(0)));
    // A wakes but does not open the menu.
    let mut fx = h.press(Button::A, Press::Down);
    fx.extend(h.press(Button::A, Press::Short));
    fx.extend(h.press(Button::A, Press::Up));
    assert!(has(&fx, &Effect::Backlight(h.m.settings.brightness)));
    assert!(matches!(h.m.screen, Screen::Dashboard { .. }), "the waking press must not act");
    // The next press acts normally.
    h.short(Button::A);
    assert!(matches!(h.m.screen, Screen::Menu { .. }));
}

#[test]
fn settings_change_persists() {
    let mut h = H::connected();
    open_menu_item(&mut h, MenuItem::Settings);
    let fx = h.short(Button::A); // brightness 4 -> 5
    assert!(has(&fx, &Effect::Backlight(5)));
    assert!(fx.iter().any(|e| matches!(e, Effect::SaveSettings(s) if s.brightness == 5)));
    h.short(Button::B);
    h.short(Button::B);
    let fx = h.short(Button::A); // sound off
    assert!(fx.iter().any(|e| matches!(e, Effect::SaveSettings(s) if !s.sound)));
}

#[test]
fn dashboard_pages_and_back_to_list() {
    let mut h = H::connected();
    h.short(Button::B);
    assert_eq!(h.m.screen, Screen::Dashboard { page: DashPage::Position });
    h.short(Button::B);
    h.short(Button::B);
    assert_eq!(h.m.screen, Screen::Dashboard { page: DashPage::Job });
    let fx = h.long_b();
    assert!(has(&fx, &Effect::Disconnect));
    assert!(has(&fx, &Effect::StartDiscovery));
    assert_eq!(h.m.machines.len(), 1, "known machine listed immediately");
}

#[test]
fn macros_listed_from_bitmask() {
    let mut h = H::connected();
    h.ev(Event::MacrosAvailable(0b1010));
    open_menu_item(&mut h, MenuItem::Macros);
    assert!(matches!(h.m.screen, Screen::Macros { .. }));
    h.short(Button::B); // second configured macro = macro3
    h.short(Button::A);
    assert!(matches!(h.m.screen, Screen::Confirm { what: Confirmable::RunMacro(3), .. }));
    h.press(Button::A, Press::Down);
    assert_eq!(sends(&h.run(CONFIRM_HOLD_MS + 100)), ["$Macros/Run=3"]);
}

#[test]
fn setup_screen_never_dims() {
    let mut h = H::new();
    h.ev(Event::Boot {
        settings: Settings::default(),
        has_creds: false,
        known: KnownMachines::new(),
        factory_hold: false,
    });
    h.run(BOOT_ANIM_MS);
    h.ev(Event::ApStarted { ssid: trunc("FluidPendant-1A2B"), password: trunc("k3x9pq2m") });
    let fx = h.run(300_000);
    assert!(!fx.iter().any(|e| matches!(e, Effect::Backlight(0 | 1))), "QR screen must stay lit");
}

#[test]
fn power_off_from_menu_mid_job_sends_nothing_to_machine() {
    let mut h = H::connected();
    h.status("<Run|MPos:1,1,0|FS:3000,500|SD:20.00,/sd/a.nc>");
    let mut fx = h.short(Button::A); // menu
    open_menu_item(&mut h, MenuItem::PowerOff);
    assert!(matches!(h.m.overlay, Some(Overlay::PowerOffPrompt { .. })));
    fx.extend(h.press(Button::A, Press::Down));
    fx.extend(h.run(CONFIRM_HOLD_MS + 100));
    assert!(fx.contains(&Effect::PowerOff));
    assert!(
        !fx.iter().any(|e| matches!(e, Effect::Realtime(_) | Effect::Send(_) | Effect::Disconnect)),
        "powering off must not touch the running job: {fx:?}"
    );
}

#[test]
fn menu_back_targets_follow_menu_order() {
    assert_eq!(MENU[menu_index(MenuItem::Settings)], MenuItem::Settings);
    assert_eq!(MENU[menu_index(MenuItem::Jog)], MenuItem::Jog);
    assert!(menu_index(MenuItem::PowerOff) <= 2, "power off sits near the top");
}
