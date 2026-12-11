// SPDX-License-Identifier: GPL-3.0-or-later
//! Minimal rtl_tcp server on loopback for one local client (stock rtl_433).
//! It sends the 12-byte greeting, then the decimated CU8 stream through a
//! [`Sink`]; client commands (rate, gain, frequency) are read and ignored.
//!
//! Only the rtl_433 process the daemon spawned may connect: the control loop
//! arms the server with its pid, the peer of each connection is matched to
//! that pid through /proc, and one client is accepted per spawn. The socket
//! has a write timeout, so a client that stops reading is dropped instead of
//! blocking the writer.

use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use tracing::{info, warn};

use crate::defaults::{RTLTCP_CMD_BYTES, RTLTCP_GAIN_COUNT, RTLTCP_TUNER_R820T};
use crate::sink::Sink;

const ACCEPT_POLL: Duration = Duration::from_millis(20);
/// A client that accepts no data for this long is dropped.
const WRITE_TIMEOUT: Duration = Duration::from_secs(1);

/// The 12-byte "RTL0" greeting: magic, tuner type, gain count (big endian).
pub fn greeting() -> [u8; 12] {
    let mut g = [0u8; 12];
    g[..4].copy_from_slice(b"RTL0");
    g[4..8].copy_from_slice(&RTLTCP_TUNER_R820T.to_be_bytes());
    g[8..].copy_from_slice(&RTLTCP_GAIN_COUNT.to_be_bytes());
    g
}

pub struct RtlTcp {
    port: u16,
    stop: Arc<AtomicBool>,
    commands: Arc<AtomicU64>,
    shared: Arc<Shared>,
    accept: Mutex<Option<JoinHandle<()>>>,
}

#[derive(Default)]
struct Shared {
    /// Pid allowed to connect next; 0 when none.
    expected: AtomicU32,
    /// Duplicate of the current client socket, to shut it down on close.
    client: Mutex<Option<TcpStream>>,
    rejected: AtomicU64,
}

impl RtlTcp {
    /// Listens on 127.0.0.1 with a kernel-chosen port.
    pub fn listen(out: Arc<Sink>) -> std::io::Result<RtlTcp> {
        let l = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))?;
        l.set_nonblocking(true)?;
        let port = l.local_addr()?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let commands = Arc::new(AtomicU64::new(0));
        let shared = Arc::new(Shared::default());
        let (st, cm, sh) = (stop.clone(), commands.clone(), shared.clone());
        let h = std::thread::Builder::new()
            .name("rtltcp".into())
            .spawn(move || accept_loop(&l, &out, &st, &cm, &sh))?;
        Ok(RtlTcp {
            port,
            stop,
            commands,
            shared,
            accept: Mutex::new(Some(h)),
        })
    }

    /// Allows exactly one connection from process `pid` (the rtl_433 just
    /// spawned). Until then, connections wait in the backlog.
    pub fn expect(&self, pid: u32) {
        self.shared.expected.store(pid, Ordering::Release);
    }

    /// Connections refused because they did not come from rtl_433.
    pub fn rejected(&self) -> u64 {
        self.shared.rejected.load(Ordering::Relaxed)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Client commands received (and ignored) so far.
    pub fn commands(&self) -> u64 {
        self.commands.load(Ordering::Relaxed)
    }

    pub fn close(&self) {
        self.stop.store(true, Ordering::Release);
        self.shared.expected.store(0, Ordering::Release);
        if let Some(c) = self
            .shared
            .client
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = c.shutdown(std::net::Shutdown::Both);
        }
        if let Some(h) = self.accept.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = h.join();
        }
    }
}

impl Drop for RtlTcp {
    fn drop(&mut self) {
        self.close();
    }
}

