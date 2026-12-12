// SPDX-License-Identifier: GPL-3.0-or-later
//! Status HTTP/1.0 server: GET /status, /healthz, readsb's /data/* files
//! and, when a web root is configured, the bundled map (see [`crate::web`]).
//! It runs on its own threads and only reads a
//! snapshot that the control loop publishes, so slow clients cannot delay
//! the scheduler. Every connection has read and write timeouts, at most
//! `HTTP_MAX_CLIENTS` are served at once, and /healthz is answered even when
//! that limit is reached, so idle clients cannot trip a health check.

use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tracing::{info, warn};

use crate::defaults::{HTTP_IO_TIMEOUT_S, HTTP_MAX_CLIENTS};

const MAX_REQUEST: usize = 4096;
const ACCEPT_POLL: Duration = Duration::from_millis(20);
/// Connections beyond the worker limit wait here (non-blocking) for at most
/// this long; only /healthz is answered for them.
const OVERFLOW_WAIT: Duration = Duration::from_millis(1000);
const OVERFLOW_MAX: usize = 64;
const OVERFLOW_POLL: Duration = Duration::from_millis(5);

const DATA_FILES: &[&str] = &[
    "aircraft.json",
    "aircraft.binCraft.zst",
    "receiver.json",
    "stats.json",
    "outline.json",
];

/// readsb's files that may be served: the fixed list, plus `history_<n>.json`.
fn data_file_ok(f: &str) -> bool {
    DATA_FILES.contains(&f)
        || f.strip_prefix("history_")
            .and_then(|r| r.strip_suffix(".json"))
            .is_some_and(|n| (1..=3).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()))
}
const MAX_FILE_BYTES: u64 = 16 << 20;

/// What the control loop publishes for the server.
#[derive(Default)]
pub struct Published {
    pub status_json: RwLock<String>,
    pub healthy: AtomicBool,
    /// Monotonic ms of the last publish; 0 = never.
    pub updated_ms: AtomicU64,
}

impl Published {
    /// Called by the control loop on every publish.
    pub fn touch(&self) {
        self.updated_ms.store(now_ms(), Ordering::Release);
    }

    /// Healthy, and the control loop published within `HEALTH_FRESH_MS`:
    /// a hung loop turns /healthz red.
    pub fn is_healthy(&self) -> bool {
        let t = self.updated_ms.load(Ordering::Acquire);
        self.healthy.load(Ordering::Acquire)
            && t != 0
            && now_ms().saturating_sub(t) <= HEALTH_FRESH_MS
    }
}

/// Monotonic ms, offset so that "some seconds ago" never underflows.
fn now_ms() -> u64 {
    (crate::time::mono_now() * 1000.0) as u64 + 3_600_000
}

/// Older snapshots make /healthz fail.
const HEALTH_FRESH_MS: u64 = 5000;

pub struct Reply {
    pub code: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
    pub encoding: Option<&'static str>,
    pub cache: &'static str,
}

impl Reply {
    fn ok(content_type: &'static str, body: Vec<u8>) -> Reply {
        Reply {
            code: 200,
            content_type,
            body,
            encoding: None,
            cache: "no-store",
        }
    }
}

fn text(code: u16, s: &str) -> Reply {
    Reply {
        code,
        ..Reply::ok("text/plain", s.as_bytes().to_vec())
    }
}

fn read_data(dir: &Path, name: &str) -> Reply {
    let p: PathBuf = dir.join(name);
    match std::fs::metadata(&p) {
        Ok(m) if m.len() <= MAX_FILE_BYTES => match std::fs::read(&p) {
            Ok(body) => Reply::ok(crate::web::content_type(name), body),
            Err(_) => text(404, "not found\n"),
        },
        _ => text(404, "not found\n"),
    }
}

/// A file of the web root.
fn read_web(root: &Path, path: &str) -> Reply {
    let Some(f) = crate::web::resolve(root, path) else {
        return text(404, "not found\n");
    };
    match std::fs::read(&f.path) {
        Ok(body) => Reply {
            encoding: f.encoding,
            cache: f.cache,
            ..Reply::ok(f.content_type, body)
        },
        Err(_) => text(404, "not found\n"),
    }
}

