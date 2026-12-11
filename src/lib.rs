// SPDX-License-Identifier: GPL-3.0-or-later
//! sdr-hopper: one RTL-SDR shared between readsb (ADS-B, 1090 MHz) and
//! rtl_433 (a periodic 433.92 MHz sensor) by retuning only around predicted
//! bursts. See docs/design.md.
#![forbid(unsafe_code)]

pub mod acquire;
pub mod band;
pub mod config;
pub mod config_check;
pub mod defaults;
pub mod learner;
pub mod scheduler;
pub mod state;
pub mod time;
#[cfg(test)]
mod world_sim;
