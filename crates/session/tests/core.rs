use app::Event;
use session::{CloseReason, Core, Out};

struct T {
    c: Core,
    now: u64,
    writes: Vec<String>,
    events: Vec<Event>,
    closed: bool,
}

impl T {
    fn new() -> Self {
        let mut t = T { c: Core::new(), now: 1000, writes: vec![], events: vec![], closed: false };
        let mut outs = vec![];
        t.c.on_connect(t.now, &mut |o| outs.push(o));
        t.take(outs);
        t
    }
    fn take(&mut self, outs: Vec<Out>) {
        for o in outs {
            match o {
                Out::Write(w) => self.writes.push(w.to_string()),
                Out::Event(e) => self.events.push(e),
                Out::Close => self.closed = true,
            }
        }
    }
    fn rx(&mut self, s: &str) {
        let mut outs = vec![];
        self.now += 10;
        self.c.on_bytes(s.as_bytes(), self.now, &mut |o| outs.push(o));
        self.take(outs);
    }
    fn tick(&mut self, ms: u64) {
        let mut outs = vec![];
        self.now += ms;
        self.c.tick(self.now, &mut |o| outs.push(o));
        self.take(outs);
    }
    fn last_write(&self) -> &str {
        self.writes.last().map(|s| s.as_str()).unwrap_or("")
    }
    /// Identify, accept report interval, answer macro probes.
    fn handshake(&mut self) {
        self.rx("Grbl 4.0 [FluidNC v4.1.1 (esp32-wifi) '$' for help]\r\n");
        assert_eq!(self.last_write(), "$I\n");
        self.rx("[VER:4.0 FluidNC v4.1.1 (esp32-wifi) :Laser 400]\r\n[OPT:PHS]\r\nok\r\n");
        assert_eq!(self.last_write(), "$Report/Interval=200\n");
        self.rx("ok\r\n");
        for (n, v) in [(0, "$H"), (1, ""), (2, ""), (3, "G0X0Y0")] {
            assert_eq!(self.last_write(), format!("$/macros/macro{n}\n"));
            self.rx(&format!("$/macros/macro{n}={v}\r\nok\r\n"));
        }
    }
}

#[test]
fn handshake_identifies_and_probes() {
    let mut t = T::new();
    assert_eq!(t.writes, ["$I\n"]);
    t.handshake();
    assert!(t.events.contains(&Event::SessionConnected {
        version: "v4.1.1".try_into().unwrap(),
        name: "Laser 400".try_into().unwrap()
    }));
    assert!(t.events.contains(&Event::MacrosAvailable(0b1001)));
}

#[test]
fn status_events_only_after_identify() {
    let mut t = T::new();
    t.rx("<Idle|MPos:0,0,0|FS:0,0>\r\n");
    assert!(!t.events.iter().any(|e| matches!(e, Event::Status(_))));
    t.handshake();
    t.rx("<Run|MPos:1,2,3|FS:100,5|SD:10.00,/sd/a.nc>\r\n");
    let Some(Event::Status(s)) = t.events.last() else { panic!("{:?}", t.events.last()) };
    assert_eq!(s.sd.as_ref().unwrap().percent, Some(10.0));
}

#[test]
fn polls_when_no_auto_report() {
    let mut t = T::new();
    t.rx("[VER:3.7 FluidNC v3.7.8 (wifi) :]\r\nok\r\n");
    // Old firmware rejects $Report/Interval.
    t.rx("error:3\r\n");
    t.writes.clear();
    t.tick(300);
    assert!(t.writes.contains(&"?".to_string()));
}

#[test]
fn not_fluidnc_closes() {
    let mut t = T::new();
    t.rx("Grbl 1.1h ['$' for help]\r\n[VER:1.1h.20190825:]\r\nok\r\n");
    assert!(t.closed);
    assert_eq!(t.c.close_reason, Some(CloseReason::NotFluidNc));
}

#[test]
fn watchdog_closes_silent_link() {
    let mut t = T::new();
    t.handshake();
    t.tick(1000);
    assert!(!t.closed);
    t.tick(2500);
    assert!(t.closed);
    assert_eq!(t.c.close_reason, Some(CloseReason::Watchdog));
}