/// Pure routing, for tests. `web`: the web root, if any.
pub fn route(method: &str, url: &str, json_dir: &Path, web: Option<&Path>, p: &Published) -> Reply {
    if method != "GET" && method != "HEAD" {
        return text(405, "method not allowed\n");
    }
    let path = url.split('?').next().unwrap_or("");
    match path {
        "/status" => Reply::ok(
            "application/json",
            p.status_json
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
                .into_bytes(),
        ),
        "/healthz" if p.is_healthy() => text(200, "ok\n"),
        "/healthz" => text(503, "unhealthy\n"),
        _ => match path.strip_prefix("/data/") {
            Some(f) if data_file_ok(f) => read_data(json_dir, f),
            Some(_) => text(404, "not found\n"),
            None => match web {
                Some(w) => read_web(w, path),
                None => text(404, "not found\n"),
            },
        },
    }
}

pub struct HttpServer {
    stop: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
    pub addr: SocketAddr,
}

struct Ctx {
    dir: PathBuf,
    web: Option<PathBuf>,
    published: Arc<Published>,
    cors: String,
    active: AtomicUsize,
    io_timeout: Duration,
    overflow: SyncSender<TcpStream>,
}

impl HttpServer {
    pub fn start(
        bind: IpAddr,
        port: u16,
        json_dir: &str,
        web_dir: &str,
        cors_origin: &str,
        published: Arc<Published>,
    ) -> anyhow::Result<HttpServer> {
        let l = TcpListener::bind(SocketAddr::new(bind, port))
            .map_err(|e| anyhow::anyhow!("http: cannot listen on {bind}:{port}: {e}"))?;
        l.set_nonblocking(true)?;
        let addr = l.local_addr()?;
        let (tx, rx) = mpsc::sync_channel(OVERFLOW_MAX);
        let ctx = Arc::new(Ctx {
            dir: json_dir.into(),
            web: (!web_dir.is_empty()).then(|| PathBuf::from(web_dir)),
            published,
            cors: cors_origin.to_string(),
            active: AtomicUsize::new(0),
            io_timeout: Duration::from_secs_f64(HTTP_IO_TIMEOUT_S),
            overflow: tx,
        });
        let stop = Arc::new(AtomicBool::new(false));
        let (oc, os) = (ctx.clone(), stop.clone());
        std::thread::Builder::new()
            .name("http-overflow".into())
            .spawn(move || overflow_loop(&rx, &oc, &os))?;
        let st = stop.clone();
        let h = std::thread::Builder::new()
            .name("http".into())
            .spawn(move || accept_loop(&l, &ctx, &st))?;
        info!("http: listening on {addr}");
        Ok(HttpServer {
            stop,
            thread: Mutex::new(Some(h)),
            addr,
        })
    }

    /// Stops accepting; in-flight requests finish within their timeouts.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        if let Some(h) = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = h.join();
        }
    }
}

