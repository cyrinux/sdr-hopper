// SPDX-License-Identifier: GPL-3.0-or-later
//! sdr-hopper: one RTL-SDR shared between readsb (ADS-B, 1090 MHz) and
//! rtl_433 (a periodic 433.92 MHz sensor) by retuning only around predicted
//! bursts. See docs/design.md.
#![forbid(unsafe_code)]

pub mod acquire;
pub mod app;
pub mod band;
pub mod bench;
pub mod child;
pub mod clockslave;
pub mod config;
pub mod config_check;
#[cfg(test)]
mod config_tests;
pub mod defaults;
pub mod events;
pub mod filler;
pub mod fir;
pub mod http;
pub mod idtrack;
pub mod learner;
pub mod mqtt;
pub mod radio;
pub mod record;
pub mod router;
pub mod rtltcp;
pub mod scheduler;
pub mod simgen;
pub mod sink;
pub mod state;
pub mod status;
pub mod time;
pub mod tuner;
pub mod web;
#[cfg(test)]
mod world_sim;
