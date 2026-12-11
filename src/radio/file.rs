// SPDX-License-Identifier: GPL-3.0-or-later
//! Replays `<prefix>.cu8` (a `--record` capture) in real time. Retune calls
//! are accepted and ignored: the capture already contains its own retunes.

use std::fs::File;
use std::io::{ErrorKind, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

use super::{BufferSink, Radio};
use crate::band::Band;
use crate::config::RadioCfg;
use crate::defaults::{SAMPLE_RATE, USB_BUF_BYTES};
use crate::time::{mono_now, sleep_s};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A streaming thread that owns state `T` while it runs and hands it back
/// when joined, so a backend can be stopped and started again.
pub(super) struct Worker<T> {
    stop: Arc<AtomicBool>,
    idle: Mutex<Option<T>>,
    handle: Mutex<Option<JoinHandle<T>>>,
}

impl<T: Send + 'static> Worker<T> {
    pub(super) fn new(state: T) -> Worker<T> {
        Worker {
            stop: Arc::new(AtomicBool::new(false)),
            idle: Mutex::new(Some(state)),
            handle: Mutex::new(None),
        }
    }

    /// Spawns `f(state, stop_flag)` on a thread named `name`.
    pub(super) fn start<F>(&self, name: &str, f: F) -> anyhow::Result<()>
    where
        F: FnOnce(T, &AtomicBool) -> T + Send + 'static,
    {
        let mut handle = lock(&self.handle);
        if handle.is_some() {
            anyhow::bail!("{name}: already streaming");
        }
        let Some(state) = lock(&self.idle).take() else {
            anyhow::bail!("{name}: streaming thread died");
        };
        self.stop.store(false, Ordering::SeqCst);
        let stop = Arc::clone(&self.stop);
        let h = std::thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || f(state, &stop))?;
        *handle = Some(h);
        Ok(())
    }

    /// Stops and joins the thread. Returns false if it was not running.
    pub(super) fn stop(&self) -> bool {
        let Some(h) = lock(&self.handle).take() else {
            return false;
        };
        self.stop.store(true, Ordering::SeqCst);
        match h.join() {
            Ok(state) => *lock(&self.idle) = Some(state),
            Err(_) => tracing::error!("radio streaming thread panicked"),
        }
        true
    }

    /// Runs `f` on the state while the thread is not running.
    pub(super) fn with_state<R>(&self, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        lock(&self.idle).as_mut().map(f)
    }

    /// True once the thread exited on its own (not through `stop`).
    pub(super) fn ended(&self) -> bool {
        let finished = lock(&self.handle).as_ref().is_some_and(|h| h.is_finished());
        finished && !self.stop.load(Ordering::SeqCst)
    }
}

pub struct FileRadio {
    worker: Worker<File>,
}

impl FileRadio {
    /// Opens `<prefix>.cu8`.
    pub fn open(prefix: &str, _cfg: &RadioCfg) -> anyhow::Result<FileRadio> {
        let path = format!("{prefix}.cu8");
        let f = File::open(&path).map_err(|e| anyhow::anyhow!("cannot open {path}: {e}"))?;
        Ok(FileRadio {
            worker: Worker::new(f),
        })
    }
}

/// Reads whole buffers paced in real time until EOF or `stop`.
fn replay(mut f: File, stop: &AtomicBool, mut sink: BufferSink) -> File {
    let mut buf = vec![0u8; USB_BUF_BYTES];
    let per_buf = USB_BUF_BYTES as f64 / 2.0 / f64::from(SAMPLE_RATE);
    let t0 = mono_now();
    let mut n: u64 = 0;
    while !stop.load(Ordering::SeqCst) {
        match f.read_exact(&mut buf) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => {
                tracing::info!("file radio: end of capture after {n} buffers");
                break;
            }
            Err(e) => {
                tracing::warn!("file radio: read error after {n} buffers: {e}");
                break;
            }
        }
        sink(&buf);
        n += 1;
        sleep_s(t0 + n as f64 * per_buf - mono_now());
    }
    f
}

impl Radio for FileRadio {
    fn name(&self) -> String {
        "file".into()
    }

    fn tune(&self, _band: Band) -> anyhow::Result<()> {
        Ok(())
    }

    fn start(&self, sink: BufferSink) -> anyhow::Result<()> {
        self.worker
            .start("radio-file", move |f, stop| replay(f, stop, sink))
    }

    fn stop(&self) {
        self.worker.stop();
    }

    fn stream_ended(&self) -> bool {
        self.worker.ended()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn replays_whole_buffers_then_ends() {
        let prefix = std::env::temp_dir().join(format!("sdrh_file_{}", std::process::id()));
        let prefix = prefix.to_string_lossy().into_owned();
        let path = format!("{prefix}.cu8");
        std::fs::write(&path, vec![7u8; 3 * USB_BUF_BYTES + 100]).expect("write capture");
        let r = super::super::open(&format!("file:{prefix}"), &RadioCfg::default())
            .expect("open file radio");
        assert_eq!(r.name(), "file");
        assert!(r.tune(Band::B433).is_ok());
        let count = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&count);
        r.start(Box::new(move |b: &[u8]| {
            assert!(b.len() == USB_BUF_BYTES && b[0] == 7);
            c.fetch_add(1, Ordering::SeqCst);
        }))
        .expect("start");
        assert!(r.start(Box::new(|_: &[u8]| {})).is_err());
        let t = mono_now();
        while !r.stream_ended() && mono_now() - t < 5.0 {
            sleep_s(0.01);
        }
        assert!(r.stream_ended());
        assert_eq!(count.load(Ordering::SeqCst), 3);
        r.stop();
        r.stop();
        assert!(!r.stream_ended());
        let _ = std::fs::remove_file(&path);
        assert!(FileRadio::open(&prefix, &RadioCfg::default()).is_err());
    }
}
