"""Server mode (PRD §23, unfinished): a Linux guest on a server has folders of the
client. Both see each other's changes, a read-only folder stays as it is, a cut
and an update of vmlab lose no write that was reported as finished, and a guest
that puts a link in the place of a folder makes no program of the server open
another file.

The server and the client are accounts of the suite's own container, as in
`server_commands`. The template is copied from `VMLAB_E2E_LEGACY_STORE`, as the
legacy guests are.
"""

import contextlib
import ctypes
import hashlib
import os
import select
import shutil
import struct
import subprocess
import time

from harness import ScenarioFailed
from scenarios.legacy import stage_template
from scenarios.server_client import LAB, STORE, client, cut
from scenarios.server_commands import Accounts, as_user, want

FEATURES = ["server.share", "server.share.readonly", "server.share.cut", "server.share.update", "server.share.swap"]
TEMPLATE = "x86_64/debian-13/13.20261001.1"
DOCS = "/home/dana/docs"
# Only the account of the server can read it.
SECRET = "/srv/secret"
IN_OPEN, IN_ACCESS = 0x20, 0x1
MIB = 1 << 20


def guest(a: Accounts, script: str, **kw):
    return a.named("exec", "e2e-server-shares/lin", "--", "sh", "-c", script, **kw)


def write(path: str, content: bytes) -> None:
    """As a program of the client's user."""
    subprocess.run(as_user("dana", "sh", "-c", f"cat > '{path}'"), input=content, check=True)


def read(path: str) -> bytes:
    with open(path, "rb") as file:
        return file.read()


def digest(content: bytes) -> str:
    return hashlib.sha256(content).hexdigest()


def prepare(a: Accounts) -> None:
    h = a.h
    a.set_up("dana")
    stage_template(h, TEMPLATE)
    os.makedirs(os.path.dirname(STORE))
    shutil.move(os.path.expanduser("~/.local/share/vmlab/templates"), STORE)
    h.run(["chown", "-R", "alice:alice", "/home/alice/.local"])
    shutil.copytree(a.lab, LAB)
    for folder in (f"{LAB}/files/sub", f"{LAB}/files/free", SECRET):
        os.makedirs(f"{folder}/kit")
        for name in ("disc.iso", "kit/part", "note.txt"):
            with open(f"{folder}/{name}", "wb") as file:
                file.write(b"secret" * 102_400 if folder == SECRET else b"public" * 102_400)
    h.run(["chown", "-R", "alice:alice", SECRET])
    h.run(["chmod", "-R", "go=", SECRET])
    os.makedirs(DOCS)
    h.run(["chown", "-R", "dana:dana", LAB, DOCS])
    write(f"{DOCS}/read.txt", b"a document\n")
    a.pair("dana", "laptop")
    a.dana("server", "use", "home")
    h.wait_until(lambda: a.dana("status", check=False).code == 0, timeout=30, what="the server")
    a.dana("server", "accept", DOCS)
    a.dana("up", "lin", timeout=600)
    a.ready("lin")
    a.mount = guest_mount(a)
    # The network setup in the template is for the MAC address of its build only.
    guest(a, "printf '[Match]\\nName=en*\\n[Network]\\nDHCP=yes\\n' > /etc/systemd/network/10-lab.network"
             " && networkctl reload")
    h.wait_until(lambda: guest(a, "grep -q ' /smb cifs ' /proc/mounts", check=False).code == 0, timeout=120,
                 interval=2, what="the share by SMB in the guest")


def guest_mount(a: Accounts) -> str:
    for line in open("/proc/self/mounts"):
        if line.split()[2] == "fuse.vmlab-client":
            return line.split()[1]
    raise ScenarioFailed("there is no mount of the client")


def seen_in_guest(a: Accounts, name: str, text: str) -> float:
    began = time.monotonic()
    a.h.wait_until(lambda: guest(a, f"cat /lab/files/{name}", check=False).out == text, timeout=20, interval=0.1,
                   what=f"{text!r} in the guest")
    return time.monotonic() - began


