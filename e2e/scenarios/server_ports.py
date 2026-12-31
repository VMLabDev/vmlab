"""Server mode (PRD §23, unfinished): the port forwards of a lab on a server open on
the client and survive a cut and a new client program. They close while their
machine is stopped and reopen when it starts. The server opens no port for them.
A port that is taken is named, and opens when it is free.

It also measures a large transfer, 200 short connections and datagrams, beside a
second lab of the same file on the server, whose forwards are local.

The accounts are those of `server_commands`, and the machines are containers.
"""

import json
import os
import shutil
import socket
import statistics
import subprocess
import threading
import time

from harness import ScenarioFailed
from scenarios.server_client import cut
from scenarios.server_commands import LAB, Accounts, as_user, want

FEATURES = ["server.forward", "server.forward.taken", "server.forward.cut", "server.forward.speed"]
HOME = "127.0.0.1"
MIB = 1 << 20
LOCAL = "/home/alice/lab"
HOLD = ("import socket, time; s = socket.socket(); s.bind(('127.0.0.1', 18083)); s.listen(); "
        "print('ready', flush=True); time.sleep(100000)")


def line(port: int, text: bytes = b"hello\n", host: str = HOME) -> bytes:
    """What the guest answers to one line."""
    with socket.create_connection((host, port), timeout=10) as stream:
        # The guest answers while it still reads.
        sender = threading.Thread(target=lambda: (stream.sendall(text), stream.shutdown(socket.SHUT_WR)))
        sender.start()
        try:
            return b"".join(iter(lambda: stream.recv(65536), b""))
        finally:
            sender.join()


def answers(port: int, host: str = HOME) -> bool:
    try:
        return line(port, host=host) == b"hello\n"
    except OSError:
        return False


def datagram(port: int, data: bytes) -> bytes:
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        sock.settimeout(5)
        sock.connect((HOME, port))
        sock.send(data)
        try:
            return sock.recv(65535)
        except TimeoutError as error:
            raise ScenarioFailed(f"a datagram of {len(data)} bytes did not come back") from error


def listeners(user: str, with_inode: bool = False) -> set[str]:
    """The sockets of this user that the network or this machine can reach. A port that
    was closed and opened again has another inode."""
    uid = os.stat(f"/home/{user}").st_uid
    found = set()
    for kind in ("tcp", "tcp6", "udp", "udp6"):
        with open(f"/proc/net/{kind}") as table:
            for row in table.read().splitlines()[1:]:
                words = row.split()
                # 0A is LISTEN. A UDP socket that waits for all is 07.
                if int(words[7]) == uid and words[3] == ("0A" if "tcp" in kind else "07"):
                    found.add(f"{kind} {words[1]}" + (f" {words[9]}" if with_inode else ""))
    return found


def forwards(a: Accounts) -> dict[int, dict]:
    """By the port of the guest."""
    return {f["guest_port"]: f for f in json.loads(a.dana("status", "--json").out)["forwards"]
            if f["machine"] == "box"}


def where(a: Accounts, guest_port: str) -> int:
    return int(a.dana("port", "box", guest_port).out)


def opened(a: Accounts) -> None:
    before = listeners("alice")
    up = a.dana("up", timeout=900)
    want("port 18083 is taken by another program" in up.err, f"`up` does not name the port that is taken: {up}")
    a.ready("box", "side")
    a.free = where(a, "8082")
    for port in (18080, a.free, 18084, 18085, 18086):
        a.h.wait_until(lambda: answers(port), timeout=30, what=f"port {port} of the client")
    want(datagram(18081, b"a datagram") == b"a datagram", "the datagram did not come back")
    # A large one, and an empty one, which is no end.
    for data in (b"", b"x" * 1400):
        want(datagram(18081, data) == data, f"a datagram of {len(data)} bytes has changed")
    want(line(18080, b"line\n" * 100_000) == b"line\n" * 100_000, "what came back through the forward is not the same")

    # On the client they are at the loopback address, when the lab file does not say more.
    own = a.h.run(["hostname", "-I"]).out.split()[0]
    want(answers(18084, own) and not answers(18080, own), "the address of a forward is not the one of the lab file")
    want(listeners("alice") == before, f"the server has new ports: {listeners('alice') - before}")
    # With the one that the other program has.
    want(len(listeners("dana")) == 7, f"the ports of the client: {listeners('dana')}")
    table = a.dana("status").out
    want("OPEN ON" in table and "laptop" in table and str(a.free) in table, f"status: {table}")
    logs = a.dana("logs", "-n", "500", "-o", "jsonl").out.splitlines()
    installed = [entry for entry in logs if "forward.installed" in entry and '"client":"laptop"' in entry]
    want(len(installed) >= 6, f"the log has {len(installed)} forwards that are open")


