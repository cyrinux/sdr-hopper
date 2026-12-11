// SPDX-License-Identifier: GPL-3.0-or-later
//! Minimal safe wrapper over the stock librtlsdr (osmocom or rtl-sdr-blog).
//!
//! This crate is the only place in sdr-hopper with `unsafe` code. It exposes
//! exactly what the daemon needs: open/configure a device, stream with
//! `rtlsdr_read_async` on one thread, and retune (gain + centre frequency)
//! from another thread while the stream runs, which librtlsdr supports (it is
//! what its own `rtl_tcp` does).

use std::ffi::{c_char, c_int, c_uchar, c_void, CStr};
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

#[allow(non_camel_case_types)]
type rtlsdr_dev_t = c_void;
#[allow(non_camel_case_types)]
type read_async_cb_t = extern "C" fn(buf: *mut c_uchar, len: u32, ctx: *mut c_void);

#[link(name = "rtlsdr")]
extern "C" {
    fn rtlsdr_get_device_count() -> u32;
    fn rtlsdr_get_device_name(index: u32) -> *const c_char;
    fn rtlsdr_open(dev: *mut *mut rtlsdr_dev_t, index: u32) -> c_int;
    fn rtlsdr_close(dev: *mut rtlsdr_dev_t) -> c_int;
    fn rtlsdr_set_sample_rate(dev: *mut rtlsdr_dev_t, rate: u32) -> c_int;
    fn rtlsdr_set_center_freq(dev: *mut rtlsdr_dev_t, freq: u32) -> c_int;
    fn rtlsdr_set_freq_correction(dev: *mut rtlsdr_dev_t, ppm: c_int) -> c_int;
    fn rtlsdr_get_tuner_gains(dev: *mut rtlsdr_dev_t, gains: *mut c_int) -> c_int;
    fn rtlsdr_set_tuner_gain_mode(dev: *mut rtlsdr_dev_t, manual: c_int) -> c_int;
    fn rtlsdr_set_tuner_gain(dev: *mut rtlsdr_dev_t, gain: c_int) -> c_int;
    fn rtlsdr_set_agc_mode(dev: *mut rtlsdr_dev_t, on: c_int) -> c_int;
    fn rtlsdr_set_bias_tee(dev: *mut rtlsdr_dev_t, on: c_int) -> c_int;
    fn rtlsdr_reset_buffer(dev: *mut rtlsdr_dev_t) -> c_int;
    fn rtlsdr_read_async(
        dev: *mut rtlsdr_dev_t,
        cb: read_async_cb_t,
        ctx: *mut c_void,
        buf_num: u32,
        buf_len: u32,
    ) -> c_int;
    fn rtlsdr_cancel_async(dev: *mut rtlsdr_dev_t) -> c_int;
}

/// A librtlsdr call returned a non-zero status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub call: &'static str,
    pub code: i32,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} returned {}", self.call, self.code)
    }
}

impl std::error::Error for Error {}

fn check(call: &'static str, code: c_int) -> Result<(), Error> {
    if code == 0 {
        Ok(())
    } else {
        Err(Error { call, code })
    }
}

/// Number of RTL-SDR dongles on the bus.
pub fn device_count() -> u32 {
    // SAFETY: no arguments, no preconditions.
    unsafe { rtlsdr_get_device_count() }
}

