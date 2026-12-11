// SPDX-License-Identifier: GPL-3.0-or-later
//! Writer thread: drains a ring into an output (readsb's stdin pipe or
//! rtl_433's rtl_tcp socket). Without an output, data is discarded so the
//! ring never backs up while a child restarts. Only this thread ever writes
//! to or drops the output, so a slow reader can stall nothing but it.

use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{JoinHandle, Thread};
use std::time::Duration;

use rtrb::Consumer;
use tracing::{info, warn};

use crate::time::mono_now;

pub type Output = Box<dyn Write + Send>;

const CHUNK: usize = 64 * 1024;
const IDLE_WAIT: Duration = Duration::from_millis(10);
const STOP_WAIT: Duration = Duration::from_secs(2);

enum Cmd {
    Attach(Output),
    Detach,
}

/// Thread-safe handle to a running sink.
pub struct Sink {
    name: &'static str,
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

#[derive(Default)]
struct Shared {
    cmd: Mutex<Option<Cmd>>,
    attached: AtomicBool,
    stop: AtomicBool,
    bytes_written: AtomicU64,
    bytes_discarded: AtomicU64,
    write_errors: AtomicU64,
    /// Bytes waiting in the ring, as last seen by the writer.
    backlog: AtomicU64,
    /// f64 bits: monotonic time of the last successful write (or attach).
    last_progress: AtomicU64,
}

/// Counters of one sink.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SinkStats {
    pub bytes_written: u64,
    pub bytes_discarded: u64,
    pub write_errors: u64,
}

impl Sink {
    /// Starts the writer thread and registers it in `waker` so the producer
    /// can unpark it after each push.
    pub fn start(
        name: &'static str,
        ring: Consumer<u8>,
        waker: &OnceLock<Thread>,
    ) -> std::io::Result<Sink> {
        let shared = Arc::new(Shared::default());
        let sh = shared.clone();
        let h = std::thread::Builder::new()
            .name(format!("sink-{name}"))
            .spawn(move || run(name, ring, &sh))?;
        let _ = waker.set(h.thread().clone());
        Ok(Sink {
            name,
            shared,
            thread: Mutex::new(Some(h)),
        })
    }

