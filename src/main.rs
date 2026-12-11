// SPDX-License-Identifier: GPL-3.0-or-later
//! sdr-hopper command line.
#![forbid(unsafe_code)]

use std::io::IsTerminal;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use sdr_hopper::app::App;
use sdr_hopper::config::{Config, LogLevel};
use tracing::error;

#[derive(Parser, Debug)]
#[command(
    version,
    about = "One RTL-SDR for ADS-B (readsb) and a periodic 433 MHz sensor (rtl_433)"
)]
struct Cli {
    /// JSON configuration file.
    #[arg(long)]
    config: Option<PathBuf>,
    /// rtlsdr | sim:<k=v,...> | file:<path-prefix>
    #[arg(long, default_value = "rtlsdr")]
    radio: String,
    /// Measure N retunes while streaming and print a JSON summary.
    #[arg(long, value_name = "N")]
    bench_retune: Option<usize>,
    /// Record raw IQ across segments, e.g. 1090:10s,433:65s (needs --out).
    #[arg(long, value_name = "SPEC", requires = "out")]
    record: Option<String>,
    /// Output prefix for --record.
    #[arg(long, value_name = "PREFIX")]
    out: Option<String>,
}

fn init_log(level: LogLevel) {
    let lvl = match level {
        LogLevel::Debug => tracing::Level::DEBUG,
        LogLevel::Info => tracing::Level::INFO,
        LogLevel::Warn => tracing::Level::WARN,
        LogLevel::Error => tracing::Level::ERROR,
    };
    tracing_subscriber::fmt()
        .with_max_level(lvl)
        .with_writer(std::io::stderr)
        .with_target(false)
        .with_ansi(std::io::stderr().is_terminal())
        .init();
}

fn run(cli: &Cli, cfg: Config) -> anyhow::Result<i32> {
    if let Some(n) = cli.bench_retune {
        sdr_hopper::bench::bench_retune(&cfg, &cli.radio, n)?;
        return Ok(0);
    }
    if let (Some(spec), Some(out)) = (&cli.record, &cli.out) {
        sdr_hopper::record::record_capture(&cfg, &cli.radio, spec, out)?;
        return Ok(0);
    }
    Ok(App::start(cfg, &cli.radio)?.run())
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let cfg = match &cli.config {
        Some(p) => Config::load(p),
        None => Ok(Config {
            mode: sdr_hopper::config::RunMode::AdsbOnly,
            ..Config::default()
        }),
    };
    let cfg = match cfg {
        Ok(c) => c,
        Err(e) => {
            init_log(LogLevel::Info);
            error!("{e}");
            return ExitCode::from(2);
        }
    };
    init_log(cfg.log_level);
    match run(&cli, cfg) {
        Ok(code) => ExitCode::from(code.clamp(0, 255) as u8),
        Err(e) => {
            error!("{e:#}");
            ExitCode::from(1)
        }
    }
}
