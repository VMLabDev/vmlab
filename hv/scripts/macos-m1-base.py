#!/usr/bin/env python3
"""The base disk of the macos-m1 boots: a composed macOS disk that went through one full boot (card #2962).

A fresh composed disk makes the work of a first boot in every run, on emulated CPUs. `make` does that work once:
it boots a copy of the composed disk, turns the guest's sleep off with pmset, waits until the first-boot work is over,
shuts the guest down in order and keeps the disk. `use` gives a run its own copy, which shares the base's blocks.

Each boot has the GPU that --render names. Without one the window server aborts every 36 s (card #3050). --render none
is for a look at such a guest. In a first boot the watchdog of macOS can end it too, when the guest is slow. Each boot
counts the problem reports about the window server into the .json file and removes them before the shutdown. --lock names a lock file, which is held for each boot with a GPU. --host-config names a private
vmlab host configuration: its pmp_clpc_name goes to vmlab-hv in such a boot, through a pipe, and into no file, output
or log. --release 27.3.1 says that --set is a boot set of that release: the machine then has the two monitors of the set,
and the dcp_interface of the host configuration goes the same way as the name. Without it the set is of 13.5.

  macos-m1-base.py make --work DIR --hv BIN --set DIR --disk FILE [--render NODE|software|none] [--lock FILE]
                        [--host-config FILE] [--release 27.3.1]
  macos-m1-base.py user --work DIR --hv BIN --set DIR [--render NODE|software|none] [--lock FILE] [--host-config FILE]
                        [--release 27.3.1]
  macos-m1-base.py warm --work DIR --hv BIN --set DIR --render NODE [--lock FILE] [--host-config FILE]
                        [--release 27.3.1]
  macos-m1-base.py use --work DIR [--user | --warm] OUT

`user` boots a copy of the base, makes the administrator `lab` in it and keeps the disk as user.img.
The password is the known one of the test VMs and templates, PASSWORD, and stands in user.pw beside the disk too: a disk
of an older run has a random one there.

`warm` boots a copy of user.img with the GPU, logs `lab` in through the USB keyboard, waits for the desktop and the end
of the work of a first login, and keeps the disk as user-warm.img: a login from it is a second one. In that login it
goes through the window that asks for the type of the USB keyboard, so that no later login shows it.
With --release 27.3.1 it first answers the pages that the setup shows before the desktop, each so that nothing is sent
and no account is made, and turns the automatic updates off. It reads the pages with the program tesseract.

Beside each disk X.img is X.sep-state, mode 600: what the security chip of the machine keeps for the disk, with a key.
`use` copies it too. A machine that boots the disk without it cannot read what the guest sealed (card #3704).

DIR gets base.img and base.json (seconds and counts only). The set is the composer's boot-set folder
(VMLAB_MACOS_COMPOSE_WORK, src/template/macos.rs), and the disk is its macos-disk.img.

The work is over when the CPU time of the guest's processes says so, not at a fixed time (settled()). The disk is
kept only when the guest asked for the power-off itself and vmlab-hv ended by it with no panic (clean_end()). The
disk of a guest that was cut off is removed.

The disk holds files that Apple licenses (C2): it stays on the machine that made it, in a folder that is outside
every git work tree or that git ignores, never in a cache, a template or a release.
"""

import argparse
import base64
import contextlib
import errno
import fcntl
import functools
import hashlib
import json
import mmap
import os
from pathlib import Path
import plistlib
import re
import shutil
import signal
import socket
import struct
import subprocess
import sys
import threading
import time

# The first hello to the agent, in seconds of the boot: nothing is on the guest's port before that.
AGENT_FROM = 8.0
# A sample every EVERY seconds of host time. The work is over after QUIET samples in a row in which no process name
# used BUSY of one CPU or more, but for those of STEADY. In the boots of card #2962 lsd and analyticsd used 0.3 to 0.9
# CPUs and ended. The window server draws all the time, ReportCrash reports coreaudiod, which ends with an illegal
# instruction every 10 s (stop G140), and Spotlight, the rest of the list, did not end in 1630 s.
EVERY = 20.0
QUIET = 4
BUSY = 0.25
STEADY = {
    "WindowServer", "ReportCrash", "mds", "mds_stores", "mdworker", "mdworker_shared", "mdsync", "mdbulkimport",
}
# How long the first-boot work may take, in seconds of the boot, before the disk is kept without its end. In 27.3.1
# audiomxd uses 0.64 to 0.70 of a CPU without an end (G1612), so the work is never over by the rule above. 13.5 has no
# such time: its work ends.
LONGEST = {"27.3.1": 900.0}
# How long the guest has from the request for the shutdown to the power-off.
SHUTDOWN = 240.0
POWER_OFF = "the SMC powers the machine off"
PANIC = b"panic(cpu"
# The scripts that run in the guest are those of the build of a template, and each says what it is for.
GUEST = Path(__file__).resolve().parents[2] / "src/template/macos_setup/guest"


def guest(name, *arguments):
    """The command that runs a script of the build of a macOS template in the guest."""
    return ["/bin/sh", "-c", (GUEST / f"{name}.sh").read_text(), "sh", *arguments]


