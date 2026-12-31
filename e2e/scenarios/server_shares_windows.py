"""Server mode (PRD §23, unfinished): a Windows guest on a server has folders of
the client through the Samba server that vmlab starts, and a Linux guest has the
same folder. Names, times, locks and open files are as in a local share, a cut
loses no write that a Windows program saw end well, and a folder that changes
its place with a link makes `smbd` open no file of the server.

The server and the client are accounts of the suite's own container, as in
`server_commands`. The templates are copied from `VMLAB_E2E_LEGACY_STORE`, as the
legacy guests are.
"""

import contextlib
import json
import os
import shutil
import subprocess
import time

from scenarios.legacy import stage_template
from scenarios.server_client import LAB, STORE, TEMPLATES, cut
from scenarios.server_commands import Accounts, as_user, want
from scenarios.server_shares import DOCS, SECRET, Watch, digest, read, swaps, write

FEATURES = ["server.windows", "server.windows.files", "server.windows.cut", "server.windows.swap"]
NAME = "e2e-server-windows"
BOTH = f"{LAB}/both"
# On the disk of the guest, because the share goes away in a cut.
SCRIPT = r"C:\guest.ps1"
# The time that the guest script gives a file, as nanoseconds. Windows counts in 100 ns.
GUEST_TIME = (631168707067890123 - 621355968000000000) * 100


def linux(a: Accounts, script: str, **kw):
    return a.named("exec", f"{NAME}/lin", "--", "sh", "-c", script, **kw)


def command(*words: str) -> list[str]:
    return ["exec", f"{NAME}/win", "--timeout", "900", "--", "powershell.exe", "-NoProfile", "-ExecutionPolicy",
            "Bypass", *words]


def windows(a: Accounts, *words: str, **kw):
    """A part of `guest.ps1`."""
    return a.named(*command("-File", SCRIPT, *words), **kw)


def shell(a: Accounts, script: str, **kw):
    return a.named(*command("-Command", script), **kw)


@contextlib.contextmanager
def running(a: Accounts, stop: str, *words: str):
    """A part of `guest.ps1` that ends when the file `stop` is there."""
    shell(a, f"Remove-Item {stop} -ErrorAction SilentlyContinue; exit 0")
    held = a.h.background(as_user("alice", "vmlab", *command("-File", SCRIPT, *words)), cwd="/home/alice")
    try:
        yield held
    finally:
        shell(a, f"Set-Content {stop} x", check=False)
        held.wait(timeout=120)


def prepare(a: Accounts) -> None:
    h = a.h
    a.set_up("dana")
    for template in TEMPLATES:
        stage_template(h, template)
    os.makedirs(os.path.dirname(STORE))
    shutil.move(os.path.expanduser("~/.local/share/vmlab/templates"), STORE)
    h.run(["chown", "-R", "alice:alice", "/home/alice/.local"])
    shutil.copytree(a.lab, LAB)
    for folder in (f"{BOTH}/free", SECRET):
        os.makedirs(f"{folder}/kit")
        text = "secret" if folder == SECRET else "public"
        for name in ("note.txt", "kit/part.txt"):
            with open(f"{folder}/{name}", "w") as file:
                file.write(text * 100)
    h.run(["chown", "-R", "alice:alice", SECRET])
    h.run(["chmod", "-R", "go=", SECRET])
    os.makedirs(DOCS)
    h.run(["chown", "-R", "dana:dana", LAB, DOCS])
    write(f"{DOCS}/read.txt", b"a document")
    a.pair("dana", "laptop")
    a.dana("server", "use", "home")
    h.wait_until(lambda: a.dana("status", check=False).code == 0, timeout=30, what="the server")
    a.dana("server", "accept", DOCS)
    a.dana("up", timeout=1200)
    a.ready("lin", "win", timeout=900)
    h.wait_until(lambda: shell(a, r"Copy-Item C:\both\tools\guest.ps1 C:\ ; Test-Path R:\read.txt, S:\part.txt",
                               check=False).out.split() == ["True", "True"],
                 timeout=330, interval=5, what="the shares in the Windows guest")


def folder(name: str) -> str:
    path = f"{BOTH}/{name}"
    os.makedirs(path)
    shutil.chown(path, "dana", "dana")
    return path