#[test]
fn quick_close_means_busy() {
    let t = T::new();
    assert!(t.c.refused(t.now + 200));
    assert!(!t.c.refused(t.now + 5000));
}

#[test]
fn user_lines_are_sequential_and_errors_reported() {
    let mut t = T::new();
    t.handshake();
    let (mut outs, now) = (vec![], t.now);
    t.c.send_line("$H", now, &mut |o| outs.push(o));
    t.c.send_line("$X", now, &mut |o| outs.push(o));
    t.take(outs);
    assert_eq!(t.last_write(), "$H\n");
    t.rx("error:9\r\n");
    assert!(t.events.contains(&Event::Error(9)));
    assert_eq!(t.last_write(), "$X\n");
}

#[test]
fn alarm_and_messages() {
    let mut t = T::new();
    t.handshake();
    t.rx("ALARM:2\r\n[MSG:INFO: Reset to continue]\r\n");
    assert!(t.events.contains(&Event::Alarm(2)));
    assert!(t.events.contains(&Event::Msg("Reset to continue".try_into().unwrap())));
}

#[test]
fn listing_via_listgcode_json() {
    let mut t = T::new();
    t.handshake();
    let (mut outs, now) = (vec![], t.now);
    t.c.list("/jobs", 0, now, &mut |o| outs.push(o));
    t.take(outs);
    assert_eq!(t.last_write(), "$Files/ListGCode=/jobs\n");
    t.rx("[JSON:{\"files\":[{\"name\":\"a.nc\",\"size\":10},{\"name\":\"su]\r\n[JSON:b\",\"size\":-1}],\"path\":\"/jobs\"}]\r\nok\r\n");
    let Some(Event::FileListing { path, total, entries, .. }) = t.events.last() else { panic!() };
    assert_eq!(path.as_str(), "/jobs");
    assert_eq!(*total, 2);
    assert!(entries[0].is_dir());
    assert_eq!(entries[1].name.as_str(), "a.nc");
}

#[test]
fn listing_via_bare_wrapped_json_fluidnc_v4() {
    // Captured from FluidNC v4.1.1 (DLC32) over telnet: bare JSON, hard-wrapped
    // every 100 characters, with a status report arriving in between.
    let mut t = T::new();
    t.handshake();
    let (mut outs, now) = (vec![], t.now);
    t.c.list("/", 0, now, &mut |o| outs.push(o));
    t.take(outs);
    assert_eq!(t.last_write(), "$Files/ListGCode=/\n");
    t.rx("{\"files\":[{\"name\":\"DLC32001.nc\",\"size\":\"8349091\"},{\"name\":\"TTS-PRO TF card-A4\",\"size\":\"-1\"},{\"name\":\r\n");
    t.rx("<Idle|MPos:0.000,0.000,0.000|FS:0,0>\r\n");
    t.rx("\"fluidburn.gcode\",\"size\":\"286\"},{\"name\":\"bernunca.gc\",\"size\":\"97129\"},{\"name\":\"fluidfire.gcode\",\"siz\r\n");
    t.rx("e\":\"1502041\"}],\"path\":\"/\"}\r\nok\r\n");
    let Some(Event::FileListing { total, entries, .. }) = t.events.last() else { panic!("{:?}", t.events.last()) };
    let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(*total, 5);
    assert_eq!(names[0], "TTS-PRO TF card-A4");
    assert!(entries[0].is_dir());
    assert!(names.contains(&"fluidfire.gcode") && names.contains(&"DLC32001.nc"));
    let ff = entries.iter().find(|e| e.name.as_str() == "fluidfire.gcode").unwrap();
    assert_eq!(ff.size, Some(1502041));
}

