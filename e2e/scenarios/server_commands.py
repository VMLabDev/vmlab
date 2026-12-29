"""Server mode (PRD §23, unfinished): each command that works with a server
gives the same output and the same exit code there and through the connection,
`vmlab shell` is a terminal, and a cut connection stops no machine.

The accounts, the port service and the link daemon run in the suite's own
container: `alice` is the account on the server, and `dana` stands for the user
of another machine. The `server` scenario has two real machines and systemd.
"""

import contextlib
import fcntl
import os
import pty
import re
import select
import shutil
import signal
import struct
import subprocess
import termios
import time

from harness import ScenarioFailed

FEATURES = ["server.commands", "server.shell", "server.cut"]
EVIL = "$(touch /tmp/evil); `touch /tmp/evil`; touch /tmp/evil | touch /tmp/evil 'a' \"b\" \\"


def want(condition: bool, text: str) -> None:
    if not condition:
        raise ScenarioFailed(text)


def as_user(user: str, *words: str) -> list[str]:
    return ["setpriv", "--reuid", user, "--regid", user, "--init-groups", "env", "-u", "XDG_RUNTIME_DIR",
            f"HOME=/home/{user}", *words]


class Accounts:
    """`vmlab` in the folder of the lab: on the server, and at the client."""

    def __init__(self, h, lab):
        self.h, self.lab = h, lab
        self.service = self.link = None

    def alice(self, *words: str, **kw):
        return self.h.run(as_user("alice", "vmlab", *words), cwd="/home/alice/lab", **kw)

    def dana(self, *words: str, **kw):
        return self.h.run(as_user("dana", "vmlab", *words), cwd="/home/dana/lab", **kw)

    def same(self, *words: str, code: int = 0):
        there, here = self.alice(*words, check=False), self.dana(*words, check=False)
        want((here.code, here.out, here.err) == (there.code, there.out, there.err),
             f"`vmlab {' '.join(words)}` differs: {here} here, {there} on the server")
        want(here.code == code, f"`vmlab {' '.join(words)}` ends with {here.code}: {here.text}")
        return here

    def start_service(self) -> None:
        self.service = self.h.background(as_user("vmlab-port", "vmlab-port", "--address", "127.0.0.1"))
        self.h.wait_until(lambda: self.h.run(["test", "-S", "/run/vmlab-port/accounts.sock"], check=False).code == 0
                          and self.h.run(["sh", "-c", "ss -ltn | grep -q :8655"], check=False).code == 0,
                          timeout=20, what="the port service")

    def ready(self, *machines: str) -> None:
        def is_ready(machine):
            lines = self.alice("status", "-v", check=False).out.splitlines()
            for line, detail in zip(lines, lines[1:]):
                if line.split()[:1] == [machine]:
                    return "ready=yes" in detail
            return False
        for machine in machines:
            self.h.wait_until(lambda: is_ready(machine), timeout=180, what=f"{machine} to report ready")

    def state(self, machine: str) -> str:
        for line in self.dana("status").out.splitlines():
            if line.split()[:1] == [machine]:
                return line
        return ""


def prepare(a: Accounts) -> None:
    h = a.h
    for user in ("vmlab-port", "alice", "dana"):
        h.run(["useradd", "-m", "-s", "/bin/sh", user])
    for path, mode in (("/var/lib/vmlab-port", "700"), ("/run/vmlab-port", "755")):
        h.run(["install", "-d", "-o", "vmlab-port", "-g", "vmlab-port", "-m", mode, path])
    for user in ("alice", "dana"):
        shutil.copytree(a.lab, f"/home/{user}/lab")
        h.run(["chown", "-R", f"{user}:{user}", f"/home/{user}/lab"])
    a.start_service()
    h.vmlab("server", "allow", "alice")
    a.link = h.background(as_user("alice", "vmlab", "__linkd"), cwd="/home/alice")
    with open("/tmp/pair", "w") as out:
        waiting = subprocess.Popen(as_user("alice", "vmlab", "server", "pair"), stdout=out, cwd="/home/alice")
    try:
        def command():
            lines = [line.strip() for line in open("/tmp/pair")]
            return next((line for line in lines if line.startswith("vmlab server add ")), None)
        words = h.wait_until(command, timeout=30, what="the command of `vmlab server pair`").split()[1:]
        a.dana(*words, "--as", "home", "--name", "laptop")
    finally:
        waiting.terminate()
        waiting.wait()
    a.alice("up", timeout=600)
    a.ready("box", "talker")
    a.dana("server", "use", "home")
    h.wait_until(lambda: a.dana("status", check=False).code == 0, timeout=30, what="the server")


