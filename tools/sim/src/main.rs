//! Host simulator: the real `app` state machine + `session` core + `ui`
//! renderer, talking TCP to `tools/fake-fluidnc` (or a real controller).
//!
//! sim [--host 127.0.0.1:2424] [--keys "w3000 a w500 b s"] [--out target/sim] [--seconds N]
//!
//! Keys: a/b/p short, A/B/P long, H hold A 2.5 s, s screenshot, wNNN wait ms.
//! Every command line and realtime byte sent is printed.

use std::{
    io::{Read, Write},
    net::TcpStream,
    time::{Duration, Instant},
};

use app::{Button, Effect, Event, Model, Press, records::*};
use session::{Core, Out};
use ui::{
    SysInfo,
    fb::{FULL, FrameBuffer},
    theme::{H, W},
};

fn save(fb: &FrameBuffer<FULL>, path: &std::path::Path) {
    let mut rgb = Vec::with_capacity((W * H * 3) as usize);
    for p in fb.px.iter() {
        let (r, g, b) = (((p >> 11) & 0x1F) as u8, ((p >> 5) & 0x3F) as u8, (p & 0x1F) as u8);
        rgb.extend([(r << 3) | (r >> 2), (g << 2) | (g >> 4), (b << 3) | (b >> 2)]);
    }
    let f = std::fs::File::create(path).unwrap();
    let mut e = png::Encoder::new(std::io::BufWriter::new(f), W as u32, H as u32);
    e.set_color(png::ColorType::Rgb);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(&rgb).unwrap();
}

struct Sim {
    m: Model,
    core: Core,
    sock: Option<TcpStream>,
    host: String,
    t0: Instant,
    pending: Vec<Event>,
}

impl Sim {
    fn now(&self) -> u64 {
        self.t0.elapsed().as_millis() as u64
    }

    fn write(&mut self, data: &[u8]) {
        if let Some(s) = self.sock.as_mut() {
            let _ = s.write_all(data);
        }
    }

    fn session_out(&mut self, outs: Vec<Out>) {
        for o in outs {
            match o {
                Out::Write(w) => {
                    if w.as_str() != "?" {
                        println!("  -> {:?}", w.as_str());
                    }
                    self.write(w.as_bytes());
                }
                Out::Event(e) => self.pending.push(e),
                Out::Close => {
                    println!("  session: close ({:?})", self.core.close_reason);
                    self.sock = None;
                    self.pending.push(Event::SessionLost);
                }
            }
        }
    }

    fn event(&mut self, e: Event) {
        let now = self.now();
        let fx = app::update(&mut self.m, e, now);
        for f in fx {
            match f {
                Effect::Connect(a) => {
                    println!("  effect: connect {:?}:{}", a.ip, a.telnet_port);
                    match TcpStream::connect(&self.host) {
                        Ok(s) => {
                            s.set_nonblocking(true).unwrap();
                            self.sock = Some(s);
                            let mut outs = vec![];
                            self.core.on_connect(now, &mut |o| outs.push(o));
                            self.session_out(outs);
                        }
                        Err(e) => {
                            println!("  connect failed: {e}");
                            self.pending.push(Event::SessionLost);
                        }
                    }
                }
                Effect::Disconnect => self.sock = None,
                Effect::Realtime(b) => {
                    println!("  -> realtime 0x{b:02X}");
                    self.write(&[b]);
                }
                Effect::Send(l) => {
                    let mut outs = vec![];
                    self.core.send_line(&l, now, &mut |o| outs.push(o));
                    self.session_out(outs);
                }
                Effect::ListFiles { path, offset } => {
                    let mut outs = vec![];
                    self.core.list(&path, offset, now, &mut |o| outs.push(o));
                    self.session_out(outs);
                }
                Effect::StartDiscovery => {
                    // Pretend discovery found the fake controller.
                    let (ip, port) = parse_ip_port(&self.host.replace("localhost", "127.0.0.1"), 23).unwrap();
                    let mut a = MachineAddr::new(ip);
                    a.telnet_port = port;
                    a.name = "fake".try_into().unwrap();
                    self.pending.push(Event::MachineFound(a));
                    self.pending.push(Event::DiscoveryDone);
                }
                Effect::ConnectWifi => self.pending.push(Event::WifiConnected { ip: [10, 0, 0, 2], rssi: -55 }),
                Effect::Play(s) => println!("  sound: {s:?}"),
                Effect::Led(n) => println!("  led x{n}"),
                Effect::PowerOff => println!("  POWER OFF"),
                Effect::FactoryReset => println!("  FACTORY RESET"),
                _ => {}
            }
        }
    }

