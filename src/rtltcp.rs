// SPDX-License-Identifier: GPL-3.0-or-later
//! Minimal rtl_tcp server on loopback for one local client (stock rtl_433).
//! It sends the 12-byte greeting, then the decimated CU8 stream through a
//! [`Sink`]; client commands (rate, gain, frequency) are read and ignored.

use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use tracing::{info, warn};

use crate::defaults::{RTLTCP_CMD_BYTES, RTLTCP_GAIN_COUNT, RTLTCP_TUNER_R820T};
use crate::sink::Sink;

const ACCEPT_POLL: Duration = Duration::from_millis(50);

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
    accept: Mutex<Option<JoinHandle<()>>>,
}

impl RtlTcp {
    /// Listens on 127.0.0.1 with a kernel-chosen port.
    pub fn listen(out: Arc<Sink>) -> std::io::Result<RtlTcp> {
        let l = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))?;
        l.set_nonblocking(true)?;
        let port = l.local_addr()?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let commands = Arc::new(AtomicU64::new(0));
        let (st, cm) = (stop.clone(), commands.clone());
        let h = std::thread::Builder::new()
            .name("rtltcp".into())
            .spawn(move || accept_loop(&l, &out, &st, &cm))?;
        Ok(RtlTcp {
            port,
            stop,
            commands,
            accept: Mutex::new(Some(h)),
        })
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

fn accept_loop(l: &TcpListener, out: &Arc<Sink>, stop: &AtomicBool, cmds: &Arc<AtomicU64>) {
    while !stop.load(Ordering::Acquire) {
        match l.accept() {
            Ok((s, _)) => {
                if let Err(e) = serve(s, out, cmds) {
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

/// Greets the client, hands the stream to the sink (replacing any previous
/// client) and drains its commands on a small thread.
fn serve(mut s: TcpStream, out: &Arc<Sink>, cmds: &Arc<AtomicU64>) -> std::io::Result<()> {
    s.set_nonblocking(false)?;
    s.set_nodelay(true)?;
    s.write_all(&greeting())?;
    let reader = s.try_clone()?;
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
}
