"""Server mode (PRD §23, unfinished): the proof of its first step. A client runs a
lab with a Linux and a Windows machine on a server, through cuts of the
connection, looks at both consoles, and a second client takes the lab over by
its name.

The server and the users of the client machines are accounts of the suite's own
container, as in `server_commands`. The templates are copied from
`VMLAB_E2E_LEGACY_STORE`, as the legacy guests are.
"""

import hashlib
import os
import re
import shutil
import signal
import subprocess
import time

import rfb
from harness import ScenarioFailed
from scenarios.legacy import stage_template
from scenarios.server_commands import Accounts, Terminal, as_user, want

FEATURES = ["server.console", "server.client", "server.client.cut", "server.client.second"]
TEMPLATES = ["x86_64/debian-13/13.20261001.1", "x86_64/windows-server-2025/26100.1742.9"]
NAME = "e2e-server-client"
LAB = "/home/dana/lab"
STORE = "/home/alice/.local/share/vmlab/templates"
LOG = "/home/dana/.local/state/vmlab/clientd.log"
WINDOWS = ["powershell.exe", "-NoProfile", "-Command"]


def client(user: str, *words: str, cwd: str = LAB) -> subprocess.Popen:
    return subprocess.Popen(as_user(user, "vmlab", *words), cwd=cwd, text=True,
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE)


def prepare(a: Accounts) -> None:
    h = a.h
    a.set_up("dana", "eve")
    for template in TEMPLATES:
        stage_template(h, template)
    # The store of the suite is that of root.
    os.makedirs(os.path.dirname(STORE))
    shutil.move(os.path.expanduser("~/.local/share/vmlab/templates"), STORE)
    h.run(["chown", "-R", "alice:alice", "/home/alice/.local"])
    shutil.copytree(a.lab, LAB)
    with open(f"{LAB}/disc.iso", "wb") as disc:
        disc.write(os.urandom(64 << 20))
    h.run(["chown", "-R", "dana:dana", LAB])
    a.pair("dana", "laptop")
    a.pair("eve", "desk")
    a.dana("server", "use", "home")
    h.wait_until(lambda: a.dana("status", check=False).code == 0, timeout=30, what="the server")


def connections() -> int:
    """How often the client program of dana got a connection."""
    with open(LOG) as log:
        return sum(" connected" in line for line in log)


def cut(a: Accounts, seconds: float) -> None:
    """Without a command that would ask for the connection."""
    before = connections()
    a.stop_service()
    time.sleep(seconds)
    a.start_service()
    a.h.wait_until(lambda: connections() > before, timeout=60, what="the client to come back by itself")


def boots(a: Accounts) -> tuple[str, str]:
    """What is another one after a new start of each machine."""
    linux = a.dana("exec", "lin", "--", "cat", "/proc/sys/kernel/random/boot_id").out
    windows = a.dana("exec", "win", "--", *WINDOWS,
                     "(Get-CimInstance Win32_OperatingSystem).LastBootUpTime.Ticks").out
    return linux, windows


def up(a: Accounts) -> None:
    """The cut comes while `up` works. The disc is read after it, over the new connection."""
    started = client("dana", "up")
    a.h.wait_until(lambda: "running" in a.named("lab", "info", NAME, check=False).out, timeout=300, interval=0.2,
                   what="the first machine that runs")
    is_early = started.poll() is None
    cut(a, 8)
    _, errors = started.communicate(timeout=60)
    want(is_early, "`up` was over before the cut")
    want(started.returncode == 1 and "`up` goes on there" in errors, f"up: {started.returncode} {errors}")
    a.ready("lin", "win", timeout=900)


def on_linux(a: Accounts, script: str, **kw):
    return a.dana("exec", "lin", "--", "sh", "-c", script, **kw)


def on_windows(a: Accounts, script: str, **kw):
    return a.dana("exec", "win", "--", *WINDOWS, script, **kw)


def commands(a: Accounts) -> None:
    status = a.dana("status").out
    want("lin" in status and "win" in status, f"status: {status}")
    want(on_linux(a, "echo out; echo err >&2; exit 7", check=False).code == 7, "the exit code of the Linux machine")
    want("Windows" in on_windows(a, "(Get-CimInstance Win32_OperatingSystem).Caption").out, "exec on Windows")
    with open(f"{LAB}/disc.iso", "rb") as disc:
        there = hashlib.sha256(disc.read()).hexdigest()
    want(there in on_linux(a, "sha256sum /dev/sr0", timeout=300).out, "the disc is not the file of the client")
    want("vm.ready" in a.dana("logs", "-n", "200", "-o", "jsonl").out, "the log has no machine that is ready")
    for machine, line, answer in (("lin", "echo sh''ell $((6*7))\n", "shell 42"),
                                  ("win", "Write-Output ('sh' + 'ell ' + 6*7)\r", "shell 42")):
        terminal = Terminal("shell", machine, cwd=LAB)
        try:
            # The first letters can come before the shell of the guest reads them.
            a.h.wait_until(lambda: (terminal.type(line), time.sleep(2), terminal.has(answer))[-1], timeout=90,
                           what=f"the shell of {machine}")
            terminal.type("exit\r")
            want(terminal.code() == 0, f"the shell of {machine}: {terminal.text!r}")
        finally:
            terminal.kill()