SAMPLE = guest("sample")
AWAKE = guest("awake")
DOWN = ["/sbin/shutdown", "-h", "now"]
REPORTS = guest("reports")
# The releases of a boot set: the first is what a call without --release has.
FIRST = "13.5"
RELEASES = (FIRST, "27.3.1")
# The callbacks and the endpoints of the display coprocessor that the 13.5 guest needs (cards #2828 and #2943).
DCP_CALLBACKS = (
    "D108,D109,D110,D111,D112,D113,D100,D206,D207,D121,D122,D574,D120,D000,D001,D577,D126,D127,D128,D576,D552,"
    "D561,D563,D565,D567,D102,D104,D107,D413,D414,D415,D404,D406,D300,D002,D589"
).split(",")
DCP_ENDPOINTS = "test,dcpexpert,dpavctrl,dcpav-power,dpsac".split(",")

# The account of `user`, in steps of (name, most seconds, script). Each step gets the record's hash and the password as
# two lines of stdin.
ACCOUNT = [(name, seconds, guest(f"account-{name}", "lab"))
           for name, seconds in [("record", 240), ("password", 240), ("home", 300), ("check", 240)]]

# The login of `warm`. The agent cannot see the login window, which draws within 85 s of the agent's answer (card
# #3018), so the password is typed LOGIN_FROM seconds after it, and again each LOGIN_AGAIN seconds while the console is
# not the user's.
LOGIN_FROM = 120.0
LOGIN_AGAIN = 60.0
LOGIN_POLL = 3.0
LOGINS = 5
KEY = 0.06
PASSWORD = "vmlab123!"
# The keys of a character of a password that is not a key of its own, on the US layout.
CHORDS = {"!": ("shift", "1")}
LOGGED_IN = guest("login-done", "lab")
DESKTOP = guest("desktop", "lab")
# macOS does not know the model's USB keyboard and asks for its type in a window, in each login until it has an answer
# (card #3032). The answers are keys: Return for its first page, the key right of the left Shift, the key left of the
# right Shift, and Return for the type that macOS found. The window comes to the front before them. It is through when
# its process ended and macOS has the type of a keyboard.
# The window came 174 s after the desktop on a busy host, and its program can run long before it: both the wait for
# the program and the rounds of keys have SETUP_FROM seconds.
SETUP_FROM = 480.0
SETUP_DRAWS = 20.0
SETUP_PAGE = 5.0
SETUP_KEYS = ("ret", "z", "slash", "ret")
SETUP_RUNS = guest("keyboard-runs")
SETUP_FRONT = guest("keyboard-front", "lab")
SETUP_DONE = guest("keyboard-done")
# The pages that the setup shows after the first login, by release, before the desktop: (name, text on the page, what
# each choice at (x, y) must be, the button that goes on). 13.5 shows none there. Each answer needs no account and no
# network and sends nothing (card #3262, seen in the boots c3262w1, c3262w4 and c3262w5). A page is known by its text, and the
# first that matches counts: the question of FileVault lies over its page.
PAGES = {"27.3.1": (
    ("no internet", "Try Again", (), (1005, 612)),
    ("network", "does not connect to the internet", ((744, 473, True),), (1276, 797)),
    ("analytics", "Analytics", ((744, 524, False), (744, 608, False)), (1276, 797)),
    ("FileVault, sure", "FileVault?", (), (1018, 603)),
    ("FileVault", "FileVault", (), (1136, 797)),
    ("updates", "Only Download Automatically", (), (682, 803)),
    ("look of the windows", "Liquid Glass", (), (1276, 797)),
)}
# The page of the updates of 27.3.1 leaves the download on, so this step turns it off after the desktop is there.
UPDATES_OFF = guest("updates-off")
# A look at the screen every PAGE_LOOK seconds. The guest draws slowly: a choice has PAGE_CHOICE seconds to show its new
# state, and the button of a page is pressed again only when the page is still there after PAGE_AGAIN: a press while a
# question still opens is lost, and a page leaves within 20 s of a press.
PAGE_LOOK = 6.0
PAGE_CHOICE = 60.0
PAGE_AGAIN = 60.0


def cpu_seconds(text):
    """The seconds of a TIME of ps: [[days-]hours:]minutes:seconds."""
    days, _, rest = text.rpartition("-")
    seconds = 0.0
    for part in rest.split(":"):
        seconds = seconds * 60 + float(part)
    return seconds + 86400 * int(days or 0)


def parse_sample(text):
    """A sample's output: the guest's clock, and the CPU seconds of each (pid, command)."""
    lines = text.splitlines()
    processes = {}
    for line in lines[2:]:
        fields = line.split(None, 2)
        if len(fields) == 3:
            processes[(fields[0], fields[2])] = cpu_seconds(fields[1])
    return int(lines[0]), processes


def busiest(before, after):
    """The process name that used most CPU between two samples, but for STEADY, and how much: 1.0 is one whole CPU.
    Processes of one name count together. The time of a process that ended in between is not seen."""
    seconds = after[0] - before[0]
    if seconds <= 0:
        return "", float("inf")
    names = {}
    for key, cpu in after[1].items():
        name = os.path.basename(key[1])
        if name not in STEADY:
            names[name] = names.get(name, 0.0) + cpu - before[1].get(key, 0.0)
    name = max(names, key=names.get, default="")
    return name, round(names.get(name, 0.0) / seconds, 2)


