import numpy as np, subprocess, sys, json
sys.argv = ["synth.py", "none"]
src = open("synth.py").read().split("if sys.argv[1] ==")[0]
exec(src)
rate = 250000
def trial(amp, prefix, seed, lead):
    global rng
    rng = np.random.default_rng(seed)
    s, _ = emax(rate, 40000, 0)
    s = s[int(0.2*rate):]                       # drop the generator's own leading pad
    body = cu8(np.concatenate([np.zeros(int(lead*rate), complex), s]), amp, 3)
    n = int(1.5 * rate) * 2
    if prefix == "silence": pre = (127 + rng.integers(0, 2, n)).astype(np.uint8)
    else: pre = cu8(np.zeros(n // 2, complex), 0, 3)
    np.concatenate([pre, body]).tofile("t.cu8")
    out = subprocess.run(["rtl_433", "-R", "215", "-F", "json", "-r", "t.cu8"], capture_output=True, text=True).stdout
    return 1 if "Emax-W6" in out else 0
for lead in (0.05, 0.3):
  for amp in (24, 18, 15, 13, 11, 9):
    r = {p: sum(trial(amp, p, s, lead) for s in range(12)) for p in ("silence", "noise")}
    print(f"lead={lead}s amp={amp:2d} (noise sigma 3): decoded of 12 -> silence-prefix {r['silence']:2d}, noise-prefix {r['noise']:2d}")
