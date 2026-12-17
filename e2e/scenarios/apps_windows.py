"""Shared apps from a Windows guest (PRD §20): the console path of
hv/docs/plans/apps-console/DESIGN.md (P1, D5), on one Windows 11 guest with
the window device and an autologon desktop.

The host session is Xvfb, X11 only. The console session's windows are shown
by `vmlab-hv-viewer` in app mode, one host window per guest window, rendered
with Mesa's lavapipe. Input goes in through XTEST (xdotool), the clipboard is
the X server's CLIPBOARD selection (xclip), and what the program saw is read
back through the agent: the program (`labs/apps-windows/e2eapp.ps1`) writes
what was typed and clicked into files.

The template is copied from `VMLAB_E2E_LEGACY_STORE`, as the legacy guests
are. Without it both features fail on vmlab-hv, naming what is missing.
"""

import base64
import os
import pathlib
import signal
import subprocess
import time

from harness import ScenarioFailed

LAB = "apps-windows"
# The lab's name in `labs/apps-windows/vmlab.wcl`: its daemon logs to
# `labd-<name>.log` in vmlab's state directory.
LAB_NAME = "e2e-apps-windows"
M = "win"
TEMPLATE = "x86_64/windows-11/26100.1742.11"
DISPLAY = ":98"
GUEST_DIR = r"C:\Users\Public\e2e"
# The agent's log of the capture helper (`appwin.log` beside the agent): each
# start, each step of a start, and what the helper said.
HELPER_LOG = r"C:\ProgramData\vmlab\appwin.log"
PROGRAM = ["powershell.exe", "-NoProfile", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden",
           "-File", GUEST_DIR + r"\e2eapp.ps1"]
TITLE = "vmlab-e2e-console"
SECOND = "vmlab-e2e-second"
# The program's colours: the first window's background, the second's, and
# its context menu's.
MAGENTA = (255, 0, 255)
CYAN = (0, 255, 255)
YELLOW = (255, 255, 0)
POPUP_TOLERANCE = 4


def host_env(display: str = DISPLAY) -> dict[str, str]:
    """This process's environment as an X11-only desktop session."""
    env = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "XAUTHORITY")}
    env["DISPLAY"] = display
    return env


def start_x(h, display: str, *extra: str) -> subprocess.Popen:
    xvfb = h.background(["Xvfb", display, "-screen", "0", "1920x1080x24", "-nolisten", "tcp", *extra])
    socket = pathlib.Path(f"/tmp/.X11-unix/X{display[1:]}")
    h.wait_until(lambda: socket.exists() or xvfb.poll() is not None, timeout=30, what=f"Xvfb {display} to listen")
    if xvfb.poll() is not None:
        raise ScenarioFailed(f"Xvfb {display} exited {xvfb.returncode}")
    return xvfb


def stop(proc: subprocess.Popen) -> None:
    proc.terminate()
    try:
        proc.wait(timeout=10)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.wait()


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


def x(h, *argv: str, check: bool = True, display: str = DISPLAY):
    return h.run(list(argv), env=host_env(display), check=check, timeout=60)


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


def near(got: tuple[int, int, int], colour: tuple[int, int, int]) -> bool:
    return all(abs(a - b) <= 24 for a, b in zip(got, colour))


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
    # The account's desktop: explorer runs, and no first sign-in animation
    # covers it (the provision turns that off).
    def desktop():
        r = h.vmlab("exec", "--user", "SYSTEM", M, "--", "tasklist", "/fi", "SESSION ne 0", "/fo", "csv", "/nh",
                    cwd=lab, check=False, timeout=60)
        return r.code == 0 and '"explorer.exe"' in r.out and "FirstLogonAnim" not in r.out
    h.wait_until(desktop, timeout=600, interval=5, what="the console desktop of dev")
    h.vmlab("machine", "install-window-driver", M, cwd=lab, timeout=600)
    h.vmlab("exec", "--user", "SYSTEM", M, "--", "cmd.exe", "/c", "mkdir", GUEST_DIR, cwd=lab, check=False)
    h.vmlab("cp", str(lab / "e2eapp.ps1"), f"{M}:{GUEST_DIR}\\e2eapp.ps1", cwd=lab)


def clean_guest_files(h, lab) -> None:
    for name in ("typed.txt", "clicked.txt", "quit.txt", "picked.txt", "size.txt"):
        h.vmlab("exec", "--user", "SYSTEM", M, "--", "cmd.exe", "/c", "del", "/f", "/q",
                f"{GUEST_DIR}\\{name}", cwd=lab, check=False)


