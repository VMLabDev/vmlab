"""Shared apps (PRD §20) over X11 and waypipe: an X11-only host session, which
Xvfb is here, makes `vmlab app run` pick X11 by itself, and the guest
program's window appears on that server. A Wayland-only session, a headless
sway here, makes it pick waypipe, and the guest program's toplevel appears in
sway's tree. RDP and the console path are `apps_windows`'s, on its Windows
guest.
"""

import json
import os
import pathlib
import signal
import subprocess
import tempfile
import time

from harness import ScenarioFailed

LAB = "apps-x11"
M = "app01"
DISPLAY = ":99"
TITLE = "vmlab-e2e-app"


def host_env() -> dict[str, str]:
    """This process's environment as an X11-only desktop session."""
    env = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "XAUTHORITY")}
    env["DISPLAY"] = DISPLAY
    return env


def has_window(h, title: str) -> bool:
    r = h.run(["xwininfo", "-root", "-tree", "-display", DISPLAY], check=False)
    return f'"{title}"' in r.out


def guest_has(h, lab, pattern: str) -> bool:
    r = h.vmlab("exec", M, "--", "pgrep", "-f", pattern, cwd=lab, check=False)
    return r.code == 0


class Sway:
    """A headless sway with no GPU and no Xwayland: its Wayland socket and
    its IPC socket. It shares vmlab's XDG_RUNTIME_DIR, as a desktop session
    does, because vmlab finds its own daemons there."""

    def __init__(self, h):
        self.runtime = pathlib.Path(os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}")
        self.runtime.mkdir(mode=0o700, parents=True, exist_ok=True)
        self.before = set(self.runtime.glob("wayland-*"))
        work = pathlib.Path(tempfile.mkdtemp(prefix="vmlab-e2e-sway-"))
        config = work / "config"
        config.write_text("xwayland disable\n")
        self.log_path = work / "sway.log"
        env = {k: v for k, v in os.environ.items() if k not in ("DISPLAY", "WAYLAND_DISPLAY")}
        env.update(XDG_RUNTIME_DIR=str(self.runtime), WLR_BACKENDS="headless",
                   WLR_RENDERER="pixman", WLR_LIBINPUT_NO_DEVICES="1")
        argv = ["sway", "--config", str(config)]
        h.log.write(f"\n[{h.scenario}] $ {' '.join(argv)} &  (XDG_RUNTIME_DIR={self.runtime})\n")
        self.log = open(self.log_path, "w")
        self.proc = subprocess.Popen(argv, env=env, stdout=self.log, stderr=subprocess.STDOUT)
        self.display = ""
        self.ipc = ""

    def wait(self, timeout: float = 30) -> str | None:
        """None once both sockets exist, else why sway did not start."""
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if self.proc.poll() is not None:
                return f"sway exited {self.proc.returncode}: {self.tail()}"
            displays = [p for p in set(self.runtime.glob("wayland-*")) - self.before
                        if not p.name.endswith(".lock")]
            ipcs = list(self.runtime.glob(f"sway-ipc.*.{self.proc.pid}.sock"))
            if displays and ipcs:
                self.display = displays[0].name
                self.ipc = str(ipcs[0])
                return None
            time.sleep(0.5)
        return f"sway made no Wayland and IPC socket within {timeout}s: {self.tail()}"

    def tail(self) -> str:
        self.log.flush()
        return self.log_path.read_text(errors="replace").strip()[-600:] or "(no output)"

    def env(self) -> dict[str, str]:
        """This process's environment as a Wayland-only desktop session."""
        env = {k: v for k, v in os.environ.items() if k not in ("DISPLAY", "XAUTHORITY")}
        env["WAYLAND_DISPLAY"] = self.display
        return env

    def has_window(self, h, title: str) -> bool:
        r = h.run(["swaymsg", "-s", self.ipc, "-t", "get_tree"], check=False)
        if r.code != 0:
            return False

        def walk(node) -> bool:
            if node.get("name") == title:
                return True
            return any(walk(n) for n in node.get("nodes", []) + node.get("floating_nodes", []))

        return walk(json.loads(r.out))

    def stop(self, h) -> None:
        self.proc.send_signal(signal.SIGTERM)
        try:
            self.proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()
        self.log.close()
        h.log.write(f"\n[{h.scenario}] sway's log:\n{self.log_path.read_text(errors='replace')}\n")