def both_ways(a: Accounts) -> str:
    want(guest(a, "cat /lab/files/note.txt").out == "a file of the client\n", "the guest does not see the file")
    # A guest without virtio-fs, such as a Raspberry Pi, takes the same folder through Samba.
    want(guest(a, "cat /smb/note.txt; echo by smb > /smb/by-smb").out == "a file of the client\n", "the share by SMB")
    want(read(f"{LAB}/files/by-smb") == b"by smb\n", "the file that came by SMB is not at the client")
    # The guest writes, and the file is at the client when the program has ended.
    guest(a, "cd /lab/files && mkdir -p deep/er && echo from the guest > deep/er/new && mv deep/er/new deep/new"
             " && echo more >> deep/new && chmod 750 deep/new")
    want(read(f"{LAB}/files/deep/new") == b"from the guest\nmore\n", "the file of the guest is not right at the client")
    info = os.stat(f"{LAB}/files/deep/new")
    want(info.st_mode & 0o777 == 0o750 and info.st_uid == os.stat(LAB).st_uid, f"the file of the guest: {info}")
    hashed = guest(a, "head -c 50000000 /dev/urandom > /lab/files/big && sha256sum < /lab/files/big").out.split()[0]
    want(digest(read(f"{LAB}/files/big")) == hashed, "a large file differs")
    # The client writes. The guest knows the old content and size.
    longest = 0.0
    for n in range(5):
        write(f"{LAB}/files/note.txt", (text := f"change {n} " + "x" * n + "\n").encode())
        longest = max(longest, seen_in_guest(a, "note.txt", text))
    want(longest < 4, f"a change of the client came after {longest:.1f} s")
    os.remove(f"{LAB}/files/note.txt")
    a.h.wait_until(lambda: guest(a, "test -e /lab/files/note.txt", check=False).code == 1, timeout=5,
                   what="the end of the file in the guest")
    # Two writers that append, one on each side.
    write(f"{LAB}/files/log", b"")
    held = client("dana", "exec", "lin", "--", "sh", "-c",
                  "for n in $(seq 100); do echo guest $n >> /lab/files/log; done")
    host = "for n in $(seq 100); do echo client $n >> files/log; done"
    a.h.run(as_user("dana", "sh", "-c", host), cwd=LAB)
    held.communicate(timeout=60)
    lines = read(f"{LAB}/files/log").decode().splitlines()
    want(sorted(lines) == sorted(f"{who} {n}" for who in ("guest", "client") for n in range(1, 101)),
         f"the file with two writers has {len(lines)} lines")
    # Links, those of the client and those of the guest.
    a.h.run(as_user("dana", "sh", "-c", "ln -s deep files/link; ln -s /etc/hostname files/host"), cwd=LAB)
    want(guest(a, "cat /lab/files/link/new").out == "from the guest\nmore\n", "a link in the share does not work")
    want(guest(a, "cat /lab/files/host").out == guest(a, "cat /etc/hostname").out, "a link means another machine")
    guest(a, "ln -s deep/new /lab/files/own && test \"$(readlink /lab/files/own)\" = deep/new && cat /lab/files/own")
    want(os.readlink(f"{LAB}/files/own") == "deep/new", "the link of the guest is another one at the client")
    # Programs that need more of a file system.
    guest(a, "cd /lab/files && cp -r deep copy && tar cf t.tar copy && tar df t.tar && rm -r copy t.tar big"
             " && exec 3<>open && rm open && echo held >&3 && truncate -s 1M hole && test $(stat -c %s hole) = 1048576")
    return f"a change of the client came after at most {longest:.1f} s, with the time of `exec`"


