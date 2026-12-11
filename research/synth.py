import numpy as np, sys
rng = np.random.default_rng(7)
def cu8(x, amp, noise):
    x = x * amp + (rng.normal(0, noise, len(x)) + 1j * rng.normal(0, noise, len(x)))
    o = np.empty(2 * len(x), np.float32); o[0::2] = x.real; o[1::2] = x.imag
    return np.clip(np.round(o + 127.5), 0, 255).astype(np.uint8)
# ---- Emax W6 (rtl_433 protocol 215): FSK PCM, 90 us/bit, frame from src/devices/emax.c raw example
def emax(rate, dev, inv, repeats=3):
    payload = bytes.fromhex("aa04594106 1f42010101 8101160101 0104050607 0809101112 1314151617 9d".replace(" ", ""))
    payload += bytes([sum(payload) & 0xff]) + bytes([0x9e])
    frame = bytes.fromhex("ffff8000aaaaaaaaaacaca54") + payload + bytes(2)
    bits = np.unpackbits(np.frombuffer(frame * repeats, np.uint8))
    spb = rate * 90e-6
    n = int(len(bits) * spb); idx = np.minimum((np.arange(n) / spb).astype(int), len(bits) - 1)
    f = np.where(bits[idx] == 1, dev, -dev) * (-1 if inv else 1)
    sig = np.exp(2j * np.pi * np.cumsum(f) / rate)
    pad = np.zeros(int(0.2 * rate), complex)
    return np.concatenate([pad, sig, pad]), payload
# ---- Mode S DF17 at 2.4 Msps (generate at 12 MHz, boxcar decimate by 5)
def modes(hexmsg):
    bits = np.unpackbits(np.frombuffer(bytes.fromhex(hexmsg), np.uint8))
    chips = np.zeros(16 + 2 * len(bits))           # 0.5 us chips
    chips[[0, 2, 7, 9]] = 1
    for i, b in enumerate(bits): chips[16 + 2 * i + (0 if b else 1)] = 1
    hi = np.repeat(chips, 6)                        # 12 MHz
    hi = np.concatenate([np.zeros(3), hi, np.zeros(7)])  # arbitrary sub-sample phase
    hi = hi[:len(hi) // 5 * 5].reshape(-1, 5).mean(axis=1)
    return hi.astype(complex)
if sys.argv[1] == "emax":
    for inv in (0, 1):
        s, p = emax(250000, 40000, inv)
        cu8(s, 40, 3).tofile(f"emax_inv{inv}_433.92M_250k.cu8")
    print("payload", p.hex())
else:
    out = [np.zeros(24000, complex)]
    for k in range(20):
        out += [modes("8D4840D6202CC371C32CE0576098"), np.zeros(24000 + 37 * k, complex)]
    cu8(np.concatenate(out), 60, 2).tofile("modes_2400k.uc8")
