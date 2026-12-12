// SPDX-License-Identifier: GPL-3.0-or-later
//! The daemon: wires the radio, router, sinks, children, scheduler and
//! status outputs together. Setup acquires resources in order and every
//! resource cleans itself up on drop, so a failure part-way through only
//! tears down what was started.

mod cmdline;
mod control;
mod report;

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Receiver;
use std::sync::Arc;

use anyhow::Context;
use tracing::{info, warn};

use crate::band::Band;
use crate::child::Managed;
use crate::config::{Config, RunMode};
use crate::defaults::{READSB_RING_BYTES, RTL433_RING_BYTES, STATE_SAVE_EVERY_S};
use crate::http::{HttpServer, Published};
use crate::idtrack::IdTracker;
use crate::mqtt::Mqtt;
use crate::radio::{self, Radio};
use crate::router::{Router, RouterCtl, RouterStats};
use crate::rtltcp::RtlTcp;
use crate::scheduler::{Sched, SchedMode};
use crate::sink::Sink;
use crate::state::SavedState;
use crate::time::{mono_now, wall_now};
use crate::tuner::Tuner;

pub use cmdline::{readsb as readsb_cmd, rtl433 as rtl433_cmd};

/// Exit codes.
pub const EXIT_OK: i32 = 0;
pub const EXIT_CHILD_FAILED: i32 = 1;
pub const EXIT_RADIO_LOST: i32 = 2;

/// One line from rtl_433's stdout and its arrival time.
pub struct Line {
    pub text: String,
    pub t: f64,
}

pub struct App {
    cfg: Config,
    // Field order is drop order: stop the producer side first.
    tuner: Arc<Tuner>,
    radio: Arc<dyn Radio>,
    readsb: Option<Managed>,
    rtl433: Managed,
    rtltcp: RtlTcp,
    sink_1090: Option<Arc<Sink>>,
    sink_433: Arc<Sink>,
    ctl: Arc<RouterCtl>,
    lines: Option<Receiver<Line>>,
    sched: Sched,
    last_mode: SchedMode,
    decodes: Vec<u64>,
    last_decode: Vec<Option<f64>>,
    /// Per track entry, the rtl_433 id it currently follows.
    ids: Vec<IdTracker>,
    n_lines: u64,
    other_events: u64,
    /// Since when rtl_433 runs without an rtl_tcp connection.
    r433_unattached_since: Option<f64>,
    started: f64,
    duty: VecDeque<(f64, RouterStats)>,
    published: Arc<Published>,
    http: Option<HttpServer>,
    mqtt: Option<Mqtt>,
    next_publish: f64,
    next_status: f64,
    next_save: f64,
    saver: Option<std::thread::JoinHandle<()>>,
    last_seq: (u64, f64),
    term: Arc<AtomicBool>,
    hup: Arc<AtomicBool>,
}

/// The scheduler and, per track entry, the id it follows, from the state
/// file when there is a usable one.
fn restore(c: &Config, now: f64) -> (Sched, Vec<IdTracker>) {
    let s = Sched::new(c, now);
    let fresh = |m: &[Option<i64>]| -> Vec<IdTracker> {
        c.track
            .iter()
            .enumerate()
            .map(|(i, t)| IdTracker::new(m.get(i).copied().flatten().or(t.id)))
            .collect()
    };
    if c.state_file.is_empty() {
        return (s, fresh(&[]));
    }
    match SavedState::load(Path::new(&c.state_file)) {
        Ok(st) => {
            let ids = fresh(&st.matched_ids(c));
            (st.apply(s, c, now, wall_now()), ids)
        }
        Err(e) => {
            info!("no usable state in {}: {e}", c.state_file);
            (s, fresh(&[]))
        }
    }
}

fn signals() -> anyhow::Result<(Arc<AtomicBool>, Arc<AtomicBool>)> {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    let term = Arc::new(AtomicBool::new(false));
    let hup = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(SIGTERM, term.clone())?;
    signal_hook::flag::register(SIGINT, term.clone())?;
    signal_hook::flag::register(SIGHUP, hup.clone())?;
    Ok((term, hup))
}

