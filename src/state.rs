// SPDX-License-Identifier: GPL-3.0-or-later
//! Learner persistence: the state file, written atomically. Phases are stored
//! as Unix time so a restart can resume tracking. Everything read back is
//! validated: a bad device entry restarts that device in SEARCH.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::defaults::MAX_TRACK;
use crate::learner::{Snapshot, Tracker};
use crate::scheduler::Sched;

#[path = "state_check.rs"]
mod check;

pub use check::Reject;

pub const STATE_VERSION: u32 = 1;
/// Larger files are not state files.
pub const STATE_MAX_BYTES: u64 = 64 * 1024;
/// On-disk id of a track entry that matches any id (the C `-1`).
const ANY_ID: i64 = -1;

#[derive(Debug, thiserror::Error)]
pub enum StateError {
    #[error("{path}: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
    #[error("state file is larger than {STATE_MAX_BYTES} bytes")]
    TooLarge,
    #[error("invalid state: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unsupported state version")]
    Version,
}

fn io_err(path: &Path) -> impl FnOnce(std::io::Error) -> StateError + '_ {
    move |source| StateError::Io {
        path: path.display().to_string(),
        source,
    }
}

/// One device as saved.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedDev {
    pub model: String,
    pub id: Option<i64>,
    pub channel: Option<i64>,
    /// false: only the period is known (fast relock).
    pub tracking: bool,
    pub period: f64,
    pub phi_unix: f64,
    pub cov: [[f64; 2]; 2],
    pub sm: f64,
    pub hit_rate: f64,
    /// Id followed when saved, when it differs from the configured one
    /// (adopted after a battery change, or locked onto without `id`).
    pub matched_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SavedState {
    pub saved_unix: f64,
    pub devices: Vec<SavedDev>,
}

#[derive(Serialize)]
struct WireOut<'a> {
    version: u32,
    saved_unix: f64,
    devices: Vec<DevOut<'a>>,
}

#[derive(Serialize)]
struct DevOut<'a> {
    model: &'a str,
    id: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    channel: Option<i64>,
    tracking: bool,
    period: f64,
    phi_unix: f64,
    #[serde(rename = "C")]
    cov: [f64; 3],
    sm: f64,
    hit_rate: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    matched_id: Option<i64>,
}

#[derive(Deserialize)]
struct WireIn {
    version: f64,
    saved_unix: f64,
    devices: Vec<serde_json::Value>,
}

/// Numbers are read as f64, as the C wrote them, and checked afterwards.
#[derive(Deserialize)]
struct DevIn {
    model: String,
    id: f64,
    #[serde(default)]
    channel: Option<f64>,
    #[serde(default)]
    tracking: bool,
    period: f64,
    phi_unix: f64,
    #[serde(rename = "C")]
    cov: [f64; 3],
    sm: f64,
    hit_rate: f64,
    #[serde(default)]
    matched_id: Option<f64>,
}

impl SavedDev {
    fn to_wire(&self) -> DevOut<'_> {
        DevOut {
            model: &self.model,
            id: self.id.unwrap_or(ANY_ID),
            channel: self.channel,
            tracking: self.tracking,
            period: self.period,
            phi_unix: self.phi_unix,
            cov: [self.cov[0][0], self.cov[0][1], self.cov[1][1]],
            sm: self.sm,
            hit_rate: self.hit_rate,
            matched_id: self.matched_id,
        }
    }

    fn from_wire(v: serde_json::Value) -> Result<SavedDev, Reject> {
        let d: DevIn = serde_json::from_value(v).map_err(|_| Reject::Malformed)?;
        let dev = SavedDev {
            model: d.model,
            id: check::id_from_wire(d.id, ANY_ID)?,
            channel: d.channel.map(check::channel_from_wire).transpose()?,
            tracking: d.tracking,
            period: d.period,
            phi_unix: d.phi_unix,
            cov: [[d.cov[0], d.cov[1]], [d.cov[1], d.cov[2]]],
            sm: d.sm,
            hit_rate: d.hit_rate,
            matched_id: d
                .matched_id
                .map(|v| check::id_from_wire(v, ANY_ID))
                .transpose()?
                .flatten(),
        };
        check::device(&dev)?;
        Ok(dev)
    }

    fn matches(&self, t: &crate::config::TrackCfg) -> bool {
        t.model == self.model && t.id == self.id && t.channel == self.channel
    }
}

impl SavedState {
    /// The devices worth saving: tracking ones, and searching ones that keep
    /// a period for fast relock.
    pub fn capture(s: &Sched, c: &Config, mono: f64, wall: f64) -> SavedState {
        let devices = s
            .dev
            .iter()
            .zip(&c.track)
            .filter(|(d, _)| d.trk.is_tracking() || d.trk.p_old > 0.0)
            .map(|(d, t)| {
                let tracking = d.trk.is_tracking();
                SavedDev {
                    model: t.model.clone(),
                    id: t.id,
                    channel: t.channel,
                    tracking,
                    period: if tracking { d.trk.period } else { d.trk.p_old },
                    phi_unix: if tracking {
                        d.trk.phi - mono + wall
                    } else {
                        0.0
                    },
                    cov: d.trk.cov,
                    sm: d.trk.sm,
                    hit_rate: d.trk.hit_rate,
                    matched_id: None,
                }
            })
            .collect();
        SavedState {
            saved_unix: wall,
            devices,
        }
    }