def commands(a: Accounts) -> None:
    for words in (["status"], ["lab", "list"], ["lab", "list", "--json"], ["lab", "info", "e2e-server-commands"],
                  ["pull"], ["pull", "box"], ["logs", "-n", "5", "-o", "jsonl"], ["logs", "box", "-n", "20"],
                  ["snapshot", "list", "box"]):
        want(a.same(*words).out or words[0] == "pull", f"{words}: no output")
    # Output and errors stay apart, and the exit code is the one of the guest.
    both = a.same("exec", "box", "--", "sh", "-c", "echo out; echo err >&2; exit 7", code=7)
    want((both.out, both.err) == ("out\n", "err\n"), f"output and errors: {both}")
    a.same("exec", "e2e-server-commands/box", "--", "id")
    want(len(a.same("exec", "box", "--", "seq", "200000").out) > 1_000_000, "a long output is cut")
    a.same("exec", "box", "--", "no-such-program", code=a.alice("exec", "box", "--", "no-such-program", check=False).code)
    # Each word gets to the guest as it was typed, and none is a command here.
    want(a.same("exec", "box", "--", "printf", "[%s]", EVIL, "", "two  words").out == f"[{EVIL}][][two  words]",
         "a word has changed")
    want(a.h.run(["test", "-e", "/tmp/evil"], check=False).code != 0, "a word became a command on the server")
    # The input of a loop is not for the command, as on this machine.
    loop = as_user("dana", "sh", "-c", "while read -r x; do vmlab exec box -- echo $x; done")
    want(a.h.run(loop, cwd="/home/dana/lab", input="1\n2\n3\n").out == "1\n2\n3\n", "the command took the input")

    # What changes something: from here, and what is there after it.
    def one(what, *words):
        there = a.alice(*what, timeout=300)
        for back in words:
            a.alice(*back, timeout=300)
        a.ready("box")
        here = a.dana(*what, timeout=300)
        want((here.out, here.err) == (there.out, there.err), f"{what} differs: {here} here, {there} on the server")

    one(["snapshot", "create", "one", "--vm", "box"], ["snapshot", "delete", "box", "one"])
    want("one" in a.same("snapshot", "list", "box").out, "the snapshot is not there")
    a.dana("exec", "box", "--", "touch", "/later")
    one(["snapshot", "restore", "one", "--vm", "box"])
    a.ready("box")
    a.same("exec", "box", "--", "test", "-e", "/later", code=1)
    one(["snapshot", "delete", "box", "one"], ["snapshot", "create", "one", "--vm", "box"])
    want("one" not in a.same("snapshot", "list", "box").out, "the snapshot is still there")
    one(["down", "talker"], ["container", "start", "talker"])
    want("running" not in a.state("talker"), f"talker runs: {a.state('talker')}")
    one(["vm", "start", "blank"], ["vm", "stop", "blank", "--force"])
    want("stopped" not in a.state("blank"), f"blank does not run: {a.state('blank')}")
    one(["vm", "stop", "blank", "--force"], ["vm", "start", "blank"])
    want("stopped" in a.state("blank"), f"blank runs: {a.state('blank')}")


