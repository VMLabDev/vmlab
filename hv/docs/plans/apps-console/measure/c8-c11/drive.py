#!/usr/bin/env python3
"""card 1441: checklist C8, C10 and C11 of hv/docs/plans/apps-console on a
headless sway (Wayland). The steps of the e2e feature `app.console`
(e2e/scenarios/apps_windows.py `console`), with the X11 tools replaced:
swaymsg for windows, focus and the pointer, wtype for keys, grim for pixels
and screenshots, wl-copy and wl-paste for the clipboard.

  drive.py prepare <lab dir>          up, the console desktop of dev, the driver, the program
  drive.py proof <lab dir> <label>    the console proof on WAYLAND_DISPLAY, evidence in /out/<label>
  drive.py keys <lab dir> <label> [esc]  F6 (card 1449): keys on a seat with a keyboard and no
                                      pointer, after an Escape with `esc`
"""

import json
import os
import pathlib
import signal
import subprocess
import sys
import time

M = "win"
GUEST_DIR = r"C:\Users\Public\e2e"
PROGRAM = ["powershell.exe", "-NoProfile", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden",
           "-File", GUEST_DIR + r"\e2eapp.ps1"]
TITLE = "vmlab-e2e-console"
SECOND = "vmlab-e2e-second"
MAGENTA = (255, 0, 255)
CYAN = (0, 255, 255)
LOG = sys.stdout


def log(msg):
    LOG.write(f"[{time.strftime('%H:%M:%S')}] {msg}\n")
    LOG.flush()


def run(argv, check=True, timeout=120, cwd=None, env=None, input=None):
    log("$ " + " ".join(argv))
    r = subprocess.run(argv, cwd=cwd, env=env, capture_output=True, text=True, timeout=timeout, input=input)
    out = (r.stdout + r.stderr).strip()
    if out:
        log("  " + out[-1500:].replace("\n", "\n  "))
    if check and r.returncode != 0:
        raise SystemExit(f"FAILED ({r.returncode}): {' '.join(argv)}")
    return r


def wait_until(fn, timeout, what, interval=2):
    end = time.time() + timeout
    while True:
        v = fn()
        if v:
            return v
        if time.time() > end:
            raise SystemExit(f"FAILED: timed out after {timeout}s waiting for {what}")
        time.sleep(interval)


def vmlab(lab, *args, check=True, timeout=120):
    return run(["vmlab", *args], cwd=lab, check=check, timeout=timeout)


def guest_file(lab, name):
    r = vmlab(lab, "exec", "--user", "SYSTEM", M, "--", "cmd.exe", "/c", "type", f"{GUEST_DIR}\\{name}",
              check=False, timeout=60)
    return r.stdout.strip() if r.returncode == 0 else ""


def prepare(lab):
    vmlab(lab, "validate")
    vmlab(lab, "up", timeout=5400)
    wait_until(lambda: "ready=yes" in vmlab(lab, "status", "-v", check=False).stdout, 900, "ready")

    def desktop():
        r = vmlab(lab, "exec", "--user", "SYSTEM", M, "--", "tasklist", "/fi", "SESSION ne 0", "/fo", "csv",
                  "/nh", check=False, timeout=60)
        return r.returncode == 0 and '"explorer.exe"' in r.stdout and "FirstLogonAnim" not in r.stdout
    wait_until(desktop, 600, "the console desktop of dev", interval=5)
    vmlab(lab, "machine", "install-window-driver", M, timeout=600)
    vmlab(lab, "exec", "--user", "SYSTEM", M, "--", "cmd.exe", "/c", "mkdir", GUEST_DIR, check=False)
    vmlab(lab, "cp", str(pathlib.Path(lab) / "e2eapp.ps1"), f"{M}:{GUEST_DIR}\\e2eapp.ps1")
    log("PREPARED")


# -- the Wayland host ---------------------------------------------------------

def wl_env(viewer=False):
    env = {k: v for k, v in os.environ.items() if k not in ("DISPLAY", "XAUTHORITY")}
    env.setdefault("WAYLAND_DISPLAY", "wayland-1")
    if "SWAYSOCK" not in env:
        socks = sorted(pathlib.Path(env.get("XDG_RUNTIME_DIR", "/run/user/0")).glob("sway-ipc.*.sock"))
        if socks:
            env["SWAYSOCK"] = str(socks[-1])
    if viewer:
        # The viewer renders with lavapipe, as in the e2e run: the host GPU is
        # the guest's (C10, C11), not the viewer's.
        env["VK_ICD_FILENAMES"] = "/usr/share/vulkan/icd.d/lvp_icd.json"
    return env


def sway(*args):
    return run(["swaymsg", *args], env=wl_env(), check=False, timeout=30)


def nodes(tree):
    yield tree
    for key in ("nodes", "floating_nodes"):
        for child in tree.get(key, []):
            yield from nodes(child)