def settled(loads):
    """Whether the first-boot work is over, by what busiest() gave for all sample pairs so far."""
    return len(loads) >= QUIET and all(load < BUSY for _, load in loads[-QUIET:])


def clean_end(code, log, serial, asked):
    """None when the guest went off in order, else why its disk is no base."""
    if PANIC in serial:
        return "the guest panicked"
    if not asked:
        return "the guest was never asked to shut down"
    if code is None:
        return "the guest did not power off in time"
    if code != 0:
        return f"vmlab-hv ended with {code}"
    if POWER_OFF not in log:
        return "vmlab-hv ended without the guest's power-off"
    return None


def folder_refusal(work, names=("base.img",)):
    """None when the disk may lie in `work` (C2), else why not."""
    work = work.resolve()
    if work == Path("/var/build/cache") or Path("/var/build/cache") in work.parents:
        return f"{work} is in a cache of the build"
    probe = work
    while not probe.exists():
        probe = probe.parent

    def git(*args):
        return subprocess.run(["git", "-C", probe, *args], capture_output=True,
                              env={**os.environ, "LC_ALL": "C"}, text=True, errors="replace")

    try:
        result = git("rev-parse")
        if result.returncode:
            if result.returncode == 128 and result.stderr.startswith("fatal: not a git repository (or any "):
                return None
            return f"cannot check {work}: {result.stderr.strip()}"
        for name in names:
            # Preserve a trailing slash for directory-only ignore rules
            # before the run directory exists.
            path = os.path.join(work, name)
            result = git("check-ignore", "-q", "--", path)
            if result.returncode == 1:
                return f"{work} is in a git work tree that does not ignore {path}"
            if result.returncode:
                return f"cannot check {path}: {result.stderr.strip()}"
    except OSError as error:
        return f"cannot check {work}: {error}"
    return None


def machine(boot_set, disk, run, render, keyboard=False, release=FIRST):
    """The machine description of the boot. `keyboard` adds the USB keyboard and tablet that vmlab gives a machine."""
    boot_set, run = str(boot_set), str(run)
    display = {"device": "apple-boot-fb", "pci": {"bus": 0, "device": 0, "function": 0}, "rom": None}
    if render != "none":
        display["gpu"] = "agx"
        display["render_node" if render.startswith("/dev/") else "render_device"] = render
    inputs = {"usb_keyboard": True, "tablet": {"bus": 0, "device": 0, "function": 0}} if keyboard else {}
    later = {}
    if release != FIRST:
        # As vmlab describes a machine of this release. The stop mode is a tool for the first boots of 13.5.
        later = {"release": release, "stop_at_unknown": False, "monitors": {
            "sptm": boot_set + "/macos-sptm.im4p", "txm": boot_set + "/macos-txm.im4p"}}
    return {
        "name": "j274", "arch": "aarch64", "accel": "tcg", "machine": {"apple": "j274"}, "cpu_model": "apple-m1",
        "vcpus": 8, "memory_mib": 8192,
        "boot": {
            "kind": "apple_kernel_collection",
            "kernelcache": boot_set + "/macos-kernelcache.im4p",
            "trust_cache": boot_set + "/macos-static.trustcache",
            "sep_firmware": boot_set + "/macos-sep-firmware.im4p",
            "device_tree": boot_set + "/macos-devicetree.im4p",
            "cmdline": "-v serial=3", "stop_at_unknown": True, **later,
        },
        "disks": [{"bus": "apple_nvme", "id": "disk0", "path": str(disk), "format": "raw", "read_only": False}],
        "nics": [],
        "ports": [{"transport": "com2", "name": "vmlab.agent.0", "socket": run + "/agent.sock"}],
        "serial_log": run + "/serial.log", "display": display,
        "dcp_callbacks": DCP_CALLBACKS, "apple_dcp_endpoints": DCP_ENDPOINTS, **inputs,
        "apple_sep_state": str(sep_state(disk)),
    }


def sep_state(disk):
    """The file beside `disk` with what the security chip keeps for it, which vmlab-hv makes when it is not there. A
    disk without it loses what the guest has sealed with its key bags (card #3704)."""
    return Path(disk).with_suffix(".sep-state")


def private_name(path):
    """The pmp_clpc_name of a vmlab host configuration, a secret. The error does not show the value."""
    found = re.findall(r'^[^#\n]*?\bpmp_clpc_name\s*=\s*"([^"\n]*)"', Path(path).read_text(), re.MULTILINE)
    if len(found) != 1 or not re.fullmatch("[ -~]{3}", found[0]):
        sys.exit(f"macos-m1-base: {path} has no pmp_clpc_name of 3 printable ASCII characters")
    return found[0]


def private_interface(path):
    """The dcp_interface of a vmlab host configuration, a secret like the name."""
    found = re.findall(r'^[^#\n]*?\bdcp_interface\s*=\s*"([^"\n]*)"', Path(path).read_text(), re.MULTILINE)
    if len(found) != 1 or not re.fullmatch("(0x)?[0-9a-fA-F]{1,8}", found[0]):
        sys.exit(f"macos-m1-base: {path} has no dcp_interface of at most 8 hexadecimal digits")
    return found[0]