class Terminal:
    """A command in a terminal of its own."""

    def __init__(self, *words: str, size=(40, 100), user: str = "dana"):
        self.text = ""
        self.pid, self.near = pty.fork()
        if self.pid == 0:
            os.chdir(f"/home/{user}/lab")
            argv = as_user(user, "vmlab", *words)
            # The size is there before the program asks for it.
            fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", *size, 0, 0))
            os.execvp(argv[0], argv)

    def resize(self, rows: int, columns: int) -> None:
        fcntl.ioctl(self.near, termios.TIOCSWINSZ, struct.pack("HHHH", rows, columns, 0, 0))

    def type(self, text: str) -> None:
        os.write(self.near, text.encode())

    def until(self, pattern: str, timeout: float = 30) -> None:
        """Reads until the output has it, and forgets what came before."""
        end = time.monotonic() + timeout
        while not (found := re.search(pattern, self.text)):
            ready, _, _ = select.select([self.near], [], [], max(0, end - time.monotonic()))
            if not ready:
                raise ScenarioFailed(f"{pattern} did not come: {self.text!r}")
            with contextlib.suppress(OSError):
                if piece := os.read(self.near, 65536):
                    self.text += piece.decode(errors="replace")
                    continue
            raise ScenarioFailed(f"it ended before {pattern}: {self.text!r}")
        self.text = self.text[found.end():]

    def read(self, wait: float = 0) -> int:
        """Takes what is there, and gives its length."""
        if not select.select([self.near], [], [], wait)[0]:
            return 0
        piece = os.read(self.near, 65536)
        self.text = (self.text + piece.decode(errors="replace"))[-65536:]
        return len(piece)

    def has(self, pattern: str) -> bool:
        self.read()
        found = re.search(pattern, self.text)
        if found:
            self.text = self.text[found.end():]
        return found is not None

    def kill(self) -> None:
        with contextlib.suppress(ProcessLookupError):
            os.kill(self.pid, signal.SIGKILL)

    def code(self) -> int:
        with contextlib.suppress(OSError):
            while piece := os.read(self.near, 65536):
                self.text += piece.decode(errors="replace")
        _, status = os.waitpid(self.pid, 0)
        os.close(self.near)
        return os.waitstatus_to_exitcode(status)


def shell(a: Accounts) -> None:
    t = Terminal("shell", "box")
    try:
        in_shell(a, t)
    finally:
        t.kill()


def in_shell(a: Accounts, t: Terminal) -> None:
    t.type("stty size\n")
    t.until(r"40 100\r\n")
    t.resize(33, 91)
    a.h.wait_until(lambda: (t.type("stty size\n"), time.sleep(0.5), t.until(r"\d+ \d+\r\n")) and True,
                   what="the shell")
    t.type("stty size; echo do''ne\n")
    t.until(r"33 91\r\ndone\r\n")
    # Ctrl-C ends the program in the guest and not the shell.
    t.type("sleep 100; echo co''de $?\n")
    time.sleep(1)
    t.type("\x03")
    t.type("echo af''ter\n")
    t.until(r"after\r\n", timeout=20)
    # A large output in another shell goes beside it.
    other = Terminal("shell", "box")
    try:
        other.type("yes a-long-line-of-output\n")
        other.until("(a-long-line-of-output\r\n){1000}")
        worst, count = 0.0, 0
        for n in range(20):
            start = time.monotonic()
            t.type(f"echo n''{n}\n")
            while not t.has(rf"n{n}\r\n"):
                count += other.read(0.01)
                want(time.monotonic() - start < 10, "the shell waits for the other output")
            worst = max(worst, time.monotonic() - start)
        want(count > 1_000_000, f"the other shell wrote only {count} bytes")
        want(worst < 2, f"a line in the shell took {worst:.1f} s beside the other output")
    finally:
        other.kill()
    t.type("exit 5\n")
    # As on the server, where the code of the guest's shell is not passed on.
    there = Terminal("shell", "box", user="alice")
    there.type("exit 5\n")
    want((codes := (t.code(), there.code())) == (0, 0), f"the shell ends with {codes}: {t.text!r}")
    # Without a terminal it is refused with the same words.
    a.same("shell", "box", code=a.alice("shell", "box", check=False).code)