def window(title):
    """The rect (x, y, w, h) of the viewer's host window `<title> - win`."""
    r = subprocess.run(["swaymsg", "-t", "get_tree"], env=wl_env(), capture_output=True, text=True, timeout=30)
    if r.returncode != 0:
        return None
    for n in nodes(json.loads(r.stdout)):
        if n.get("name") == f"{title} - {M}" and n.get("type") in ("con", "floating_con"):
            rect, inner = n["rect"], n.get("window_rect") or {"x": 0, "y": 0}
            return (rect["x"] + inner["x"], rect["y"] + inner["y"],
                    inner.get("width", rect["width"]), inner.get("height", rect["height"]), n.get("app_id"))
    return None


def pixel(px, py):
    r = subprocess.run(["grim", "-g", f"{px},{py} 1x1", "-t", "ppm", "-"], env=wl_env(), capture_output=True,
                       timeout=30)
    if r.returncode != 0 or len(r.stdout) < 3:
        raise SystemExit(f"FAILED: grim of {px},{py}: {r.stderr.decode(errors='replace')}")
    return tuple(r.stdout[-3:])


def shows(title, colour, fy):
    w = window(title)
    if not w:
        return False
    x, y, ww, wh, _ = w
    got = pixel(x + ww // 2, y + int(wh * fy))
    log(f"pixel of `{title}` at {fy:.2f}: {got}, want {colour}")
    return all(abs(a - b) <= 24 for a, b in zip(got, colour))


def kbd(line):
    """A line for the seat's virtual keyboard and pointer (vkbd.py --serve)."""
    with open("/tmp/vkbd.fifo", "w") as f:
        f.write(line + "\n")
    log(f"seat input: {line}")
    time.sleep(0.5)


def click(x, y, button="click"):
    kbd(f"{button} {x} {y}")


def focus(title):
    sway(f'[title="^{title} - {M}$"]', "focus")


def proof(lab, label):
    out = pathlib.Path("/out") / label
    out.mkdir(parents=True, exist_ok=True)
    for name in ("typed.txt", "clicked.txt", "quit.txt", "picked.txt", "size.txt"):
        vmlab(lab, "exec", "--user", "SYSTEM", M, "--", "cmd.exe", "/c", "del", "/f", "/q",
              f"{GUEST_DIR}\\{name}", check=False)
    argv = ["vmlab", "app", "run", "--via", "console", "--clipboard", M, "--", *PROGRAM]
    log("$ " + " ".join(argv) + f" &  (WAYLAND_DISPLAY={os.environ.get('WAYLAND_DISPLAY')}, no DISPLAY)")
    applog = open(out / "app-run.log", "w")
    app = subprocess.Popen(argv, cwd=lab, env=wl_env(viewer=True), stdout=applog, stderr=subprocess.STDOUT)
    results = []

    def step(name, fn):
        t = time.time()
        try:
            v = fn()
            results.append((name, "pass", f"{time.time() - t:.0f}s"))
            log(f"STEP {name}: pass")
            return v
        except SystemExit as e:
            results.append((name, "FAIL", str(e)))
            log(f"STEP {name}: FAIL {e}")
            raise
    try:
        def first():
            w = wait_until(lambda: window(TITLE) or (app.poll() is not None and "exited"), 300,
                           f"the host window of `{TITLE}`")
            if w == "exited":
                raise SystemExit(f"app run exited {app.returncode} before the window showed")
            return w
        w = step("host window with the guest title", first)
        log(f"host window {w}")
        step("the window's picture (magenta)", lambda: wait_until(lambda: shows(TITLE, MAGENTA, 0.4), 120,
                                                                     "the window's picture"))
        run(["grim", str(out / "host-first.png")], env=wl_env(), check=False)
        vmlab(lab, "vm", "screenshot", M, str(out / "guest-first.png"), check=False)

        def typed():
            focus(TITLE)
            x, y, ww, wh, _ = window(TITLE)
            click(x + 20, y + wh * 2 // 5)
            time.sleep(0.5)
            vmlab(lab, "vm", "screenshot", M, str(out / "guest-before-typing.png"), check=False)
            kbd("hello42")
            return wait_until(lambda: "hello42" in guest_file(lab, "typed.txt"), 60, "the typed text")
        step("typed text reaches the program", typed)

        def clicked():
            x, y, ww, wh, _ = window(TITLE)
            click(x + ww // 2, y + wh - 60)
            return wait_until(lambda: guest_file(lab, "clicked.txt") == "clicked", 60, "the click on the button")
        step("a click lands on the button", clicked)
        step("a second host window", lambda: wait_until(lambda: window(SECOND), 120, f"`{SECOND}`"))
        step("the second window's picture (cyan)", lambda: wait_until(lambda: shows(SECOND, CYAN, 0.5), 120,
                                                                         "the second window's picture"))
        run(["grim", str(out / "host-second.png")], env=wl_env(), check=False)

        def clip_in():
            copier = subprocess.Popen(["wl-copy", "host-clip-71"], env=wl_env())
            copier.wait(timeout=30)
            focus(SECOND)
            time.sleep(0.5)
            focus(TITLE)
            return wait_until(lambda: vmlab(lab, "clipboard", "get", M, check=False).stdout.strip()
                              == "host-clip-71", 60, "the host clipboard in the guest")
        step("clipboard host to guest", clip_in)

        def clip_out():
            vmlab(lab, "clipboard", "set", M, "guest-clip-93")
            return wait_until(lambda: run(["wl-paste", "-n"], env=wl_env(), check=False).stdout == "guest-clip-93",
                              60, "the guest clipboard on the host")
        step("clipboard guest to host", clip_out)

        def exit_code():
            vmlab(lab, "exec", "--user", "SYSTEM", M, "--", "cmd.exe", "/c", f"echo quit> {GUEST_DIR}\\quit.txt")
            code = app.wait(timeout=300)
            if code != 7:
                raise SystemExit(f"app run exited {code}, the program 7")
            return wait_until(lambda: not window(TITLE) and not window(SECOND), 30, "the host windows to close")
        step("exit code 7 and the windows close", exit_code)
    except SystemExit:
        run(["grim", str(out / "host-failure.png")], env=wl_env(), check=False)
        vmlab(lab, "vm", "screenshot", M, str(out / "guest-failure.png"), check=False)
    finally:
        if app.poll() is None:
            app.send_signal(signal.SIGINT)
            try:
                app.wait(timeout=60)
            except subprocess.TimeoutExpired:
                app.kill()
        subprocess.run(["pkill", "-f", "vmlab-hv-viewer"])
        applog.close()
    (out / "steps.json").write_text(json.dumps(results, indent=1))
    for r in results:
        log("RESULT " + " | ".join(r))
    return all(r[1] == "pass" for r in results) and len(results) == 9


def seat_caps():
    r = subprocess.run(["swaymsg", "-t", "get_seats"], env=wl_env(), capture_output=True, text=True, timeout=30)
    seats = json.loads(r.stdout) if r.returncode == 0 else []
    return [(s["name"], s.get("capabilities"), [d.get("type") for d in s.get("devices", [])]) for s in seats]


def keys(lab, label, esc=False):
    """F6: the seat holds a keyboard and no pointer (vkbd.py with
    VKBD_NO_POINTER=1); sway gives the viewer's window the focus, and
    `hello42` typed with no click must reach the program's text box. With
    `esc`, an Escape is typed first: on a fresh Windows profile the Start
    menu holds the guest's foreground, and only a key can close it here."""
    out = pathlib.Path("/out") / label
    out.mkdir(parents=True, exist_ok=True)
    for name in ("typed.txt", "quit.txt"):
        vmlab(lab, "exec", "--user", "SYSTEM", M, "--", "cmd.exe", "/c", "del", "/f", "/q",
              f"{GUEST_DIR}\\{name}", check=False)
    caps = seat_caps()
    log(f"seats: {caps}")
    if any("pointer" in devs for _, _, devs in caps):
        raise SystemExit("FAILED: the seat has a pointer")
    argv = ["vmlab", "app", "run", "--via", "console", M, "--", *PROGRAM]
    log("$ " + " ".join(argv) + " &")
    applog = open(out / "app-run.log", "w")
    app = subprocess.Popen(argv, cwd=lab, env=wl_env(viewer=True), stdout=applog, stderr=subprocess.STDOUT)
    ok = False
    try:
        wait_until(lambda: window(TITLE), 300, f"the host window of `{TITLE}`")
        wait_until(lambda: shows(TITLE, MAGENTA, 0.4), 120, "the window's picture")
        focus(TITLE)
        time.sleep(1)
        vmlab(lab, "vm", "screenshot", M, str(out / "guest-before.png"), check=False)
        if esc:
            kbd("esc")
            time.sleep(2)
        log(f"focused: {[n.get('name') for n in nodes(json.loads(sway('-t', 'get_tree').stdout)) if n.get('focused')]}")
        kbd("hello42")
        ok = bool(wait_until(lambda: "hello42" in guest_file(lab, "typed.txt"), 60, "the typed text", interval=3))
    except SystemExit as e:
        log(str(e))
        log(f"typed.txt: {guest_file(lab, 'typed.txt')!r}")
    finally:
        run(["grim", str(out / "host.png")], env=wl_env(), check=False)
        vmlab(lab, "vm", "screenshot", M, str(out / "guest.png"), check=False)
        vmlab(lab, "exec", "--user", "SYSTEM", M, "--", "cmd.exe", "/c", f"echo quit> {GUEST_DIR}\\quit.txt",
              check=False)
        try:
            log(f"app run exited {app.wait(timeout=120)}")
        except subprocess.TimeoutExpired:
            app.send_signal(signal.SIGINT)
            app.wait(timeout=60)
        applog.close()
    return ok


def main():
    cmd, lab = sys.argv[1], sys.argv[2]
    if cmd == "prepare":
        prepare(lab)
    elif cmd == "proof":
        ok = proof(lab, sys.argv[3])
        log("PROOF " + ("PASSED" if ok else "FAILED"))
        sys.exit(0 if ok else 1)
    elif cmd == "keys":
        ok = keys(lab, sys.argv[3], esc=sys.argv[4:] == ["esc"])
        log("KEYS " + ("PASSED" if ok else "FAILED"))
        sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
