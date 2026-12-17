//! Render every screen into PNGs: `cargo run -p ui --example snapshots -- <outdir>`.

use app::{records::*, *};
use fluidnc_proto::{
    files::FileEntry,
    status::{MachineStatus, parse},
    trunc,
};
use ui::{
    SysInfo,
    fb::{FULL, FrameBuffer},
    render,
    theme::{H, W},
};

fn save(fb: &FrameBuffer<FULL>, path: &std::path::Path) {
    let mut rgb = Vec::with_capacity((W * H * 3) as usize);
    for p in fb.px.iter() {
        let r = ((p >> 11) & 0x1F) as u8;
        let g = ((p >> 5) & 0x3F) as u8;
        let b = (p & 0x1F) as u8;
        rgb.extend([(r << 3) | (r >> 2), (g << 2) | (g >> 4), (b << 3) | (b >> 2)]);
    }
    let f = std::fs::File::create(path).unwrap();
    let mut e = png::Encoder::new(std::io::BufWriter::new(f), W as u32, H as u32);
    e.set_color(png::ColorType::Rgb);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(&rgb).unwrap();
}

fn status(m: &mut Model, line: &str) {
    let mut s = m.status.clone();
    s.update(&parse(line).unwrap());
    m.status = s;
    m.have_status = true;
}