def snapshots(a: Accounts) -> None:
    on_linux(a, "echo before > /root/state && sync")
    on_windows(a, "Set-Content C:\\state.txt before")
    a.dana("snapshot", "create", "one", timeout=900)
    on_linux(a, "echo after > /root/state")
    on_windows(a, "Set-Content C:\\state.txt after")
    for machine in ("lin", "win"):
        want("one" in a.dana("snapshot", "list", machine).out, f"{machine} has no snapshot")
    a.dana("snapshot", "restore", "one", timeout=900)
    a.ready("lin", "win", timeout=600)
    want(on_linux(a, "cat /root/state").out == "before\n", "the Linux machine is not restored")
    want(on_windows(a, "Get-Content C:\\state.txt").out.strip() == "before", "the Windows machine is not restored")


class Console:
    """`vmlab console --tcp`, and the address and the password that it prints."""

    def __init__(self, user: str, *words: str, cwd: str = LAB):
        self.process = client(user, *words, cwd=cwd)
        head = [self.process.stdout.readline() for _ in range(2)]
        port = re.search(r"on 127\.0\.0\.1:(\d+)$", head[0])
        password = re.search(r"^password: (\S+)$", head[1])
        if not port or not password:
            self.process.kill()
            raise ScenarioFailed(f"{words}: {head} {self.process.communicate()}")
        self.port, self.password = int(port[1]), password[1]

    def session(self) -> rfb.Session:
        session = rfb.Session(self.port, self.password)
        want(session.asks, "the console asks for no password")
        return session

    def end(self) -> None:
        self.process.send_signal(signal.SIGINT)
        want(self.process.wait(timeout=10) == 0, f"Ctrl-C ends the console with {self.process.returncode}")


def ports_of_alice(a: Accounts) -> set[str]:
    """The addresses on which a program of the server listens."""
    uid = a.h.run(["id", "-u", "alice"]).out.strip()
    lines = a.h.run(["ss", "-Hltne"]).out.splitlines()
    return {line.split()[3] for line in lines if f"uid:{uid} " in line}


def colours(picture: bytes) -> int:
    return len(set(zip(*[iter(picture)] * 4)))


def console(a: Accounts) -> None:
    before = ports_of_alice(a)
    for machine in ("lin", "win"):
        shown = Console("dana", "console", "--tcp", machine)
        session = shown.session()
        picture = session.picture()
        want(session.width >= 640 and colours(picture) > 1, f"{machine}: {session.width}x{session.height} is empty")
        want(ports_of_alice(a) == before, f"new ports on the server: {ports_of_alice(a) - before}")
        try:
            rfb.Session(shown.port, "wrong")
        except rfb.Refused:
            pass
        else:
            raise ScenarioFailed("the console takes a wrong password")
        if machine == "lin":
            # What is typed at the console comes to the first terminal of the machine.
            held = client("dana", "exec", "lin", "--", "sh", "-c",
                          "systemctl stop getty@tty1; touch /tmp/reads; head -n 1 < /dev/tty1")
            a.h.wait_until(lambda: on_linux(a, "test -e /tmp/reads", check=False).code == 0, timeout=60,
                           what="the program that reads the terminal")
            time.sleep(1)
            session.type("from the console\n")
            out, errors = held.communicate(timeout=60)
            want(out == "from the console\n", f"the keys: {out!r} {errors!r}")
            on_linux(a, "systemctl start getty@tty1")
            # The cut ends the picture. The command stays, and takes the viewer again.
            cut(a, 3)
            try:
                while session.picture():
                    pass
            except (EOFError, OSError):
                pass
            session = shown.session()
            want(colours(session.picture()) > 1, "the console is empty after the cut")
        session.close()
        shown.end()
    for words, why in ((["console", "no-such"], "not found"), (["console", "lin", "--clipboard"], "does not work with a")):
        refused = a.dana(*words, check=False)
        want(refused.code == 1 and why in refused.err, f"{words}: {refused}")
    # A viewer from the user's own settings takes a socket, and no password.
    config = "/home/dana/.config/vmlab/config.wcl"
    with open(config, "w") as file:
        file.write('import <vmlab-host.wcl>\n\nhost {\n  viewer = "sh -c \'python3 /e2e/rfb.py $0 > /tmp/viewer\' {}"\n}\n')
    want("opened" in a.dana("console", "win").out, "no viewer")
    seen = a.h.wait_until(lambda: os.path.exists("/tmp/viewer") and open("/tmp/viewer").read(), timeout=30,
                          what="the picture in the viewer")
    want("colours" in seen, f"the viewer: {seen}")
    os.remove(config)


