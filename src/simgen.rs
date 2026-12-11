// SPDX-License-Identifier: GPL-3.0-or-later
//! Synthetic test signals at 2.4 Msps: Emax-W6 FSK frames (rtl_433 protocol
//! 215) and Mode S DF17 squitters. Validated against the stock decoders: the
//! Emax frame decodes in rtl_433 as model "Emax-W6", id 1428, channel 4.

use std::f64::consts::PI;

pub const EMAX_FRAME_BYTES: usize = 47;
pub const EMAX_REPEATS: usize = 3;
pub const EMAX_BIT_US: f64 = 90.0;
pub const EMAX_DEV_HZ: f64 = 40_000.0;
pub const MODES_TEST_FRAME: &str = "8D4840D6202CC371C32CE0576098";

const PREAMBLE: [u8; 12] = [
    0xff, 0xff, 0x80, 0x00, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xca, 0xca, 0x54,
];
/// Sample payload from the rtl_433 decoder comment (31 bytes before checksum).
const PAYLOAD: [u8; 31] = [
    0xaa, 0x04, 0x59, 0x41, 0x06, 0x1f, 0x42, 0x01, 0x01, 0x01, 0x81, 0x01, 0x16, 0x01, 0x01, 0x01,
    0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x9d,
];

/// Bytes of one Emax frame (preamble, 33-byte payload with checksum, 2 zero
/// bytes).
pub fn emax_frame() -> [u8; EMAX_FRAME_BYTES] {
    let mut out = [0u8; EMAX_FRAME_BYTES];
    out[..12].copy_from_slice(&PREAMBLE);
    out[12..43].copy_from_slice(&PAYLOAD);
    let sum: u32 = PAYLOAD.iter().map(|&b| u32::from(b)).sum();
    out[43] = (sum & 0xff) as u8;
    out[44] = 0x9e;
    out
}

/// Number of samples of the FSK burst (repeats included) at `rate`.
pub fn emax_samples(rate: f64) -> usize {
    let bits = EMAX_FRAME_BYTES * 8 * EMAX_REPEATS;
    (bits as f64 * rate * EMAX_BIT_US * 1e-6) as usize
}

/// Writes the unit-amplitude complex burst as interleaved I,Q floats into
/// `iq`. Returns the sample count: min of `iq.len() / 2` and
/// [`emax_samples`].
pub fn emax_waveform(iq: &mut [f32], rate: f64, dev_hz: f64) -> usize {
    let frame = emax_frame();
    let nbits = EMAX_FRAME_BYTES * 8 * EMAX_REPEATS;
    let n = emax_samples(rate).min(iq.len() / 2);
    let spb = rate * EMAX_BIT_US * 1e-6;
    let mut phase = 0.0f64;
    for (i, s) in iq[..2 * n].chunks_exact_mut(2).enumerate() {
        let b = ((i as f64 / spb) as usize).min(nbits - 1);
        let byte = (b / 8) % EMAX_FRAME_BYTES;
        let bit = (frame[byte] >> (7 - b % 8)) & 1;
        phase += 2.0 * PI * if bit != 0 { dev_hz } else { -dev_hz } / rate;
        s[0] = phase.cos() as f32;
        s[1] = phase.sin() as f32;
    }
    n
}

/// Hex digit value; anything else reads as all ones (the C returned -1).
fn hex_nibble(c: u8) -> u8 {
    match c {
        b'0'..=b'9' => c - b'0',
        b'a'..=b'f' => c - b'a' + 10,
        b'A'..=b'F' => c - b'A' + 10,
        _ => 0xf,
    }
}