def three_ways(a: Accounts) -> str:
    """Each of the client, the Linux guest and the Windows guest sees what the others write."""
    want(shell(a, r"Get-Content C:\both\note.txt").out.strip() == "a file of the client", "the file of the client")
    shell(a, r"[IO.File]::WriteAllText('C:\both\by-windows', 'windows')")
    want(read(f"{BOTH}/by-windows") == b"windows", "the client does not see the file of the Windows guest")
    want(linux(a, "cat /both/by-windows").out == "windows", "the Linux guest does not see it")
    linux(a, "printf linux > /both/by-linux")
    longest = 0.0
    for name, text, make in (("by-linux", "linux", lambda: None),
                             ("by-windows", "changed", lambda: write(f"{BOTH}/by-windows", b"changed")),
                             ("by-windows", "again", lambda: linux(a, "printf again > /both/by-windows")),
                             ("new", "new", lambda: write(f"{BOTH}/new", b"new"))):
        make()
        began = time.monotonic()
        a.h.wait_until(lambda: shell(a, rf"[IO.File]::ReadAllText('C:\both\{name}')", check=False).out.strip() == text,
                       timeout=30, interval=0.1, what=f"{text!r} in the Windows guest")
        longest = max(longest, time.monotonic() - began)
    # A large file, and one that the guest has only read.
    made = shell(a, "$b = [byte[]]::new(50MB); [Random]::new().NextBytes($b);"
                    r" [IO.File]::WriteAllBytes('C:\both\big', $b); (Get-FileHash C:\both\big).Hash").out.strip().lower()
    want(digest(read(f"{BOTH}/big")) == made, "a large file differs at the client")
    want(linux(a, "sha256sum < /both/big").out.split()[0] == made, "a large file differs in the Linux guest")
    shell(a, r"Remove-Item C:\both\big, C:\both\new")
    want(not os.path.exists(f"{BOTH}/big"), "the client still has a file that the guest removed")
    # Read-only.
    want(shell(a, r"Get-Content R:\read.txt").out.strip() == "a document", "the read-only share")
    for script in (r"[IO.File]::WriteAllText('R:\new', 'x')", r"[IO.File]::AppendAllText('R:\read.txt', 'x')",
                   r"[IO.File]::Delete('R:\read.txt')", r"[IO.File]::Move('R:\read.txt', 'R:\other')"):
        want(shell(a, script, check=False).code != 0, f"`{script}` works in a read-only share")
    want(os.listdir(DOCS) == ["read.txt"] and read(f"{DOCS}/read.txt") == b"a document", "the folder has changed")
    return f"a change was in the Windows guest after at most {longest:.1f} s, with the time of `exec`"


def files(a: Accounts) -> str:
    """Names, times, locks, and files that change while they are open."""
    at = folder("foreign")
    names = ["Read.txt", "a:b.txt", "what?.txt", "star*.txt", 'quote".txt', "back\\slash.txt", "end.", "trail ",
             "con.txt", "ünï€.txt", "l" * 251 + ".txt"]
    for name in names:
        write(f"{at}/{name}", name.encode())
    seen = json.loads(windows(a, "list", "foreign").out)
    want(sorted(seen.values()) == sorted(names), f"the guest does not reach each file: {seen}")
    kept = [name for name in names if seen.get(name) == name]
    want({"Read.txt", "ünï€.txt", "l" * 251 + ".txt"} <= set(kept), f"names that Windows allows are others: {seen}")

    at = folder("names")
    windows(a, "names")
    deep = "/".join(str(n) * 100 for n in range(1, 5))
    want(sorted(os.listdir(at)) == sorted(["mixed.txt", "n" * 251 + ".txt", "1" * 100, "Ünïc€.txt"]),
         f"the names of the guest: {os.listdir(at)}")
    want(read(f"{at}/{deep}/deep.txt") == b"deep", "the file at the end of a long path")

    at = folder("times")
    write(f"{at}/client", b"x")
    os.utime(f"{at}/client", ns=(0, 1_234_567_890_123_456_700))
    ticks = int(windows(a, "times").out)
    want((ticks - 621355968000000000) * 100 == 1_234_567_890_123_456_700, f"the time of the client is {ticks}")
    for name in ("guest", "copy"):
        time_ns = os.stat(f"{at}/{name}").st_mtime_ns
        want(time_ns == GUEST_TIME, f"the time of `{name}` is {time_ns} and not {GUEST_TIME}")

    folder("locks")
    windows(a, "locks")

    at = folder("held")
    write(f"{at}/file", b"one")
    out = "/tmp/watched"
    with open(out, "w") as log:
        shell(a, r"Remove-Item C:\stop-watching -ErrorAction SilentlyContinue; exit 0")
        words = command("-File", SCRIPT, "watch", r"C:\both\held\file")
        held = subprocess.Popen(as_user("alice", "vmlab", *words), stdout=log, cwd="/home/alice")
        try:
            def sees(*lines: str) -> float:
                began = time.monotonic()
                a.h.wait_until(lambda: set(lines) <= set(open(out).read().splitlines()), timeout=30, interval=0.1,
                               what=f"{lines} in the guest")
                return time.monotonic() - began

            sees("held one", "named one")
            write(f"{at}/file", b"two, and longer")
            changed = sees("held two, and longer", "named two, and longer")
            write(f"{at}/next", b"three")
            os.rename(f"{at}/next", f"{at}/file")
            replaced = sees("named three")
            os.remove(f"{at}/file")
            sees("named gone")
        finally:
            shell(a, r"Set-Content C:\stop-watching x", check=False)
            held.wait(timeout=60)
    want("held three" not in open(out).read(), "an open file became another one")
    return (f"names as at the client: {len(kept)} of {len(names)}; an open file changed after {changed:.1f} s, "
            f"and was replaced after {replaced:.1f} s")


def lines(a: Accounts, name: str) -> list[str]:
    return shell(a, rf"Get-Content C:\{name} -ErrorAction SilentlyContinue; exit 0").out.splitlines()