def private_values(path, release):
    """The fields of the machine description that come from a vmlab host configuration."""
    values = {"apple_pmp_clpc_name": private_name(path)}
    if release != FIRST:
        values["apple_dcp_interface"] = private_interface(path)
    return values


def start(command, path, description, private, **options):
    """Start vmlab-hv with the description at `path`. With private values, vmlab-hv reads the description from a pipe
    there, and the file that stays has none of them."""
    text = json.dumps(description, indent=1)
    if not private:
        path.write_text(text)
        return subprocess.Popen(command, **options)
    os.mkfifo(path, 0o600)
    child = subprocess.Popen(command, **options)
    # The open fails while nothing reads the pipe, so a vmlab-hv that ended does not hang this script.
    pipe = None
    while pipe is None and child.poll() is None:
        try:
            pipe = os.open(path, os.O_WRONLY | os.O_NONBLOCK)
        except OSError as error:
            if error.errno != errno.ENXIO:
                raise
            time.sleep(0.01)
    if pipe is not None:
        os.set_blocking(pipe, True)
        with contextlib.suppress(BrokenPipeError), open(pipe, "w") as file:
            file.write(json.dumps({**description, **private}))
    path.unlink()
    path.write_text(text)
    return child


class Agent:
    """The agent's exec over its socket, one command at a time (guest/agent-proto)."""

    def __init__(self, path):
        self.socket = socket.socket(socket.AF_UNIX)
        self.socket.connect(str(path))
        self.buffer = b""
        self.channel = 0
        self.code = None

    def send(self, message, channel=0, kind=0):
        body = json.dumps(message).encode()
        self.socket.sendall(b"VMLB" + struct.pack("<IBI", len(body), kind, channel) + body)

    def frames(self, seconds):
        """The frames that come within `seconds`, as (kind, channel, payload)."""
        end = time.monotonic() + seconds
        while (left := end - time.monotonic()) > 0:
            start = self.buffer.find(b"VMLB")
            self.buffer = self.buffer[start:] if start >= 0 else self.buffer[-3:]
            if start >= 0 and len(self.buffer) >= 13:
                length, kind, channel = struct.unpack("<IBI", self.buffer[4:13])
                if len(self.buffer) >= 13 + length:
                    payload, self.buffer = self.buffer[13:13 + length], self.buffer[13 + length:]
                    yield kind, channel, payload
                    continue
            self.socket.settimeout(left)
            try:
                data = self.socket.recv(65536)
            except TimeoutError:
                return
            if not data:
                raise ConnectionError("the agent's socket ended")
            self.buffer += data

    def hello(self):
        self.channel += 1
        self.send({"cmd": "hello", "proto_version": 2, "token": f"t{self.channel}"})

    def answered(self, seconds):
        return any(kind == 0 and "features" in json.loads(payload) for kind, _, payload in self.frames(seconds))

    def run(self, argv, seconds, stdin=b""):
        """The output of `argv`, or None when it did not exit in time. Its exit code is in `code`."""
        self.channel += 1
        self.code = None
        number, output, got = self.channel + 100, b"", 0
        self.send({"cmd": "open_exec", "id": number, "argv": argv, "env": []})
        if stdin:
            self.socket.sendall(b"VMLB" + struct.pack("<IBI", len(stdin), 1, number) + stdin)
        self.send({"cmd": "eof", "id": number})
        for kind, channel, payload in self.frames(seconds):
            if kind == 0:
                message = json.loads(payload)
                if message.get("id") == number and message.get("event") == "exited":
                    self.code = message.get("code")
                    return output.decode(errors="replace")
            elif channel == number:
                output += payload if kind == 1 else b""
                got += len(payload)
                if got >= 65536:
                    self.send({"cmd": "window_adjust", "id": number, "bytes": got})
                    got = 0
        self.send({"cmd": "close", "id": number})
        return None


def picture(path):
    """The present picture of the machine as (width, height, stride, bytes of 4 for a pixel, blue first), from a client
    of its own (Hello is 1, Buffers is 2, Frame is 3)."""
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(10)
        client.connect(str(path))
        # Version 1, with the capabilities FRAMES and POINTER_PIXELS.
        client.sendall(struct.pack("<IHHII", 16, 1, 0, 1, 1 | 256))
        buffers, shape = [], None
        try:
            while True:
                head, sent, _, _ = socket.recv_fds(client, 8, 16)
                if sent:
                    for number in buffers:
                        os.close(number)
                    buffers = sent
                if len(head) < 8:
                    raise ConnectionError("the display socket ended")
                size, kind, _ = struct.unpack("<IHH", head)
                body = client.recv(size - 8, socket.MSG_WAITALL) if size > 8 else b""
                if kind == 2:
                    _, width, height, _, stride = struct.unpack("<QIIII", body[:24])
                    shape = width, height, stride
                elif kind == 3 and shape:
                    number = struct.unpack("<QI", body[:12])[1]
                    with mmap.mmap(buffers[number], shape[1] * shape[2], prot=mmap.PROT_READ) as pixels:
                        return *shape, pixels[:]
        finally:
            for number in buffers:
                os.close(number)


def between(one, other):
    """The bytes half way between two rows of the same length: the halves of all bytes are added as one number."""
    halves = int.from_bytes(b"\x7f" * len(one))
    total = sum(int.from_bytes(row) >> 1 & halves for row in (one, other))
    return total.to_bytes(len(one))