fn first_band(s: &Sched, now: f64) -> Band {
    s.want(now).band
}

impl App {
    /// Opens everything and starts streaming.
    pub fn start(cfg: Config, radio_spec: &str) -> anyhow::Result<App> {
        let now = mono_now();
        let (term, hup) = signals().context("cannot install signal handlers")?;
        let (sched, ids) = restore(&cfg, now);
        let ctl = Arc::new(RouterCtl::new());
        ctl.set_hopping(cfg.mode == RunMode::Auto);
        let (p433, c433) = rtrb::RingBuffer::<u8>::new(RTL433_RING_BYTES);
        let sink_433 = Arc::new(Sink::start("rtl_433", c433, &ctl.consumer_433)?);
        let (p1090, sink_1090) = if cfg.readsb.enabled {
            let (p, c) = rtrb::RingBuffer::<u8>::new(READSB_RING_BYTES);
            if let Err(e) = std::fs::create_dir_all(&cfg.readsb.json_dir) {
                warn!("cannot create {}: {e}", cfg.readsb.json_dir);
            }
            (
                Some(p),
                Some(Arc::new(Sink::start("readsb", c, &ctl.consumer_1090)?)),
            )
        } else {
            (None, None)
        };
        let rtltcp = RtlTcp::listen(sink_433.clone()).context("rtl_tcp server")?;
        let readsb = cfg
            .readsb
            .enabled
            .then(|| Managed::new(cmdline::readsb(&cfg)));
        let rtl433 = Managed::new(cmdline::rtl433(&cfg, rtltcp.port()));
        let radio = radio::open(radio_spec, &cfg.radio)?;
        let band = first_band(&sched, now);
        radio.tune(band).context("initial tuning failed")?;
        let mut router = Router::new(&cfg, p1090, p433, ctl.clone());
        radio.start(Box::new(move |b| router.process(b, mono_now())))?;
        let tuner = match Tuner::start(radio.clone(), ctl.clone(), cfg.radio.settle_buffers, band) {
            Ok(t) => Arc::new(t),
            Err(e) => {
                radio.stop();
                return Err(e).context("cannot start the tuner thread");
            }
        };
        let published = Arc::new(Published::default());
        let http = start_http(&cfg, &published);
        let mqtt = Mqtt::start(&cfg);
        info!(
            "sdr-hopper {} running: mode {}, radio {}, rtl_tcp port {}",
            crate::defaults::VERSION,
            cfg.mode.name(),
            radio.name(),
            rtltcp.port()
        );
        let n = cfg.track.len();
        let last_mode = sched.mode;
        Ok(App {
            tuner,
            radio,
            readsb,
            rtl433,
            rtltcp,
            sink_1090,
            sink_433,
            ctl,
            lines: None,
            sched,
            last_mode,
            decodes: vec![0; n],
            last_decode: vec![None; n],
            ids,
            n_lines: 0,
            other_events: 0,
            r433_unattached_since: None,
            started: now,
            duty: VecDeque::new(),
            published,
            http,
            mqtt,
            next_publish: now,
            next_status: now + 1.0,
            next_save: now + STATE_SAVE_EVERY_S,
            saver: None,
            last_seq: (0, now),
            term,
            hup,
            cfg,
        })
    }
}

fn start_http(cfg: &Config, published: &Arc<Published>) -> Option<HttpServer> {
    if cfg.http.port == 0 {
        return None;
    }
    let bind = cfg.http.bind.parse().ok()?;
    HttpServer::start(
        bind,
        cfg.http.port,
        &cfg.readsb.json_dir,
        &cfg.http.web_dir,
        &cfg.http.cors_origin,
        published.clone(),
    )
    .map_err(|e| warn!("{e:#}"))
    .ok()
}
