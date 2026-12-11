import numpy as np, subprocess, sys
sys.argv = ["synth.py", "none"]
exec(open("synth.py").read().split("if sys.argv[1] ==")[0])
rate = 250000
def trial(amp, seed, extra):
    global rng
    rng = np.random.default_rng(seed)
    s, _ = emax(rate, 40000, 0)
    pre = np.zeros(int(1.0 * rate), complex)
    cu8(np.concatenate([pre, s]), amp, 3).tofile("t.cu8")
    out = subprocess.run(["rtl_433", "-R", "215", "-F", "json", "-r", "t.cu8"] + extra, capture_output=True, text=True).stdout
    return 1 if "Emax-W6" in out else 0
for extra in ([], ["-Y", "autolevel"], ["-Y", "minlevel=-30"], ["-Y", "autolevel", "-Y", "minsnr=6"]):
    print(" ".join(extra) or "(defaults)", {amp: sum(trial(amp, s, extra) for s in range(10)) for amp in (30, 24, 18, 12, 9, 7)})