def words(image):
    """The text of a picture, read by tesseract: its green part at twice the size, with the values between two pixels
    in the new ones. With each pixel doubled it misread two pages of the setup."""
    width, height, stride, pixels = image
    rows, before = [], None
    for y in range(height):
        green = pixels[y * stride + 1:y * stride + width * 4:4]
        row = bytearray(2 * width)
        row[0::2], row[1::2] = green, between(green, green[1:] + green[-1:])
        rows += [between(before or row, row), row]
        before = row
    read = subprocess.run(["tesseract", "-", "-", "--psm", "11"], capture_output=True, check=True,
                          input=b"P5\n%d %d\n255\n" % (2 * width, 2 * height) + b"".join(rows))
    return " ".join(read.stdout.decode(errors="replace").split())


def is_on(image, x, y):
    """Whether the box or choice at (x, y) is on: macOS then fills it with blue."""
    _, _, stride, pixels = image
    seen = [pixels[(y + j) * stride + 4 * (x + i):][:3] for j in range(-6, 6) for i in range(-7, 7)]
    return 2 * sum(blue - red > 40 for blue, _, red in seen) > len(seen)


class Keyboard:
    """The keys of the machine, over the display socket (vmlab-hv-display's protocol: Hello is 1, Key is 8)."""

    def __init__(self, path):
        self.socket = socket.socket(socket.AF_UNIX)
        self.socket.connect(str(path))
        # Version 1, with the capabilities INPUT and POINTER_PIXELS.
        self.send(1, struct.pack("<II", 1, 4 | 256))
        threading.Thread(target=self.drain, daemon=True).start()

    def send(self, kind, payload):
        self.socket.sendall(struct.pack("<IHH", len(payload) + 8, kind, 0) + payload)

    def drain(self):
        """Read what the server sends, so that it does not wait for this client."""
        with contextlib.suppress(OSError):
            while self.socket.recv(65536):
                pass

    def press(self, *keys):
        """Press the keys in this order and let them go in the other."""
        for down, names in [(1, keys), (0, keys[::-1])]:
            for name in names:
                self.send(8, struct.pack("<II", down, len(name)) + name.encode())
                time.sleep(KEY)

    def login(self, password):
        """Type the password over what the field holds, and Return."""
        self.press("meta_l", "a")
        self.press("backspace")
        for character in password:
            self.press(*CHORDS.get(character, (character,)))
        self.press("ret")

    def click(self, x, y):
        """Move the pointer to (x, y) and press its first button."""
        for place in [(x - 6, y - 4), (x, y)]:
            self.send(9, struct.pack("<IIII", *place, 0, 0))
            time.sleep(10 * KEY)
        for down in (1, 0):
            self.send(10, struct.pack("<I", down))
            time.sleep(6 * KEY)

    def close(self):
        # The shutdown wakes the thread that reads.
        with contextlib.suppress(OSError):
            self.socket.shutdown(socket.SHUT_RDWR)
        self.socket.close()


class Pages:
    """The pages of the setup after the first login: step() looks at the screen once and answers the page it shows."""

    def __init__(self, pages, keyboard, display, since):
        self.pages, self.keyboard, self.display, self.since = pages, keyboard, display, since
        self.pressed = {}

    def choose(self, x, y, want):
        """Bring the choice at (x, y) into the state `want`: whether the screen shows it."""
        for _ in range(3):
            if is_on(picture(self.display), x, y) == want:
                return True
            self.keyboard.click(x, y)
            end = time.monotonic() + PAGE_CHOICE
            while time.monotonic() < end and is_on(picture(self.display), x, y) != want:
                time.sleep(PAGE_LOOK / 3)
        return is_on(picture(self.display), x, y) == want

    def step(self):
        """The name of the page that got its answer, or None. A choice that does not take its state is an error: the
        page must not go on with it."""
        text = words(picture(self.display))
        page = next((page for page in self.pages if page[1] in text), None)
        if page is None or time.monotonic() - self.pressed.get(page[0], -PAGE_AGAIN) < PAGE_AGAIN:
            return None
        name, _, choices, button = page
        if not all(self.choose(*choice) for choice in choices):
            raise PageError(f"a choice of the page {name} does not take its state")
        self.keyboard.click(*button)
        self.pressed[name] = time.monotonic()
        print(f"{self.since()} s: the setup page {name} is answered", flush=True)
        return name


class PageError(Exception):
    """A page of the setup that cannot be answered as it must."""


def first_boot(agent, going, since, facts, longest=None):
    """Wait for the end of the first-boot work. True when it is over, or at `longest` seconds of the boot: then the
    facts and the output name the process that was still busy."""
    facts["loads"] = []
    before = None
    while going() and not settled(facts["loads"]):
        started = time.monotonic()
        text = agent.run(SAMPLE, 60)
        if text:
            sample = parse_sample(text)
            if before:
                facts["loads"].append(busiest(before, sample))
                print(f"{since()} s: {len(sample[1])} processes, the busiest {facts['loads'][-1]}", flush=True)
            before = sample
        if longest is not None and since() >= longest and facts["loads"] and not settled(facts["loads"]) and going():
            name, load = facts["still_busy"] = facts["loads"][-1]
            print(f"the first-boot work is NOT over at {since()} s, {name} still uses {load} of a CPU: the guest shuts "
                  "down without its end", flush=True)
            return True
        time.sleep(max(0.0, EVERY - (time.monotonic() - started)))
    if not going() or not settled(facts["loads"]):
        return False
    facts["settled"] = since()
    print(f"the first-boot work is over at {since()} s, the guest shuts down", flush=True)
    return True


