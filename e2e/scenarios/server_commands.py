"""Server mode (PRD §23, unfinished): a client starts a lab on a server with its
own files, each command that works with a server gives the same output and the
same exit code there and through the connection, `vmlab shell` is a terminal,
and a cut connection stops no machine.

The accounts, the port service and the link daemon run in the suite's own
container: `alice` is the account on the server, and `dana` stands for the user
of another machine. The `server` scenario has two real machines and systemd.
"""

import contextlib
import fcntl
import glob
import json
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
from scenarios.template import copy_source

FEATURES = ["server.up", "server.template", "server.commands", "server.others", "server.shell", "server.cut", "server.away"]
NAME = "e2e-server-commands"
LAB = "/home/dana/lab"
ISO = "/home/dana/files/tools.iso"
EVIL = "$(touch /tmp/evil); `touch /tmp/evil`; touch /tmp/evil | touch /tmp/evil 'a' \"b\" \\"


def want(condition: bool, text: str) -> None:
    if not condition:
        raise ScenarioFailed(text)


def as_user(user: str, *words: str, cwd: str | None = None) -> list[str]:
    """`cwd` is for a folder that only this user can enter, and not root."""
    words = (*(("env", "-C", cwd) if cwd else ()), *words)
    return ["setpriv", "--reuid", user, "--regid", user, "--init-groups", "env", "-u", "XDG_RUNTIME_DIR",
            f"HOME=/home/{user}", *words]


class Accounts:
    """`vmlab` in the folder of the lab: on the server, and at the client."""

    def __init__(self, h, lab, folder: str = LAB):
        self.h, self.lab, self.folder = h, lab, folder
        self.service = self.link = None
        self.users: list[str] = []
        self.mount = ""

    def alice(self, *words: str, **kw):
        """In the folder of the lab as the server has it: in the mount."""
        return self.h.run(as_user("alice", "vmlab", *words, cwd=self.mount + self.folder), **kw)

    def named(self, *words: str, **kw):
        """On the server without a file of the client, for when it is away."""
        return self.h.run(as_user("alice", "vmlab", *words), cwd="/home/alice", **kw)

    def dana(self, *words: str, cwd: str | None = None, **kw):
        return self.h.run(as_user("dana", "vmlab", *words), cwd=cwd or self.folder, **kw)

    def same(self, *words: str, code: int | None = 0, note: str = "", input: str | None = None):
        """`note` is what the client says first, and without `code` each one is right."""
        there, here = (run(*words, check=False, input=input) for run in (self.alice, self.dana))
        if note:
            first, _, rest = here.err.partition("\n")
            want(note in first and '"home"' in first, f"`vmlab {' '.join(words)}` does not say {note!r}: {here}")
            here.err = rest
        for result in (there, here):
            # The memory and the disk of the server change all the time.
            result.out = re.sub(r"\d+ MiB available", "n MiB available", result.out)
        # The client reads its own paths.
        out, err = (text.replace(self.mount, "") for text in (there.out, there.err))
        want((here.code, here.out, here.err) == (there.code, out, err),
             f"`vmlab {' '.join(words)}` differs: {here} here, {there} on the server")
        want(code in (None, here.code), f"`vmlab {' '.join(words)}` ends with {here.code}: {here.text}")
        return here

    def start_service(self) -> None:
        self.service = self.h.background(as_user("vmlab-port", "vmlab-port", "--address", "127.0.0.1"))
        self.h.wait_until(lambda: self.h.run(["test", "-S", "/run/vmlab-port/accounts.sock"], check=False).code == 0
                          and self.h.run(["sh", "-c", "ss -ltn | grep -q :8655"], check=False).code == 0,
                          timeout=20, what="the port service")

    def stop_service(self) -> None:
        """Cuts the connection of each client."""
        self.service.kill()
        self.service.wait()

    def set_up(self, *users: str) -> None:
        """The server with the account of alice, and the users of other machines."""
        for user in ("vmlab-port", "alice", *users):
            self.h.run(["useradd", "-m", "-s", "/bin/sh", user])
            self.users.append(user)
        for path, mode in (("/var/lib/vmlab-port", "700"), ("/run/vmlab-port", "755")):
            self.h.run(["install", "-d", "-o", "vmlab-port", "-g", "vmlab-port", "-m", mode, path])
        self.start_service()
        self.h.vmlab("server", "allow", "alice")
        self.link = self.h.background(as_user("alice", "vmlab", "__linkd"), cwd="/home/alice")

    def pair(self, user: str, name: str) -> None:
        """The server is `home` for this user, who is `name` there."""
        with open("/tmp/pair", "w") as out:
            waiting = subprocess.Popen(as_user("alice", "vmlab", "server", "pair"), stdout=out, cwd="/home/alice")
        try:
            def command():
                lines = [line.strip() for line in open("/tmp/pair")]
                return next((line for line in lines if line.startswith("vmlab server add ")), None)
            words = self.h.wait_until(command, timeout=30, what="the command of `vmlab server pair`").split()[1:]
            self.h.run(as_user(user, "vmlab", *words, "--as", "home", "--name", name), cwd=f"/home/{user}")
        finally:
            waiting.terminate()
            waiting.wait()

    def tear_down(self) -> None:
        """All of it goes, because the next scenario makes the same accounts."""
        for process in (self.link, self.service):
            if process:
                process.kill()
                process.wait()
        for user in self.users:
            self.h.run(["pkill", "-KILL", "-u", user], check=False)
        time.sleep(1)
        # The link daemon was killed, so its mounts are still there.
        for line in open("/proc/self/mounts").read().splitlines():
            if line.split()[2] == "fuse.vmlab-client":
                self.h.run(["umount", "-l", line.split()[1]])
        for user in self.users:
            uid = self.h.run(["id", "-u", user]).out.strip()
            self.h.run(["userdel", "-r", user])
            self.h.run(["rm", "-rf", f"/tmp/vmlab-{uid}"])
        self.h.run(["rm", "-rf", "/var/lib/vmlab-port", "/run/vmlab-port"])

    def ready(self, *machines: str, timeout: float = 180) -> None:
        def is_ready(machine):
            lines = self.dana("status", "-v", check=False).out.splitlines()
            for line, detail in zip(lines, lines[1:]):
                if line.split()[:1] == [machine]:
                    return "ready=yes" in detail
            return False
        for machine in machines:
            self.h.wait_until(lambda: is_ready(machine), timeout=timeout, what=f"{machine} to report ready")

    def state(self, machine: str) -> str:
        for line in self.dana("status").out.splitlines():
            if line.split()[:1] == [machine]:
                return line
        return ""


