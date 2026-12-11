// SPDX-License-Identifier: GPL-3.0-or-later
//! librtlsdr backend (stock osmocom or rtl-sdr-blog library, through the
//! `rtlsdr-ffi` crate).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use anyhow::{bail, Context};
use rtlsdr_ffi::Device;
use tracing::{error, info, warn};

use super::{BufferSink, Radio};
use crate::band::Band;
use crate::config::{Gain, RadioCfg};
use crate::defaults::{RETUNE_RETRIES, SAMPLE_RATE, USB_BUFFERS, USB_BUF_BYTES};

/// Gain currently applied, so a retune to the same band setting skips it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Applied {
    Unknown,
    Is(Gain),
}

pub struct RtlRadio {
    dev: Arc<Device>,
    cfg: RadioCfg,
    gains: Vec<i32>,
    applied: Mutex<Applied>,
    reader: Mutex<Option<JoinHandle<()>>>,
    stopping: Arc<AtomicBool>,
    ended: Arc<AtomicBool>,
}

/// Supported gain nearest to `tenths` (the list is never empty).
pub fn nearest_gain(gains: &[i32], tenths: i32) -> i32 {
    gains
        .iter()
        .copied()
        .min_by_key(|g| (g - tenths).abs())
        .unwrap_or(tenths)
}

impl RtlRadio {
    pub fn open(cfg: &RadioCfg) -> anyhow::Result<RtlRadio> {
        let count = rtlsdr_ffi::device_count();
        if cfg.device >= count {
            bail!("rtlsdr device {} not found ({count} present)", cfg.device);
        }
        let dev = Device::open(cfg.device).with_context(|| {
            format!(
                "cannot open rtlsdr device {} (busy, or kernel DVB driver loaded?)",
                cfg.device
            )
        })?;
        let gains = configure(&dev, cfg)?;
        info!(
            "rtlsdr device {}: {}, {} gains, max {:.1} dB",
            cfg.device,
            rtlsdr_ffi::device_name(cfg.device),
            gains.len(),
            f64::from(gains[gains.len() - 1]) / 10.0
        );
        Ok(RtlRadio {
            dev: Arc::new(dev),
            cfg: cfg.clone(),
            gains,
            applied: Mutex::new(Applied::Unknown),
            reader: Mutex::new(None),
            stopping: Arc::new(AtomicBool::new(false)),
            ended: Arc::new(AtomicBool::new(false)),
        })
    }

    fn apply_gain(&self, g: Gain) -> anyhow::Result<()> {
        let mut applied = self.applied.lock().unwrap_or_else(|e| e.into_inner());
        if *applied == Applied::Is(g) {
            return Ok(());
        }
        *applied = Applied::Unknown;
        match g {
            Gain::Auto => self.dev.set_tuner_gain_mode(false)?,
            Gain::Max | Gain::Tenths(_) => {
                let t = match g {
                    Gain::Tenths(t) => nearest_gain(&self.gains, t),
                    _ => self.gains[self.gains.len() - 1],
                };
                self.dev.set_tuner_gain_mode(true)?;
                self.dev.set_tuner_gain(t)?;
            }
        }
        *applied = Applied::Is(g);
        Ok(())
    }
}

fn configure(dev: &Device, cfg: &RadioCfg) -> anyhow::Result<Vec<i32>> {
    dev.set_sample_rate(SAMPLE_RATE)
        .context("cannot set the sample rate")?;
    if cfg.ppm != 0 {
        dev.set_freq_correction(cfg.ppm)
            .with_context(|| format!("cannot set ppm {}", cfg.ppm))?;
    }
    if let Err(e) = dev.set_bias_tee(cfg.bias_tee) {
        if cfg.bias_tee {
            return Err(e).context("cannot enable the bias tee");
        }
    }
    if let Err(e) = dev.set_agc_mode(false) {
        warn!("cannot disable the RTL2832 AGC: {e}");
    }
    let gains = dev.tuner_gains().context("cannot read the tuner gains")?;
    if gains.is_empty() || gains.len() > 64 {
        bail!("tuner reports {} gains", gains.len());
    }
    Ok(gains)
}

impl Radio for RtlRadio {
    fn name(&self) -> String {
        format!("rtlsdr:{}", self.cfg.device)
    }

