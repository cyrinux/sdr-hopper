import subprocess, sys, time, json, os, socket, threading, tempfile
devel = sys.argv[1:]
d = tempfile.mkdtemp(dir=os.path.dirname(os.path.abspath(__file__)))
args = ["readsb", "--device-type", "ifile", "--ifile", "-", "--iformat", "UC8", "--net", "--net-bo-port", "31005",
        "--write-json", d, "--write-json-every", "1", "--quiet"] + devel
p = subprocess.Popen(args, stdin=subprocess.PIPE, stderr=subprocess.PIPE)
def rd_err():
    for l in p.stderr: print("ERR:", l.decode(errors="replace").rstrip()[:160])
threading.Thread(target=rd_err, daemon=True).start()
RATE = 2400000; CH = 65536; buf = bytes([127]) * CH
t0 = time.monotonic(); sent = 0; last = 0; stalled = False; off = 0.0
while time.monotonic() - t0 < 16:
    el = time.monotonic() - t0
    if el > 8.0 and not stalled:
        print("-- stalling input 1.5 s (no padding)"); time.sleep(1.5); off = 1.5; stalled = True
    p.stdin.write(buf); p.stdin.flush(); sent += CH
    due = t0 + off + sent / (2 * RATE); dl = due - time.monotonic()
    if dl > 0: time.sleep(dl)
    if el - last >= 2:
        last = el
        try:
            st = os.stat(d + "/aircraft.json"); j = json.load(open(d + "/aircraft.json"))
            print(f"t={el:5.1f}s json.now-wall={j['now']-time.time():+.3f}s file_age={time.time()-st.st_mtime:.2f}s messages={j.get('messages')}")
        except Exception as e: print("no json yet", e)
        try:
            s2 = socket.create_connection(("127.0.0.1", 31005), timeout=0.5); s2.close(); print("   beast port 31005 accepts connections")
        except Exception as e: print("   beast port:", e)
p.stdin.close(); time.sleep(1); print("exit code", p.poll()); p.terminate()
