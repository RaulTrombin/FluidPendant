use fluidnc_proto::{files, jog, line, status};
use proptest::prelude::*;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4000))]

    #[test]
    fn status_parse_never_panics(s in ".{0,200}") {
        let _ = status::parse(&s);
        let _ = line::classify(&s);
    }

    #[test]
    fn status_like_never_panics(s in "<(Idle|Run|Hold:[01]|Alarm|Door:[0-3])(\\|[A-Za-z]{1,4}:[-0-9.,/a-z ]{0,30}){0,8}>") {
        if let Ok(r) = status::parse(&s) {
            let mut m = status::MachineStatus::new();
            m.update(&r);
        }
    }

    #[test]
    fn status_roundtrip(
        st in prop::sample::select(vec!["Idle", "Run", "Jog", "Home", "Alarm", "Hold:0", "Door:1"]),
        pos in prop::collection::vec(-1000.0f32..1000.0, 3..=6),
        feed in 0u32..20000, sp in 0u32..1000,
        ov in prop::array::uniform3(10u16..200),
        pct in prop::option::of(0.0f32..100.0),
    ) {
        let axes: Vec<String> = pos.iter().map(|p| format!("{:.3}", p)).collect();
        let mut l = format!("<{}|MPos:{}|FS:{},{}|Ov:{},{},{}", st, axes.join(","), feed, sp, ov[0], ov[1], ov[2]);
        if let Some(p) = pct { l += &format!("|SD:{:.2},/sd/job.gcode", p); }
        l.push('>');
        let r = status::parse(&l).unwrap();
        prop_assert_eq!(r.mpos.unwrap().len(), pos.len());
        prop_assert_eq!(r.feed, Some(feed as f32));
        prop_assert_eq!(r.ov, Some(ov));
        prop_assert_eq!(r.sd.is_some(), pct.is_some());
        for (a, b) in status::parse(&l).unwrap().mpos.unwrap().iter().zip(pos.iter()) {
            prop_assert!((a - b).abs() < 0.001);
        }
    }

    #[test]
    fn json_scanner_never_panics(s in "[\\[\\]{}\":,a-z0-9 \\\\-]{0,300}") {
        let mut sc = files::JsonFilesScanner::new();
        sc.feed(&s, |_| {});
    }

    #[test]
    fn sd_walker_never_panics(lines in prop::collection::vec("(FILE:|DIR:)[ a-z.]{0,12}(\\|SIZE:[0-9]{1,5})?", 0..30), dir in "(/[a-z]{1,3}){0,3}") {
        let mut w = files::SdListWalker::new(&dir);
        for l in &lines { let _ = w.feed(l); }
    }

    #[test]
    fn manual_rejects_any_spindle_on(prefix in "(G0 X[0-9]{1,3} )?", m in prop::sample::select(vec!["M3", "M03", "M4", "M004", "m3", "M3.0"]), s in "( S[0-9]{1,4})?") {
        let cmd = format!("{}{}{}", prefix, m, s);
        prop_assert!(jog::check_manual(&cmd).is_err(), "{}", cmd);
    }

    #[test]
    fn manual_rejects_s_word(g in "G[0-3] X[0-9]{1,3}", s in "[0-9]{1,5}") {
        let cmd = format!("{} S{}", g, s);
        prop_assert!(jog::check_manual(&cmd).is_err());
    }

    #[test]
    fn jog_builder_always_safe(axis in 0usize..3, d in -500.0f32..500.0, f in 1u32..20000) {
        prop_assume!(d != 0.0);
        let a = [jog::Axis::X, jog::Axis::Y, jog::Axis::Z][axis];
        let c = jog::jog(a, d, f).unwrap();
        prop_assert!(jog::check_manual(&c).is_ok());
    }
}