def waypipe(h, lab, sway: Sway) -> bool:
    """app.waypipe: a Wayland-only host session makes `app run` pick waypipe,
    the guest program's toplevel appears in sway, and Ctrl-C ends both."""
    r = h.vmlab("exec", M, "--", "apk", "add", "--no-cache", "waypipe", cwd=lab, check=False, timeout=300)
    if r.code != 0:
        raise ScenarioFailed(f"the guest could not install waypipe: {r.text.strip()[-400:]}")
    h.vmlab("cp", str(lab / "wlclient.py"), f"{M}:/tmp/wlclient.py", cwd=lab)
    argv = ["vmlab", "app", "run", M, "--", "python3", "/tmp/wlclient.py", TITLE]
    h.log.write(f"\n[{h.scenario}] $ {' '.join(argv)} &  (WAYLAND_DISPLAY={sway.display}, no DISPLAY)\n")
    app = subprocess.Popen(argv, cwd=lab, env=sway.env(), stdout=h.log,
                           stderr=subprocess.STDOUT, text=True)
    try:
        h.wait_until(lambda: sway.has_window(h, TITLE) or app.poll() is not None,
                     timeout=120, what="the guest toplevel in sway")
        if not sway.has_window(h, TITLE):
            raise ScenarioFailed(f"app run exited {app.returncode} before the toplevel appeared")
        assert guest_has(h, lab, "waypipe"), "no waypipe server in the guest"
        app.send_signal(signal.SIGINT)
        code = app.wait(timeout=60)
        assert code == 130, f"app run exited {code} on SIGINT, not 130"
        h.wait_until(lambda: not guest_has(h, lab, "wlclient.py"), timeout=30,
                     what="the guest program to be killed")
        h.wait_until(lambda: not sway.has_window(h, TITLE), timeout=30,
                     what="the toplevel to go")
        return True
    finally:
        if app.poll() is None:
            app.kill()
            app.wait()


def run(h):
    sway = Sway(h)
    sway_error = sway.wait()

    socket = pathlib.Path(f"/tmp/.X11-unix/X{DISPLAY[1:]}")
    xvfb = h.background(["Xvfb", DISPLAY, "-screen", "0", "1024x768x24", "-nolisten", "tcp"])
    try:
        h.wait_until(socket.exists, timeout=30, what="Xvfb to listen")
        with h.lab(LAB) as lab:
            h.vmlab("up", cwd=lab, timeout=900)
            h.wait_ready(lab, M)
            h.vmlab("cp", str(lab / "xclient.py"), f"{M}:/tmp/xclient.py", cwd=lab)

            # -- app.x11: the window appears on the host X server ------------
            argv = ["vmlab", "app", "run", M, "--", "python3", "/tmp/xclient.py", TITLE]
            h.log.write(f"\n[{h.scenario}] $ {' '.join(argv)} &  (DISPLAY={DISPLAY})\n")
            app = subprocess.Popen(argv, cwd=lab, env=host_env(), stdout=h.log,
                                   stderr=subprocess.STDOUT, text=True)
            try:
                shown = h.check("app.x11", lambda: h.wait_until(
                    lambda: has_window(h, TITLE) or app.poll() is not None,
                    timeout=120, what="the guest window on Xvfb") and has_window(h, TITLE),
                    f"`{TITLE}` on {DISPLAY}, no --via")

                # -- app.interrupt: Ctrl-C ends the session and the program --
                def interrupt():
                    if not shown:
                        raise ScenarioFailed("the session never showed its window")
                    assert guest_has(h, lab, "xclient.py"), "the program is not running in the guest"
                    app.send_signal(signal.SIGINT)
                    code = app.wait(timeout=60)
                    assert code == 130, f"app run exited {code} on SIGINT, not 130"
                    h.wait_until(lambda: not guest_has(h, lab, "xclient.py"), timeout=30,
                                 what="the guest program to be killed")
                    h.wait_until(lambda: not has_window(h, TITLE), timeout=30,
                                 what="the window to go")
                    return True

                h.check("app.interrupt", interrupt, "exit 130, program and window gone")
            finally:
                if app.poll() is None:
                    app.kill()
                    app.wait()

            # -- app.exit-code: the program's code is app run's --------------
            r = h.run(["vmlab", "app", "run", M, "--", "python3", "/tmp/xclient.py", TITLE, "3"],
                      cwd=lab, env=host_env(), check=False, timeout=120)
            h.ok("app.exit-code", r.code == 3, f"exit={r.code}")

            # -- app.waypipe: the toplevel appears in the host's sway ---------
            if sway_error:
                h.skip("app.waypipe", f"the headless Wayland compositor did not start: {sway_error}")
            else:
                h.check("app.waypipe", lambda: waypipe(h, lab, sway),
                        f"`{TITLE}` in sway's tree, no DISPLAY, no --via; exit 130 on SIGINT")
    finally:
        sway.stop(h)
        xvfb.send_signal(signal.SIGTERM)
        try:
            xvfb.wait(timeout=10)
        except subprocess.TimeoutExpired:
            xvfb.kill()
