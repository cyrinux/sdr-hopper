import socket, struct, subprocess, sys, threading, time, os
import numpy as np
sample = np.fromfile(sys.argv[1], dtype=np.uint8)
blk = int(sys.argv[2]); extra = sys.argv[3:]
RATE = 250000
srv = socket.socket(); srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1); srv.bind(("127.0.0.1", 0)); srv.listen(1)
port = srv.getsockname()[1]
p = subprocess.Popen(["rtl_433", "-d", f"rtl_tcp:127.0.0.1:{port}", "-f", "433.92M", "-s", "250k", "-b", str(blk), "-F", "json", "-M", "time:unix:usec", "-T", "9"] + extra,
                     stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
marks = {}
def rd_out():
    for l in p.stdout:
        t = time.time()
        print(f"JSON at {t:.3f} lat_from_burst_end={t-marks.get('end',0):.3f}s lat_from_burst_start={t-marks.get('start',0):.3f}s :: {l.strip()[:160]}")
def rd_err():
    for l in p.stderr: print("ERR:", l.rstrip()[:200])
threading.Thread(target=rd_out, daemon=True).start(); threading.Thread(target=rd_err, daemon=True).start()
c, _ = srv.accept(); c.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
c.sendall(b"RTL0" + struct.pack(">II", 5, 29))
def cmds():
    while True:
        d = c.recv(5, socket.MSG_WAITALL)
        if len(d) < 5: return
        print("CMD 0x%02x %d" % (d[0], struct.unpack(">I", d[1:])[0]))
threading.Thread(target=cmds, daemon=True).start()
rng = np.random.default_rng(1)
CH = 4000  # bytes per 8 ms
t0 = time.monotonic(); sent = 0; state = "pre"; pos = 0
try:
    while time.monotonic() - t0 < 8.5:
        el = time.monotonic() - t0
        if state == "pre" and el > 3.0: state = "sig"; marks["start"] = time.time()
        if state == "sig":
            chunk = sample[pos:pos+CH].tobytes(); pos += CH
            if pos >= len(sample): state = "post"; marks["end"] = time.time()
        else:
            chunk = (127 + rng.integers(0, 2, CH)).astype(np.uint8).tobytes()
        c.sendall(chunk); sent += len(chunk)
        due = t0 + sent / (2 * RATE)
        d = due - time.monotonic()
        if d > 0: time.sleep(d)
except Exception as e: print("send error", e)
time.sleep(1.5); p.terminate()