def record_hash(password):
    """The ShadowHashData of a directory record for `password`, in base64."""
    salt, rounds = os.urandom(32), 60000
    entropy = hashlib.pbkdf2_hmac("sha512", password.encode(), salt, rounds, 128)
    record = {"SALTED-SHA512-PBKDF2": {"entropy": entropy, "iterations": rounds, "salt": salt}}
    return base64.b64encode(plistlib.dumps(record, fmt=plistlib.FMT_BINARY)).decode()


def account(password):
    """The work of a boot that makes the account."""
    lines = f"{record_hash(password)}\n{password}\n".encode()

    def work(agent, going, since, facts):
        for name, seconds, script in ACCOUNT:
            if not going():
                return False
            agent.run(script, seconds, lines)
            # What the tools print stays out of the output: only the step and its code.
            print(f"{since()} s: the step {name} of the account ended with {agent.code}", flush=True)
            if agent.code != 0:
                facts["failed"] = name
                return False
        facts["account"] = since()
        return True

    return work


def first_login(password, run, limit, pages=()):
    """The work of a boot that logs the account in and answers the `pages` of the setup that come before the desktop. The work after the desktop may take until `limit`: the disk is good
    without its end, which the facts then do not have."""

    def work(agent, going, since, facts):
        def wait(argv, end):
            """Whether `argv` ended with 0 before `end`, or before the boot did."""
            while going() and since() < end:
                agent.run(argv, 60)
                if agent.code == 0:
                    return True
                time.sleep(LOGIN_POLL)
            return False

        while going() and since() < facts["agent"] + LOGIN_FROM:
            time.sleep(0.1)
        if not going():
            return False
        def keyboard_type():
            """Go through the window for the type of the keyboard: whether it is through, or None when none came."""
            if not wait(SETUP_RUNS, since() + SETUP_FROM):
                return None
            time.sleep(SETUP_DRAWS)
            end = since() + SETUP_FROM
            while going() and since() < end:
                agent.run(SETUP_FRONT, 60)
                for key in SETUP_KEYS:
                    time.sleep(SETUP_PAGE)
                    keyboard.press(key)
                if wait(SETUP_DONE, since() + SETUP_DRAWS):
                    return True
            return False

        keyboard = Keyboard(run / "display.sock")
        try:
            for number in range(1, LOGINS + 1):
                keyboard.login(password)
                facts["return"] = since()
                print(f"{since()} s: the password and Return are sent, time {number}", flush=True)
                if wait(LOGGED_IN, since() + LOGIN_AGAIN):
                    break
            else:
                return False
            facts["login"] = since()
            setup = Pages(pages, keyboard, run / "display.sock", since)
            while not wait(DESKTOP, min(limit, since() + LOGIN_POLL)):
                if not going() or since() >= limit:
                    return False
                if pages:
                    setup.step()
                    time.sleep(PAGE_LOOK)
            facts["desktop"] = since()
            print(f"the Dock and the Finder run at {since()} s", flush=True)
            if pages:
                agent.run(UPDATES_OFF, 120)
                facts["updates_off"] = agent.code == 0
                print(f"{since()} s: the step for no automatic updates ended with {agent.code}", flush=True)
                if not facts["updates_off"]:
                    return False
            facts["keyboard_type"] = keyboard_type()
            print(f"{since()} s: the window for the type of the keyboard is through: {facts['keyboard_type']}",
                  flush=True)
        finally:
            keyboard.close()
        first_boot(agent, lambda: going() and since() < limit, since, facts)
        return going()

    return work