def change(old: str, new: str) -> None:
    """In the lab file of the client."""
    with open(f"{LAB}/vmlab.wcl") as file:
        text = file.read()
    want(old in text, f"the lab file has no {old!r}")
    with open(f"{LAB}/vmlab.wcl", "w") as file:
        file.write(text.replace(old, new, 1))


def prepare(a: Accounts) -> None:
    h = a.h
    a.set_up("dana")
    # Only the client has the lab. A part of it is behind an absolute link, and the ISO
    # image is outside of its folder.
    shutil.copytree(a.lab, LAB)
    os.rename(f"{LAB}/scripts", f"{LAB}/parts")
    os.symlink(f"{LAB}/parts", f"{LAB}/scripts")
    os.mkdir(os.path.dirname(ISO))
    with open(ISO, "wb") as iso:
        iso.write(bytes(1 << 20))
    change("    cpus     = 1\n", f'    cpus     = 1\n    cdrom    = "{ISO}"\n')
    h.run(["chown", "-Rh", "dana:dana", LAB, os.path.dirname(ISO)])
    a.pair("dana", "laptop")
    a.dana("server", "use", "home")
    h.wait_until(lambda: a.dana("status", check=False).code == 0, timeout=30, what="the server")


def up(a: Accounts) -> None:
    # Nothing starts before the user has said yes to the path outside.
    for words in (["validate"], ["up"]):
        asked = a.dana(*words, check=False)
        want(asked.code == 1 and ISO in asked.err and "Nothing was started" in asked.err, f"no question: {asked}")
    a.dana("server", "accept", ISO)

    # What does not work yet says so, and starts nothing.
    share = '    mode    = :idle\n    volume { host = "parts" target = "/parts" }\n'
    change("    mode    = :idle\n", share)
    for words in (["validate"], ["up"]):
        refused = a.dana(*words, check=False)
        want(refused.code == 1 and "a volume in a folder of the host" in refused.err, f"no refusal: {refused}")
    change(share, "    mode    = :idle\n")
    want("not running" in a.dana("status").out, "a refused lab runs")

    valid = a.dana("validate")
    want("ok: lab" in valid.out, f"validate: {valid}")
    clients = glob.glob("/home/alice/.local/state/vmlab/clients/*/")
    want(len(clients) == 1, f"the clients of alice: {clients}")
    a.mount = f"{clients[0]}root"
    a.same("validate")
    a.dana("up", timeout=600)
    a.ready("box", "talker")
    # The script and the file beside it came from the client.
    a.h.wait_until(lambda: a.dana("exec", "box", "--", "cat", "/note.txt", check=False).out == "a file of the client\n",
                   timeout=60, what="the file of the provision")
    # The state is on the server only.
    states = glob.glob("/home/alice/.local/share/vmlab/clients/*/labs/lab-*")
    want(len(states) == 1, f"the state of the lab: {states}")
    want(not os.path.exists(f"{LAB}/.vmlab"), "the client has a state folder")
    listed = a.dana("lab", "list").out
    want(f" {LAB}\n" in listed, f"the folder of the lab: {listed}")

    # By its name, from another folder.
    a.dana("vm", "stop", "blank", "--force")
    a.dana("--server", "home", "vm", "start", f"{NAME}/blank", cwd="/home/dana", timeout=300)
    want("stopped" not in a.state("blank"), f"blank: {a.state('blank')}")

    # A lab that is down is found by its folder too.
    a.dana("down", timeout=300)
    a.dana("snapshot", "create", "cold", "--vm", "box", timeout=300)
    want("cold" in a.dana("snapshot", "list", "box").out, "no snapshot of the lab that is down")
    a.dana("snapshot", "delete", "box", "cold")
    a.dana("up", timeout=600)
    a.ready("box", "talker")