fn accept_loop(
    l: &TcpListener,
    out: &Arc<Sink>,
    stop: &AtomicBool,
    cmds: &Arc<AtomicU64>,
    sh: &Shared,
) {
    let Ok(server) = l.local_addr() else {
        warn!("rtl_tcp: listener has no address");
        return;
    };
    while !stop.load(Ordering::Acquire) {
        let pid = sh.expected.load(Ordering::Acquire);
        if pid == 0 {
            std::thread::sleep(ACCEPT_POLL); // not armed: leave it queued
            continue;
        }
        match l.accept() {
            Ok((s, peer)) => {
                if let Err(why) = peer_is_pid(peer, server, pid) {
                    sh.rejected.fetch_add(1, Ordering::Relaxed);
                    warn!("rtl_tcp: refused a connection from {peer}: {why}");
                    continue;
                }
                sh.expected.store(0, Ordering::Release); // one client per spawn
                if let Err(e) = serve(s, out, cmds, sh) {
                    warn!("rtl_tcp client setup failed: {e}");
                }
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => std::thread::sleep(ACCEPT_POLL),
            Err(e) => {
                warn!("rtl_tcp accept: {e}");
                std::thread::sleep(ACCEPT_POLL);
            }
        }
    }
}

/// Checks that the accepted connection `peer` -> `server` belongs to
/// process `pid`: the ESTABLISHED socket with exactly that 4-tuple is looked
/// up in /proc/net/tcp{,6} and its inode searched in /proc/<pid>/fd.
/// Returns why the check failed.
pub fn peer_is_pid(
    peer: std::net::SocketAddr,
    server: std::net::SocketAddr,
    pid: u32,
) -> Result<(), &'static str> {
    let inode = ["/proc/net/tcp", "/proc/net/tcp6"]
        .iter()
        .filter_map(|f| std::fs::read_to_string(f).ok())
        .find_map(|t| socket_inode(&t, peer, server))
        .ok_or("no matching socket in /proc/net/tcp")?;
    let want = format!("socket:[{inode}]");
    let fds = std::fs::read_dir(format!("/proc/{pid}/fd"))
        .map_err(|_| "cannot read /proc/<rtl_433 pid>/fd")?;
    fds.filter_map(Result::ok)
        .filter_map(|e| std::fs::read_link(e.path()).ok())
        .any(|l| l.to_string_lossy() == want)
        .then_some(())
        .ok_or("socket not owned by rtl_433")
}

/// The /proc/net/tcp{,6} spellings of `a` ("0100007F:1F90", and the
/// IPv4-mapped IPv6 form), uppercase hex in host (little-endian) order.
fn proc_addrs(a: std::net::SocketAddr) -> Vec<String> {
    let port = a.port();
    let v4 = match a.ip() {
        std::net::IpAddr::V4(v) => Some(v),
        std::net::IpAddr::V6(v) => v.to_ipv4_mapped(),
    };
    let mut out = Vec::new();
    if let Some(v) = v4 {
        let w = u32::from_le_bytes(v.octets());
        out.push(format!("{w:08X}:{port:04X}"));
        out.push(format!("0000000000000000FFFF0000{w:08X}:{port:04X}"));
    }
    if let std::net::IpAddr::V6(v) = a.ip() {
        let o = v.octets();
        let words: String = o
            .chunks(4)
            .map(|c| format!("{:08X}", u32::from_le_bytes([c[0], c[1], c[2], c[3]])))
            .collect();
        out.push(format!("{words}:{port:04X}"));
    }
    out
}

/// Inode of the ESTABLISHED socket whose local end is `local` and remote end
/// `remote`, from the text of /proc/net/tcp{,6}. Entries without an inode
/// (TIME_WAIT, orphans) are skipped.
fn socket_inode(
    table: &str,
    local: std::net::SocketAddr,
    remote: std::net::SocketAddr,
) -> Option<u64> {
    let (l, r) = (proc_addrs(local), proc_addrs(remote));
    table.lines().skip(1).find_map(|line| {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() <= 9 || f[3] != "01" {
            return None;
        }
        let hit = l.iter().any(|a| a.eq_ignore_ascii_case(f[1]))
            && r.iter().any(|a| a.eq_ignore_ascii_case(f[2]));
        hit.then(|| f[9].parse::<u64>().ok())
            .flatten()
            .filter(|&n| n != 0)
    })
}

