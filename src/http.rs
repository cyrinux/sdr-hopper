// SPDX-License-Identifier: GPL-3.0-or-later
//! Status HTTP server: GET /status, /healthz and /data/{aircraft,receiver,
//! stats}.json. It runs on its own threads and only reads a snapshot that
//! the control loop publishes, so slow clients cannot delay the scheduler.

use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::JoinHandle;
use std::time::Duration;

use tiny_http::{Header, Method, Request, Response, Server};
use tracing::{info, warn};

use crate::defaults::HTTP_MAX_CLIENTS;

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
pub fn route(method: &Method, url: &str, json_dir: &Path, p: &Published) -> Reply {
    if *method != Method::Get && *method != Method::Head {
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
    cors: Option<Header>,
    active: AtomicUsize,
}

impl HttpServer {
    pub fn start(
        bind: IpAddr,
        port: u16,
        json_dir: &str,
        cors_origin: &str,
        published: Arc<Published>,
    ) -> anyhow::Result<HttpServer> {
        let server = Server::http(SocketAddr::new(bind, port))
            .map_err(|e| anyhow::anyhow!("http: cannot listen on {bind}:{port}: {e}"))?;
        let addr = server
            .server_addr()
            .to_ip()
            .unwrap_or(SocketAddr::new(bind, port));
        let cors = (!cors_origin.is_empty())
            .then(|| Header::from_bytes("Access-Control-Allow-Origin", cors_origin).ok())
            .flatten();
        let ctx = Arc::new(Ctx {
            dir: json_dir.into(),
            published,
            cors,
            active: AtomicUsize::new(0),
        });
        let stop = Arc::new(AtomicBool::new(false));
        let st = stop.clone();
        let h = std::thread::Builder::new()
            .name("http".into())
            .spawn(move || accept_loop(&server, &ctx, &st))?;
        info!("http: listening on {addr}");
        Ok(HttpServer {
            stop,
            thread: Mutex::new(Some(h)),
            addr,
        })
    }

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

fn accept_loop(server: &Server, ctx: &Arc<Ctx>, stop: &AtomicBool) {
    while !stop.load(Ordering::Acquire) {
        let req = match server.recv_timeout(Duration::from_millis(200)) {
            Ok(Some(r)) => r,
            Ok(None) => continue,
            Err(e) => {
                warn!("http: {e}");
                continue;
            }
        };
        if ctx.active.load(Ordering::Acquire) >= HTTP_MAX_CLIENTS {
            let _ = req.respond(Response::from_string("busy\n").with_status_code(503));
            continue;
        }
        ctx.active.fetch_add(1, Ordering::AcqRel);
        let c = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("http-req".into())
            .spawn(move || {
                answer(req, &c);
                c.active.fetch_sub(1, Ordering::AcqRel);
            });
        if spawned.is_err() {
            ctx.active.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

fn answer(req: Request, ctx: &Ctx) {
    let r = route(req.method(), req.url(), &ctx.dir, &ctx.published);
    let mut resp = Response::from_data(r.body).with_status_code(r.code);
    if let Ok(h) = Header::from_bytes("Content-Type", r.content_type) {
        resp.add_header(h);
    }
    if let Ok(h) = Header::from_bytes("Cache-Control", "no-store") {
        resp.add_header(h);
    }
    if let Some(h) = &ctx.cors {
        resp.add_header(h.clone());
    }
    let _ = req.respond(resp);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn routes() {
        let p = Published::default();
        *p.status_json.write().unwrap() = "{\"mode\":\"x\"}".into();
        let dir = std::env::temp_dir().join(format!("sdrh-http-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let r = route(&Method::Get, "/status?x=1", &dir, &p);
        assert_eq!(
            (r.code, r.body.as_slice()),
            (200, b"{\"mode\":\"x\"}".as_slice())
        );
        assert_eq!(route(&Method::Get, "/healthz", &dir, &p).code, 503);
        p.healthy.store(true, Ordering::Release);
        assert_eq!(route(&Method::Get, "/healthz", &dir, &p).code, 200);
        assert_eq!(route(&Method::Post, "/status", &dir, &p).code, 405);
        assert_eq!(
            route(&Method::Get, "/data/../../etc/passwd", &dir, &p).code,
            404
        );
        assert_eq!(
            route(&Method::Get, "/data/aircraft.json", &dir, &p).code,
            404
        );
        std::fs::write(dir.join("aircraft.json"), "{\"now\":1}").unwrap();
        let r = route(&Method::Get, "/data/aircraft.json", &dir, &p);
        assert_eq!(
            (r.code, r.body.as_slice()),
            (200, b"{\"now\":1}".as_slice())
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn get(addr: SocketAddr, path: &str) -> String {
        let mut s = std::net::TcpStream::connect(addr).unwrap();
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
        let srv =
            HttpServer::start("127.0.0.1".parse().unwrap(), 0, "/nonexistent", "", p).unwrap();
        // Clients that connect and never send keep their threads busy only.
        let idle: Vec<_> = (0..3)
            .map(|_| std::net::TcpStream::connect(srv.addr).unwrap())
            .collect();
        let r = get(srv.addr, "/status");
        assert!(
            r.starts_with("HTTP/1.0 200") || r.starts_with("HTTP/1.1 200"),
            "{r}"
        );
        assert!(!r
            .to_ascii_lowercase()
            .contains("access-control-allow-origin"));
        drop(idle);
        srv.stop();
    }
}
