// SPDX-License-Identifier: GPL-3.0-or-later
//! Radio backends: librtlsdr, synthetic signal generator, file replay. All
//! deliver 2.4 Msps CU8 in fixed-size buffers from their own thread and
//! retune without stopping the stream.

use std::sync::Arc;

use crate::band::Band;
use crate::config::RadioCfg;

/// Called on the backend's streaming thread for every buffer. Must not block
/// or allocate.
pub type BufferSink = Box<dyn FnMut(&[u8]) + Send>;

pub trait Radio: Send + Sync {
    /// Short description for logs, e.g. "rtlsdr:0" or "sim".
    fn name(&self) -> String;
    /// Blocking retune (gain for the band, then centre frequency). Callable
    /// from any thread while streaming.
    fn tune(&self, band: Band) -> anyhow::Result<()>;
    /// Starts streaming on a new thread.
    fn start(&self, sink: BufferSink) -> anyhow::Result<()>;
    /// Stops streaming and joins the thread. Idempotent; a no-op if never
    /// started.
    fn stop(&self);
    /// True once the stream ended without `stop` (device unplugged, end of
    /// a replayed file).
    fn stream_ended(&self) -> bool;
}

/// `spec`: "rtlsdr", "sim:<k=v,...>" or "file:<path-prefix>".
pub fn open(spec: &str, cfg: &RadioCfg) -> anyhow::Result<Arc<dyn Radio>> {
    let (kind, opts) = spec.split_once(':').unwrap_or((spec, ""));
    match kind {
        #[cfg(feature = "rtlsdr")]
        "rtlsdr" => Ok(Arc::new(rtlsdr::RtlRadio::open(cfg)?)),
        #[cfg(not(feature = "rtlsdr"))]
        "rtlsdr" => anyhow::bail!("built without librtlsdr support (feature \"rtlsdr\")"),
        "sim" => Ok(Arc::new(sim::SimRadio::open(opts, cfg)?)),
        "file" => Ok(Arc::new(file::FileRadio::open(opts, cfg)?)),
        _ => anyhow::bail!("unknown radio {spec:?} (use rtlsdr, sim:<opts> or file:<prefix>)"),
    }
}

pub mod file;
#[cfg(feature = "rtlsdr")]
pub mod rtlsdr;
pub mod sim;