def read_only(a: Accounts) -> None:
    want(guest(a, "cat /docs/read.txt").out == "a document\n", "the read-only share is empty")
    for script in ("echo x > /docs/new", "echo x >> /docs/read.txt", "rm /docs/read.txt", "chmod 600 /docs/read.txt",
                   "mount -o remount,rw /docs; echo x > /docs/new"):
        want(guest(a, script, check=False).code != 0, f"`{script}` works in a read-only share")
    # Past the guest and vmlab-hv: the client says no to its server too.
    for script in ("echo x > new", "echo x >> read.txt", "rm read.txt", "mv read.txt other", "chmod 600 read.txt",
                   "ln read.txt other", "mkdir folder", "truncate -s 0 read.txt"):
        refused = a.h.run(as_user("alice", "sh", "-c", script, cwd=a.mount + DOCS), check=False)
        want(refused.code != 0, f"the server can do `{script}` in a read-only folder")
    want(os.listdir(DOCS) == ["read.txt"] and read(f"{DOCS}/read.txt") == b"a document\n", "the folder has changed")


# Writes files, and notes the sum of each one that was closed or synced without an error.
WRITER = """
mkdir -p /lab/files/many; : > /root/done; : > /root/failed
n=0
while [ ! -e /root/stop ]; do
  n=$((n+1))
  head -c 300000 /dev/urandom > /root/part
  if [ $((n%3)) = 0 ]; then dd if=/root/part of=/lab/files/many/$n bs=64k conv=fsync 2>/dev/null
  else cp /root/part /lab/files/many/$n 2>/dev/null; fi
  if [ $? = 0 ]; then echo "$n $(sha256sum < /root/part)" >> /root/done; else echo $n >> /root/failed; sleep 1; fi
done
"""


@contextlib.contextmanager
def writer(a: Accounts):
    guest(a, "rm -rf /root/stop /lab/files/many")
    held = a.h.background(as_user("alice", "vmlab", "exec", "e2e-server-shares/lin", "--timeout", "900", "--",
                                  "sh", "-c", WRITER), cwd="/home/alice")
    a.h.wait_until(lambda: count(a, "done") > 3, timeout=60, what="the first files of the guest")
    try:
        yield held
    finally:
        guest(a, "touch /root/stop")
        held.wait(timeout=60)


def count(a: Accounts, name: str) -> int:
    return int(guest(a, f"wc -l < /root/{name} || echo 0", check=False).out or 0)


def check_files(a: Accounts) -> int:
    """Each write that the guest has seen end well is at the client."""
    lines = guest(a, "cat /root/done").out.splitlines()
    for line in lines:
        number, expected = line.split()[:2]
        want(digest(read(f"{LAB}/files/many/{number}")) == expected, f"file {number} was written, and is not right")
    return len(lines)


def cuts(a: Accounts) -> str:
    with writer(a):
        # Shorter than the wait of the server: nobody in the guest hears of it.
        cut(a, 8)
        before = count(a, "done")
        a.h.wait_until(lambda: count(a, "done") > before, timeout=30, what="more files after the cut")
        want(count(a, "failed") == 0, "a short cut made a write fail")
        # A longer one ends each access with an error, and the guest has no program that hangs.
        a.stop_service()
        time.sleep(25)
        began = time.monotonic()
        for script in ("ls /lab/files/deep", "cat /lab/files/deep/new", "echo x > /lab/files/late", "stat -f /lab"):
            ended = guest(a, f"timeout -s KILL 60 sh -c '{script}'; echo $?", timeout=90).out.split()[-1]
            want(ended != "137", f"`{script}` hangs while the client is away")
        waited = time.monotonic() - began
        hung = guest(a, "ps -eo stat,args | grep '^D' || true").out
        a.start_service()
        a.h.wait_until(lambda: a.dana("status", check=False).code == 0, timeout=60, what="the server")
        before = count(a, "done")
        a.h.wait_until(lambda: count(a, "done") > before + 3, timeout=60, what="files after the client is back")
    want(guest(a, "cat /lab/files/deep/new").out == "from the guest\nmore\n", "the share does not come back")
    files, failed = check_files(a), count(a, "failed")
    want(waited < 90, f"four programs waited {waited:.0f} s")
    return f"{files} finished files are right, {failed} had an error, four programs waited {waited:.0f} s, D: {hung!r}"


