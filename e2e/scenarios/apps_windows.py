"""Shared apps from a Windows guest (PRD §20): the console path of
hv/docs/plans/apps-console/DESIGN.md (P1, D5) and RDP RemoteApp, on one
Windows 11 guest with the window device and an autologon desktop.

The host session is Xvfb, X11 only. The console session's windows are shown
by `vmlab-hv-viewer` in app mode, one host window per guest window, rendered
with Mesa's lavapipe. Input goes in through XTEST (xdotool), the clipboard is
the X server's CLIPBOARD selection (xclip), and what the program saw is read
back through the agent: the program (`labs/apps-windows/e2eapp.ps1`) writes
what was typed and clicked into files.

The template is copied from `VMLAB_E2E_LEGACY_STORE`, as the legacy guests
are. Without it both features fail on vmlab-hv, naming what is missing.
RDP runs last: its logon takes the console session of the same account.
"""

import os
import pathlib
import subprocess

from harness import ScenarioFailed

LAB = "apps-windows"
M = "win"
TEMPLATE = "x86_64/windows-11/26100.1742.11"
DISPLAY = ":98"
GUEST_DIR = r"C:\Users\Public\e2e"
PROGRAM = ["powershell.exe", "-NoProfile", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden",
           "-File", GUEST_DIR + r"\e2eapp.ps1"]
TITLE = "vmlab-e2e-console"
SECOND = "vmlab-e2e-second"
# The program's colours: the first window's background, the second's.
MAGENTA = (255, 0, 255)
CYAN = (0, 255, 255)


def host_env() -> dict[str, str]:
    """This process's environment as an X11-only desktop session."""
    env = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "XAUTHORITY")}
    env["DISPLAY"] = DISPLAY
    return env


def stage_template(h) -> None:
    store = pathlib.Path(os.environ.get("XDG_DATA_HOME", pathlib.Path.home() / ".local/share")) / "vmlab/templates"
    target = store / TEMPLATE
    if (target / "template.wcl").is_file() and (target / "disk.qcow2").is_file():
        return
    source = os.environ.get("VMLAB_E2E_LEGACY_STORE")
    if not source or not (pathlib.Path(source) / TEMPLATE / "disk.qcow2").is_file():
        raise ScenarioFailed(f"missing template {TEMPLATE}; set VMLAB_E2E_LEGACY_STORE to a populated template store")
    target.parent.mkdir(parents=True, exist_ok=True)
    h.run(["cp", "-a", "--reflink=auto", "--sparse=always", str(pathlib.Path(source) / TEMPLATE), str(target)],
          timeout=3600)


def x(h, *argv: str, check: bool = True):
    return h.run(list(argv), env=host_env(), check=check, timeout=60)


def window(h, title: str) -> str | None:
    """The X window id of the viewer's host window for the guest window
    `title` (the viewer titles it `<title> - <machine>`)."""
    r = x(h, "xdotool", "search", "--name", f"^{title} - {M}$", check=False)
    ids = r.out.split()
    return ids[0] if r.code == 0 and ids else None


def geometry(h, wid: str) -> tuple[int, int, int, int]:
    """Absolute x, y, width and height of an X window."""
    values = {}
    for line in x(h, "xwininfo", "-id", wid).out.splitlines():
        key, _, value = line.strip().partition(":")
        values[key] = value.strip()
    return (int(values["Absolute upper-left X"]), int(values["Absolute upper-left Y"]),
            int(values["Width"]), int(values["Height"]))


def pixel(h, px: int, py: int) -> tuple[int, int, int]:
    """One pixel of the X screen, read through ffmpeg's x11grab."""
    r = subprocess.run(["ffmpeg", "-loglevel", "error", "-f", "x11grab", "-video_size", "1x1",
                        "-i", f"{DISPLAY}+{px},{py}", "-frames:v", "1", "-f", "rawvideo",
                        "-pix_fmt", "rgb24", "-"], capture_output=True, env=host_env(), timeout=60)
    if r.returncode != 0 or len(r.stdout) != 3:
        raise ScenarioFailed(f"x11grab of {px},{py} failed: {r.stderr.decode(errors='replace')[-300:]}")
    return r.stdout[0], r.stdout[1], r.stdout[2]


