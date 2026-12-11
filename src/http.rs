// SPDX-License-Identifier: GPL-3.0-or-later
//! Status HTTP/1.0 server: GET /status, /healthz and /data/{aircraft,
//! receiver,stats}.json. It runs on its own threads and only reads a
//! snapshot that the control loop publishes, so slow clients cannot delay
//! the scheduler. Every connection has read and write timeouts, at most
//! `HTTP_MAX_CLIENTS` are served at once, and /healthz is answered even when
//! that limit is reached, so idle clients cannot trip a health check.

use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tracing::{info, warn};

use crate::defaults::{HTTP_IO_TIMEOUT_S, HTTP_MAX_CLIENTS};

const MAX_REQUEST: usize = 4096;
const ACCEPT_POLL: Duration = Duration::from_millis(50);
/// Budget for a request handled on the accept thread when at the limit.
const INLINE_IO: Duration = Duration::from_millis(250);

const DATA_FILES: &[&str] = &["aircraft.json", "receiver.json", "stats.json"];
const MAX_FILE_BYTES: u64 = 16 << 20;

/// What the control loop publishes for the server.
#[derive(Default)]
pub struct Published {
    pub status_json: RwLock<String>,
    pub healthy: AtomicBool,
}

pub struct Reply {
    pub code: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
}

fn text(code: u16, s: &str) -> Reply {
    Reply {
        code,
        content_type: "text/plain",
        body: s.as_bytes().to_vec(),
    }
}

fn read_data(dir: &Path, name: &str) -> Reply {
    let p: PathBuf = dir.join(name);
    match std::fs::metadata(&p) {
        Ok(m) if m.len() <= MAX_FILE_BYTES => match std::fs::read(&p) {
            Ok(body) => Reply {
                code: 200,
                content_type: "application/json",
                body,
            },
            Err(_) => text(404, "not found\n"),
        },
        _ => text(404, "not found\n"),
    }
}

/// Pure routing, for tests.
pub fn route(method: &str, url: &str, json_dir: &Path, p: &Published) -> Reply {
    if method != "GET" && method != "HEAD" {
        return text(405, "method not allowed\n");
    }
    let path = url.split('?').next().unwrap_or("");
    match path {
        "/status" => Reply {
            code: 200,
            content_type: "application/json",
            body: p
                .status_json
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
                .into_bytes(),
        },
        "/healthz" if p.healthy.load(Ordering::Acquire) => text(200, "ok\n"),
        "/healthz" => text(503, "unhealthy\n"),
        _ => match path.strip_prefix("/data/") {
            Some(f) if DATA_FILES.contains(&f) => read_data(json_dir, f),
            _ => text(404, "not found\n"),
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
    published: Arc<Published>,
    cors: String,
    active: AtomicUsize,
    io_timeout: Duration,
}

impl HttpServer {
    pub fn start(
        bind: IpAddr,
        port: u16,
        json_dir: &str,
        cors_origin: &str,
        published: Arc<Published>,
    ) -> anyhow::Result<HttpServer> {
        let l = TcpListener::bind(SocketAddr::new(bind, port))
            .map_err(|e| anyhow::anyhow!("http: cannot listen on {bind}:{port}: {e}"))?;
        l.set_nonblocking(true)?;
        let addr = l.local_addr()?;
        let ctx = Arc::new(Ctx {
            dir: json_dir.into(),
            published,
            cors: cors_origin.to_string(),
            active: AtomicUsize::new(0),
            io_timeout: Duration::from_secs_f64(HTTP_IO_TIMEOUT_S),
        });
        let stop = Arc::new(AtomicBool::new(false));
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

fn dispatch(s: TcpStream, ctx: &Arc<Ctx>) {
    if ctx.active.fetch_add(1, Ordering::AcqRel) >= HTTP_MAX_CLIENTS {
        ctx.active.fetch_sub(1, Ordering::AcqRel);
        // At the limit: answer /healthz (tiny) on this thread with a short
        // budget, refuse anything else.
        serve(s, ctx, INLINE_IO, true);
        return;
    }
    let c = ctx.clone();
    let spawned = std::thread::Builder::new()
        .name("http-req".into())
        .spawn(move || {
            serve(s, &c, c.io_timeout, false);
            c.active.fetch_sub(1, Ordering::AcqRel);
        });
    if spawned.is_err() {
        ctx.active.fetch_sub(1, Ordering::AcqRel);
    }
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

fn serve(mut s: TcpStream, ctx: &Ctx, io: Duration, busy: bool) {
    let _ = s.set_nonblocking(false);
    let _ = s.set_read_timeout(Some(io));
    let _ = s.set_write_timeout(Some(io));
    let Some(line) = read_head(&mut s, Instant::now() + io) else {
        return;
    };
    let mut it = line.split_whitespace();
    let (method, url) = (it.next().unwrap_or(""), it.next().unwrap_or(""));
    let r = if busy && url.split('?').next() != Some("/healthz") {
        text(503, "busy\n")
    } else {
        route(method, url, &ctx.dir, &ctx.published)
    };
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
    format!(
        "HTTP/1.0 {} {reason}\r\nContent-Type: {}\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\n{cors}Connection: close\r\n\r\n",
        r.code,
        r.content_type,
        r.body.len()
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
        let r = route("GET", "/status?x=1", &dir, &p);
        assert_eq!(
            (r.code, r.body.as_slice()),
            (200, b"{\"mode\":\"x\"}".as_slice())
        );
        assert_eq!(route("GET", "/healthz", &dir, &p).code, 503);
        p.healthy.store(true, Ordering::Release);
        assert_eq!(route("GET", "/healthz", &dir, &p).code, 200);
        assert_eq!(route("POST", "/status", &dir, &p).code, 405);
        assert_eq!(route("GET", "/data/../../etc/passwd", &dir, &p).code, 404);
        assert_eq!(route("GET", "/data/aircraft.json", &dir, &p).code, 404);
        std::fs::write(dir.join("aircraft.json"), "{\"now\":1}").unwrap();
        let r = route("GET", "/data/aircraft.json", &dir, &p);
        assert_eq!(
            (r.code, r.body.as_slice()),
            (200, b"{\"now\":1}".as_slice())
        );
        std::fs::remove_dir_all(&dir).unwrap();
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
        let srv =
            HttpServer::start("127.0.0.1".parse().unwrap(), 0, "/nonexistent", "", p).unwrap();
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
}