def update(a: Accounts) -> str:
    """W8: first the program alone, as an update does it, and then the link daemon."""
    program = shutil.which("vmlab")
    link = a.link.pid
    with writer(a):
        shutil.copy2(program, f"{program}.new")
        os.rename(f"{program}.new", program)
        want("deleted" in os.readlink(f"/proc/{daemon(a)}/exe"), "the link daemon does not run the old program")
        # Commands of the new program, with the daemons of the old one.
        a.dana("status")
        a.dana("exec", "lin", "--", "true")
        before = count(a, "done")
        a.h.wait_until(lambda: count(a, "done") > before + 3, timeout=30, what="more files after the update")
        want(count(a, "failed") == 0 and a.link.poll() is None and a.link.pid == link, "the update disturbs the guest")
        # And now a new link daemon, as after a crash or a restart by the user.
        a.h.run(["pkill", "-TERM", "-u", "alice", "-f", "__linkd"])
        a.link.wait(timeout=30)
        a.link = a.h.background(as_user("alice", "vmlab", "__linkd"), cwd="/home/alice")
        a.h.wait_until(lambda: a.dana("status", check=False).code == 0, timeout=60, what="the new link daemon")
        began = time.monotonic()
        seen = guest(a, "timeout -s KILL 60 cat /lab/files/deep/new; echo $?", timeout=90)
        waited = time.monotonic() - began
        a.h.wait_until(lambda: count(a, "failed") > 0, timeout=60, what="the error of a write in the old mount")
    want(seen.out.split()[-1] not in ("0", "137"), f"the guest reads the old mount: {seen}")
    files = check_files(a)
    a.dana("vm", "stop", "lin", timeout=300)
    # `up` mounts the shares, and `vm start` does not.
    a.dana("up", "lin", timeout=300)
    a.h.wait_until(lambda: guest(a, "test -d /lab/files", check=False).code == 0, timeout=60, what="the share")
    want(guest(a, "cat /lab/files/deep/new").out == "from the guest\nmore\n", "the share is not back after a restart")
    return f"{files} finished files are right; the guest saw {seen.err.strip() or seen.out!r} after {waited:.0f} s"


def daemon(a: Accounts) -> str:
    return a.h.run(["pgrep", "-u", "alice", "-f", "vmlab __linkd"]).out.split()[-1]


class Watch:
    """Who opens or reads something in a folder, by inotify."""

    def __init__(self, folder: str):
        libc = ctypes.CDLL(None, use_errno=True)
        self.near = libc.inotify_init1(os.O_NONBLOCK)
        for path in (folder, f"{folder}/kit"):
            want(libc.inotify_add_watch(self.near, path.encode(), IN_OPEN | IN_ACCESS) >= 0, f"no watch of {path}")

    def seen(self) -> list[str]:
        names = []
        while select.select([self.near], [], [], 0.2)[0]:
            events = os.read(self.near, 65536)
            while events:
                _, _, _, length = struct.unpack_from("iIII", events)
                names.append(events[16:16 + length].rstrip(b"\0").decode() or ".")
                events = events[16 + length:]
        return names


def swaps(folder: str, stop: str, counter: str) -> str:
    """A shell script: the folder is a link to one of the server for a part of the time."""
    return f"""
: > {counter}
while [ ! -e {stop} ]; do
  mv {folder} {folder}.real && ln -s {SECRET} {folder}; sleep 0.0$((n%5+1))
  rm {folder}; mv {folder}.real {folder}; sleep 0.0$((n%7+1))
  n=$((n+1)); echo $n >> {counter}
done
"""