def end_app(h, app: subprocess.Popen) -> None:
    """End an `app run` that is still running the way a user does, with
    Ctrl-C, which also ends its viewer; then make sure no viewer is left."""
    if app.poll() is None:
        app.send_signal(signal.SIGINT)
        try:
            app.wait(timeout=60)
        except subprocess.TimeoutExpired:
            app.kill()
            app.wait()
    h.run(["pkill", "-f", "vmlab-hv-viewer"], check=False)


def start_app(h, lab, *flags: str, display: str = DISPLAY, program_args=()) -> subprocess.Popen:
    argv = ["vmlab", "app", "run", *flags, M, "--", *PROGRAM, *program_args]
    h.log.write(f"\n[{h.scenario}] $ {' '.join(argv)} &  (DISPLAY={display})\n")
    return subprocess.Popen(argv, cwd=lab, env=host_env(display), stdout=h.log, stderr=subprocess.STDOUT,
                            text=True)


def quit_app(h, lab, app: subprocess.Popen) -> int:
    """Ask the program to exit (it exits 7) and return `app run`'s code."""
    h.vmlab("exec", "--user", "SYSTEM", M, "--", "cmd.exe", "/c", f"echo quit> {GUEST_DIR}\\quit.txt", cwd=lab)
    return app.wait(timeout=300)


def console(h, lab) -> bool:
    """The proof of P1 on the console path: the window with its title and
    picture, typed text, a click, a second surface, the clipboard both ways
    and the exit code. With no `--via` (AC11): the console path is the
    default for a Windows guest with the window device, which the lab does
    not declare, and the viewer shows the window."""
    clean_guest_files(h, lab)
    app = start_app(h, lab, "--clipboard")
    try:
        wid = h.wait_until(lambda: window(h, TITLE) or (app.poll() is not None and "exited"),
                           timeout=300, what=f"the host window of `{TITLE}`")
        if wid == "exited":
            raise ScenarioFailed(f"app run exited {app.returncode} before the window showed")
        h.wait_until(lambda: shows(h, wid, MAGENTA, 0.4), timeout=120, what="the window's picture")
        if h.run(["pgrep", "-f", "vmlab-hv-viewer"], check=False).code != 0:
            raise ScenarioFailed("app run with no --via did not take the console path: no vmlab-hv-viewer runs")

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
        # viewer syncs it while one of its windows has the focus, and sends
        # the host's text when a window gains the focus.
        subprocess.run(["xclip", "-selection", "clipboard", "-i"], input=b"host-clip-71", env=host_env(),
                       timeout=30, check=True)
        x(h, "xdotool", "windowfocus", "--sync", second)
        x(h, "xdotool", "windowfocus", "--sync", wid)
        h.wait_until(lambda: h.vmlab("clipboard", "get", M, cwd=lab, check=False).out.strip() == "host-clip-71",
                     timeout=60, what="the host clipboard in the guest")
        # The first guest poll after a host write only sets the baseline (§11).
        # Allow two one-second polls plus scheduling slack before copying.
        time.sleep(2.5)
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
        end_app(h, app)


def client_size(h, lab) -> tuple[int, int] | None:
    """The program's last client size, from size.txt."""
    width, _, height = guest_file(h, lab, "size.txt").partition("x")
    return (int(width), int(height)) if width.isdigit() and height.isdigit() else None