/// Mode S frame from `hex` (14 bytes for DF17) at 2.4 Msps: preamble + PPM
/// bits built at 12 MHz and averaged by 5. Real amplitude 0..1, written to
/// `amp`. Returns the sample count.
pub fn modes_waveform(amp: &mut [f32], hex: &str) -> usize {
    const CH: usize = 6;
    const MAXBITS: usize = 112;
    const HI: usize = (16 + 2 * MAXBITS) * CH + 10;
    const PRE: [usize; 4] = [0, 2, 7, 9]; // 0.5 us chips with a pulse
    const OFF: usize = 3; // arbitrary sub-sample phase
    let mut hi = [0.0f32; HI];
    let hex = hex.as_bytes();
    let nbits = (hex.len() * 4).min(MAXBITS);
    let mut pulse = |chip: usize| hi[OFF + chip * CH..OFF + (chip + 1) * CH].fill(1.0);
    PRE.iter().for_each(|&c| pulse(c));
    for i in 0..nbits {
        let bit = (hex_nibble(hex[i / 4]) >> (3 - i % 4)) & 1;
        pulse(16 + 2 * i + usize::from(bit == 0));
    }
    let total = OFF + (16 + 2 * nbits) * CH + 7;
    let n = (total / 5).min(amp.len());
    for (i, a) in amp[..n].iter_mut().enumerate() {
        let h = &hi[5 * i..5 * i + 5];
        *a = (h[0] + h[1] + h[2] + h[3] + h[4]) / 5.0;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filler::{quant, xorshift};
    use crate::fir::Decimator;
    use std::path::PathBuf;
    use std::process::Command;

    const RATE: f64 = 2_400_000.0;

    /// Box-Muller normal deviate from a xorshift stream.
    fn gauss(s: &mut u32) -> f64 {
        let u = (f64::from(xorshift(s)) + 1.0) / (f64::from(u32::MAX) + 2.0);
        let v = (f64::from(xorshift(s)) + 1.0) / (f64::from(u32::MAX) + 2.0);
        (-2.0 * u.ln()).sqrt() * (2.0 * PI * v).cos()
    }

    fn have(bin: &str) -> bool {
        std::env::var_os("PATH")
            .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(bin).is_file()))
    }

    fn tmp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("sdrh_{}_{name}", std::process::id()))
    }

    #[test]
    fn frame_layout() {
        let f = emax_frame();
        assert_eq!(f[0], 0xff);
        assert_eq!(f[11], 0x54);
        let s: u32 = f[12..43].iter().map(|&b| u32::from(b)).sum();
        assert_eq!(u32::from(f[43]), s & 0xff);
        assert_eq!(f[44], 0x9e);
        assert_eq!(f[46], 0);
        // 1128 bits at 90 us: 101.5 ms
        assert!((emax_samples(RATE) as f64 / RATE - 0.10152).abs() < 1e-4);
    }

    #[test]
    fn fsk_unit_amplitude() {
        let mut iq = vec![0f32; 2 * 300_000];
        let n = emax_waveform(&mut iq, RATE, EMAX_DEV_HZ);
        assert_eq!(n, emax_samples(RATE));
        let maxdev = iq[..2 * n]
            .chunks_exact(2)
            .map(|s| (f64::from(s[0]).hypot(f64::from(s[1])) - 1.0).abs())
            .fold(0.0, f64::max);
        assert!(maxdev < 1e-5);
        assert_eq!(emax_waveform(&mut iq[..20], RATE, EMAX_DEV_HZ), 10);
    }

    #[test]
    fn modes_pulses() {
        let mut a = [0f32; 400];
        let n = modes_waveform(&mut a, MODES_TEST_FRAME);
        // (16 + 224 chips) * 6 / 5 = 288 samples
        assert!((288..=292).contains(&n));
        let sum: f64 = a[..n].iter().map(|&x| f64::from(x)).sum();
        // 4 preamble chips + 112 data chips, 6 hi samples each, /5
        assert!((sum - (4.0 + 112.0) * 6.0 / 5.0).abs() < 0.01);
        assert_eq!(modes_waveform(&mut a[..5], MODES_TEST_FRAME), 5);
        assert_eq!(hex_nibble(b'g'), 0xf);
        assert_eq!(hex_nibble(b'b'), 11);
    }

    #[test]
    fn rtl433_decodes_decimated_emax() {
        if !have("rtl_433") {
            tracing::info!("skipped: rtl_433 not in PATH");
            return;
        }
        let (pre, nb) = ((0.3 * RATE) as usize, emax_samples(RATE));
        let tot = 2 * pre + nb;
        let mut iq = vec![0f32; 2 * nb];
        emax_waveform(&mut iq, RATE, EMAX_DEV_HZ);
        let mut s = 12345u32;
        let mut raw = vec![0u8; 2 * tot];
        for i in 0..tot {
            let on = i >= pre && i < pre + nb;
            for c in 0..2 {
                let sig = if on {
                    12.0 * f64::from(iq[2 * (i - pre) + c])
                } else {
                    0.0
                };
                raw[2 * i + c] = quant(sig + 3.0 * gauss(&mut s));
            }
        }
        let mut dec = vec![0u8; 2 * tot / 10 + 64];
        let n = Decimator::new(3.0).process(&raw, &mut dec);
        let path = tmp("emax_240k.cu8");
        std::fs::write(&path, &dec[..2 * n]).expect("write capture");
        let out = Command::new("rtl_433")
            .args(["-R", "215", "-F", "json", "-s", "240k", "-r"])
            .arg(format!("cu8:{}", path.display()))
            .output()
            .expect("run rtl_433");
        let _ = std::fs::remove_file(&path);
        let text = String::from_utf8_lossy(&out.stdout);
        let ev = text
            .lines()
            .filter_map(crate::events::parse_event)
            .find(|e| e.model == "Emax-W6");
        let ev = ev.expect("rtl_433 decoded no Emax-W6 frame");
        assert_eq!((ev.id, ev.channel), (Some(1428), Some(4)));
    }

    #[test]
    fn readsb_decodes_modes() {
        if !have("readsb") {
            tracing::info!("skipped: readsb not in PATH");
            return;
        }
        const GAP: usize = 24_000;
        const FR: usize = 20;
        let mut a = [0f32; 400];
        let n = modes_waveform(&mut a, MODES_TEST_FRAME);
        let tot = FR * (GAP + n) + GAP;
        let mut s = 777u32;
        let mut raw = vec![0u8; 2 * tot];
        for i in 0..tot {
            let k = i % (GAP + n);
            let on = i < FR * (GAP + n) && k >= GAP;
            let sig = if on {
                60.0 * f64::from(a[k - GAP])
            } else {
                0.0
            };
            raw[2 * i] = quant(sig + 2.0 * gauss(&mut s));
            raw[2 * i + 1] = quant(2.0 * gauss(&mut s));
        }
        let path = tmp("modes.uc8");
        std::fs::write(&path, &raw).expect("write capture");
        let out = Command::new("readsb")
            .args(["--device-type", "ifile", "--ifile"])
            .arg(&path)
            .args(["--iformat", "UC8", "--stats"])
            .output()
            .expect("run readsb");
        let _ = std::fs::remove_file(&path);
        let text = String::from_utf8_lossy(&out.stdout).into_owned()
            + &String::from_utf8_lossy(&out.stderr);
        let good = text.lines().filter(|l| {
            let w: Vec<&str> = l.split_whitespace().collect();
            w.len() >= 2 && w[0] == "20" && l.contains("accepted with correct CRC")
        });
        assert_eq!(good.count(), 1, "readsb output:\n{text}");
    }
}