def template(a: Accounts) -> None:
    """The Alpine template of the suite, with links on the way to its files."""
    folder = "/home/dana/image"
    shutil.copytree(copy_source(a.h), folder)
    os.mkdir(f"{folder}/parts")
    for name in ("vmlab.wcl", "cloudinit/user-data", "scripts"):
        os.rename(f"{folder}/{name}", f"{folder}/parts/{os.path.basename(name)}")
    os.symlink("parts/vmlab.wcl", f"{folder}/image.wcl")
    os.symlink("../parts/user-data", f"{folder}/cloudinit/user-data")
    os.symlink(f"{folder}/parts/scripts", f"{folder}/scripts")
    with open(f"{folder}/vmlab.wcl", "w") as file:
        file.write('import <vmlab.wcl>\nimport "image.wcl"\nlab "e2e-server-image" { }\n')
    a.h.run(["chown", "-Rh", "dana:dana", folder])
    a.dana("server", "use", "home", cwd=folder)
    a.dana("template", "build", "--version", "1.0.0", cwd=folder, timeout=900)
    built = json.loads(a.named("template", "list", "--json").out)
    want([(it["name"], it["version"]) for it in built] == [("e2e-alpine", "1.0.0")], f"the store of alice: {built}")
    want(not os.path.exists("/home/dana/.local/share/vmlab/templates"), "the client has a store")


def commands(a: Accounts) -> None:
    for words in (["status"], ["lab", "list"], ["lab", "list", "--json"], ["lab", "info", NAME],
                  ["pull"], ["pull", "box"], ["logs", "-n", "5", "-o", "jsonl"], ["logs", "box", "-n", "20"],
                  ["snapshot", "list", "box"]):
        want(a.same(*words).out or words[0] == "pull", f"{words}: no output")
    # Output and errors stay apart, and the exit code is the one of the guest.
    both = a.same("exec", "box", "--", "sh", "-c", "echo out; echo err >&2; exit 7", code=7)
    want((both.out, both.err) == ("out\n", "err\n"), f"output and errors: {both}")
    a.same("exec", f"{NAME}/box", "--", "id")
    want(len(a.same("exec", "box", "--", "seq", "200000").out) > 1_000_000, "a long output is cut")
    a.same("exec", "box", "--", "no-such-program", code=a.alice("exec", "box", "--", "no-such-program", check=False).code)
    # Each word gets to the guest as it was typed, and none is a command here.
    want(a.same("exec", "box", "--", "printf", "[%s]", EVIL, "", "two  words").out == f"[{EVIL}][][two  words]",
         "a word has changed")
    want(a.h.run(["test", "-e", "/tmp/evil"], check=False).code != 0, "a word became a command on the server")
    # The input of a loop is not for the command, as on this machine.
    loop = as_user("dana", "sh", "-c", "while read -r x; do vmlab exec box -- echo $x; done")
    want(a.h.run(loop, cwd=LAB, input="1\n2\n3\n").out == "1\n2\n3\n", "the command took the input")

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