def accesses(a: Accounts) -> dict[str, tuple[int, str]]:
    result = {}
    for line in windows(a, "access", timeout=400).out.splitlines():
        name, seconds, end = line.split(maxsplit=2)
        result[name] = (int(seconds), end)
    return result


def cuts(a: Accounts) -> str:
    said = []
    with running(a, r"C:\stop", "writer"):
        a.h.wait_until(lambda: len(lines(a, "done")) > 5, timeout=120, interval=2, what="the first files of the guest")
        cut(a, 8)
        before = len(lines(a, "done"))
        a.h.wait_until(lambda: len(lines(a, "done")) > before + 3, timeout=60, what="more files after the cut")
        want(not (failed := lines(a, "failed")), f"a short cut made a write fail: {failed}")
        # Three longer ones, so that the end of the wait meets each kind of write.
        for turn in range(3):
            a.stop_service()
            time.sleep(24 + turn)
            if turn == 0:
                away = accesses(a)
                said.append(f"while the client is away {away}")
            a.start_service()
            a.h.wait_until(lambda: a.dana("status", check=False).code == 0, timeout=60, what="the server")
            began = time.monotonic()
            a.h.wait_until(lambda: all(end == "ok" for _, end in accesses(a).values()), timeout=60,
                           what="the share after the client is back")
            back = time.monotonic() - began
            before = len(lines(a, "done"))
            a.h.wait_until(lambda: len(lines(a, "done")) > before + 5, timeout=60, what="files after the client is back")
    said.append(f"back after {back:.0f} s")
    done, failed = lines(a, "done"), lines(a, "failed")
    lost = []
    for line in done:
        number, expected, _ = line.split()
        try:
            if digest(read(f"{BOTH}/many/{number}")) != expected:
                lost.append(line)
        except FileNotFoundError:
            lost.append(line)
    want(not lost, f"{len(lost)} of {len(done)} files ended well in the guest, and are not right: {lost}; {failed}")
    want(failed, "no write met the end of the wait")
    want(all(end != "ok" and seconds <= 25 for seconds, end in away.values()), f"the client was away: {away}")
    return f"{len(done)} finished files are right, {len(failed)} had an error: {failed}; {'; '.join(said)}"


def swap(a: Accounts) -> str:
    """The Linux guest swaps the folder `free`, and the client the folder `parts`, in which the
    share `S:` is. The guest cannot do that: the path of a share keeps its place."""
    watch = Watch(SECRET)
    a.h.run(as_user("alice", "sha256sum", f"{SECRET}/note.txt"))
    want("note.txt" in watch.seen(), "the watch sees nothing")
    linux(a, "rm -f /root/stop")
    held = [a.h.background(as_user("alice", "vmlab", "exec", f"{NAME}/lin", "--timeout", "900", "--", "sh", "-c",
                                   swaps("/both/free", "/root/stop", "/root/swaps")), cwd="/home/alice"),
            a.h.background(as_user("dana", "sh", "-c", swaps(f"{LAB}/parts", "/home/dana/stop", "/home/dana/swaps")))]
    try:
        ends = json.loads(windows(a, "swapped", timeout=300).out)
    finally:
        linux(a, "touch /root/stop")
        a.h.run(as_user("dana", "touch", "/home/dana/stop"))
        for process in held:
            process.wait(timeout=60)
    counts = [int(linux(a, "wc -l < /root/swaps").out), len(read("/home/dana/swaps").splitlines())]
    want(min(counts) > 100, f"only {counts} swaps")
    want(not (names := watch.seen()), f"a program of the server opened {names}")
    want(all(good and bad for good, bad in ends.values()), f"the race was not met: {ends}")
    # The links stay.
    linux(a, f"cd /both && mv free real && ln -s {SECRET} free")
    a.h.run(as_user("dana", "sh", "-c", f"cd {LAB} && mv parts real && ln -s {SECRET} parts"))
    for script in (r"[IO.File]::ReadAllText('C:\both\free\note.txt')", r"[IO.Directory]::GetFiles('C:\both\free')",
                   r"net use S: /delete /y; net use S: \\10.82.0.1\kit; [IO.File]::ReadAllText('S:\part.txt')"):
        ended = shell(a, script, check=False)
        want(ended.code != 0 and "secretsecret" not in ended.text, f"`{script}` follows a link: {ended}")
    want(not (names := watch.seen()), f"a program of the server opened {names}")
    return f"{counts} swaps by the Linux guest and by the client; worked and refused: {ends}"


def run(h):
    with h.lab("server-shares-windows") as lab:
        a = Accounts(h, lab, LAB)
        try:
            prepare(a)
            steps = {"server.windows": three_ways, "server.windows.files": files, "server.windows.cut": cuts,
                     "server.windows.swap": swap}
            for feature, step in steps.items():
                said = []
                if h.check(feature, lambda: said.append(step(a))):
                    print(f"      {feature}: {said[0]}", flush=True)
        finally:
            a.dana("destroy", check=False, timeout=300)
            a.tear_down()
            shutil.rmtree(SECRET, ignore_errors=True)