/// Greets the client, hands the stream to the sink (replacing any previous
/// client) and drains its commands on a small thread.
fn serve(
    mut s: TcpStream,
    out: &Arc<Sink>,
    cmds: &Arc<AtomicU64>,
    sh: &Shared,
) -> std::io::Result<()> {
    s.set_nonblocking(false)?;
    s.set_nodelay(true)?;
    s.set_write_timeout(Some(WRITE_TIMEOUT))?;
    s.write_all(&greeting())?;
    let reader = s.try_clone()?;
    *sh.client.lock().unwrap_or_else(|e| e.into_inner()) = Some(s.try_clone()?);
    if out.attached() {
        warn!("rtl_tcp: new client replaces the previous one");
    }
    out.attach(Box::new(Client(s)));
    info!("rtl_tcp client connected");
    let cmds = cmds.clone();
    std::thread::Builder::new()
        .name("rtltcp-cmd".into())
        .spawn(move || {
            drain_commands(reader, &cmds);
        })?;
    Ok(())
}

/// The client socket as the sink's output. Dropping it shuts the connection
/// down in both directions, so rtl_433 sees EOF even though the command
/// reader thread still holds a duplicate of the descriptor.
struct Client(TcpStream);

impl Write for Client {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.write(b)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.0.shutdown(std::net::Shutdown::Both);
    }
}