#[test]
fn listing_falls_back_to_sd_list() {
    let mut t = T::new();
    t.handshake();
    let (mut outs, now) = (vec![], t.now);
    t.c.list("/", 0, now, &mut |o| outs.push(o));
    t.take(outs);
    t.rx("error:20\r\n");
    assert_eq!(t.last_write(), "$SD/List\n");
    t.rx("[DIR:jobs]\r\n[FILE:  a.nc|SIZE:10]\r\n[FILE: root.nc|SIZE:40]\r\n[/sd Free:7 GB Used:1 MB Total:7 GB]\r\nok\r\n");
    let Some(Event::FileListing { entries, .. }) = t.events.last() else { panic!("{:?}", t.events.last()) };
    let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["jobs", "root.nc"]);
    assert!(!t.events.contains(&Event::Error(20)), "fallback errors are not shown");
}

#[test]
fn large_listing_takes_two_passes() {
    let mut t = T::new();
    t.handshake();
    let (mut outs, now) = (vec![], t.now);
    t.c.list("/", 8, now, &mut |o| outs.push(o));
    t.take(outs);
    let mut json = String::from("{\"files\":[");
    for i in 0..20 {
        json += &format!("{}{{\"name\":\"f{i:02}.nc\",\"size\":{i}}}", if i > 0 { "," } else { "" });
    }
    json += ",{\"name\":\"zdir\",\"size\":-1}],\"path\":\"/\"}";
    // FluidNC wraps JSON output in [JSON:...] lines of ~120 chars.
    let mut reply = String::new();
    for chunk in json.as_bytes().chunks(120) {
        reply += &format!("[JSON:{}]\r\n", std::str::from_utf8(chunk).unwrap());
    }
    reply += "ok\r\n";
    t.rx(&reply);
    // Second pass re-requests the same listing.
    assert_eq!(t.last_write(), "$Files/ListGCode=/\n");
    t.rx(&reply);
    let Some(Event::FileListing { offset, total, entries, .. }) = t.events.last() else { panic!() };
    assert_eq!((*offset, *total), (8, 21));
    // Sorted view: zdir f00 f01 ... -> offset 8 starts at f07.
    assert_eq!(entries[0].name.as_str(), "f07.nc");
    assert_eq!(entries.len(), 8);
}

#[test]
fn reconnect_drops_queued_commands() {
    let mut t = T::new();
    t.handshake();
    let (mut outs, now) = (vec![], t.now);
    t.c.send_line("$J=G91 G21 X10.000 F3000", now, &mut |o| outs.push(o));
    t.c.send_line("$J=G91 G21 X10.000 F3000", now, &mut |o| outs.push(o));
    t.take(outs);
    t.writes.clear();
    let mut outs = vec![];
    t.c.on_connect(t.now, &mut |o| outs.push(o));
    t.take(outs);
    t.handshake();
    assert!(!t.writes.iter().any(|w| w.starts_with("$J=")), "motion must never be resent: {:?}", t.writes);
}

/// Reply captured from a real MKS DLC32 (FluidNC v4.1.1); IP/MAC anonymised:
/// no banner on connect, extra `[CLUSTER:]` and `[MSG:]` lines, empty name.
#[test]
fn real_dlc32_identify_reply() {
    let mut t = T::new();
    t.rx("[VER:4.1 FluidNC v4.1.1 (esp32-wifi) :]\r\n[OPT:PHS]\r\n[CLUSTER:16]\r\n[MSG:Machine: CO2 Laser 400x400]\r\n[MSG:Mode=STA:SSID=x:Status=Connected:IP=192.168.1.50:MAC=02-00-00-00-00-01]\r\nok\r\n");
    assert!(!t.closed);
    assert!(t.events.iter().any(|e| matches!(e, Event::SessionConnected { version, name } if version.as_str() == "v4.1.1" && name.as_str() == "CO2 Laser 400x400")));
    t.rx("[MSG:INFO: telnet auto report interval set to 200 ms]\r\nok\r\n"); // $Report/Interval
    assert!(!t.events.iter().any(|e| matches!(e, Event::Msg(_))), "routine messages are not shown");
    t.rx("<Idle|MPos:0.000,0.000,0.000|FS:0,0|Ov:100,100,100>\r\n");
    let Some(Event::Status(s)) = t.events.iter().rev().find(|e| matches!(e, Event::Status(_))) else { panic!() };
    assert_eq!(s.state, fluidnc_proto::status::State::Idle);
}