def pick_popup(h, lab, wid: str, *, edge: bool) -> None:
    h.vmlab("exec", "--user", "SYSTEM", M, "--", "cmd.exe", "/c", "del", "/f", "/q",
            f"{GUEST_DIR}\\picked.txt", cwd=lab, check=False)
    if guest_file(h, lab, "picked.txt"):
        raise ScenarioFailed("could not clear the previous menu selection")

    wx, wy, ww, wh = geometry(h, wid)
    cx, cy = (ww - 24, wh - 24) if edge else (20, wh * 2 // 5)
    x(h, "xdotool", "mousemove", "--window", wid, "--sync", str(cx), str(cy))
    x(h, "xdotool", "click", "3")
    menu = h.wait_until(lambda: window(h, "untitled"), timeout=60, what="the context menu's host window")
    mx, my, mw, mh = geometry(h, menu)
    h.log.write(f"[{h.scenario}] menu host window {mw}x{mh} at {mx},{my}; clicked at {wx + cx},{wy + cy}\n")
    if abs(mx - (wx + cx)) > POPUP_TOLERANCE or abs(my - (wy + cy)) > POPUP_TOLERANCE:
        raise ScenarioFailed(f"the menu's host window is at {mx},{my}, not at the click {wx + cx},{wy + cy}")
    if edge and (mx + mw <= wx + ww or my + mh <= wy + wh):
        raise ScenarioFailed("the X11 popup does not extend past both edges of the parent window")

    px, py = mx + mw - 8, my + mh // 2
    h.wait_until(lambda: near(pixel(h, px, py), YELLOW), timeout=60, what="the menu's yellow item")
    x(h, "xdotool", "mousemove", "--sync", str(px), str(py))
    x(h, "xdotool", "click", "1")
    h.wait_until(lambda: guest_file(h, lab, "picked.txt") == "picked", timeout=60,
                 what="the click on the menu item")
    h.wait_until(lambda: not window(h, "untitled"), timeout=60,
                 what="the menu's host window to close with the menu")


def console_p2(h, lab) -> bool:
    """P2 of the console path (AC9): a context menu as a popup with a
    parent, placed at the click in the interior and at the corner; a host
    resize that the guest window takes; and one past the guest desktop,
    which the guest clamps and the host window takes back (U7)."""
    clean_guest_files(h, lab)
    app = start_app(h, lab, "--via", "console", program_args=("-PopupEdge",))
    try:
        wid = h.wait_until(lambda: window(h, TITLE) or (app.poll() is not None and "exited"),
                           timeout=300, what=f"the host window of `{TITLE}`")
        if wid == "exited":
            raise ScenarioFailed(f"app run exited {app.returncode} before the window showed")
        h.wait_until(lambda: shows(h, wid, MAGENTA, 0.4), timeout=120, what="the window's picture")
        x(h, "xdotool", "windowfocus", "--sync", wid)

        pick_popup(h, lab, wid, edge=False)
        pick_popup(h, lab, wid, edge=True)

        # A host resize: the guest window takes the size, and the host window
        # keeps it once the guest's frames have it.
        before = h.wait_until(lambda: client_size(h, lab), timeout=60, what="the program's first size")
        _, _, ww, wh = geometry(h, wid)
        want = (ww + 100, wh + 40)
        x(h, "xdotool", "windowsize", "--sync", wid, *map(str, want))
        h.wait_until(lambda: (client_size(h, lab) or (0, 0))[0] >= before[0] + 90, timeout=60,
                     what="the guest window to take the host window's size")
        h.wait_until(lambda: geometry(h, wid)[2:] == want, timeout=30,
                     what=f"the host window to keep {want}")

        # Past the guest desktop: the guest clamps the size to its work area,
        # and the host window takes the guest's size back.
        x(h, "xdotool", "windowsize", "--sync", wid, "3000", "2000")
        h.wait_until(lambda: geometry(h, wid)[2] < 3000, timeout=60,
                     what="the host window to take back the guest's clamped size")
        clamped = geometry(h, wid)[2:]
        h.log.write(f"[{h.scenario}] past the desktop: host window {clamped}, guest client {client_size(h, lab)}\n")
        if clamped[0] <= want[0]:
            raise ScenarioFailed(f"the clamped window {clamped} is not wider than {want}")
        # Back to a size that fits, for the exit.
        x(h, "xdotool", "windowsize", "--sync", wid, *map(str, want))
        h.wait_until(lambda: geometry(h, wid)[2:] == want, timeout=60, what=f"the host window back at {want}")

        code = quit_app(h, lab, app)
        if code != 7:
            raise ScenarioFailed(f"app run exited {code}, the program 7")
        return True
    finally:
        end_app(h, app)


# What the guest says about its agent after a failure: when the agent process
# started (a start after the feature began is a restart), and what the Service
# Control Manager and the Application log recorded about it (a crash, a
# restart, an exit code) in the last half hour.
AGENT_EVENTS = r"""
Get-Process vmlab-agent -ErrorAction SilentlyContinue | Format-Table -AutoSize Id, SessionId, StartTime, CPU, WorkingSet64
$since = (Get-Date).AddMinutes(-30)
foreach ($log in 'System', 'Application') {
    Get-WinEvent -FilterHashtable @{ LogName = $log; StartTime = $since } -ErrorAction SilentlyContinue |
        Where-Object { $_.Message -match 'vmlab' -or $_.ProviderName -match 'Application Error|Windows Error Reporting' } |
        Format-List TimeCreated, ProviderName, Id, Message
}
"""


def powershell(script: str) -> list[str]:
    """`script` as a powershell.exe argv that needs no quoting."""
    encoded = base64.b64encode(script.encode("utf-16-le")).decode("ascii")
    return ["powershell.exe", "-NoProfile", "-NonInteractive", "-EncodedCommand", encoded]


def evidence(h, lab) -> None:
    """The guest's side of a failed feature, into the run's log while the
    lab still exists: the agent's log of the capture helper, the agent
    processes that run (a helper the agent ended and that is still there is
    stuck in the kernel), whether the agent restarted, and the host's logs of
    the lab daemon and the machine. A failure often follows a guest whose
    agent stopped answering, so the guest's side waits for it to answer
    again first."""
    h.log.write(f"\n[{h.scenario}] evidence from the guest (the run logs each output)\n")
    labd_log = pathlib.Path(os.environ.get("XDG_STATE_HOME", pathlib.Path.home() / ".local/state")) \
        / "vmlab" / f"labd-{LAB_NAME}.log"
    try:
        lines = labd_log.read_text(errors="replace").splitlines()
    except OSError as error:
        lines = [f"cannot read {labd_log}: {error}"]
    agent_lines = [line for line in lines if "agent" in line][-60:]
    h.log.write(f"[{h.scenario}] the lab daemon's last agent lines ({labd_log}):\n" + "\n".join(agent_lines) + "\n")
    h.vmlab("logs", M, "-n", "60", cwd=lab, check=False, timeout=60)
    try:
        h.wait_until(lambda: h.vmlab("exec", "--user", "SYSTEM", M, "--", "cmd.exe", "/c", "ver",
                                     cwd=lab, check=False, timeout=60).code == 0,
                     timeout=240, interval=10, what="the agent to answer again")
    except ScenarioFailed as error:
        h.log.write(f"[{h.scenario}] {error}\n")
        return
    for argv in (["cmd.exe", "/c", "type", HELPER_LOG],
                 ["tasklist", "/v", "/fo", "csv", "/fi", "IMAGENAME eq vmlab-agent.exe"],
                 powershell(AGENT_EVENTS)):
        h.vmlab("exec", "--user", "SYSTEM", M, "--", *argv, cwd=lab, check=False, timeout=120)


def console_restore(h, lab) -> bool:
    """C6: the first console app after an online restore shows its window."""
    clean_guest_files(h, lab)
    h.vmlab("snapshot", "create", "chk", "--vm", M, cwd=lab)
    app = start_app(h, lab, "--via", "console")
    try:
        h.wait_until(lambda: window(h, TITLE), timeout=300, what="the window before restore")
        h.vmlab("snapshot", "restore", "chk", "--vm", M, cwd=lab)
        first = start_app(h, lab, "--via", "console")
        try:
            if app.wait(timeout=60) != 1:
                raise ScenarioFailed(f"the pre-restore app exited {app.returncode}, expected 1")

            def restored_window():
                if first.poll() is not None:
                    raise ScenarioFailed(f"the first app after restore exited {first.returncode}")
                return window(h, TITLE)

            new = h.wait_until(restored_window, timeout=300, what="the first window after restore")
            h.wait_until(lambda: shows(h, new, MAGENTA, 0.4), timeout=120, what="the restored app picture")
            code = quit_app(h, lab, first)
            if code != 7:
                raise ScenarioFailed(f"the first app after restore exited {code}, expected 7")
            return True
        finally:
            end_app(h, first)
    finally:
        end_app(h, app)


def with_evidence(h, lab, feature):
    """`feature` that, when it fails, leaves the guest's evidence in the log."""
    def step():
        try:
            return feature(h, lab)
        except Exception:
            evidence(h, lab)
            raise
    return step


def run(h):
    try:
        stage_template(h)
    except ScenarioFailed as error:
        for feature in ("app.console", "app.console.p2", "app.console.restore"):
            h.ok(feature, False, str(error))
        return
    xvfb = start_x(h, DISPLAY)
    try:
        with h.lab(LAB) as lab:
            prepare(h, lab)
            h.check("app.console", with_evidence(h, lab, console),
                    "title and picture, typed text, a click, a second surface, clipboard both ways, exit code")
            h.check("app.console.p2", with_evidence(h, lab, console_p2),
                    "popup selection at the interior and corner, a host resize, a resize past the guest desktop")
            h.check("app.console.restore", with_evidence(h, lab, console_restore),
                    "the first console app launched immediately after an online restore shows its window")
    finally:
        stop(xvfb)