def boot(args, render, disk, run, work, keyboard=False):
    """Boot `disk`, do `work` in the guest and shut down: the facts of the boot, and why the disk is not kept (None:
    it is)."""
    description = run / "machine.json"
    private = private_values(args.host_config, args.release) if args.host_config and render != "none" else {}
    begin = time.monotonic()
    facts = {"load_at_start": os.getloadavg()[0]}
    asked = False
    agent = None

    def since():
        return round(time.monotonic() - begin, 1)

    def panicked():
        try:
            return PANIC in (run / "serial.log").read_bytes()
        except FileNotFoundError:
            return False

    log_filter = "warn,vmlab_hv_vmm::apple=info,vmlab_hv_devices::apple::sep=info"
    environment = {"VMLAB_HV_BOOT_INSTRUCTIONS": "1", "VMLAB_HV_LOG": log_filter, **os.environ}
    with open(run / "hv.log", "wb") as log:
        child = start(
            [args.hv, "--machine", description, "--control", run / "control.sock"], description,
            machine(args.set.resolve(), disk, run, render, keyboard, args.release), private,
            stdout=log, stderr=log, env=environment, start_new_session=True,
        )

    def going():
        return child.poll() is None and since() < args.limit and not panicked()

    try:
        while going() and (since() < AGENT_FROM or not (run / "agent.sock").exists()):
            time.sleep(0.1)
        if going():
            agent = Agent(run / "agent.sock")
        said = -20.0
        while going() and "agent" not in facts:
            if since() - said >= 20:
                said = since()
                agent.hello()
            if agent.answered(1):
                facts["agent"] = since()
                print(f"the agent answered at {since()} s", flush=True)
        if going():
            agent.run(AWAKE, 120)
            facts["awake"] = agent.code == 0
            print(f"{since()} s: the step for no sleep ended with {agent.code}", flush=True)
        if going() and facts["awake"] and work(agent, going, since, facts):
            counts = re.findall(r"(\d+) (\d+)", agent.run(REPORTS, 120) or "")
            facts["window_server_reports"] = {kind: int(count) for count, kind in counts}
            asked = agent.code == 0
            print(f"{since()} s: problem reports about the window server by type, removed with {agent.code}: "
                  f"{facts['window_server_reports']}", flush=True)
        if asked:
            agent.send({"cmd": "open_exec", "id": 99, "argv": DOWN, "env": []})
            agent.send({"cmd": "eof", "id": 99})
            end = time.monotonic() + SHUTDOWN
            while child.poll() is None and time.monotonic() < end and not panicked():
                time.sleep(0.2)
        facts["ended"] = since()
    except OSError as error:
        # The agent's socket or the display's: closed, silent for its time limit, or gone from the folder.
        print(f"the connection to the machine ended: {type(error).__name__}: {error}", file=sys.stderr)
    except PageError as error:
        print(f"{since()} s: {error}", flush=True)
    finally:
        if agent:
            agent.socket.close()
        # An exit of its own is what clean_end() judges: a machine that still runs has none.
        code = child.poll()
        if code is None:
            os.killpg(child.pid, signal.SIGTERM)
            try:
                child.wait(30)
            except subprocess.TimeoutExpired:
                os.killpg(child.pid, signal.SIGKILL)
                child.wait()
    serial = run / "serial.log"
    text = (run / "hv.log").read_text(errors="replace")
    return facts, clean_end(code, text, serial.read_bytes() if serial.exists() else b"", asked)


def copy(source, target):
    """A copy that shares the blocks. It fails on a file system that cannot."""
    subprocess.run(["cp", "--reflink=always", "--", source, target], check=True)
    os.chmod(target, 0o600)


def copy_disk(source, disk):
    """Copy `source` with its state of the security chip, if it has one, in the place of an older `disk`."""
    remove_disk(disk)
    copy(source, disk)
    if sep_state(source).exists():
        # The file has a key: it is private from the start.
        with open(os.open(sep_state(disk), os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600), "wb") as state:
            state.write(sep_state(source).read_bytes())


def keep_disk(disk, target):
    """Make `disk` with its state the finished disk `target`. The disk comes last: a run that is cut off leaves none."""
    os.chmod(disk, 0o400)
    sep_state(target).unlink(missing_ok=True)
    if sep_state(disk).exists():
        sep_state(disk).rename(sep_state(target))
    disk.rename(target)


def remove_disk(disk):
    disk.unlink(missing_ok=True)
    sep_state(disk).unlink(missing_ok=True)


@contextlib.contextmanager
def lock(path):
    """Hold the lock file `path`, if one is named."""
    if path is None:
        yield
        return
    with open(path, "a") as held:
        fcntl.flock(held, fcntl.LOCK_EX)
        yield


def keep_trying(args, render, source, disk, run, stem, work, keyboard=False):
    """Boot copies of `source` as `disk` until one ends in order: its facts, or None. The logs go into `run`. `work`
    gets the folder of the logs of its boot."""
    for number in range(1, args.tries + 1):
        log = run / f"{stem}-{number}"
        log.mkdir()
        with lock(args.lock if render != "none" else None):
            copy_disk(source, disk)
            fact, why = boot(args, render, disk, log, work(log), keyboard)
        if not why:
            return {"render": render, **fact}
        print(f"{log.name}: the disk is not kept: {why} ({json.dumps(fact)}). The logs are in {log}", flush=True)
    return None


def make(args):
    if why := folder_refusal(args.work, ["base.img", "making.img", "base.json", "making/", "base.sep-state", "making.sep-state"]):
        return why
    os.umask(0o077)
    work = args.work.resolve()
    base, disk, run = work / "base.img", work / "making.img", work / "making"
    if base.exists():
        return f"{base} is there already: remove it for a new one"
    try:
        work.mkdir(parents=True, exist_ok=True)
        run.mkdir()
    except FileExistsError:
        return f"{run} is there: another run makes the base, or one was cut off. Look at it and remove it"
    try:
        fact = keep_trying(args, args.render, args.disk, disk, run, "make",
                           lambda _: functools.partial(first_boot, longest=LONGEST.get(args.release)))
        if fact is None:
            return "no boot made a base"
        (work / "base.json").write_text(json.dumps(fact) + "\n")
        keep_disk(disk, base)
    finally:
        remove_disk(disk)
    print(f"{base}: {json.dumps(fact)}")
    return None


