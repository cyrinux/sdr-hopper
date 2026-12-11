// SPDX-License-Identifier: GPL-3.0-or-later
//! rtl_433 JSON lines -> events matched against the `track` list.

use serde_json::Value;

use crate::config::TrackCfg;

/// Longest accepted model name (the C kept it in a `char[CFG_STR]`, 128).
const MODEL_MAX: usize = 127;
/// Longest line [`LineBuf`] passes on (the C buffer was 8192 bytes).
const LINE_MAX: usize = 8191;

/// One decoded rtl_433 message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RtlEvent {
    pub model: String,
    pub id: Option<i64>,
    pub channel: Option<i64>,
}

/// rtl_433 prints ids and channels as numbers for most devices and as strings
/// for some; accept both when the value is an integer.
fn int_field(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => n.as_i64().or_else(|| {
            let f = n.as_f64()?;
            (f == f.floor() && f.abs() < 9.2e18).then_some(f as i64)
        }),
        Value::String(s) => s.trim_start().parse::<i64>().ok(),
        _ => None,
    }
}

/// Parses one line. `None` when it is not a JSON object with a string
/// `model` (status lines, garbage, partial lines).
pub fn parse_event(line: &str) -> Option<RtlEvent> {
    let v: Value = serde_json::from_str(line).ok()?;
    let obj = v.as_object()?;
    let model = obj.get("model")?.as_str()?;
    if model.len() > MODEL_MAX {
        return None;
    }
    Some(RtlEvent {
        model: model.to_owned(),
        id: int_field(obj.get("id")),
        channel: int_field(obj.get("channel")),
    })
}

/// True when `ev` has the model of `t` and, if `t` names a channel, that
/// channel. Which id is followed is decided by [`crate::idtrack`].
pub fn same_sensor_kind(ev: &RtlEvent, t: &TrackCfg) -> bool {
    ev.model == t.model && t.channel.is_none_or(|ch| ev.channel == Some(ch))
}

/// Index of the first matching track entry. A track with `id: None` matches
/// any id; one with a channel requires the event to carry that channel.
pub fn match_track(ev: &RtlEvent, tracks: &[TrackCfg]) -> Option<usize> {
    tracks.iter().position(|t| {
        ev.model == t.model
            && t.id.is_none_or(|id| ev.id == Some(id))
            && t.channel.is_none_or(|ch| ev.channel == Some(ch))
    })
}

/// Accumulates bytes from a pipe and yields complete lines.
#[derive(Debug, Default)]
pub struct LineBuf {
    buf: Vec<u8>,
    /// Dropping the rest of an over-long line, up to its newline.
    dropping: bool,
    overflows: u64,
}

impl LineBuf {
    pub fn new() -> LineBuf {
        LineBuf {
            buf: Vec::with_capacity(LINE_MAX),
            dropping: false,
            overflows: 0,
        }
    }

    /// Number of over-long lines dropped.
    pub fn overflows(&self) -> u64 {
        self.overflows
    }

    /// Appends `data`; calls `f` for every complete line (without the
    /// newline, invalid UTF-8 replaced). Lines over 8191 bytes are dropped
    /// and counted.
    pub fn feed(&mut self, data: &[u8], mut f: impl FnMut(&str)) {
        for &c in data {
            if c == b'\n' {
                if !self.dropping {
                    f(&String::from_utf8_lossy(&self.buf));
                }
                self.buf.clear();
                self.dropping = false;
            } else if self.dropping {
                continue;
            } else if self.buf.len() < LINE_MAX {
                self.buf.push(c);
            } else {
                self.overflows += 1;
                self.dropping = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(model: &str, id: Option<i64>, channel: Option<i64>) -> TrackCfg {
        TrackCfg {
            model: model.into(),
            id,
            channel,
            ..TrackCfg::default()
        }
    }

    #[test]
    fn real_lines() {
        let emax = r#"{"time" : "2024-01-01 12:00:00", "model" : "Emax-W6", "id" : 1428, "channel" : 4, "battery_ok" : 1, "temperature_C" : 8.5, "humidity" : 77, "wind_avg_km_h" : 1.6, "mic" : "CHECKSUM"}"#;
        let e = parse_event(emax).expect("emax line");
        assert_eq!(e.model, "Emax-W6");
        assert_eq!(e.id, Some(1428));
        assert_eq!(e.channel, Some(4));
        let e = parse_event(r#"{"model":"Foo","id":"0042","channel":"A"}"#).expect("foo");
        assert_eq!(e.id, Some(42));
        assert_eq!(e.channel, None);
        let e = parse_event(r#"{"model":"F","id":-3.0,"channel":""}"#).expect("f");
        assert_eq!((e.id, e.channel), (Some(-3), None));
    }

    #[test]
    fn malformed() {
        assert!(parse_event("").is_none());
        assert!(parse_event(r#"{"time":"x"}"#).is_none());
        assert!(parse_event(r#"{"model":5}"#).is_none());
        assert!(parse_event(r#"["model"]"#).is_none());
        assert!(parse_event(r#"{"model":"Emax-W6","#).is_none());
        assert!(parse_event("Found Rafael Micro R820T tuner").is_none());
        let long = format!(r#"{{"model":"{}"}}"#, "m".repeat(MODEL_MAX + 1));
        assert!(parse_event(&long).is_none());
        let e = parse_event(r#"{"model":"X","id":1.5}"#).expect("x");
        assert_eq!(e.id, None);
        let e = parse_event(r#"{"model":"X","id":true}"#).expect("x");
        assert_eq!(e.id, None);
    }

    #[test]
    fn matching() {
        let tracks = [
            track("Emax-W6", Some(1428), None),
            track("Acurite-Tower", Some(7), Some(2)),
            track("AnyId", None, None),
        ];
        let mut e = RtlEvent {
            model: "Emax-W6".into(),
            id: Some(1428),
            channel: None,
        };
        assert_eq!(match_track(&e, &tracks), Some(0));
        e.id = Some(3813);
        assert_eq!(match_track(&e, &tracks), None);
        e.model = "Acurite-Tower".into();
        e.id = Some(7);
        assert_eq!(match_track(&e, &tracks), None); // channel missing
        e.channel = Some(2);
        assert_eq!(match_track(&e, &tracks), Some(1));
        e.channel = Some(3);
        assert_eq!(match_track(&e, &tracks), None);
        e.model = "AnyId".into();
        e.id = None;
        assert_eq!(match_track(&e, &tracks), Some(2));
        e.model = "Emax-W6".into();
        assert_eq!(match_track(&e, &tracks), None);
    }

    #[test]
    fn line_splitting() {
        let mut lb = LineBuf::new();
        let mut lines: Vec<String> = Vec::new();
        lb.feed(b"ab", |l| lines.push(l.into()));
        assert!(lines.is_empty());
        lb.feed(b"c\nde\n\nf", |l| lines.push(l.into()));
        assert_eq!(lines, ["abc", "de", ""]);
        lb.feed(&[b'x'; 10_000], |l| lines.push(l.into()));
        lb.feed(b"\nok\n", |l| lines.push(l.into()));
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[3], "ok");
        assert_eq!(lb.overflows(), 1);
        // 8191 bytes still pass; the flag only drops to the next newline.
        lb.feed(&[b'y'; LINE_MAX], |l| lines.push(l.into()));
        lb.feed(b"\n", |l| lines.push(l.len().to_string()));
        assert_eq!(lines[4], "8191");
        assert_eq!(LineBuf::default().overflows(), 0);
    }
}