def others(a: Accounts) -> None:
    """The commands for machines, templates and the host, and those that are refused."""
    box = f"{NAME}/box"
    a.dana("vm", "start", "blank")
    for words in (["container", "exec", "box", "--", "id"], ["container", "exec", box, "--", "id"],
                  ["container", "logs", "box", "-n", "5"], ["osinfo", "box"], ["osinfo", box],
                  ["machine", "capabilities", "box"], ["machine", "capabilities", "blank", "--json"],
                  ["playbook", "list"], ["template", "list"], ["template", "list", "--json"], ["template", "status"],
                  ["template", "registry", "list"], ["template", "clean"]):
        want(a.same(*words).out, f"{words}: no output")
    a.same("dns")
    want(a.same("container", "exec", "box", "--", "sh", "-c", "exit 9", code=9).code == 9, "the code of the guest")
    # Some of these machines cannot do it. Then the message and the code are the same too.
    for words in (["container", "ip", "box"], ["vm", "ip", "box"], ["vm", "balloon", "blank", "128"],
                  ["machine", "repair-agent", "box"], ["eventlog", "box"], ["clipboard", "get", "box"],
                  ["clipboard", "set", "box", "text"], ["vm", "mouse-move", "blank", "5", "5"],
                  ["vm", "click", "blank", "5", "5"], ["vm", "drag", "blank", "1", "1", "9", "9"],
                  ["playbook", "check", "box"], ["osinfo", "no-such-machine"],
                  ["template", "rm", "x86_64/no-such@1"], ["template", "stop", "no-such", "--arch", "x86_64"]):
        a.same(*words, code=None)
    a.same("clipboard", "set", "box", code=None, input="from a pipe\n")
    want("memory" in a.dana("machine", "stats", "box").out, "no metrics")
    a.same("vm", "sendkeys", "blank", "enter")
    a.dana("vm", "ocr", "blank")

    # It follows a file, and Ctrl-C ends it.
    a.dana("exec", "box", "--", "touch", "/grows")
    follow = subprocess.Popen(as_user("dana", "vmlab", "tail", "box", "/grows"), cwd=LAB, stdout=subprocess.PIPE)

    def grown():
        a.dana("exec", "box", "--", "sh", "-c", "echo a line >> /grows")
        return select.select([follow.stdout], [], [], 1)[0]
    try:
        a.h.wait_until(grown, timeout=30, what="a line of `tail`")
        want(follow.stdout.readline() == b"a line\n", "`tail` shows something else")
        follow.send_signal(signal.SIGINT)
        want(follow.wait(timeout=20) != 0, "`tail` that was interrupted has worked")
    finally:
        follow.kill()

    # The debugger. A dump lands on the client.
    want("Running" in a.same("debug", "blank", "status").out, "blank does not run")
    a.dana("debug", "blank", "pause")
    try:
        a.same("debug", "blank", "registers")
        a.same("debug", "blank", "read", "0x7c00", "16")
        told = a.dana("debug", "blank", "dump", "0xf0000", "4096", "rom.bin")
        want(told.out == f"4096 bytes written to {LAB}/rom.bin\n", f"the dump: {told}")
        found = os.stat(f"{LAB}/rom.bin")
        want((found.st_size, found.st_uid) == (4096, os.stat(LAB).st_uid), f"the file of the dump: {found}")
        again = a.dana("debug", "blank", "dump", "0xf0000", "4096", "rom.bin", check=False)
        want(again.code != 0 and "already exists" in again.err, f"a dump over a file: {again}")
    finally:
        a.dana("debug", "blank", "continue")

    # What is about the host says that it means the server.
    a.same("doctor", code=None, note="This checks the server")
    a.same("fastpath", note="This is about the server")
    a.same("usb", "list", note="plugged into the server")
    a.same("usb", "attach", "blank", "ffff:ffff", code=None, note="one of the server")
    want("server" not in a.dana("--server=", "doctor", check=False).err, "doctor of this machine speaks of a server")

    # Refused for good, with the reason, and never done on this machine instead.
    for words, why in ((["debug", "blank", "gdb"], "opens a port"), (["lab", "move", NAME], "belong to its folder"),
                       (["template", "build", "--file", "vmlab.wcl"], "Import the file")):
        refused = a.dana(*words, check=False)
        want(refused.code == 1 and "does not work with a server. " in refused.err and why in refused.err,
             f"{words}: {refused}")

    # A template goes to the client and back.
    a.dana("template", "export", "x86_64/e2e-alpine@1.0.0", "image.tar.zst", timeout=600)
    a.dana("template", "rm", "x86_64/e2e-alpine@1.0.0")
    want("e2e-alpine" not in a.named("template", "list").out, "the template is still there")
    a.dana("template", "import", "image.tar.zst", timeout=600)
    want("e2e-alpine" in a.same("template", "list").out, "the template did not come back")
    # The password comes from the client, on a pipe, and is stored on the server.
    a.dana("template", "login", "localhost:5000", "-u", "e2e", "--password-stdin", input="a-secret\n")
    want(os.path.exists("/home/alice/.docker/config.json"), "the server has no login")
    want(not os.path.exists("/home/dana/.docker"), "the client has a login")
    # The link to the repository is that of the folder at the client.
    git = lambda *words: a.h.run(as_user("dana", "git", *words), cwd=LAB)
    git("init", "-q")
    git("remote", "add", "origin", "https://example.com/dana/lab.git")
    try:
        pushed = a.dana("template", "push", "x86_64/e2e-alpine@1.0.0", "localhost:5000/server/e2e-alpine", timeout=600)
        want("source https://example.com/dana/lab" in pushed.out, f"the push: {pushed}")
    finally:
        shutil.rmtree(f"{LAB}/.git")
    a.dana("template", "rm", "x86_64/e2e-alpine@1.0.0")
    a.dana("template", "pull", "localhost:5000/server/e2e-alpine:1.0.0", "--arch", "x86_64", timeout=600)
    want("e2e-alpine" in a.named("template", "list").out, "the template was not pulled")

    # What changes a machine.
    a.dana("container", "stop", "talker")
    want("running" not in a.state("talker"), f"talker runs: {a.state('talker')}")
    a.dana("container", "start", "talker", timeout=300)
    a.ready("talker")
    a.dana("container", "restart", "talker", timeout=300)
    a.ready("talker")
    busy = a.dana("lab", "restart", NAME, check=False)
    want(busy.code == 1 and "still has machines running" in busy.err, f"a restart of a lab that runs: {busy}")
    a.dana("vm", "stop", "blank", "--force")
    want("blank" in a.dana("vm", "destroy", "blank").out, "blank was not destroyed")
    a.dana("down", timeout=300)
    a.dana("lab", "restart", NAME)
    # A lab that is down still has the log of a container.
    a.dana("down", timeout=300)
    want(a.dana("container", "logs", "talker", "-n", "5").out, "no log of a container that is down")

    # A playbook of the client, named another way than the lab knows it.
    weave = os.environ.get("VMLAB_CONFIG_WEAVE_DIR")
    if weave and os.path.exists(f"{weave}/config-weave-linux-x86_64"):
        shutil.copytree("/e2e/labs/playbooks-lab/playbooks/marker", f"{LAB}/parts/marker")
        a.h.run(["chown", "-R", "dana:dana", f"{LAB}/parts/marker"])
        mode = "    mode    = :idle\n"
        change(mode, mode + '    playbook "scripts/marker" { play = "marker" }\n')
        a.dana("up", "--wait", "box", "talker", timeout=600)
        want("play marker" in a.same("playbook", "list").out, "the playbook is not listed")
        applied = a.dana("playbook", "apply", "box", "--playbook", "scripts/marker", timeout=300)
        want("apply: 1 " in applied.out, f"the playbook: {applied}")
        checked = a.same("playbook", "check", "box", "--playbook", "./parts/marker")
        want("1 already_configured" in checked.out, f"the playbook after it: {checked}")
        a.same("playbook", "check", "box", "--playbook", "scripts/other", code=None)
    a.dana("up", timeout=600)
    a.ready("box", "talker")