fn drain_commands(mut r: TcpStream, cmds: &AtomicU64) {
    let mut buf = [0u8; 256];
    let mut pending = 0usize;
    loop {
        match r.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                pending += n;
                cmds.fetch_add((pending / RTLTCP_CMD_BYTES) as u64, Ordering::Relaxed);
                pending %= RTLTCP_CMD_BYTES;
            }
        }
    }
    info!("rtl_tcp client disconnected");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::OnceLock;

    #[test]
    fn greeting_bytes() {
        assert_eq!(
            greeting(),
            [b'R', b'T', b'L', b'0', 0, 0, 0, 5, 0, 0, 0, 29]
        );
    }

    #[test]
    fn client_gets_greeting_then_stream_and_commands_count() {
        let (mut p, c) = rtrb::RingBuffer::<u8>::new(4096);
        let waker = OnceLock::new();
        let sink = Arc::new(Sink::start("t", c, &waker).unwrap());
        let srv = RtlTcp::listen(sink.clone()).unwrap();
        srv.expect(std::process::id()); // this test process is the client
        let mut cl = TcpStream::connect(("127.0.0.1", srv.port())).unwrap();
        cl.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut g = [0u8; 12];
        cl.read_exact(&mut g).unwrap();
        assert_eq!(g, greeting());
        for _ in 0..300 {
            if sink.attached() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        p.write_chunk_uninit(8)
            .unwrap()
            .fill_from_iter([1, 2, 3, 4, 5, 6, 7, 8]);
        waker.get().unwrap().unpark();
        let mut d = [0u8; 8];
        cl.read_exact(&mut d).unwrap();
        assert_eq!(d, [1, 2, 3, 4, 5, 6, 7, 8]);
        cl.write_all(&[0u8; 12]).unwrap();
        for _ in 0..300 {
            if srv.commands() == 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(srv.commands(), 2);
        srv.close();
    }

    #[test]
    fn foreign_clients_are_refused_and_one_client_per_spawn() {
        let (_p, c) = rtrb::RingBuffer::<u8>::new(4096);
        let waker = OnceLock::new();
        let sink = Arc::new(Sink::start("t", c, &waker).unwrap());
        let srv = RtlTcp::listen(sink.clone()).unwrap();
        let mut other = std::process::Command::new("sleep")
            .arg("5")
            .spawn()
            .unwrap();
        srv.expect(other.id()); // armed for another process
        let mut cl = TcpStream::connect(("127.0.0.1", srv.port())).unwrap();
        cl.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut g = [0u8; 12];
        assert!(
            cl.read_exact(&mut g).is_err(),
            "foreign client got a greeting"
        );
        assert_eq!(srv.rejected(), 1);
        assert!(!sink.attached());
        let _ = other.kill();
        let _ = other.wait();
        // Armed for us: the first connection is served, a second one waits.
        srv.expect(std::process::id());
        let mut a = TcpStream::connect(("127.0.0.1", srv.port())).unwrap();
        a.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        a.read_exact(&mut g).unwrap();
        let mut b = TcpStream::connect(("127.0.0.1", srv.port())).unwrap();
        b.set_read_timeout(Some(Duration::from_millis(300)))
            .unwrap();
        assert!(b.read_exact(&mut g).is_err(), "second client served");
        srv.close();
    }

    #[test]
    fn inode_lookup_matches_the_full_4_tuple() {
        let a = |s: &str| s.parse::<std::net::SocketAddr>().unwrap();
        let hdr = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n";
        let row = |l: &str, r: &str, st: &str, ino: u64| {
            format!("   0: {l} {r} {st} 00000000:00000000 00:00000000 00000000  1000        0 {ino} 1 0 20 4 30 10 -1\n")
        };
        let (cl, sv) = (a("127.0.0.1:41394"), a("127.0.0.1:8080"));
        // A spoofer on 127.0.0.2 with the same source port, listed first;
        // a TIME_WAIT entry and an inode-less one must be skipped too.
        let t = format!(
            "{hdr}{}{}{}{}",
            row("0200007F:A1B2", "0100007F:1F90", "01", 111),
            row("0100007F:A1B2", "0100007F:1F90", "06", 222),
            row("0100007F:A1B2", "0100007F:1F90", "01", 0),
            row("0100007F:A1B2", "0100007F:1F90", "01", 424242),
        );
        assert_eq!(socket_inode(&t, cl, sv), Some(424242));
        assert_eq!(socket_inode(&t, sv, cl), None);
        let t6 = format!(
            "{hdr}{}",
            row(
                "0000000000000000FFFF00000100007F:A1B2",
                "0000000000000000FFFF00000100007F:1F90",
                "01",
                7
            )
        );
        assert_eq!(socket_inode(&t6, cl, sv), Some(7));
    }

    /// Review H1 reproduction: a client that never reads fills the socket
    /// buffers and blocks the writer in write_all. close() must shut the
    /// socket down so the writer fails, and stop() must then return quickly
    /// (with the old code it joined forever).
    #[test]
    fn a_client_that_stops_reading_cannot_block_close_and_stop() {
        // Run in a thread so a regression fails instead of hanging.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            stalled_client_body();
            let _ = tx.send(());
        });
        rx.recv_timeout(Duration::from_secs(15))
            .expect("close/stop hung on a stalled client");
    }

    fn stalled_client_body() {
        let (mut p, c) = rtrb::RingBuffer::<u8>::new(1 << 20);
        let waker = OnceLock::new();
        let sink = Arc::new(Sink::start("t", c, &waker).unwrap());
        let srv = RtlTcp::listen(sink.clone()).unwrap();
        srv.expect(std::process::id());
        let cl = TcpStream::connect(("127.0.0.1", srv.port())).unwrap();
        for _ in 0..300 {
            if sink.attached() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(sink.attached());
        // Push far more than the loopback buffers hold (never read).
        let feed = std::time::Instant::now();
        let mut pushed = 0usize;
        while pushed < 64 << 20 && feed.elapsed() < Duration::from_secs(3) {
            let n = p.slots().min(1 << 16);
            if n > 0 {
                p.write_chunk_uninit(n)
                    .unwrap()
                    .fill_from_iter(std::iter::repeat(7u8));
                pushed += n;
                waker.get().unwrap().unpark();
            } else {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        let t0 = std::time::Instant::now();
        srv.close();
        sink.stop();
        assert!(
            t0.elapsed() < Duration::from_millis(2500),
            "{:?}",
            t0.elapsed()
        );
        drop(cl);
    }
}
