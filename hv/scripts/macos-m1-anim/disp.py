"""disp.py: one client (card 3168) of vmlab-hv's display.sock: every published frame, input, delays, and the counter of anim.c. Counts and times only."""
import mmap, os, socket, struct, threading, time
import numpy as np
PAL = 8
def tri(n, period, amp): p = n % period; return (p if p < period // 2 else period - p) * amp // (period // 2)
X, Y = np.meshgrid(np.arange(320), np.arange(200))
def expected(n):
    c = 160 + tri(n, 400, 200); s = 40 + tri(n, 260, 180); k = n % 100000
    return ((((-Y * s + k * 331) + X * c) >> 12) ^ (((Y * c + k * 173) + X * s) >> 12)) & 7
SX = ((np.arange(640) + .5) / 2).astype(int); SY = ((np.arange(480) + .5) / 2.4).astype(int)
MARK = np.array([0xa5c396f0 >> (31 - i) & 1 for i in range(32)], bool); CX = np.arange(32) * 20 + 10
class Disp:
    def __init__(self, path):
        self.s = socket.socket(socket.AF_UNIX); self.s.connect(path); self.lock = threading.RLock(); self.out = threading.Lock(); self.bufs = {}; self.geo = {}; self.held = None
        self.times = []; self.watch = None; self.count = None; self.pos = None; self.lost = 0; self.open = True
        self.send(1, struct.pack("<II", 1, 1 | 4 | 256)); threading.Thread(target=self.loop, daemon=True).start()
    def send(self, kind, p):
        with self.out: self.s.sendall(struct.pack("<IHH", len(p) + 8, kind, 0) + p)
    def read(self, n):
        b = b""
        while len(b) < n:
            c = self.s.recv(n - len(b))
            if not c: raise EOFError
            b += c
        return b
    def loop(self):
        try:
            while True:
                head, fds, _, _ = socket.recv_fds(self.s, 8, 16)
                if not head: raise EOFError
                if len(head) < 8: head += self.read(8 - len(head))
                n, kind, _ = struct.unpack("<IHH", head); p = self.read(n - 8)
                if kind == 2:
                    sid, w, h, _, stride = struct.unpack("<QIIII", p[:24])
                    with self.lock: self.bufs = {(sid, i): mmap.mmap(f, stride * h, prot=mmap.PROT_READ) for i, f in enumerate(fds)}; self.geo = {sid: (w, h, stride)}; self.held = None
                    for f in fds: os.close(f)
                elif kind == 3:
                    sid, buf, seq, ts = struct.unpack("<QIQQ", p[:28]); t = time.monotonic()
                    with self.lock:
                        old = self.held; self.held = (sid, buf, seq); w, h, st = self.geo[sid]; a = np.frombuffer(self.bufs[(sid, buf)], np.uint8).reshape(h, st)[:, : w * 4].reshape(h, w, 4); self.a = a; self.times.append(t)
                        try: self.see(t, a)
                        except Exception as e: self.lost += 1; self.err = repr(e)[:200]
                    if old: self.send(4, struct.pack("<QIQ", *old))
        except (EOFError, OSError): self.open = False
    def grab(self):
        with self.lock: return None if self.held is None else self.a[..., 2::-1].copy()
    def ppm(self, path):
        b = self.grab()
        if b is not None: open(path, "wb").write(b"P6\n%d %d\n255\n" % (b.shape[1], b.shape[0]) + b.tobytes())
        return b
    def see(self, t, a):
        w = self.watch
        if w and w["hit"] is None:
            x0, y0, x1, y1 = w["box"]; k = w["step"]; n = int((np.abs(a[y0:y1:k, x0:x1:k, :3].astype(np.int16) - w["ref"]).max(2) > 16).sum()); w["last"] = n
            if n >= w["thr"]: w["hit"] = t; w["ev"].set()
        c = self.count
        if c is not None: self.counter(t, a, c)
    def arm(self, box, thr, step=1):
        """Watch `box` for `thr` changed pixels against the picture of now."""
        x0, y0, x1, y1 = box
        with self.lock: self.watch = {"box": box, "thr": thr, "step": step, "hit": None, "last": 0, "ref": self.a[y0:y1:step, x0:x1:step, :3].astype(np.int16), "ev": threading.Event()}
        return self.watch
    def still(self, box=(0, 30, 1920, 950), secs=.8, most=20, thr=400):
        """Wait until fewer than thr pixels of `box` change within secs; gives the seconds until the last change, or None."""
        t0 = time.monotonic(); x0, y0, x1, y1 = box; last = None; since = t0
        while time.monotonic() - t0 < most and self.open:
            b = self.grab()
            if b is None: time.sleep(.2); continue
            b = b[y0:y1:2, x0:x1:2].astype(np.int16)
            if last is None or (np.abs(b - last).max(2) > 16).sum() * 4 > thr: last = b; since = time.monotonic()
            elif time.monotonic() - since > secs: return since - t0
            time.sleep(.1)
        return None
    # the counter
    def find(self, a):
        g = a[:, :, 1] > 128; h, w = g.shape
        for y in range(40, h - 480, 6):
            r = g[y]
            if r.sum() < 200: continue
            idx = np.arange(0, w - 640)[:, None] + CX; ok = np.flatnonzero((r[idx] == MARK).all(1))
            if len(ok):
                x = int(ok[len(ok) // 2]); up = y
                while up > 0 and (g[up - 1, x + CX] == MARK).all(): up -= 1
                return x, up
        return None
    def word(self, a, x, y):
        g = a[:, :, 1]
        if y + 480 > g.shape[0] or not ((g[y + 19, x + CX] > 128) == MARK).all(): return None
        v = g[y + 57, x + CX] > 128; i = g[y + 96, x + CX] > 128; n = int("".join("01"[int(b)] for b in v), 2); return n, bool((v != i).all())
    def counter(self, t, a, c):
        r = self.word(a, *self.pos) if self.pos else None
        if r is None:
            if t - c["looked"] > 1: c["looked"] = t; self.pos = self.find(a); r = self.word(a, *self.pos) if self.pos else None
            if r is None: c["none"] += 1; return
        n, ok = r
        if not ok:
            c["torn"] += 1
            if len(c.setdefault("torns", [])) < 3: c["torns"].append(a[..., 2::-1].copy())
            return
        if c["seen"] and c["seen"][-1][1] == n: c["same"] += 1; return
        c["seen"].append((t, n))
        if c["check"] and len(c["seen"]) % c["check"] == 0:
            x, y = self.pos; e = expected(n & 0xffffff)[SY][:, SX]; p = a[y:y + 480, x:x + 640, :3].astype(np.int16); inn = np.zeros(e.shape, bool); m = e[4:-4, 4:-4]
            inn[4:-4, 4:-4] = (m == e[:-8, 4:-4]) & (m == e[8:, 4:-4]) & (m == e[4:-4, :-8]) & (m == e[4:-4, 8:]) & (m == e[:-8, :-8]) & (m == e[8:, 8:]); inn[:124] = False; inn[-12:] = False
            if "col" not in c:
                c["col"] = np.array([np.median(p[inn & (e == i)], 0) if (inn & (e == i)).any() else [-1] * 3 for i in range(8)])
                x = c["col"]; c["apart"] = int(min(np.abs(x[i] - x[j]).max() for i in range(8) for j in range(i)))
            d = np.abs(p - c["col"][e]).max(2); bad = int((d[inn] > 24).sum()); c["checked"] += 1; c["pixels"] = int(inn.sum())
            if bad: c["wrong"].append((round(t, 3), n, bad))
            if bad and "keep" not in c: c["keep"] = a[..., 2::-1].copy()
    def begin(self, check=4):
        with self.lock: self.count = {"seen": [], "none": 0, "torn": 0, "same": 0, "checked": 0, "wrong": [], "check": check, "looked": 0}; self.pos = None; return self.count
    # input
    def key(self, q, down): b = q.encode(); self.send(8, struct.pack("<II", int(down), len(b)) + b)
    def chord(self, names, hold=.08):
        names = names.split("+")
        for q in names: self.key(q, 1); time.sleep(.05)
        t = time.monotonic(); time.sleep(hold)
        for q in reversed(names): self.key(q, 0); time.sleep(.05)
        return t
    def move(self, x, y): self.send(9, struct.pack("<IIII", int(x), int(y), 0, 0))
    def button(self, m): self.send(10, struct.pack("<I", m))
