// SPDX-License-Identifier: GPL-3.0-or-later
//! Command lines of the two stock decoders.

use crate::child::ChildSpec;
use crate::config::Config;
use crate::defaults::{RTL433_BLOCK_BYTES, RTL433_RATE_ARG};

/// readsb reading UC8 samples on stdin.
pub fn readsb(c: &Config) -> ChildSpec {
    let r = &c.readsb;
    let mut a: Vec<String> = [
        "--device-type",
        "ifile",
        "--ifile",
        "-",
        "--iformat",
        "UC8",
        "--net",
        "--net-bo-port",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    a.push(r.beast_port.to_string());
    a.extend([
        "--write-json".into(),
        r.json_dir.clone(),
        "--write-json-every".into(),
        "1".into(),
    ]);
    if let (Some(lat), Some(lon)) = (r.lat, r.lon) {
        a.extend([
            "--lat".into(),
            format!("{lat:.6}"),
            "--lon".into(),
            format!("{lon:.6}"),
        ]);
    }
    a.push("--quiet".into());
    a.extend(r.extra_args.iter().cloned());
    ChildSpec {
        name: "readsb",
        program: r.path.clone(),
        args: a,
        env: Vec::new(),
        pipe_stdin: true,
        pipe_stdout: false,
    }
}

/// rtl_433 as an rtl_tcp client of our server on `port`. MQTT credentials go
/// through the environment, never the command line.
pub fn rtl433(c: &Config, port: u16) -> ChildSpec {
    let r = &c.rtl433;
    let m = &c.mqtt;
    let mut a: Vec<String> = vec![
        "-d".into(),
        format!("rtl_tcp:127.0.0.1:{port}"),
        "-f".into(),
        c.radio.freq_433.to_string(),
        "-s".into(),
        RTL433_RATE_ARG.into(),
        "-b".into(),
        RTL433_BLOCK_BYTES.to_string(),
    ];
    for p in &r.protocols {
        a.extend(["-R".into(), p.to_string()]);
    }
    a.extend(["-C".into(), r.convert.clone()]);
    let mut env = Vec::new();
    if !m.host.is_empty() {
        let base = if r.mqtt_base.is_empty() {
            String::new()
        } else {
            format!(",base={}", r.mqtt_base)
        };
        a.extend([
            "-F".into(),
            format!("mqtt://{}:{},retain=0{base}", url_host(&m.host), m.port),
        ]);
        if !m.username.is_empty() {
            env.push(("MQTT_USERNAME".to_string(), m.username.clone()));
        }
        if !m.password.is_empty() {
            env.push(("MQTT_PASSWORD".to_string(), m.password.clone()));
        }
    }
    a.extend(["-F".into(), "json".into()]);
    a.extend(r.extra_args.iter().cloned());
    ChildSpec {
        name: "rtl_433",
        program: r.path.clone(),
        args: a,
        env,
        pipe_stdin: false,
        pipe_stdout: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readsb_args() {
        let mut c = Config::default();
        c.readsb.lat = Some(1.5);
        c.readsb.lon = Some(-2.25);
        c.readsb.extra_args = vec!["--stats-every".into(), "60".into()];
        let s = readsb(&c);
        let j = s.args.join(" ");
        assert!(
            j.starts_with("--device-type ifile --ifile - --iformat UC8 --net --net-bo-port 30005")
        );
        assert!(j.contains("--write-json /run/readsb --write-json-every 1"));
        assert!(j.contains("--lat 1.500000 --lon -2.250000 --quiet --stats-every 60"));
        assert!(s.pipe_stdin && !s.pipe_stdout);
    }

    #[test]
    fn rtl433_args_keep_credentials_out() {
        let mut c = Config::default();
        c.rtl433.protocols = vec![215, 12];
        c.mqtt.host = "broker".into();
        c.mqtt.username = "u".into();
        c.mqtt.password = "secret".into();
        c.rtl433.mqtt_base = "rtl_433/test".into();
        let s = rtl433(&c, 1234);
        let j = s.args.join(" ");
        assert!(j.starts_with(
            "-d rtl_tcp:127.0.0.1:1234 -f 433920000 -s 240k -b 32768 -R 215 -R 12 -C si"
        ));
        assert!(j.contains("-F mqtt://broker:1883,retain=0,base=rtl_433/test -F json"));
        assert!(!j.contains("secret"));
        assert!(s.env.contains(&("MQTT_PASSWORD".into(), "secret".into())));
        assert!(!format!("{s:?}").contains("secret"));
        c.mqtt.host.clear();
        assert!(!rtl433(&c, 1).args.join(" ").contains("mqtt"));
    }
}

/// An IPv6 literal needs brackets in a URL.
pub fn url_host(h: &str) -> String {
    if h.contains(':') && !h.starts_with('[') {
        format!("[{h}]")
    } else {
        h.to_string()
    }
}

#[cfg(test)]
mod url_tests {
    #[test]
    fn ipv6_hosts_are_bracketed() {
        assert_eq!(super::url_host("fd00::1"), "[fd00::1]");
        assert_eq!(super::url_host("broker"), "broker");
    }
}