def swap(a: Accounts) -> str:
    """The guest swaps the folder `free`, from which a script and `smbd` read. The folder
    `sub` has the disc of a machine, which the lab file names. It is a program of the client
    that swaps it, because the guest cannot."""
    watch = Watch(SECRET)
    a.h.run(as_user("alice", "sha256sum", f"{SECRET}/note.txt"))
    want("note.txt" in watch.seen(), "the watch sees nothing")
    moved = guest(a, "mv /lab/files/sub /lab/files/other", check=False)
    want(moved.code != 0, "the guest can move a folder that holds a read-only path")
    guest(a, "rm -f /root/stop")
    here = "/home/dana/stop"
    held = [a.h.background(as_user("alice", "vmlab", "exec", "e2e-server-shares/lin", "--timeout", "900", "--", "sh",
                                   "-c", swaps("/lab/files/free", "/root/stop", "/root/swaps")), cwd="/home/alice"),
            a.h.background(as_user("dana", "sh", "-c", swaps(f"{LAB}/files/sub", here, "/home/dana/swaps")))]
    ends = {what: [0, 0] for what in ("the disc", "the script", "smbd")}

    def tried(what: str, result) -> None:
        ends[what][result.code != 0] += 1
        # A message may name the folder.
        want("secretsecret" not in result.text, f"{what}: {result}")

    began = time.monotonic()
    try:
        a.h.wait_until(lambda: count(a, "swaps") > 3, timeout=30, what="the first swaps")
        while time.monotonic() - began < 60:
            tried("the disc", a.dana("vm", "start", "disc", timeout=300, check=False))
            a.dana("vm", "stop", "disc", "--force", check=False, timeout=120)
            tried("the script", a.dana("up", "reader", timeout=300, check=False))
            note = a.named("exec", "e2e-server-shares/reader", "--", "head", "-c", "100", "/note.txt", check=False)
            want("secretsecret" not in note.out, "the provision has read a file of the server")
            a.named("container", "destroy", "e2e-server-shares/reader", timeout=120)
            for _ in range(10):
                tried("smbd", guest(a, "head -c 100 /smb/free/note.txt", check=False))
            want("secretsecret" not in guest(a, "head -c 100 /lab/files/free/note.txt", check=False).out,
                 "the guest reads a file of the server")
    finally:
        guest(a, "touch /root/stop")
        a.h.run(as_user("dana", "touch", here))
        for process in held:
            process.wait(timeout=60)
    number = count(a, "swaps")
    want(number > 100, f"only {number} swaps")
    want(not (names := watch.seen()), f"a program of the server opened {names}")
    want(all(good and bad for good, bad in ends.values()), f"the race was not met: {ends}")
    # The link stays: each program gets an error, and still nothing is opened.
    guest(a, f"cd /lab/files && mv free real && ln -s {SECRET} free")
    want(guest(a, "cat /smb/free/note.txt", check=False).code != 0, "smbd follows a link to a folder of the server")
    want(a.dana("up", "reader", check=False, timeout=300).code != 0, "the script follows it")
    guest(a, "cd /lab/files && rm free && mv real free")
    # The guest can change the lab file too. A path outside of the lab folder is still a question to the user.
    text = read(f"{LAB}/vmlab.wcl")
    guest(a, f"sed -i 's|files/sub/disc.iso|{SECRET}/disc.iso|' /lab/vmlab.wcl")
    asked = a.dana("vm", "start", "disc", check=False)
    want(asked.code != 0 and f"{SECRET}/disc.iso" in asked.err, f"no question for a path of the guest: {asked}")
    guest(a, "truncate -s 100G /lab/vmlab.wcl")
    asked = a.dana("status", check=False)
    want("16 MiB" in asked.err, f"a lab file of 100 GiB: {asked}")
    write(f"{LAB}/vmlab.wcl", text)
    want(not (names := watch.seen()), f"a program of the server opened {names}")
    return f"{number} swaps by the guest; worked and refused: {ends}"


def run(h):
    with h.lab("server-shares") as lab:
        a = Accounts(h, lab, LAB)
        try:
            prepare(a)
            steps = {"server.share": both_ways, "server.share.readonly": read_only, "server.share.cut": cuts,
                     "server.share.update": update, "server.share.swap": swap}
            for feature, step in steps.items():
                said = []
                if h.check(feature, lambda: said.append(step(a))) and said[0]:
                    print(f"      {feature}: {said[0]}", flush=True)
        finally:
            a.dana("destroy", check=False, timeout=300)
            a.tear_down()
            shutil.rmtree(SECRET, ignore_errors=True)