def cuts(a: Accounts) -> None:
    before = boots(a)
    # Of `exec` the program goes on in the guest.
    held = client("dana", "exec", "lin", "--timeout", "120", "--", "sh", "-c", "touch /tmp/on; sleep 25; touch /tmp/off")
    a.h.wait_until(lambda: on_linux(a, "test -e /tmp/on", check=False).code == 0, timeout=30, what="the program")
    cut(a, 5)
    _, errors = held.communicate(timeout=30)
    want(held.returncode == 1 and "may go on in the guest" in errors, f"exec: {held.returncode} {errors}")
    a.h.wait_until(lambda: on_linux(a, "test -e /tmp/off", check=False).code == 0, timeout=60,
                   what="the end of the program in the guest")
    # While the lab only runs, for longer than the files of the client may be away.
    cut(a, 30)
    want(on_linux(a, "head -c 1000000 /dev/sr0 | wc -c").out == "1000000\n", "the disc does not come back")
    want(boots(a) == before, "a machine started again")


def second(a: Accounts) -> None:
    def eve(*words: str, cwd: str = "/home/eve", **kw):
        return a.h.run(as_user("eve", "vmlab", "--server", "home", *words), cwd=cwd, **kw)

    # The first client is switched off: nothing of it runs, and nothing comes back.
    a.h.run(["pkill", "-KILL", "-u", "dana", "-f", "__clientd"])
    time.sleep(25)
    began = time.monotonic()
    want(f"laptop:{LAB}" in eve("lab", "list").out, "the list does not name the client of the lab")
    want(f"laptop:{LAB}" in eve("lab", "info", NAME).out, "the lab does not name its client")
    want(eve("exec", f"{NAME}/lin", "--", "echo", "eve").out == "eve\n", "exec of the second client")
    want("vm.ready" in eve("logs", NAME, "-n", "200", "-o", "jsonl").out, "logs of the second client")
    want(time.monotonic() - began < 15, f"the second client waited {time.monotonic() - began:.0f} s")
    shown = Console("eve", "--server", "home", "console", "--tcp", f"{NAME}/win", cwd="/home/eve")
    want(colours(shown.session().picture()) > 1, "the console of the second client is empty")
    shown.end()
    # The same lab file in a folder of the second client is another lab.
    shutil.copytree(a.lab, "/home/eve/lab")
    a.h.run(["touch", "/home/eve/lab/disc.iso"])
    a.h.run(["chown", "-R", "eve:eve", "/home/eve/lab"])
    taken = eve("up", cwd="/home/eve/lab", check=False)
    want(taken.code == 5 and f"laptop:{LAB}" in taken.err and "/clients/" not in taken.err, f"the taken name: {taken}")
    began = time.monotonic()
    eve("vm", "stop", f"{NAME}/lin", timeout=300)
    want("stopped" in eve("lab", "info", NAME).out, "lin runs after its stop")
    want(time.monotonic() - began < 120, "the stop waited for the first client")
    # A start needs the lab file, and says whose it is.
    away = eve("vm", "start", f"{NAME}/lin", check=False)
    want(away.code == 1 and '"laptop" are out of reach' in away.err and f"{LAB}/vmlab.wcl" in away.err
         and "/clients/" not in away.err, f"a start without the first client: {away}")
    # The first client is back, and sees what the second one did.
    want("stopped" in a.state("lin"), f"lin: {a.state('lin')}")
    # By its name it is the lab that runs, and not the copy in the folder of eve.
    eve("vm", "start", f"{NAME}/lin", timeout=300)
    a.ready("lin", timeout=300)


def end(a: Accounts) -> None:
    a.dana("down", timeout=600)
    want("not running" in a.dana("status").out, "the lab runs after `down`")
    a.dana("destroy", timeout=300)
    left = a.h.run(["sh", "-c", "ls -A /home/alice/.local/share/vmlab/clients/*/labs"], check=False).out
    want(not left.strip(), f"the lab left something: {left}")


def client_runs_a_lab(a: Accounts) -> None:
    commands(a)
    snapshots(a)


def run(h):
    with h.lab("server-client") as lab:
        a = Accounts(h, lab, LAB)
        try:
            prepare(a)
            is_up = h.check("server.client.cut", lambda: up(a), "`up` goes on and ends")
            if not is_up:
                raise ScenarioFailed("the lab did not come up")
            h.check("server.client", lambda: client_runs_a_lab(a), "both machines, from the status to a restore")
            h.check("server.console", lambda: console(a), "both pictures, keys, a cut, and no new port")
            h.check("server.client.cut", lambda: cuts(a), "during `up` and `exec` and without a command")
            h.check("server.client.second", lambda: second(a), "by its name, with the first client off")
            h.check("server.client", lambda: end(a), "from `up` to `destroy`")
        finally:
            a.dana("destroy", "--discard-guest-changes", check=False)
            a.tear_down()