def shows(h, wid: str, colour: tuple[int, int, int], fy: float) -> bool:
    """Whether the window shows `colour` at mid width and `fy` of its height."""
    wx, wy, ww, wh = geometry(h, wid)
    got = pixel(h, wx + ww // 2, wy + int(wh * fy))
    h.log.write(f"[{h.scenario}] pixel of {wid} at {fy:.2f}: {got}, want {colour}\n")
    return all(abs(a - b) <= 24 for a, b in zip(got, colour))


def guest_file(h, lab, name: str) -> str:
    r = h.vmlab("exec", "--user", "SYSTEM", M, "--", "cmd.exe", "/c", "type", f"{GUEST_DIR}\\{name}",
                cwd=lab, check=False, timeout=60)
    return r.out.strip() if r.code == 0 else ""


def prepare(h, lab) -> None:
    """The lab up with the account logged on at the console, the IVSHMEM
    driver installed and the program in the guest."""
    h.vmlab("validate", cwd=lab)
    # The clone's first boot (specialize, OOBE, the warm-up hold of the
    # template), the account provision and autologon's guest restart.
    h.vmlab("up", cwd=lab, timeout=5400)
    h.wait_ready(lab, M, timeout=900)
    h.vmlab("machine", "install-window-driver", M, cwd=lab, timeout=600)
    h.vmlab("exec", "--user", "SYSTEM", M, "--", "cmd.exe", "/c", "mkdir", GUEST_DIR, cwd=lab, check=False)
    h.vmlab("cp", str(lab / "e2eapp.ps1"), f"{M}:{GUEST_DIR}\\e2eapp.ps1", cwd=lab)


def clean_guest_files(h, lab) -> None:
    for name in ("typed.txt", "clicked.txt", "quit.txt"):
        h.vmlab("exec", "--user", "SYSTEM", M, "--", "cmd.exe", "/c", "del", "/f", "/q",
                f"{GUEST_DIR}\\{name}", cwd=lab, check=False)


def start_app(h, lab, *flags: str) -> subprocess.Popen:
    argv = ["vmlab", "app", "run", *flags, M, "--", *PROGRAM]
    h.log.write(f"\n[{h.scenario}] $ {' '.join(argv)} &  (DISPLAY={DISPLAY})\n")
    return subprocess.Popen(argv, cwd=lab, env=host_env(), stdout=h.log, stderr=subprocess.STDOUT, text=True)


def quit_app(h, lab, app: subprocess.Popen) -> int:
    """Ask the program to exit (it exits 7) and return `app run`'s code."""
    h.vmlab("exec", "--user", "SYSTEM", M, "--", "cmd.exe", "/c", f"echo quit> {GUEST_DIR}\\quit.txt", cwd=lab)
    return app.wait(timeout=300)


def console(h, lab) -> bool:
    """The proof of P1 on the console path: the window with its title and
    picture, typed text, a click, a second surface, the clipboard both ways
    and the exit code."""
    clean_guest_files(h, lab)
    app = start_app(h, lab, "--via", "console", "--clipboard")
    try:
        wid = h.wait_until(lambda: window(h, TITLE) or (app.poll() is not None and "exited"),
                           timeout=300, what=f"the host window of `{TITLE}`")
        if wid == "exited":
            raise ScenarioFailed(f"app run exited {app.returncode} before the window showed")
        h.wait_until(lambda: shows(h, wid, MAGENTA, 0.4), timeout=120, what="the window's picture")

        # Text typed on the host reaches the program. A click on the form's
        # background gives the guest window the focus, and the form gives it
        # to its text box.
        x(h, "xdotool", "windowfocus", "--sync", wid)
        x(h, "xdotool", "mousemove", "--window", wid, "--sync", "20", str(geometry(h, wid)[3] * 2 // 5))
        x(h, "xdotool", "click", "1")
        x(h, "xdotool", "type", "--delay", "150", "hello42")
        h.wait_until(lambda: "hello42" in guest_file(h, lab, "typed.txt"), timeout=60,
                     what="the typed text in the program")

        # A click lands on the button, which opens a second window: its own
        # host window and surface.
        _, _, ww, wh = geometry(h, wid)
        x(h, "xdotool", "mousemove", "--window", wid, "--sync", str(ww // 2), str(wh - 60))
        x(h, "xdotool", "click", "1")
        h.wait_until(lambda: guest_file(h, lab, "clicked.txt") == "clicked", timeout=60,
                     what="the click on the button")
        second = h.wait_until(lambda: window(h, SECOND), timeout=120, what=f"the host window of `{SECOND}`")
        if second == wid:
            raise ScenarioFailed("the second guest window has no host window of its own")
        h.wait_until(lambda: shows(h, second, CYAN, 0.5), timeout=120, what="the second window's picture")

        # The clipboard, host to guest and guest to host (--clipboard): the
        # viewer syncs it while one of its windows has the focus.
        x(h, "xdotool", "windowfocus", "--sync", wid)
        subprocess.run(["xclip", "-selection", "clipboard", "-i"], input=b"host-clip-71", env=host_env(),
                       timeout=30, check=True)
        h.wait_until(lambda: h.vmlab("clipboard", "get", M, cwd=lab, check=False).out.strip() == "host-clip-71",
                     timeout=60, what="the host clipboard in the guest")
        h.vmlab("clipboard", "set", M, "guest-clip-93", cwd=lab)
        h.wait_until(lambda: x(h, "xclip", "-selection", "clipboard", "-o", check=False).out == "guest-clip-93",
                     timeout=60, what="the guest clipboard on the host")

        code = quit_app(h, lab, app)
        if code != 7:
            raise ScenarioFailed(f"app run exited {code}, the program 7")
        h.wait_until(lambda: not window(h, TITLE) and not window(h, SECOND), timeout=30,
                     what="the host windows to close")
        return True
    finally:
        if app.poll() is None:
            app.kill()
            app.wait()


def rdp(h, lab) -> bool:
    """RemoteApp: the program's window on the host, and its exit code."""
    clean_guest_files(h, lab)
    app = start_app(h, lab, "--via", "rdp")
    try:
        def shown():
            r = x(h, "xdotool", "search", "--name", TITLE, check=False)
            return r.code == 0 and r.out.split() or (app.poll() is not None and "exited")
        if h.wait_until(shown, timeout=300, what=f"the RemoteApp window of `{TITLE}`") == "exited":
            raise ScenarioFailed(f"app run exited {app.returncode} before the window showed")
        code = quit_app(h, lab, app)
        if code != 7:
            raise ScenarioFailed(f"app run exited {code}, the program 7")
        return True
    finally:
        if app.poll() is None:
            app.kill()
            app.wait()


def run(h):
    try:
        stage_template(h)
    except ScenarioFailed as error:
        for feature in ("app.console", "app.rdp"):
            h.ok(feature, False, str(error))
        return
    socket = pathlib.Path(f"/tmp/.X11-unix/X{DISPLAY[1:]}")
    xvfb = h.background(["Xvfb", DISPLAY, "-screen", "0", "1920x1080x24", "-nolisten", "tcp"])
    try:
        h.wait_until(socket.exists, timeout=30, what="Xvfb to listen")
        with h.lab(LAB) as lab:
            prepare(h, lab)
            h.check("app.console", lambda: console(h, lab),
                    "title and picture, typed text, a click, a second surface, clipboard both ways, exit code")
            h.check("app.rdp", lambda: rdp(h, lab), "the RemoteApp window and the exit code")
    finally:
        xvfb.terminate()
        try:
            xvfb.wait(timeout=10)
        except subprocess.TimeoutExpired:
            xvfb.kill()