/// USB product name of device `index`, empty when unknown.
pub fn device_name(index: u32) -> String {
    // SAFETY: librtlsdr returns a pointer to a static string ("" for a bad
    // index), never NULL in current versions; NULL is handled anyway.
    let p = unsafe { rtlsdr_get_device_name(index) };
    if p.is_null() {
        return String::new();
    }
    // SAFETY: p is a valid NUL-terminated static string (see above).
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

/// An open dongle. Control calls are serialised by an internal mutex and may
/// run on any thread, concurrently with the one thread allowed inside
/// [`Device::read_async`] (a second concurrent `read_async` is refused).
pub struct Device {
    dev: *mut rtlsdr_dev_t,
    /// Held for every control call (register access over USB control
    /// transfers); never held across `read_async`.
    ctl: Mutex<()>,
    /// True while a thread is inside `read_async`.
    streaming: AtomicBool,
}

// SAFETY: the handle is an opaque pointer owned by this struct and only
// freed in Drop, which requires exclusive ownership, so moving the owner to
// another thread is sound.
unsafe impl Send for Device {}
// SAFETY: shared use follows the only concurrency pattern librtlsdr
// supports (the one rtl_tcp relies on): at most one thread streaming in
// rtlsdr_read_async (enforced by `streaming`), control calls from other
// threads one at a time (enforced by `ctl`, since librtlsdr itself does not
// serialise register access), and rtlsdr_cancel_async from any thread (it
// only flips the async state and cancels libusb transfers).
unsafe impl Sync for Device {}

impl Device {
    fn lock(&self) -> MutexGuard<'_, ()> {
        self.ctl.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Opens device `index`.
    pub fn open(index: u32) -> Result<Device, Error> {
        let mut dev: *mut rtlsdr_dev_t = std::ptr::null_mut();
        // SAFETY: `dev` is a valid out-pointer; on success librtlsdr stores a
        // handle that stays valid until rtlsdr_close.
        check("rtlsdr_open", unsafe { rtlsdr_open(&mut dev, index) })?;
        if dev.is_null() {
            return Err(Error {
                call: "rtlsdr_open",
                code: -1,
            });
        }
        Ok(Device {
            dev,
            ctl: Mutex::new(()),
            streaming: AtomicBool::new(false),
        })
    }

    pub fn set_sample_rate(&self, rate: u32) -> Result<(), Error> {
        let _g = self.lock();
        // SAFETY: self.dev is a live handle (invariant of Device).
        check("rtlsdr_set_sample_rate", unsafe {
            rtlsdr_set_sample_rate(self.dev, rate)
        })
    }

    pub fn set_center_freq(&self, hz: u32) -> Result<(), Error> {
        let _g = self.lock();
        // SAFETY: live handle.
        check("rtlsdr_set_center_freq", unsafe {
            rtlsdr_set_center_freq(self.dev, hz)
        })
    }

    pub fn set_freq_correction(&self, ppm: i32) -> Result<(), Error> {
        let _g = self.lock();
        // SAFETY: live handle.
        check("rtlsdr_set_freq_correction", unsafe {
            rtlsdr_set_freq_correction(self.dev, ppm)
        })
    }

    /// Supported tuner gains in tenths of dB, ascending.
    pub fn tuner_gains(&self) -> Result<Vec<i32>, Error> {
        let _g = self.lock();
        // SAFETY: live handle; a NULL array asks only for the count.
        let n = unsafe { rtlsdr_get_tuner_gains(self.dev, std::ptr::null_mut()) };
        if n <= 0 {
            return Err(Error {
                call: "rtlsdr_get_tuner_gains",
                code: n,
            });
        }
        let mut gains = vec![0 as c_int; n as usize];
        // SAFETY: the buffer holds exactly `n` ints, the count just reported.
        let m = unsafe { rtlsdr_get_tuner_gains(self.dev, gains.as_mut_ptr()) };
        if m != n {
            return Err(Error {
                call: "rtlsdr_get_tuner_gains",
                code: m,
            });
        }
        Ok(gains)
    }

    /// `manual == false` selects tuner AGC.
    pub fn set_tuner_gain_mode(&self, manual: bool) -> Result<(), Error> {
        let _g = self.lock();
        // SAFETY: live handle.
        check("rtlsdr_set_tuner_gain_mode", unsafe {
            rtlsdr_set_tuner_gain_mode(self.dev, c_int::from(manual))
        })
    }

    pub fn set_tuner_gain(&self, tenths_db: i32) -> Result<(), Error> {
        let _g = self.lock();
        // SAFETY: live handle.
        check("rtlsdr_set_tuner_gain", unsafe {
            rtlsdr_set_tuner_gain(self.dev, tenths_db)
        })
    }

    pub fn set_agc_mode(&self, on: bool) -> Result<(), Error> {
        let _g = self.lock();
        // SAFETY: live handle.
        check("rtlsdr_set_agc_mode", unsafe {
            rtlsdr_set_agc_mode(self.dev, c_int::from(on))
        })
    }

    pub fn set_bias_tee(&self, on: bool) -> Result<(), Error> {
        let _g = self.lock();
        // SAFETY: live handle.
        check("rtlsdr_set_bias_tee", unsafe {
            rtlsdr_set_bias_tee(self.dev, c_int::from(on))
        })
    }

    pub fn reset_buffer(&self) -> Result<(), Error> {
        let _g = self.lock();
        // SAFETY: live handle.
        check("rtlsdr_reset_buffer", unsafe {
            rtlsdr_reset_buffer(self.dev)
        })
    }

    /// Streams until [`Device::cancel_async`] is called or the device fails,
    /// calling `f` with every USB buffer on the calling thread. Returns the
    /// librtlsdr status (an error after a USB unplug).
    pub fn read_async(
        &self,
        buf_num: u32,
        buf_len: u32,
        f: &mut (dyn FnMut(&[u8]) + Send),
    ) -> Result<(), Error> {
        if self.streaming.swap(true, Ordering::AcqRel) {
            return Err(Error {
                call: "rtlsdr_read_async (already streaming)",
                code: -16,
            });
        }
        let mut cb: &mut (dyn FnMut(&[u8]) + Send) = f;
        let ctx = &mut cb as *mut &mut (dyn FnMut(&[u8]) + Send) as *mut c_void;
        // SAFETY: `ctx` points to `cb` on this stack frame. On a normal
        // cancel, rtlsdr_read_async does not return before all its transfers
        // have completed or been cancelled, so `cb` outlives every callback.
        // (After a fatal libusb event error librtlsdr frees the transfers
        // itself and returns; the caller then treats the stream as ended
        // and stops issuing control transfers.) The callback runs from
        // libusb event handling, usually on this thread but possibly on
        // another thread that drives libusb events at the same moment (a
        // synchronous control transfer, such as a retune on the tuner
        // thread), which is why the closure must be Send. libusb's event
        // lock lets only one thread handle events at a time, so callbacks
        // never run concurrently and the &mut is never aliased.
        let rc = unsafe { rtlsdr_read_async(self.dev, trampoline, ctx, buf_num, buf_len) };
        self.streaming.store(false, Ordering::Release);
        check("rtlsdr_read_async", rc)
    }

    /// Makes a concurrent [`Device::read_async`] return.
    pub fn cancel_async(&self) -> Result<(), Error> {
        // SAFETY: live handle; cancel_async is the one call meant to run on
        // another thread while read_async streams (see the Sync impl).
        check("rtlsdr_cancel_async", unsafe {
            rtlsdr_cancel_async(self.dev)
        })
    }
}

extern "C" fn trampoline(buf: *mut c_uchar, len: u32, ctx: *mut c_void) {
    if buf.is_null() || ctx.is_null() {
        return;
    }
    // SAFETY: ctx was created in read_async from a `&mut &mut (dyn FnMut +
    // Send)` that lives until rtlsdr_read_async returns, which happens only
    // after the last callback. Callbacks are serialised by libusb's event
    // lock (see read_async), so this is the only live reference to it.
    let cb = unsafe { &mut *(ctx as *mut &mut (dyn FnMut(&[u8]) + Send)) };
    // SAFETY: librtlsdr hands a buffer of exactly `len` bytes that stays
    // valid until the callback returns.
    let data = unsafe { std::slice::from_raw_parts(buf, len as usize) };
    cb(data);
}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: exclusive ownership; the handle is not used after this. A
        // reader thread cannot still be inside read_async because it borrows
        // the Device (through an Arc) and Drop only runs once every borrow
        // has ended.
        unsafe {
            rtlsdr_close(self.dev);
        }
    }
}