    fn send(&self, c: Cmd) {
        *self.shared.cmd.lock().unwrap_or_else(|e| e.into_inner()) = Some(c);
        if let Some(h) = self
            .thread
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            h.thread().unpark();
        }
    }

    /// Hands a new output to the writer, which drops queued data first so
    /// the new reader starts with fresh samples. Replaces any previous output.
    pub fn attach(&self, out: Output) {
        self.send(Cmd::Attach(out));
    }

    /// Drops the current output, if any.
    pub fn detach(&self) {
        self.send(Cmd::Detach);
    }

    pub fn attached(&self) -> bool {
        self.shared.attached.load(Ordering::Acquire)
    }

    pub fn stats(&self) -> SinkStats {
        let s = &self.shared;
        SinkStats {
            bytes_written: s.bytes_written.load(Ordering::Relaxed),
            bytes_discarded: s.bytes_discarded.load(Ordering::Relaxed),
            write_errors: s.write_errors.load(Ordering::Relaxed),
        }
    }

    /// Seconds the attached output has had data queued without accepting
    /// any (a hung reader), or 0.
    pub fn stalled_for(&self, now: f64) -> f64 {
        let s = &self.shared;
        if !self.attached() || s.backlog.load(Ordering::Relaxed) == 0 {
            return 0.0;
        }
        (now - f64::from_bits(s.last_progress.load(Ordering::Relaxed))).max(0.0)
    }

    /// Stops and joins the writer. Outputs have write timeouts (rtl_tcp)
    /// or lose their reader first (readsb), so this normally returns fast.
    pub fn stop(&self) {
        self.stop_by(std::time::Instant::now() + STOP_WAIT);
    }

    /// Like [`Sink::stop`], but leaves the writer behind at `deadline`.
    pub fn stop_by(&self, deadline: std::time::Instant) {
        self.shared.stop.store(true, Ordering::Release);
        let h = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(h) = h {
            h.thread().unpark();
            while !h.is_finished() {
                if std::time::Instant::now() >= deadline {
                    warn!("{} writer is blocked; leaving it behind", self.name);
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            if h.join().is_err() {
                warn!("{} writer thread panicked", self.name);
            }
        }
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        self.stop();
    }
}

fn discard_all(ring: &mut Consumer<u8>, sh: &Shared) {
    let n = ring.slots();
    if let Ok(c) = ring.read_chunk(n) {
        c.commit_all();
    }
    sh.bytes_discarded.fetch_add(n as u64, Ordering::Relaxed);
}

fn take_cmd(name: &str, ring: &mut Consumer<u8>, sh: &Shared, out: &mut Option<Output>) {
    let cmd = sh.cmd.lock().unwrap_or_else(|e| e.into_inner()).take();
    match cmd {
        Some(Cmd::Attach(o)) => {
            discard_all(ring, sh);
            *out = Some(o);
            sh.last_progress
                .store(mono_now().to_bits(), Ordering::Relaxed);
            sh.attached.store(true, Ordering::Release);
            info!("{name}: output attached");
        }
        Some(Cmd::Detach) => {
            *out = None;
            sh.attached.store(false, Ordering::Release);
        }
        None => {}
    }
}

/// Writes one chunk; returns false (and drops the output) on error.
fn write_chunk(name: &str, o: &mut Output, a: &[u8], b: &[u8], sh: &Shared) -> bool {
    match o.write_all(a).and_then(|()| o.write_all(b)) {
        Ok(()) => {
            sh.bytes_written
                .fetch_add((a.len() + b.len()) as u64, Ordering::Relaxed);
            sh.last_progress
                .store(mono_now().to_bits(), Ordering::Relaxed);
            true
        }
        Err(e) => {
            sh.write_errors.fetch_add(1, Ordering::Relaxed);
            info!("{name}: output closed ({e})");
            false
        }
    }
}

fn run(name: &'static str, mut ring: Consumer<u8>, sh: &Shared) {
    let mut out: Option<Output> = None;
    while !sh.stop.load(Ordering::Acquire) {
        take_cmd(name, &mut ring, sh, &mut out);
        let n = ring.slots().min(CHUNK);
        sh.backlog.store(ring.slots() as u64, Ordering::Relaxed);
        if n == 0 {
            std::thread::park_timeout(IDLE_WAIT);
            continue;
        }
        let Ok(chunk) = ring.read_chunk(n) else {
            continue;
        };
        let (a, b) = chunk.as_slices();
        let ok = match out.as_mut() {
            Some(o) => write_chunk(name, o, a, b, sh),
            None => {
                sh.bytes_discarded.fetch_add(n as u64, Ordering::Relaxed);
                true
            }
        };
        chunk.commit_all();
        if !ok {
            out = None;
            sh.attached.store(false, Ordering::Release);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    struct Chan(mpsc::Sender<Vec<u8>>);
    impl Write for Chan {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0
                .send(b.to_vec())
                .map_err(|_| std::io::Error::from(std::io::ErrorKind::BrokenPipe))?;
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn wait_for(f: impl Fn() -> bool) -> bool {
        (0..300).any(|_| {
            std::thread::sleep(Duration::from_millis(5));
            f()
        })
    }

    #[test]
    fn discards_without_output_then_writes_fresh_data() {
        let (mut p, c) = rtrb::RingBuffer::<u8>::new(1024);
        let waker = OnceLock::new();
        let s = Sink::start("t", c, &waker).unwrap();
        p.write_chunk_uninit(100)
            .unwrap()
            .fill_from_iter(std::iter::repeat(1));
        assert!(wait_for(|| s.stats().bytes_discarded == 100));
        let (tx, rx) = mpsc::channel();
        s.attach(Box::new(Chan(tx)));
        assert!(wait_for(|| s.attached()));
        p.write_chunk_uninit(10)
            .unwrap()
            .fill_from_iter(std::iter::repeat(7));
        waker.get().unwrap().unpark();
        let got: Vec<u8> = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(got.iter().all(|&b| b == 7));
        assert!(wait_for(|| s.stats().bytes_written == 10));
        assert_eq!(s.stalled_for(mono_now()), 0.0);
        s.detach();
        assert!(wait_for(|| !s.attached()));
        s.stop();
    }

    #[test]
    fn write_error_detaches() {
        let (mut p, c) = rtrb::RingBuffer::<u8>::new(1024);
        let waker = OnceLock::new();
        let s = Sink::start("t", c, &waker).unwrap();
        let (tx, rx) = mpsc::channel();
        drop(rx);
        s.attach(Box::new(Chan(tx)));
        assert!(wait_for(|| s.attached()));
        p.write_chunk_uninit(10)
            .unwrap()
            .fill_from_iter(std::iter::repeat(7));
        assert!(wait_for(|| !s.attached()));
        assert_eq!(s.stats().write_errors, 1);
    }
}