    fn pump(&mut self) {
        let mut buf = [0u8; 1024];
        let mut got = vec![];
        if let Some(s) = self.sock.as_mut() {
            loop {
                match s.read(&mut buf) {
                    Ok(0) => {
                        got.push(None);
                        break;
                    }
                    Ok(n) => got.push(Some(buf[..n].to_vec())),
                    Err(_) => break,
                }
            }
        }
        let now = self.now();
        for g in got {
            match g {
                Some(d) => {
                    let mut outs = vec![];
                    self.core.on_bytes(&d, now, &mut |o| outs.push(o));
                    self.session_out(outs);
                }
                None => {
                    let busy = self.core.refused(now);
                    println!("  socket closed (busy={busy})");
                    self.sock = None;
                    self.pending.push(if busy { Event::SessionBusy } else { Event::SessionLost });
                }
            }
        }
        if self.sock.is_some() {
            let mut outs = vec![];
            self.core.tick(now, &mut |o| outs.push(o));
            self.session_out(outs);
        }
        while !self.pending.is_empty() {
            let e = self.pending.remove(0);
            self.event(e);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let arg = |k: &str, d: &str| args.iter().position(|a| a == k).map(|i| args[i + 1].clone()).unwrap_or(d.into());
    let host = arg("--host", "127.0.0.1:2424");
    let keys = arg("--keys", "");
    let out = std::path::PathBuf::from(arg("--out", "target/sim"));
    let seconds: u64 = arg("--seconds", "0").parse().unwrap();
    std::fs::create_dir_all(&out).unwrap();
    let mut sim = Sim { m: Model::new(), core: Core::new(), sock: None, host, t0: Instant::now(), pending: vec![] };
    sim.event(Event::Boot {
        settings: Settings::default(),
        has_creds: true,
        known: KnownMachines::new(),
        factory_hold: false,
    });
    let sys = SysInfo { version: "sim", mac: [2, 0, 0, 0, 0, 1], heap_free: 0, heap_min: 0 };
    let mut fb: FrameBuffer<FULL> = FrameBuffer::new();
    let mut keys: Vec<String> = keys.split_whitespace().map(String::from).collect();
    keys.reverse();
    let mut next_key = Instant::now() + Duration::from_millis(300);
    let mut last_tick = Instant::now();
    let mut shot = 0;
    let mut last_screen = String::new();
    loop {
        sim.pump();
        if last_tick.elapsed() >= Duration::from_millis(100) {
            last_tick = Instant::now();
            sim.event(Event::Tick);
        }
        let scr = format!("{:?}", std::mem::discriminant(&sim.m.screen));
        if scr != last_screen {
            println!(
                "[{:6} ms] screen: {}",
                sim.now(),
                format!("{:?}", sim.m.screen).chars().take(110).collect::<String>()
            );
            last_screen = scr;
        }
        if Instant::now() >= next_key {
            match keys.pop() {
                None if seconds == 0 => break,
                None => {}
                Some(k) => {
                    next_key = Instant::now() + Duration::from_millis(250);
                    if let Some(ms) = k.strip_prefix('w').and_then(|n| n.parse::<u64>().ok()) {
                        next_key = Instant::now() + Duration::from_millis(ms);
                    } else {
                        println!("[{:6} ms] key {k}", sim.now());
                        let press = |sim: &mut Sim, b: Button, hold: u64| {
                            sim.event(Event::Input(b, Press::Down));
                            let long = if b == Button::Pwr { 2000 } else { 700 };
                            let t = Instant::now();
                            let mut sent_long = false;
                            while t.elapsed() < Duration::from_millis(hold) {
                                sim.pump();
                                if last_tick.elapsed() >= Duration::from_millis(100) {
                                    sim.event(Event::Tick);
                                }
                                if !sent_long && t.elapsed() >= Duration::from_millis(long) {
                                    sim.event(Event::Input(b, Press::Long));
                                    sent_long = true;
                                }
                                std::thread::sleep(Duration::from_millis(20));
                            }
                            if !sent_long {
                                sim.event(Event::Input(b, Press::Short));
                            }
                            sim.event(Event::Input(b, Press::Up));
                        };
                        match k.as_str() {
                            "a" => press(&mut sim, Button::A, 80),
                            "b" => press(&mut sim, Button::B, 80),
                            "p" => press(&mut sim, Button::Pwr, 80),
                            "A" => press(&mut sim, Button::A, 900),
                            "B" => press(&mut sim, Button::B, 900),
                            "P" => press(&mut sim, Button::Pwr, 2200),
                            "H" => press(&mut sim, Button::A, 2600),
                            "s" => {
                                shot += 1;
                                ui::render(&mut fb, &sim.m, &sys, sim.now());
                                let p = out.join(format!("sim_{shot:02}.png"));
                                save(&fb, &p);
                                println!("[{:6} ms] screenshot {}", sim.now(), p.display());
                            }
                            other => println!("unknown key {other}"),
                        }
                    }
                }
            }
        }
        if seconds > 0 && sim.now() > seconds * 1000 {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