class Terminal:
    """A command in a terminal of its own."""

    def __init__(self, *words: str, size=(40, 100), user: str = "dana", cwd: str = LAB):
        self.text = ""
        self.pid, self.near = pty.fork()
        if self.pid == 0:
            argv = ["env", "-C", cwd, *as_user(user, "vmlab", *words)]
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
    # Both the client and the CLI on the server return the guest shell's exit code.
    there = Terminal("shell", f"{NAME}/box", user="alice", cwd="/home/alice")
    there.type("exit 5\n")
    want((codes := (t.code(), there.code())) == (5, 5), f"the shell ends with {codes}: {t.text!r}")
    # Without a terminal it is refused with the same words.
    a.same("shell", "box", code=a.alice("shell", "box", check=False).code)


def cut(a: Accounts) -> None:
    def start(*words):
        return subprocess.Popen(as_user("dana", "vmlab", *words), cwd=LAB, text=True,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE)

    def commands_there() -> str:
        return a.h.run(["pgrep", "-u", "alice", "-fa", "__command"], check=False).out

    def in_guest(seconds: int) -> bool:
        """Whether the `sleep` with this number runs in the guest."""
        look = f"ps | grep -q '[s]leep {seconds}' && echo yes || echo no"
        return a.named("exec", f"{NAME}/box", "--", "sh", "-c", look).out == "yes\n"

    # Ctrl-C ends the command and not its program in the guest, here as on the server.
    local = subprocess.Popen(as_user("alice", "vmlab", "exec", f"{NAME}/box", "--", "sleep", "4320"),
                             cwd="/home/alice")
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
    a.stop_service()
    for name, process in held.items():
        _, errors = process.communicate(timeout=30)
        want(process.returncode == 1 and "was lost" in errors, f"{name}: {process.returncode} {errors}")
        said = {"exec": "may go on in the guest", "logs": "has ended with it", "vm stop": "goes on there"}[name]
        want(said in errors, f"{name}: {errors}")
    code = t.code()
    want(code == 1 and "was lost" in t.text, f"shell: {code} {t.text!r}")
    a.h.wait_until(lambda: len(commands_there().splitlines()) <= 1, timeout=30, what="the end of what only shows")
    # What works by name does not wait for the client (F20).
    began = time.monotonic()
    want(NAME in a.named("lab", "list").out, "the lab is not listed")
    a.named("lab", "info", NAME)
    a.named("exec", f"{NAME}/box", "--", "true")
    want(time.monotonic() - began < 10, f"commands by name took {time.monotonic() - began:.0f} s without the client")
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