def taken(a: Accounts) -> None:
    status = forwards(a)[8083]
    refused = a.dana("port", "box", "8083", check=False)
    want(refused.code != 0 and "taken by another program" in refused.err, f"`vmlab port`: {refused}")
    want("taken by another program" in json.dumps(status), f"status: {status}")
    want("running" in a.state("box"), "the lab does not run")
    a.holder.kill()
    a.holder.wait()
    a.h.wait_until(lambda: answers(18083), timeout=20, what="the port that is free now")
    a.h.wait_until(lambda: a.dana("port", "box", "8083", check=False).out == "18083\n", timeout=10,
                   what="`vmlab port` to know it")


def ended(stream: socket.socket) -> str:
    try:
        return "end" if stream.recv(10) == b"" else "data"
    except TimeoutError:
        return "nothing"
    except ConnectionResetError:
        return "reset"


def through_cuts(a: Accounts) -> None:
    def all_open():
        for port in (18080, 18083, a.free, 18085, 18086):
            a.h.wait_until(lambda: answers(port), timeout=60, interval=0.2, what=f"port {port}")
        want(where(a, "8082") == a.free, "the free port is another one")

    ports = listeners("dana", with_inode=True)
    with socket.create_connection((HOME, 18080), timeout=30) as stream:
        stream.sendall(b"before\n")
        want(stream.recv(100) == b"before\n", "the connection does not work")
        cut(a, 5)
        # It can not go on, and must not look like a good end.
        want((how := ended(stream)) == "reset", f"a connection in a cut ends with {how}")
    all_open()
    # By now the client has the list of the server again.
    a.h.wait_until(lambda: "not open" not in a.dana("status").out, timeout=30, what="all forwards")
    time.sleep(2)
    want(listeners("dana", with_inode=True) == ports, "the ports have closed for a moment")
    a.dana("vm", "stop", "box", timeout=300)
    a.dana("vm", "start", "box", timeout=300)
    a.ready("box")
    # The program in the guest is new, so somebody has to start it.
    a.dana("exec", "box", "--", "sh", "-c", "setsid nohup python3 /serve.py >/dev/null 2>&1 </dev/null &")
    # The script that opened 18086 has not run again. A local forward of a script ends here too.
    for port in (18080, 18083, a.free):
        a.h.wait_until(lambda: answers(port), timeout=60, what=f"port {port} after the restart")
    want(where(a, "8082") == a.free, "the free port is another one after the restart")
    # A new client program, as after the end of the session.
    a.h.run(["pkill", "-KILL", "-u", "dana", "-f", "__clientd"])
    a.h.wait_until(lambda: a.dana("status", check=False).code == 0, timeout=30, what="the new client program")
    for port in (18080, 18083, a.free, 18085):
        a.h.wait_until(lambda: answers(port), timeout=60, what=f"port {port} with the new client program")
    want(where(a, "8082") == a.free, "the free port is another one with the new client program")


# ---- Speed ----------------------------------------------------------------


def transfer(port: int, word: str, count: int) -> float:
    """MB/s of one connection."""
    piece = bytes(MIB)
    began = time.monotonic()
    with socket.create_connection((HOME, port), timeout=120) as stream:
        stream.sendall(b"%s %d\n" % (word.encode(), count))
        left = count
        if word == "put":
            while left:
                left -= stream.send(piece[:left])
            want(stream.recv(100) == b"%d\n" % count, "the guest did not get all")
        while left:
            got = len(stream.recv(MIB))
            want(got > 0, "the transfer has ended early")
            left -= got
    return count / 1e6 / (time.monotonic() - began)


def short(port: int) -> float:
    """200 connections one after the other, in ms for each."""
    began = time.monotonic()
    for _ in range(200):
        want(line(port) == b"hello\n", "a short connection has no answer")
    return (time.monotonic() - began) * 1000 / 200