impl Drop for HttpServer {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Never exits on accept errors (EMFILE, ENOBUFS ...): it logs, waits and
/// tries again, so the server cannot die silently.
fn accept_loop(l: &TcpListener, ctx: &Arc<Ctx>, stop: &AtomicBool) {
    let mut last_err = Instant::now() - Duration::from_secs(60);
    while !stop.load(Ordering::Acquire) {
        match l.accept() {
            Ok((s, _)) => dispatch(s, ctx),
            Err(e) if e.kind() == ErrorKind::WouldBlock => std::thread::sleep(ACCEPT_POLL),
            Err(e) => {
                if last_err.elapsed() > Duration::from_secs(10) {
                    warn!("http: accept: {e}");
                    last_err = Instant::now();
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
}

/// Never does I/O on the accept thread: a free worker takes the connection,
/// otherwise the overflow thread does (or it is closed when that is full).
fn dispatch(s: TcpStream, ctx: &Arc<Ctx>) {
    if ctx.active.fetch_add(1, Ordering::AcqRel) >= HTTP_MAX_CLIENTS {
        ctx.active.fetch_sub(1, Ordering::AcqRel);
        if let Err(TrySendError::Full(s) | TrySendError::Disconnected(s)) = ctx.overflow.try_send(s)
        {
            drop(s);
        }
        return;
    }
    let c = ctx.clone();
    let spawned = std::thread::Builder::new()
        .name("http-req".into())
        .spawn(move || {
            serve(s, &c, c.io_timeout);
            c.active.fetch_sub(1, Ordering::AcqRel);
        });
    if spawned.is_err() {
        ctx.active.fetch_sub(1, Ordering::AcqRel);
    }
}

struct Pending {
    s: TcpStream,
    since: Instant,
    buf: Vec<u8>,
}

/// Holds connections that arrived while every worker was busy, reading them
/// without blocking. A complete GET /healthz is answered (small, so the
/// write is effectively non-blocking); anything else gets 503; silent
/// connections are closed after `OVERFLOW_WAIT`.
fn overflow_loop(rx: &Receiver<TcpStream>, ctx: &Ctx, stop: &AtomicBool) {
    let mut pend: Vec<Pending> = Vec::new();
    while !stop.load(Ordering::Acquire) {
        // Idle: block (with a timeout for the stop flag) instead of polling.
        let wait = if pend.is_empty() {
            ACCEPT_POLL * 5
        } else {
            OVERFLOW_POLL
        };
        match rx.recv_timeout(wait) {
            Ok(s) => {
                if s.set_nonblocking(true).is_ok() {
                    if pend.len() >= OVERFLOW_MAX {
                        pend.remove(0);
                    }
                    pend.push(Pending {
                        s,
                        since: Instant::now(),
                        buf: Vec::new(),
                    });
                }
                while let Ok(s) = rx.try_recv() {
                    if pend.len() >= OVERFLOW_MAX {
                        pend.remove(0);
                    }
                    if s.set_nonblocking(true).is_ok() {
                        pend.push(Pending {
                            s,
                            since: Instant::now(),
                            buf: Vec::new(),
                        });
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        pend.retain_mut(|p| !overflow_step(p, ctx));
    }
}

/// Advances one pending connection; true when it is finished.
fn overflow_step(p: &mut Pending, ctx: &Ctx) -> bool {
    let mut chunk = [0u8; 512];
    loop {
        match p.s.read(&mut chunk) {
            Ok(0) => return true,
            Ok(n) => {
                p.buf.extend_from_slice(&chunk[..n]);
                if p.buf.len() >= MAX_REQUEST {
                    return true;
                }
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => break,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => return true,
        }
    }
    if let Some(end) = p.buf.iter().position(|&b| b == b'\n') {
        let line = String::from_utf8_lossy(&p.buf[..end])
            .trim_end()
            .to_string();
        let mut it = line.split_whitespace();
        let (method, url) = (it.next().unwrap_or(""), it.next().unwrap_or(""));
        let r = if url.split('?').next() == Some("/healthz") {
            route(method, url, &ctx.dir, None, &ctx.published)
        } else {
            text(503, "busy\n")
        };
        let mut out = head(&r, &ctx.cors).into_bytes();
        if method != "HEAD" {
            out.extend_from_slice(&r.body);
        }
        let _ = p.s.write(&out); // a few dozen bytes: fits the socket buffer
        let _ = p.s.shutdown(std::net::Shutdown::Both);
        return true;
    }
    p.since.elapsed() > OVERFLOW_WAIT
}

/// Reads the request head (bounded in size and time).
fn read_head(s: &mut TcpStream, deadline: Instant) -> Option<String> {
    let mut buf = Vec::with_capacity(512);
    let mut chunk = [0u8; 512];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") && !buf.windows(2).any(|w| w == b"\n\n") {
        if buf.len() >= MAX_REQUEST || Instant::now() >= deadline {
            break;
        }
        match s.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
    let line = buf.split(|&b| b == b'\n').next()?;
    Some(String::from_utf8_lossy(line).trim_end().to_string())
}

fn serve(mut s: TcpStream, ctx: &Ctx, io: Duration) {
    let _ = s.set_nonblocking(false);
    let _ = s.set_read_timeout(Some(io));
    let _ = s.set_write_timeout(Some(io));
    let Some(line) = read_head(&mut s, Instant::now() + io) else {
        return;
    };
    let mut it = line.split_whitespace();
    let (method, url) = (it.next().unwrap_or(""), it.next().unwrap_or(""));
    let r = route(method, url, &ctx.dir, ctx.web.as_deref(), &ctx.published);
    let _ = s.write_all(head(&r, &ctx.cors).as_bytes());
    if method != "HEAD" {
        let _ = s.write_all(&r.body);
    }
    let _ = s.shutdown(std::net::Shutdown::Both);
}

fn head(r: &Reply, cors: &str) -> String {
    let reason = match r.code {
        200 => "OK",
        404 => "Not Found",
        405 => "Method Not Allowed",
        503 => "Service Unavailable",
        _ => "Error",
    };
    let cors = if cors.is_empty() {
        String::new()
    } else {
        format!("Access-Control-Allow-Origin: {cors}\r\n")
    };
    let enc = r
        .encoding
        .map_or_else(String::new, |e| format!("Content-Encoding: {e}\r\n"));
    format!(
        "HTTP/1.0 {} {reason}\r\nContent-Type: {}\r\nContent-Length: {}\r\n\
         Cache-Control: {}\r\n{enc}{cors}Connection: close\r\n\r\n",
        r.code,
        r.content_type,
        r.body.len(),
        r.cache
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes() {
        let p = Published::default();
        *p.status_json.write().unwrap() = "{\"mode\":\"x\"}".into();
        let dir = std::env::temp_dir().join(format!("sdrh-http-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let r = route("GET", "/status?x=1", &dir, None, &p);
        assert_eq!(
            (r.code, r.body.as_slice()),
            (200, b"{\"mode\":\"x\"}".as_slice())
        );
        assert_eq!(route("GET", "/healthz", &dir, None, &p).code, 503);
        p.healthy.store(true, Ordering::Release);
        assert_eq!(route("GET", "/healthz", &dir, None, &p).code, 503); // never published
        p.touch();
        assert_eq!(route("GET", "/healthz", &dir, None, &p).code, 200);
        // A control loop that stopped publishing 6 s ago is unhealthy.
        p.updated_ms.store(now_ms() - 6000, Ordering::Release);
        assert_eq!(route("GET", "/healthz", &dir, None, &p).code, 503);
        assert_eq!(route("POST", "/status", &dir, None, &p).code, 405);
        assert_eq!(
            route("GET", "/data/../../etc/passwd", &dir, None, &p).code,
            404
        );
        assert_eq!(
            route("GET", "/data/aircraft.json", &dir, None, &p).code,
            404
        );
        std::fs::write(dir.join("aircraft.json"), "{\"now\":1}").unwrap();
        let r = route("GET", "/data/aircraft.json", &dir, None, &p);
        assert_eq!(
            (r.code, r.body.as_slice()),
            (200, b"{\"now\":1}".as_slice())
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn readsb_files_for_the_map_are_whitelisted() {
        for f in [
            "aircraft.json",
            "aircraft.binCraft.zst",
            "receiver.json",
            "outline.json",
            "history_0.json",
            "history_119.json",
        ] {
            assert!(data_file_ok(f), "{f}");
        }
        for f in [
            "history_.json",
            "history_1234.json",
            "history_1a.json",
            "stats.prom",
            "getState",
            "../aircraft.json",
        ] {
            assert!(!data_file_ok(f), "{f}");
        }
    }

    #[test]
    fn web_root_is_served_under_slash_only_when_configured() {
        let p = Published::default();
        let base = std::env::temp_dir().join(format!("sdrh-httpweb-{}", std::process::id()));
        let (json, web) = (base.join("json"), base.join("web"));
        std::fs::create_dir_all(&json).unwrap();
        std::fs::create_dir_all(web.join("db-1")).unwrap();
        std::fs::write(web.join("index.html"), "<html>map").unwrap();
        std::fs::write(web.join("db-1/A.js"), [0x1f, 0x8b, 0]).unwrap();
        std::fs::write(json.join("aircraft.binCraft.zst"), [0x28, 0xb5]).unwrap();
        assert_eq!(route("GET", "/", &json, None, &p).code, 404);
        let r = route("GET", "/?x=1", &json, Some(&web), &p);
        assert_eq!((r.code, r.body.as_slice()), (200, b"<html>map".as_slice()));
        assert_eq!(r.cache, "no-cache");
        let h = head(&route("GET", "/db-1/A.js", &json, Some(&web), &p), "");
        assert!(h.contains("Content-Encoding: gzip\r\n"), "{h}");
        assert!(
            h.contains("Cache-Control: public, max-age=1209600\r\n"),
            "{h}"
        );
        let r = route("GET", "/data/aircraft.binCraft.zst", &json, Some(&web), &p);
        assert_eq!((r.code, r.content_type), (200, "application/octet-stream"));
        let h = head(&r, "");
        assert!(!h.contains("Content-Encoding"), "{h}");
        assert!(h.contains("Cache-Control: no-store\r\n"), "{h}");
        // /data/ never falls through to the web root.
        std::fs::create_dir_all(web.join("data")).unwrap();
        std::fs::write(web.join("data/x.json"), "{}").unwrap();
        assert_eq!(
            route("GET", "/data/x.json", &json, Some(&web), &p).code,
            404
        );
        assert_eq!(
            route(
                "GET",
                "/../json/aircraft.binCraft.zst",
                &json,
                Some(&web),
                &p
            )
            .code,
            404
        );
        std::fs::remove_dir_all(&base).unwrap();
    }

    fn get(addr: SocketAddr, path: &str) -> String {
        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        write!(s, "GET {path} HTTP/1.0\r\n\r\n").unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    }

    #[test]
    fn serves_on_loopback_without_cors_and_survives_idle_clients() {
        let p = Arc::new(Published::default());
        *p.status_json.write().unwrap() = "{}".into();
        p.healthy.store(true, Ordering::Release);
        p.touch();
        let srv =
            HttpServer::start("127.0.0.1".parse().unwrap(), 0, "/nonexistent", "", "", p).unwrap();
        // More idle clients than the limit: they hold every worker slot.
        let idle: Vec<_> = (0..HTTP_MAX_CLIENTS + 4)
            .map(|_| TcpStream::connect(srv.addr).unwrap())
            .collect();
        std::thread::sleep(Duration::from_millis(300));
        let t0 = Instant::now();
        let r = get(srv.addr, "/healthz");
        assert!(r.starts_with("HTTP/1.0 200"), "{r}");
        assert!(t0.elapsed() < Duration::from_secs(1), "{:?}", t0.elapsed());
        let busy = get(srv.addr, "/status");
        assert!(busy.starts_with("HTTP/1.0 503"), "{busy}");
        // Idle clients time out and free their slots.
        std::thread::sleep(Duration::from_secs_f64(HTTP_IO_TIMEOUT_S + 0.5));
        let r = get(srv.addr, "/status");
        assert!(r.starts_with("HTTP/1.0 200"), "{r}");
        assert!(!r
            .to_ascii_lowercase()
            .contains("access-control-allow-origin"));
        drop(idle);
        let t0 = Instant::now();
        srv.stop();
        assert!(t0.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn cors_header_only_when_configured() {
        let p = Arc::new(Published::default());
        let srv = HttpServer::start(
            "127.0.0.1".parse().unwrap(),
            0,
            "/nonexistent",
            "",
            "https://example.org",
            p,
        )
        .unwrap();
        let r = get(srv.addr, "/status");
        assert!(
            r.contains("Access-Control-Allow-Origin: https://example.org\r\n"),
            "{r}"
        );
        srv.stop();
    }

    /// Reproduction of the review's H3: a stream of idle connections (one
    /// every 20 ms) must not make /healthz time out.
    #[test]
    fn healthz_survives_a_stream_of_idle_connections() {
        let p = Arc::new(Published::default());
        p.healthy.store(true, Ordering::Release);
        let srv = HttpServer::start(
            "127.0.0.1".parse().unwrap(),
            0,
            "/nonexistent",
            "",
            "",
            p.clone(),
        )
        .unwrap();
        let addr = srv.addr;
        let stop = Arc::new(AtomicBool::new(false));
        let st = stop.clone();
        let flood = std::thread::spawn(move || {
            let mut held = Vec::new();
            while !st.load(Ordering::Acquire) {
                if let Ok(c) = TcpStream::connect(addr) {
                    held.push(c);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        std::thread::sleep(Duration::from_millis(500));
        for _ in 0..5 {
            p.touch();
            let t0 = Instant::now();
            let r = get(addr, "/healthz");
            assert!(r.starts_with("HTTP/1.0 200"), "{r}");
            assert!(t0.elapsed() < Duration::from_secs(1), "{:?}", t0.elapsed());
            std::thread::sleep(Duration::from_millis(300));
        }
        stop.store(true, Ordering::Release);
        flood.join().unwrap();
        srv.stop();
    }
}
