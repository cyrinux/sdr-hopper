// SPDX-License-Identifier: GPL-3.0-or-later
//! Persistence tests (port of tests/test_state.c) and the validation of
//! untrusted state files.

use super::*;
use crate::acquire::AcqResult;
use crate::config::TrackCfg;
use crate::learner::TrkState;
use crate::scheduler::SchedMode;
use crate::world_sim::{base_cfg, stream, World};

const WALL: f64 = 1.8e9;

fn near(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

fn cfg2() -> Config {
    let mut c = base_cfg();
    let other = TrackCfg {
        model: "Other".into(),
        id: Some(9),
        channel: Some(3),
        ..c.track[0].clone()
    };
    c.track.push(other);
    c
}

/// Device 0 locked on 30.0004 s (or `period`), device 1 with a fast-relock
/// period of 47 s, at monotonic time 121.
fn sched2(c: &Config, period: f64) -> Sched {
    let a = AcqResult {
        period,
        phi: 120.0,
        sigma: 0.02,
        span: 6,
        n: 5,
    };
    let mut s = Sched::new(c, 100.0);
    s.dev[0].trk = s.dev[0].trk.lock(&a, 121.0);
    s.dev[1].trk.p_old = 47.0;
    s
}

#[test]
fn roundtrip_encode_decode() {
    let c = cfg2();
    // The C test captured at 200 without ticking (phase 50 s stale); the
    // daemon always ticks before capturing, and a stale phase is now
    // rejected, so tick to the capture time first.
    let s = sched2(&c, 30.0004).tick(200.0);
    let st = SavedState::capture(&s, &c, 200.0, WALL);
    assert_eq!(st.devices.len(), 2);
    let txt = st.encode().expect("encode");
    let back = SavedState::decode(&txt).expect("decode");
    assert_eq!(back.devices.len(), 2);
    let d0 = &back.devices[0];
    assert!(d0.tracking);
    assert!(near(d0.period, 30.0004, 1e-9));
    assert!(near(d0.phi_unix, s.dev[0].trk.phi - 200.0 + WALL, 1e-6));
    assert!(near(d0.cov[0][1], s.dev[0].trk.cov[0][1], 1e-15));
    assert_eq!(d0.id, Some(1428));
    let d1 = &back.devices[1];
    assert!(!d1.tracking);
    assert_eq!(d1.channel, Some(3));
    assert!(near(back.saved_unix, WALL, 1e-3));
}

#[test]
fn decode_rejects_garbage() {
    assert!(SavedState::decode("nope").is_err());
    let v2 = r#"{"version":2,"saved_unix":1,"devices":[]}"#;
    assert!(matches!(SavedState::decode(v2), Err(StateError::Version)));
    let bad_dev = r#"{"version":1,"saved_unix":1,"devices":[{"model":5}]}"#;
    assert_eq!(SavedState::decode(bad_dev).expect("ok").devices.len(), 0);
    assert!(SavedState::decode(r#"{"version":1,"devices":[]}"#).is_err());
    assert!(SavedState::decode("[1,2]").is_err());
}

fn temp_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("sdrh_{name}_{}.json", std::process::id()))
}

#[test]
fn file_save_load_and_apply_after_one_hour() {
    let c = cfg2();
    let s = sched2(&c, 30.0).tick(200.0); // see roundtrip_encode_decode
    let path = temp_path("save_load");
    let st = SavedState::capture(&s, &c, 200.0, WALL);
    st.save(&path).expect("save");
    assert!(!tmp_path(&path).exists());
    let back = SavedState::load(&path).expect("load");
    // New process 1 h later, different monotonic origin.
    let n = back.apply(Sched::new(&c, 50.0), &c, 50.0, WALL + 3600.0);
    assert_eq!(n.dev[0].trk.st, TrkState::Tentative);
    assert!(n.dev[0].trk.phi > 50.0 && n.dev[0].trk.phi <= 80.0);
    assert_eq!(n.dev[1].trk.st, TrkState::Search);
    assert_eq!(n.dev[1].trk.p_old, 47.0);
    fs::remove_file(&path).expect("rm");
    assert!(SavedState::load(&path).is_err());
    assert!(st.save(Path::new("/nonexistent/dir/state.json")).is_err());
}

#[test]
fn load_rejects_oversized_and_empty_files() {
    let path = temp_path("big");
    fs::write(&path, vec![b' '; STATE_MAX_BYTES as usize + 1]).expect("write");
    assert!(matches!(SavedState::load(&path), Err(StateError::TooLarge)));
    fs::write(&path, "").expect("write");
    assert!(SavedState::load(&path).is_err());
    fs::remove_file(&path).expect("rm");
}

#[test]
fn restart_resumes_tentative_then_locked_in_world() {
    let c = base_cfg();
    let mut w = World::new(&c, 21);
    w.st = vec![stream(30.0, 0.01, 0.0)];
    w.st[0].phase = 3.0;
    w.start_streams();
    w.run(1800.0);
    assert_eq!(w.s.dev[0].trk.st, TrkState::Locked);
    let st = SavedState::capture(&w.s, &c, w.now, WALL + w.now);
    // Restart 1 h later: the same world clock keeps running.
    w.run(1800.0 + 3600.0);
    let fresh = Sched::new(&c, w.now).set_t_switch(0.1);
    w.s = st.apply(fresh, &c, w.now, WALL + w.now);
    assert_eq!(w.s.dev[0].trk.st, TrkState::Tentative);
    assert_eq!(w.s.mode, SchedMode::Locked);
    w.run(w.now + 65.0);
    assert_eq!(w.s.dev[0].trk.st, TrkState::Locked);
    assert_eq!(w.s.dev[0].trk.lost_count, 0);
    // Restart 30 h later: search with fast relock.
    let st = SavedState::capture(&w.s, &c, w.now, WALL + w.now);
    let fresh = Sched::new(&c, w.now).set_t_switch(0.1);
    w.s = st.apply(fresh, &c, w.now, WALL + w.now + 30.0 * 3600.0);
    assert_eq!(w.s.dev[0].trk.st, TrkState::Search);
    assert_eq!(w.s.mode, SchedMode::Search);
    let before = w.decoded[0];
    while w.s.dev[0].trk.st != TrkState::Locked && w.now < 1e6 {
        w.run(w.now + 1.0);
    }
    assert!(w.decoded[0] - before <= 3);
}

// ---- validation of untrusted state ----

/// A valid state of `cfg2()` saved at mono 200, and the restored scheduler
/// 1 h later with device 0 replaced by `edit`.
fn apply_edited(c: &Config, edit: impl Fn(&mut SavedDev)) -> Sched {
    let s = sched2(c, 30.0).tick(200.0);
    let mut st = SavedState::capture(&s, c, 200.0, WALL);
    edit(&mut st.devices[0]);
    st.apply(Sched::new(c, 50.0), c, 50.0, WALL + 3600.0)
}

/// Device 0 rejected (fresh tracker), device 1 still restored.
fn assert_rejected(c: &Config, edit: impl Fn(&mut SavedDev)) {
    let n = apply_edited(c, edit);
    assert_eq!(n.dev[0].trk, Tracker::new());
    assert_eq!(n.dev[1].trk.p_old, 47.0);
}

#[test]
fn valid_state_is_accepted() {
    let n = apply_edited(&cfg2(), |_| {});
    assert_eq!(n.dev[0].trk.st, TrkState::Tentative);
}

#[test]
fn rejects_non_finite_numbers() {
    let c = cfg2();
    assert_rejected(&c, |d| d.period = f64::NAN);
    assert_rejected(&c, |d| d.phi_unix = f64::INFINITY);
    assert_rejected(&c, |d| d.cov[0][1] = f64::NAN);
    assert_rejected(&c, |d| d.sm = f64::NAN);
    assert_rejected(&c, |d| d.hit_rate = f64::NEG_INFINITY);
}

#[test]
fn rejects_bad_covariance() {
    let c = cfg2();
    assert_rejected(&c, |d| d.cov[0][0] = -1e-6);
    assert_rejected(&c, |d| d.cov[1][1] = -1e-12);
    assert_rejected(&c, |d| {
        d.cov[0][1] = 1.0;
        d.cov[1][0] = 1.0;
    });
    assert_rejected(&c, |d| d.cov[1][0] = d.cov[0][1] + 1e-3);
    assert_rejected(&c, |d| d.cov[1][1] = 1e300); // c00 * c11 would overflow
    assert_rejected(&c, |d| d.cov[0][0] = 1e6);
}

#[test]
fn rejects_period_outside_config() {
    let c = cfg2();
    assert_rejected(&c, |d| d.period = c.learner.period_min_s - 0.5);
    assert_rejected(&c, |d| d.period = c.learner.period_max_s + 1.0);
    // Also for a device that only kept its period for fast relock.
    let n = apply_edited(&c, |d| d.tracking = false);
    assert_eq!(n.dev[0].trk.p_old, 30.0);
    let s = sched2(&c, 30.0).tick(200.0);
    let mut st = SavedState::capture(&s, &c, 200.0, WALL);
    st.devices[1].period = 1e6;
    let n = st.apply(Sched::new(&c, 50.0), &c, 50.0, WALL + 3600.0);
    assert_eq!(n.dev[1].trk, Tracker::new());
}

#[test]
fn rejects_phase_far_from_save_time() {
    let c = cfg2();
    assert_rejected(&c, |d| d.phi_unix = WALL + 2.0 * d.period);
    assert_rejected(&c, |d| {
        d.phi_unix = WALL - d.period - c.learner.margin_max_s - 1.0
    });
    // The C fixture: captured 79 s after the last tick, phase 50 s stale.
    let s = sched2(&c, 30.0);
    let st = SavedState::capture(&s, &c, 200.0, WALL);
    let n = st.apply(Sched::new(&c, 50.0), &c, 50.0, WALL + 3600.0);
    assert_eq!(n.dev[0].trk, Tracker::new());
}

#[test]
fn rejects_negative_age() {
    let c = cfg2();
    let s = sched2(&c, 30.0).tick(200.0);
    let st = SavedState::capture(&s, &c, 200.0, WALL);
    let n = st.apply(Sched::new(&c, 50.0), &c, 50.0, WALL - 10.0);
    assert_eq!(n.dev[0].trk, Tracker::new());
    assert_eq!(n.dev[1].trk, Tracker::new());
    let nan = SavedState {
        saved_unix: f64::NAN,
        ..st
    };
    let n = nan.apply(Sched::new(&c, 50.0), &c, 50.0, WALL);
    assert_eq!(n.dev[0].trk, Tracker::new());
}

#[test]
fn rejects_ids_and_channels_out_of_range() {
    // Only a configuration built in code can hold such ids; the saved
    // entry matches it and must still be refused.
    let mut c = cfg2();
    c.track[0].id = Some(-5);
    assert_rejected(&c, |_| {});
    c.track[0].id = Some(i64::MAX);
    assert_rejected(&c, |_| {});
    c.track[0].id = Some(1428);
    c.track[0].channel = Some(256);
    assert_rejected(&c, |_| {});
    c.track[0].channel = Some(-1);
    assert_rejected(&c, |_| {});
}

fn decode_one(dev: &str) -> usize {
    let txt = format!(r#"{{"version":1,"saved_unix":1.8e9,"devices":[{dev}]}}"#);
    SavedState::decode(&txt).map_or(usize::MAX, |s| s.devices.len())
}

#[test]
fn decode_drops_invalid_devices() {
    let ok = r#""model":"M","tracking":true,"period":30,"phi_unix":1.8e9,"C":[1e-4,0,1e-8],"sm":0.05,"hit_rate":0.9"#;
    assert_eq!(decode_one(&format!(r#"{{{ok},"id":-1}}"#)), 1);
    assert_eq!(decode_one(&format!(r#"{{{ok},"id":7,"channel":255}}"#)), 1);
    for bad in [
        r#""id":-2"#,
        r#""id":1.5"#,
        r#""id":1e19"#,
        r#""id":7,"channel":256"#,
        r#""id":7,"channel":-1"#,
        r#""id":"7""#,
    ] {
        assert_eq!(decode_one(&format!("{{{ok},{bad}}}")), 0, "{bad}");
    }
    let neg = ok.replace("[1e-4,0,1e-8]", "[-1e-4,0,1e-8]");
    assert_eq!(decode_one(&format!(r#"{{{neg},"id":7}}"#)), 0);
    let empty_model = ok.replace(r#""model":"M""#, r#""model":"""#);
    assert_eq!(decode_one(&format!(r#"{{{empty_model},"id":7}}"#)), 0);
    let ctrl_model = ok.replace(r#""model":"M""#, r#""model":"M\u0007""#);
    assert_eq!(decode_one(&format!(r#"{{{ctrl_model},"id":7}}"#)), 0);
    // Out-of-range numbers make the whole file unreadable.
    let huge = ok.replace(r#""sm":0.05"#, r#""sm":1e999"#);
    assert_eq!(decode_one(&format!(r#"{{{huge},"id":7}}"#)), usize::MAX);
    // At most MAX_TRACK devices are kept.
    let one = format!(r#"{{{ok},"id":7}}"#);
    let many = vec![one; MAX_TRACK + 3].join(",");
    assert_eq!(decode_one(&many), MAX_TRACK);
}

#[test]
fn non_finite_capture_does_not_survive_encoding() {
    let c = cfg2();
    let mut s = sched2(&c, 30.0).tick(200.0);
    s.dev[0].trk.sm = f64::NAN;
    let st = SavedState::capture(&s, &c, 200.0, WALL);
    let back = SavedState::decode(&st.encode().expect("encode")).expect("decode");
    assert_eq!(back.devices.len(), 1);
    assert!(!back.devices[0].tracking);
}

#[test]
fn restored_tentative_never_sticks() {
    let c = cfg2();
    let n = apply_edited(&c, |_| {});
    assert_eq!(n.dev[0].trk.st, TrkState::Tentative);
    // No decode ever arrives: TENTATIVE_MAX_MISSES slots later it searches.
    let later = n.dev[0].trk.phi + 7.0 * 30.0;
    let n = n.tick(later);
    assert_eq!(n.dev[0].trk.st, TrkState::Search);
    assert_eq!(n.dev[0].trk.p_old, 30.0);
}

#[test]
fn adopted_ids_survive_a_restart_and_old_files_still_load() {
    let c = cfg2();
    let s = sched2(&c, 30.0).tick(200.0);
    // Device 0 adopted a new id; device 1 still follows its configured 9.
    let st = SavedState::capture(&s, &c, 200.0, WALL).with_matched(&c, &[Some(2051), Some(9)]);
    let txt = st.encode().expect("encode");
    assert!(txt.contains("\"matched_id\":2051"), "{txt}");
    assert_eq!(txt.matches("matched_id").count(), 1, "{txt}");
    let back = SavedState::decode(&txt).expect("decode");
    assert_eq!(back.matched_ids(&c), vec![Some(2051), None]);
    // A file written before matched_id existed.
    let old = txt.replace(",\"matched_id\":2051", "");
    let back = SavedState::decode(&old).expect("decode old");
    assert_eq!(back.matched_ids(&c), vec![None, None]);
    // A hostile id is rejected with its device.
    let bad = txt.replace("\"matched_id\":2051", "\"matched_id\":1e300");
    assert_eq!(SavedState::decode(&bad).expect("envelope").devices.len(), 1);
}