fn main() {
    let out = std::path::PathBuf::from(std::env::args().nth(1).unwrap_or("target/snapshots".into()));
    std::fs::create_dir_all(&out).unwrap();
    let sys =
        SysInfo { version: "v0.1.0", mac: [0x02, 0x00, 0x00, 0x00, 0x1a, 0x2b], heap_free: 61_000, heap_min: 48_000 };
    let mut fb: FrameBuffer<FULL> = FrameBuffer::new();
    let mut base = Model::new();
    base.wifi = Wifi::Connected { ip: [192, 168, 1, 120], rssi: -58 };
    base.battery = Some((72, false));
    let mut laser = MachineAddr::new([192, 168, 1, 50]);
    laser.name = trunc("CO2 Laser 400");
    laser.version = trunc("v4.1.1");

    let mut shots: Vec<(&str, Model, u64)> = Vec::new();
    let mut m = base.clone();
    m.screen = Screen::Boot { since: 0 };
    shots.push(("01_boot", m.clone(), 1_700));
    m.screen = Screen::FactoryHold { since: 0 };
    shots.push(("02_factory_hold", m.clone(), 3_100));
    m.screen = Screen::FactoryConfirm { released: true, deadline: 0 };
    shots.push(("03_factory_confirm", m.clone(), 0));
    m.screen =
        Screen::Provision(ProvisionStage::WaitJoin { ssid: trunc("FluidPendant-1A2B"), password: trunc("k3x9pq2m") });
    shots.push(("04_provision_qr", m.clone(), 0));
    m.screen = Screen::Provision(ProvisionStage::Joined { ssid: trunc("FluidPendant-1A2B") });
    shots.push(("05_provision_url", m.clone(), 0));
    m.screen = Screen::WifiConnecting;
    shots.push(("06_wifi", m.clone(), 400));
    m.screen = Screen::Discovery { sel: 1 };
    m.scanning = true;
    m.scan = Some((97, 254));
    m.machines.push(Machine { addr: laser.clone(), online: true, known: true }).unwrap();
    let mut other = MachineAddr::new([192, 168, 1, 77]);
    other.version = trunc("v3.7.8");
    m.machines.push(Machine { addr: other, online: true, known: false }).unwrap();
    m.machines.push(Machine { addr: MachineAddr::new([192, 168, 1, 9]), online: false, known: true }).unwrap();
    shots.push(("07_discovery", m.clone(), 700));

    let mut c = base.clone();
    c.current = Some(laser.clone());
    c.session = Session::Connected;
    status(
        &mut c,
        "<Run|MPos:120.512,80.250,0.000|FS:3000,450|WCO:-10,-5,0|Ov:100,100,100|A:S|SD:45.20,/sd/jobs/logo_engrave.gcode>",
    );
    c.job = Some(JobView {
        file: trunc("/jobs/logo_engrave.gcode"),
        percent: 45.2,
        elapsed_s: 754,
        estimate: Some(fluidnc_proto::eta::Estimate::Remaining(915)),
    });
    c.screen = Screen::Dashboard { page: DashPage::Job };
    shots.push(("10_dash_job", c.clone(), 0));
    c.screen = Screen::Dashboard { page: DashPage::Position };
    shots.push(("11_dash_pos", c.clone(), 0));
    status(&mut c, "<Hold:0|MPos:120.512,80.250,0.000|FS:0,0|Ov:120,50,80|SD:45.20,/sd/jobs/logo_engrave.gcode>");
    c.screen = Screen::Dashboard { page: DashPage::Overrides };
    shots.push(("12_dash_ov", c.clone(), 0));
    let mut idle = c.clone();
    status(&mut idle, "<Idle|MPos:0,0,0|FS:0,0>");
    idle.job = None;
    idle.screen = Screen::Dashboard { page: DashPage::Job };
    shots.push(("13_dash_idle", idle.clone(), 0));
    let mut lost = idle.clone();
    lost.session = Session::Lost;
    shots.push(("14_dash_lost", lost, 0));
    idle.screen = Screen::Menu { sel: 4 };
    shots.push(("20_menu", idle.clone(), 0));
    idle.screen = Screen::Confirm { what: Confirmable::Home, hold_since: Some(0), deadline: 0, back: ScreenBack::Menu };
    shots.push(("21_confirm_home", idle.clone(), 900));
    let entries: heapless::Vec<FileEntry, PAGE> = [
        ("jobs", None),
        ("logo_engrave.gcode", Some(182_340)),
        ("test square.nc", Some(2048)),
        ("big_cut.gcode", Some(5_400_000)),
    ]
    .iter()
    .map(|(n, s)| FileEntry { name: trunc(n), size: *s })
    .collect();
    idle.screen = Screen::Files { path: trunc("/"), offset: 0, total: 4, sel: 1, loading: false, entries };
    shots.push(("22_files", idle.clone(), 0));
    idle.screen = Screen::Confirm {
        what: Confirmable::StartJob { path: trunc("/logo_engrave.gcode"), size: 182_340 },
        hold_since: None,
        deadline: 0,
        back: ScreenBack::Files,
    };
    shots.push(("23_start_job", idle.clone(), 0));
    idle.screen = Screen::Jog { sel: 2, step: 2, feed: 2, last_jog: Some(0), tilt_armed: false };
    shots.push(("24_jog", idle.clone(), 0));
    idle.screen = Screen::Overrides { sel: 0 };
    shots.push(("25_overrides", idle.clone(), 0));
    idle.screen = Screen::Settings { sel: 4 };
    shots.push(("26_settings", idle.clone(), 0));
    idle.screen = Screen::About;
    shots.push(("27_about", idle.clone(), 0));
    let mut ov = idle.clone();
    ov.screen = Screen::Dashboard { page: DashPage::Job };
    ov.overlay = Some(Overlay::Alarm(2));
    status(&mut ov, "<Alarm|MPos:0,0,0|FS:0,0>");
    shots.push(("30_alarm", ov.clone(), 0));
    ov.overlay = Some(Overlay::JobDone { file: trunc("/sd/jobs/logo_engrave.gcode"), secs: 1689 });
    shots.push(("31_job_done", ov.clone(), 0));
    ov.overlay = Some(Overlay::PowerOffPrompt { hold_since: Some(0) });
    shots.push(("32_power_off", ov.clone(), 700));
    ov.overlay = Some(Overlay::Error(9));
    shots.push(("33_error", ov.clone(), 700));

    let _ = MachineStatus::new();
    for (name, m, now) in shots {
        render(&mut fb, &m, &sys, now);
        save(&fb, &out.join(format!("{name}.png")));
    }
    println!("wrote {}", out.display());
}