def user(args):
    names = ["user.img", "user.pw", "user.json", "making-user.img", "making-user/"]
    if why := folder_refusal(args.work, [*names, "user.sep-state", "making-user.sep-state"]):
        return why
    os.umask(0o077)
    base, made, word, facts, disk, run = (args.work.resolve() / name for name in ["base.img", *names])
    if not base.exists():
        return f"there is no {base}: run make first"
    if made.exists() or word.exists():
        return f"{made} or {word} is there already: remove both for a new one"
    try:
        run.mkdir()
    except FileExistsError:
        return f"{run} is there: another run makes the disk, or one was cut off. Look at it and remove it"
    try:
        word.write_text(PASSWORD + "\n")
        fact = keep_trying(args, args.render, base, disk, run, "user", lambda _: account(PASSWORD))
        if fact is None:
            return "no boot made the user"
        facts.write_text(json.dumps(fact) + "\n")
        keep_disk(disk, made)
    finally:
        remove_disk(disk)
        if not made.exists():
            word.unlink(missing_ok=True)
    print(f"{made}: {json.dumps(fact)}, the password is in {word}")
    return None


def warm(args):
    names = ["user-warm.img", "user-warm.json", "making-warm.img", "making-warm/"]
    if why := folder_refusal(args.work, [*names, "user-warm.sep-state", "making-warm.sep-state"]):
        return why
    os.umask(0o077)
    source, word, made, facts, disk, run = (args.work.resolve() / name for name in ["user.img", "user.pw", *names])
    if not source.exists() or not word.exists():
        return f"there is no {source} with its {word.name}: run user first"
    if args.render == "none":
        return "a login needs the GPU: name one with --render"
    if PAGES.get(args.release) and shutil.which("tesseract") is None:
        return f"the setup of {args.release} has pages that tesseract reads, and this host has no tesseract"
    if made.exists():
        return f"{made} is there already: remove it for a new one"
    try:
        run.mkdir()
    except FileExistsError:
        return f"{run} is there: another run makes the disk, or one was cut off. Look at it and remove it"
    password = word.read_text().strip()
    try:
        # The order to shut down comes within the limit of the boot.
        work = lambda log: first_login(password, log, args.limit - 60, PAGES.get(args.release, ()))
        fact = keep_trying(args, args.render, source, disk, run, "warm", work, keyboard=True)
        if fact is None:
            return "no boot logged the user in"
        if fact["keyboard_type"] is not True:
            return "keyboard setup did not finish, so the warm disk was not kept"
        facts.write_text(json.dumps(fact) + "\n")
        keep_disk(disk, made)
    finally:
        remove_disk(disk)
    print(f"{made}: {json.dumps(fact)}")
    return None


def use(args):
    if why := folder_refusal(args.out.parent, [args.out.name, sep_state(args.out).name]):
        return why
    verb = "warm" if args.warm else "user" if args.user else "make"
    base = args.work / {"make": "base.img", "user": "user.img", "warm": "user-warm.img"}[verb]
    if not base.exists():
        return f"there is no {base}: run {verb} first"
    if args.out.exists():
        return f"{args.out} is there already"
    copy_disk(base, args.out)
    return None


def boots(verb):
    """The arguments of a verb that boots."""
    verb.add_argument("--work", type=Path, required=True)
    verb.add_argument("--hv", type=Path, required=True)
    verb.add_argument("--set", type=Path, required=True)
    verb.add_argument("--limit", type=float, default=3000.0, help="the most seconds of the whole boot")
    verb.add_argument("--tries", type=int, default=3, help="the most boots of a verb: S30 can end one")


def gpu(verb, **render):
    """The arguments of a verb that boots with the GPU. `render` is what --render has more than its help."""
    verb.add_argument("--render", help="the GPU: a render node, software, or none", **render)
    verb.add_argument("--lock", type=Path, help="the lock file of the GPU")
    verb.add_argument("--host-config", type=Path, help="a private host configuration, for its values of the machine")
    verb.add_argument("--release", choices=RELEASES, default=FIRST, help="the macOS version of the boot set")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    verbs = parser.add_subparsers(required=True)
    verb = verbs.add_parser("make", help="boot the composed disk once and keep it as the base")
    boots(verb)
    verb.add_argument("--disk", type=Path, required=True)
    gpu(verb, default="software")
    verb.set_defaults(action=make)
    verb = verbs.add_parser("user", help="make a disk with a throwaway administrator from the base")
    boots(verb)
    gpu(verb, default="software")
    verb.set_defaults(action=user)
    verb = verbs.add_parser("warm", help="make a disk whose user has logged in once, from the disk with the user")
    boots(verb)
    gpu(verb, required=True)
    verb.set_defaults(action=warm)
    verb = verbs.add_parser("use", help="copy the base for one run")
    verb.add_argument("--work", type=Path, required=True)
    disks = verb.add_mutually_exclusive_group()
    disks.add_argument("--user", action="store_true", help="copy the disk with the user")
    disks.add_argument("--warm", action="store_true", help="copy the disk whose user has logged in once")
    verb.add_argument("out", type=Path)
    verb.set_defaults(action=use)
    args = parser.parse_args()
    if getattr(args, "release", FIRST) != FIRST and (args.render == "none" or not args.host_config):
        sys.exit(f"macos-m1-base: a boot of {args.release} needs a GPU and --host-config")
    if why := args.action(args):
        sys.exit(f"macos-m1-base: {why}")


if __name__ == "__main__":
    main()