    /// Records the ids the track entries follow (by track index); kept only
    /// where they differ from the configured id.
    pub fn with_matched(mut self, c: &Config, followed: &[Option<i64>]) -> SavedState {
        for d in &mut self.devices {
            if let Some(i) = c.track.iter().position(|t| d.matches(t)) {
                let f = followed.get(i).copied().flatten();
                d.matched_id = f.filter(|&f| Some(f) != c.track[i].id);
            }
        }
        self
    }

    /// The followed id saved for each track entry (by track index).
    pub fn matched_ids(&self, c: &Config) -> Vec<Option<i64>> {
        c.track
            .iter()
            .map(|t| {
                self.devices
                    .iter()
                    .find(|d| d.matches(t))
                    .and_then(|d| d.matched_id)
            })
            .collect()
    }

    /// Restores every saved device that matches a track entry; `mono` and
    /// `wall` are the current monotonic and Unix times.
    pub fn apply(&self, s: Sched, c: &Config, mono: f64, wall: f64) -> Sched {
        self.devices
            .iter()
            .fold(s, |s, d| self.apply_dev(s, d, c, mono, wall))
            .tick(mono)
    }

    fn apply_dev(&self, s: Sched, d: &SavedDev, c: &Config, mono: f64, wall: f64) -> Sched {
        let age = wall - self.saved_unix;
        let Some(i) = c.track.iter().position(|t| d.matches(t)) else {
            return s;
        };
        if i >= s.dev.len() {
            return s;
        }
        let mut s = s;
        let dev = &mut s.dev[i];
        dev.trk = match check::apply(d, &dev.tp.lc, self.saved_unix, age) {
            Err(why) => {
                tracing::warn!(model = ?d.model, id = ?d.id, "ignoring saved state: {why}");
                Tracker::new()
            }
            Ok(()) if !d.tracking => Tracker {
                p_old: d.period,
                ..Tracker::new()
            },
            Ok(()) => {
                let snap = Snapshot {
                    period: d.period,
                    // Unix phase to this process's monotonic clock.
                    phi: d.phi_unix - wall + mono,
                    cov: d.cov,
                    sm: d.sm,
                    hit_rate: d.hit_rate,
                    age,
                };
                let t = Tracker::restore(&snap, &dev.tp, mono);
                tracing::info!(
                    "restored {:?}/{:?}: {}, period {:.4} s, saved {:.0} s ago",
                    d.model,
                    d.id,
                    t.st.name(),
                    d.period,
                    age
                );
                t
            }
        };
        s
    }

    /// JSON text, in the format of the C daemon.
    pub fn encode(&self) -> Result<String, StateError> {
        let wire = WireOut {
            version: STATE_VERSION,
            saved_unix: self.saved_unix,
            devices: self.devices.iter().map(SavedDev::to_wire).collect(),
        };
        Ok(serde_json::to_string(&wire)?)
    }

    /// Parses a state file. Invalid device entries are dropped (at most
    /// MAX_TRACK valid ones are kept); a bad envelope is an error.
    pub fn decode(json: &str) -> Result<SavedState, StateError> {
        let w: WireIn = serde_json::from_str(json)?;
        if w.version != f64::from(STATE_VERSION) || !w.saved_unix.is_finite() {
            return Err(StateError::Version);
        }
        let devices = w
            .devices
            .into_iter()
            .filter_map(|v| {
                SavedDev::from_wire(v)
                    .map_err(|why| tracing::warn!("dropping saved device: {why}"))
                    .ok()
            })
            .take(MAX_TRACK)
            .collect();
        Ok(SavedState {
            saved_unix: w.saved_unix,
            devices,
        })
    }

    /// Writes atomically: temporary file, fsync, rename, fsync of the
    /// directory.
    pub fn save(&self, path: &Path) -> Result<(), StateError> {
        let r = self
            .encode()
            .and_then(|txt| write_atomic(path, txt.as_bytes()));
        if let Err(e) = &r {
            tracing::warn!("cannot save state to {}: {e}", path.display());
        }
        r
    }

    pub fn load(path: &Path) -> Result<SavedState, StateError> {
        let f = File::open(path).map_err(io_err(path))?;
        let r = read_capped(f, path).and_then(|txt| SavedState::decode(&txt));
        if let Err(e) = &r {
            tracing::warn!("ignoring unreadable state file {}: {e}", path.display());
        }
        r
    }
}

fn read_capped(f: File, path: &Path) -> Result<String, StateError> {
    let mut txt = String::new();
    f.take(STATE_MAX_BYTES + 1)
        .read_to_string(&mut txt)
        .map_err(io_err(path))?;
    if txt.len() as u64 > STATE_MAX_BYTES {
        return Err(StateError::TooLarge);
    }
    Ok(txt)
}

fn tmp_path(path: &Path) -> PathBuf {
    let mut s = OsString::from(path.as_os_str());
    s.push(".tmp");
    PathBuf::from(s)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), StateError> {
    let tmp = tmp_path(path);
    let written = File::create(&tmp)
        .and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all()))
        .and_then(|()| fs::rename(&tmp, path));
    if let Err(e) = written {
        // Best effort: do not leave a partial temporary file behind.
        let _ = fs::remove_file(&tmp);
        return Err(io_err(path)(e));
    }
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    // The rename is durable once the directory is synced; some file
    // systems refuse to sync a directory, which is not an error here.
    let _ = File::open(dir).and_then(|d| d.sync_all());
    Ok(())
}

#[cfg(test)]
#[path = "state_tests.rs"]
mod tests;