def at_once(port: int) -> float:
    """200 connections, 50 at a time, in ms for all."""
    from concurrent.futures import ThreadPoolExecutor
    began = time.monotonic()
    with ThreadPoolExecutor(50) as pool:
        want(all(pool.map(lambda _: line(port) == b"hello\n", range(200))), "a short connection has no answer")
    return (time.monotonic() - began) * 1000


def datagrams(port: int) -> float:
    """The round trip of one datagram, in ms."""
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        sock.settimeout(5)
        sock.connect((HOME, port))
        sock.send(b"first")
        sock.recv(100)
        began = time.monotonic()
        for _ in range(1000):
            sock.send(b"x" * 1200)
            sock.recv(2000)
        return time.monotonic() - began


ROWS = [("get, MB/s", 8080, lambda port: transfer(port, "get", 512 * MIB)),
        ("put, MB/s", 8080, lambda port: transfer(port, "put", 512 * MIB)),
        ("200 short in turn, ms each", 8080, short),
        ("200 short, 50 at a time, ms for all", 8080, at_once),
        ("datagram and back, ms", 8081, datagrams)]


def measure(a: Accounts) -> str:
    """The second lab has the same guest and forwards of the server."""
    shutil.copytree(LAB, LOCAL)
    with open(f"{LOCAL}/vmlab.wcl") as file:
        text = file.read()
    text = text.replace("e2e-server-ports", "e2e-server-ports-local").replace("host_port = 180", "host_port = 190")
    # Without the second segment, which has the same name.
    text = text[:text.index("  // Its gateway")] + text[text.index('  container "box"'):text.index('  container "side"')]
    with open(f"{LOCAL}/vmlab.wcl", "w") as file:
        file.write(text.replace("10.84.0.", "10.85.0.") + "}\n")
    script = f"{LOCAL}/scripts/setup.ws"
    with open(script) as file:
        text = file.read()
    with open(script, "w") as file:
        file.write(text.replace("18086", "19086"))
    a.h.run(["chown", "-R", "alice:alice", LOCAL])
    a.h.run(as_user("alice", "vmlab", "up"), cwd=LOCAL, timeout=600)
    a.h.wait_until(lambda: answers(19080), timeout=120, what="the local forward")
    rows = []
    for name, port, run in ROWS:
        # In turn, so other work on the computer meets both.
        tries = [(run(port + 11000), run(port + 10000)) for _ in range(3)]
        local, there = (statistics.median(column) for column in zip(*tries))
        rows.append(f"{name}: {local:.3g} local, {there:.3g} client")
    want(answers(18080), "the forward is gone after the measurement")
    a.h.run(as_user("alice", "vmlab", "destroy"), cwd=LOCAL, check=False, timeout=120)
    return "; ".join(rows)


def prepare(a: Accounts) -> None:
    a.set_up("dana")
    shutil.copytree(a.lab, LAB)
    a.h.run(["chown", "-R", "dana:dana", LAB])
    a.pair("dana", "laptop")
    a.dana("server", "use", "home")
    a.h.wait_until(lambda: a.dana("status", check=False).code == 0, timeout=30, what="the server")
    a.holder = subprocess.Popen(as_user("dana", "python3", "-c", HOLD), stdout=subprocess.PIPE, text=True)
    want(a.holder.stdout.readline() == "ready\n", "the program that has the port")


def run(h):
    with h.lab("server-ports") as lab:
        a = Accounts(h, lab)
        a.holder = None
        try:
            prepare(a)
            h.check("server.forward", lambda: opened(a),
                    "TCP, UDP, a free port, a global segment and a script on the client, none on the server")
            h.check("server.forward.taken", lambda: taken(a), "named by `up`, `port` and `status`, then opened")
            h.check("server.forward.cut", lambda: through_cuts(a), "a cut, a restart and a new client program")
            try:
                h.ok("server.forward.speed", True, measure(a))
            except (ScenarioFailed, OSError) as error:
                h.ok("server.forward.speed", False, str(error))
            a.dana("down", timeout=300)
            h.wait_until(lambda: not listeners("dana"), timeout=20, what="the ports to close with the lab")
            a.dana("destroy", check=False, timeout=120)
        finally:
            if a.holder:
                a.holder.kill()
                a.holder.wait()
            a.tear_down()