    fn tune(&self, band: Band) -> anyhow::Result<()> {
        // After the stream ended, no more control transfers: libusb could
        // otherwise run a leftover bulk callback on this thread.
        anyhow::ensure!(!self.stream_ended(), "rtlsdr stream ended");
        let (gain, f) = match band {
            Band::B433 => (self.cfg.gain_433, self.cfg.freq_433),
            Band::B1090 => (self.cfg.gain_1090, self.cfg.freq_1090),
        };
        let gain_res = self.apply_gain(gain);
        if let Err(e) = &gain_res {
            warn!("rtlsdr gain {gain:?} failed: {e}");
        }
        let mut res = self.dev.set_center_freq(f);
        for _ in 0..RETUNE_RETRIES {
            match &res {
                Ok(()) => break,
                Err(e) => {
                    warn!("rtlsdr_set_center_freq({f}) failed ({e}), retrying");
                    res = self.dev.set_center_freq(f);
                }
            }
        }
        res.with_context(|| format!("cannot tune to {f} Hz"))?;
        gain_res
    }

    fn start(&self, mut sink: BufferSink) -> anyhow::Result<()> {
        let mut slot = self.reader.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_some() {
            bail!("rtlsdr stream already running");
        }
        if let Err(e) = self.dev.reset_buffer() {
            warn!("rtlsdr_reset_buffer failed: {e}");
        }
        self.stopping.store(false, Ordering::Release);
        self.ended.store(false, Ordering::Release);
        let (dev, stopping, ended) = (self.dev.clone(), self.stopping.clone(), self.ended.clone());
        let h = std::thread::Builder::new()
            .name("usb".into())
            .spawn(move || {
                if stopping.load(Ordering::Acquire) {
                    return; // stopped before streaming began
                }
                let rc = dev.read_async(USB_BUFFERS, USB_BUF_BYTES as u32, &mut |b| sink(b));
                if !stopping.load(Ordering::Acquire) {
                    error!("rtlsdr stream ended unexpectedly: {rc:?} (device unplugged?)");
                    ended.store(true, Ordering::Release);
                }
                info!("rtlsdr reader thread exits");
            })
            .context("cannot start the USB reader thread")?;
        *slot = Some(h);
        Ok(())
    }

    fn stop(&self) {
        let h = self.reader.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(h) = h {
            self.stopping.store(true, Ordering::Release);
            stop_reader(h, || self.dev.cancel_async().is_ok());
        }
    }

    fn stream_ended(&self) -> bool {
        self.ended.load(Ordering::Acquire)
    }
}

/// librtlsdr ignores cancel_async until read_async has started streaming
/// (and read_async clears a pending cancel on entry), so a stop issued right
/// after start would be lost: repeat the cancel until the reader is gone, and
/// give up on joining it after `STOP_DEADLINE`.
fn stop_reader(h: std::thread::JoinHandle<()>, mut cancel: impl FnMut() -> bool) {
    let t0 = std::time::Instant::now();
    while !h.is_finished() {
        if t0.elapsed() > STOP_DEADLINE {
            error!("USB reader thread did not stop; leaving it behind");
            return;
        }
        let _ = cancel();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    if h.join().is_err() {
        error!("USB reader thread panicked");
    }
}

const STOP_DEADLINE: std::time::Duration = std::time::Duration::from_secs(3);

impl Drop for RtlRadio {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::nearest_gain;

    /// A reader that only reacts to a cancel issued after it "starts
    /// streaming" (as librtlsdr does) is still stopped by stop_reader.
    #[test]
    fn stop_right_after_start_is_not_lost() {
        use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
        use std::sync::Arc;
        let streaming = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::new(AtomicBool::new(false));
        let calls = Arc::new(AtomicU32::new(0));
        let (s2, c2) = (streaming.clone(), cancelled.clone());
        let h = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            c2.store(false, Ordering::SeqCst); // read_async clears a pending cancel
            s2.store(true, Ordering::SeqCst);
            while !c2.load(Ordering::SeqCst) {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        });
        let (s3, c3, n3) = (streaming.clone(), cancelled.clone(), calls.clone());
        let t0 = std::time::Instant::now();
        super::stop_reader(h, move || {
            n3.fetch_add(1, Ordering::SeqCst);
            if s3.load(Ordering::SeqCst) {
                c3.store(true, Ordering::SeqCst);
                true
            } else {
                false // -2: not streaming yet
            }
        });
        assert!(t0.elapsed() < std::time::Duration::from_secs(1));
        assert!(calls.load(Ordering::SeqCst) >= 2);
    }

    #[test]
    fn nearest_gain_picks_closest_step() {
        let g = [
            0, 9, 14, 27, 37, 77, 87, 125, 144, 157, 166, 197, 207, 229, 254, 280, 297, 328, 338,
            364, 372, 386, 402, 421, 434, 439, 445, 480, 496,
        ];
        assert_eq!(nearest_gain(&g, 386), 386);
        assert_eq!(nearest_gain(&g, 400), 402);
        assert_eq!(nearest_gain(&g, 600), 496);
        assert_eq!(nearest_gain(&g, -5), 0);
    }
}