def away(a: Accounts) -> None:
    """An `up` that needs a file after the client has gone."""
    change("scripts/setup.jrh", "scripts/slow.jrh")
    # The words of the lab daemon stay in the log.
    held = subprocess.Popen(as_user("dana", "vmlab", "up", "--wait"), cwd=LAB, text=True,
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    a.h.wait_until(lambda: a.named("exec", f"{NAME}/box", "--", "test", "-e", "/started", check=False).code == 0,
                   timeout=300, what="the script in box")
    a.stop_service()
    _, errors = held.communicate(timeout=30)
    want(held.returncode == 1 and "`up` goes on there" in errors, f"up: {held.returncode} {errors}")

    def lost():
        lines = a.named("logs", NAME, "-n", "200", "-o", "jsonl").out.splitlines()
        return next((line for line in lines if "client.files_lost" in line), None)
    said = a.h.wait_until(lost, timeout=120, interval=2, what="the end of `up` without its file")
    for part in ("laptop", f"{LAB}/parts/note.txt", "Run the command again"):
        want(part in said, f"the message has no {part!r}: {said}")
    # The lab stops without the client too.
    a.named("lab", "stop", NAME, timeout=300)
    a.start_service()
    a.h.wait_until(lambda: a.dana("status", check=False).code == 0, timeout=60, what="the server")
    a.dana("destroy", timeout=300)


def run(h):
    src = h.lab("server-commands")
    with src as lab:
        a = Accounts(h, lab)
        try:
            prepare(a)
            steps = {
                "server.up": (up, "a lab with its files at the client starts, and what cannot run says so"),
                "server.template": (template, "a build on the server with the files of the client, over links"),
                "server.commands": (commands, "the same output, errors and exit code there and through the connection"),
                "server.others": (others, "machines, the debugger, templates, playbooks and the host, or a refusal"),
                "server.shell": (shell, "size, Ctrl-C, its end, and no wait beside a large output"),
                "server.cut": (cut, "the machines go on, and the command says what goes on"),
                "server.away": (away, "`up` stops with the client and the file in its message"),
            }
            for feature, (step, detail) in steps.items():
                h.check(feature, lambda: step(a), detail)
        finally:
            a.dana("destroy", "--discard-guest-changes", check=False)
            a.tear_down()