def cut(a: Accounts) -> None:
    def start(*words):
        return subprocess.Popen(as_user("dana", "vmlab", *words), cwd="/home/dana/lab", text=True,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE)

    def commands_there() -> str:
        return a.h.run(["pgrep", "-u", "alice", "-fa", "__command"], check=False).out

    def in_guest(seconds: int) -> bool:
        """Whether the `sleep` with this number runs in the guest."""
        look = f"ps | grep -q '[s]leep {seconds}' && echo yes || echo no"
        return a.alice("exec", "box", "--", "sh", "-c", look).out == "yes\n"

    # Ctrl-C ends the command and not its program in the guest, here as on the server.
    local = subprocess.Popen(as_user("alice", "vmlab", "exec", "box", "--", "sleep", "4320"), cwd="/home/alice/lab")
    held = start("exec", "box", "--", "sleep", "4321")
    for process, seconds in ((local, 4320), (held, 4321)):
        a.h.wait_until(lambda: in_guest(seconds), timeout=30, what="the program in the guest")
        process.send_signal(signal.SIGINT)
        want(process.wait(timeout=20) != 0, "a command that was interrupted has worked")
    a.h.wait_until(lambda: not commands_there(), timeout=20, what="the end of the command on the server")
    want((left := (in_guest(4320), in_guest(4321))) == (True, True), f"after Ctrl-C the programs run: {left}")

    a.alice("vm", "start", "blank")
    held = {"exec": start("exec", "box", "--timeout", "90", "--", "sleep", "4322"), "logs": start("logs", "talker", "-f"),
            # Nothing in this machine hears that it shall stop, so this takes long.
            "vm stop": start("vm", "stop", "blank")}
    t = Terminal("shell", "box")
    t.type("echo re''ady\n")
    t.until(r"ready\r\n")
    t.type("sleep 4323\n")
    for seconds in (4322, 4323):
        a.h.wait_until(lambda: in_guest(seconds), timeout=30, what=f"sleep {seconds} in the guest")
    a.h.wait_until(lambda: len(commands_there().splitlines()) >= 4, timeout=30, what="four commands on the server")
    a.service.kill()
    a.service.wait()
    for name, process in held.items():
        _, errors = process.communicate(timeout=30)
        want(process.returncode == 1 and "was lost" in errors, f"{name}: {process.returncode} {errors}")
        said = {"exec": "may go on in the guest", "logs": "has ended with it", "vm stop": "goes on there"}[name]
        want(said in errors, f"{name}: {errors}")
    code = t.code()
    want(code == 1 and "was lost" in t.text, f"shell: {code} {t.text!r}")
    a.h.wait_until(lambda: len(commands_there().splitlines()) <= 1, timeout=30, what="the end of what only shows")
    # What the messages have said is so.
    want(in_guest(4322), "the program of `exec` does not go on in the guest")
    a.h.wait_until(lambda: not in_guest(4323), timeout=30, what="the end of the program in the shell")
    a.h.wait_until(lambda: not in_guest(4322), timeout=120, what="the end of the program of `exec` after `--timeout`")
    a.start_service()
    a.h.wait_until(lambda: a.dana("status", check=False).code == 0, timeout=60, what="the server")
    want("running" in a.state("box"), f"box does not run any more: {a.state('box')}")
    a.dana("exec", "box", "--", "true")
    a.h.wait_until(lambda: "stopped" in a.state("blank"), timeout=300, interval=3,
                   what="the end of `vm stop`, which goes on without the client")
    a.dana("destroy", timeout=300)
    want("not running" in a.same("status").out, "the lab is still there")


def run(h):
    src = h.lab("server-commands")
    with src as lab:
        a = Accounts(h, lab)
        try:
            prepare(a)
            steps = {
                "server.commands": (commands, "the same output, errors and exit code there and through the connection"),
                "server.shell": (shell, "size, Ctrl-C, its end, and no wait beside a large output"),
                "server.cut": (cut, "the machines go on, and the command says what goes on"),
            }
            for feature, (step, detail) in steps.items():
                h.check(feature, lambda: step(a), detail)
        finally:
            a.alice("destroy", "--discard-guest-changes", check=False)
            for process in (a.link, a.service):
                if process:
                    process.kill()
                    process.wait()
