"""The `sinkhole` and `block` lines of examples/macos-m1 on Linux guests.

The lines come from the example file itself. Nothing here asks a server
outside: the DNS upstream is a stand-in in this container, and the whole range
of the `block` line is routed to this container's loopback before a guest
starts, where a stand-in web server would see a packet that got through.
"""

import http.server
import ipaddress
import json
import pathlib
import re
import socket
import threading

from harness import ScenarioFailed
from scenarios.macos import config_path
from scenarios.network import gexec, gsh, host_ip

FEATURE = "net.example.macos-m1"
EXAMPLE = pathlib.Path(__file__).resolve().parents[2] / "examples/macos-m1/vmlab.wcl"
MARKER = b"stand-in"
WEB_PORT = 9100
DNS_PORT = 5399
FREE, ALIAS = "free.e2e.test", "alias.e2e.test"
# "At once" is far below the seconds a resolver or a connect waits.
AT_ONCE = 1.0

# Runs in the guest: argv is the DNS server, then JSON with the names and the
# (address, port) pairs to try. Prints what each gave and its seconds.
PROBE = r'''
import json, socket, struct, sys, time
server, want = sys.argv[1], json.loads(sys.argv[2])
def dns(name, qtype):
    q = struct.pack(">6H", 7, 0x0100, 1, 0, 0, 0)
    q += b"".join(bytes([len(p)]) + p.encode() for p in name.split(".")) + b"\0" + struct.pack(">2H", qtype, 1)
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); s.settimeout(5); t = time.monotonic()
    try:
        s.sendto(q, (server, 53)); a = s.recv(2048)
        return a[3] & 15, socket.inet_ntoa(a[-4:]) if a[7] else "", time.monotonic() - t
    except OSError as e:
        return -1, str(e), time.monotonic() - t
def tcp(ip, port):
    t = time.monotonic()
    try:
        s = socket.create_connection((ip, port), 5); s.sendall(b"GET / HTTP/1.0\r\n\r\n"); d = b""
        while (b := s.recv(4096)): d += b
        return d.decode(errors="replace")[-8:], time.monotonic() - t
    except OSError as e:
        return type(e).__name__, time.monotonic() - t
def udp(ip, port):
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); s.setsockopt(socket.SOL_IP, 11, 1); s.settimeout(5); t = time.monotonic()
    try:
        s.connect((ip, port)); s.send(b"x"); s.recv(100); return "answer", time.monotonic() - t
    except socket.timeout:
        return "timeout", time.monotonic() - t
    except OSError as e:
        return "refused", time.monotonic() - t
print(json.dumps({"dns": [dns(*n) for n in want["dns"]], "tcp": [tcp(*a) for a in want["tcp"]], "udp": [udp(*a) for a in want["udp"]]}))
'''


def example_lines() -> tuple[str, list[str], ipaddress.IPv4Network]:
    """The anchored lines, their patterns and the blocked range."""
    m = re.search(r"# ANCHOR: apple-servers\n(.*?)# ANCHOR_END: apple-servers", EXAMPLE.read_text(), re.S)
    if not m:
        raise ScenarioFailed(f"{EXAMPLE} has no apple-servers anchor")
    lines = m.group(1)
    patterns = re.findall(r'^\s*sinkhole \{ pattern = "([^"]+)" \}$', lines, re.M)
    cidrs = re.findall(r'^\s*block \{ cidr = "([^"]+)" \}$', lines, re.M)
    rules = [l for l in lines.splitlines() if l.strip() and not l.strip().startswith("#")]
    if len(cidrs) != 1 or not patterns or len(rules) != len(patterns) + 1:
        raise ScenarioFailed(f"unexpected lines in the example: {len(rules)} rules, {len(patterns)} sinkholes, {cidrs}")
    return lines, patterns, ipaddress.ip_network(cidrs[0])


class StandIns:
    """A resolver on loopback that answers every name, and a web server on
    every local address. Both keep what reached them."""

    def __init__(self, inside: str, outside: str, alias_to: str):
        self.names: list[str] = []
        self.reached: list[str] = []
        self.inside, self.outside, self.alias_to = inside, outside, alias_to
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.sock.bind(("127.0.0.1", DNS_PORT))
        reached = self.reached

        class Web(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                reached.append(self.connection.getsockname()[0])
                self.send_response(200)
                self.end_headers()
                self.wfile.write(MARKER)

            def log_message(self, *args):
                pass

        self.web = http.server.ThreadingHTTPServer(("0.0.0.0", WEB_PORT), Web)
        for serve in (self.dns, self.web.serve_forever):
            threading.Thread(target=serve, daemon=True).start()

    @staticmethod
    def encode(name: str) -> bytes:
        return b"".join(bytes([len(p)]) + p.encode() for p in name.split(".")) + b"\0"

    def dns(self):
        while True:
            try:
                q, client = self.sock.recvfrom(2048)
            except OSError:
                return
            labels, i = [], 12
            while q[i]:
                labels.append(q[i + 1:i + 1 + q[i]].decode())
                i += q[i] + 1
            name, end = ".".join(labels).lower(), i + 5
            self.names.append(name)
            ip = self.outside if name == FREE else self.inside
            record = lambda owner, kind, data: owner + bytes([0, kind, 0, 1, 0, 0, 0, 60, 0, len(data)]) + data
            pointer, answers = b"\xc0\x0c", []
            if name == ALIAS:
                target = self.encode(self.alias_to)
                answers.append(record(pointer, 5, target))
                pointer = target
            answers.append(record(pointer, 1, socket.inet_aton(ip)))
            head = q[:2] + b"\x81\x80\0\x01" + bytes([0, len(answers)]) + b"\0\0\0\0"
            self.sock.sendto(head + q[12:end] + b"".join(answers), client)

    def close(self):
        self.sock.close()
        self.web.shutdown()
        self.web.server_close()


def probe(h, lab, machine: str, server: str, dns, tcp, udp=()) -> dict:
    want = json.dumps({"dns": dns, "tcp": tcp, "udp": list(udp)})
    r = gexec(h, lab, machine, "python3", "-c", PROBE, server, want, timeout=120)
    if r.code != 0:
        raise ScenarioFailed(f"the probe on {machine} failed: {r.text.strip()[-300:]}")
    return json.loads(r.out)


def one_tier(h, tier: str, lines: str, patterns: list[str], block, stand: StandIns, host: str) -> str:
    said = h.vmlab("fastpath").out.splitlines()[0]
    assert tier in said, f"wanted {tier}: {said}"
    # A pattern is asked as it stands, or as a name one and two labels below.
    names = [n for p in patterns for n in ([p] if p[0] != "*" else ["a" + p[1:], "b.a" + p[1:]])]
    # A, AAAA and HTTPS: a sinkhole holds the name, not a record type.
    queries = [(n, 1) for n in names] + [(n, t) for n in names[:4] for t in (28, 65)]
    inside = [str(block[1]), stand.inside, str(block[-2])]
    beside = [str(block.network_address - 1), str(block.broadcast_address + 1)]
    with h.lab("example-macos-lines") as lab:
        wcl = lab / "vmlab.wcl"
        wcl.write_text(wcl.read_text().replace("@LINES@", lines))
        h.vmlab("up", cwd=lab, timeout=600)
        h.wait_ready(lab, "ruled", "open", "shared")
        stand.names.clear()
        stand.reached.clear()
        slowest = 0.0
        for machine, gateway, egress in (("ruled", "10.83.0.1", True), ("shared", "10.83.2.1", False)):
            got = probe(h, lab, machine, gateway, queries + [(ALIAS, 1), (FREE, 1)],
                        [(ip, WEB_PORT) for ip in inside + (beside + [host] if egress else [])],
                        [(ip, 443) for ip in inside])
            refused = got["dns"][:-1]
            assert all(rcode == 3 for rcode, _, _ in refused), (machine, [q for q, a in zip(queries, refused) if a[0] != 3])
            assert got["dns"][-1][:2] == [0, stand.outside], (machine, got["dns"][-1])
            blocked, others = got["tcp"][:len(inside)], got["tcp"][len(inside):]
            assert all(what == "ConnectionRefusedError" for what, _ in blocked), (machine, blocked)
            assert all(what == MARKER.decode() for what, _ in others), (machine, others)
            assert all(what == "refused" for what, _ in got["udp"]), (machine, got["udp"])
            slowest = max([slowest] + [a[-1] for a in refused + blocked + got["udp"]])
            pinged = gexec(h, lab, machine, "ping", "-c", "1", "-W", "2", stand.inside)
            assert pinged.code != 0, (machine, "ping answered")
        assert slowest < AT_ONCE, f"a refusal took {slowest:.2f} s"
        assert set(stand.names) == {ALIAS, FREE}, f"names left the segment: {sorted(set(stand.names))[:5]}"
        # Neither the range nor an address beside it was reached by mistake.
        assert set(stand.reached) == set(beside + [host]), stand.reached

        # A guest has no address and no route beyond the link over IPv6.
        six = gsh(h, lab, "ruled", "ip -6 -o addr show dev eth0; echo ==; ip -6 route").out
        addresses, routes = six.split("==")
        assert "scope global" not in addresses and "default" not in routes, six

        # Without the lines the same name and address go through: the
        # stand-ins see what the lines keep in.
        name = names[0]
        got = probe(h, lab, "open", "10.83.1.1", [(name, 1), (ALIAS, 1)], [(stand.inside, WEB_PORT)])
        assert [a[:2] for a in got["dns"]] == [[0, stand.inside]] * 2 and got["tcp"][0][0] == MARKER.decode(), got
        assert name in stand.names and stand.inside in stand.reached
    return f"{tier}: {len(names)} names refused, slowest refusal {slowest * 1000:.0f} ms"


def run(h):
    lines, patterns, block = example_lines()
    host = host_ip()
    beside = [f"{block.network_address - 1}/32", f"{block.broadcast_address + 1}/32"]
    config = config_path()
    before = config.read_text() if config.exists() else None
    routed, stand, done = [], None, []

    def tiers():
        for mode, tier in (("afxdp", "afxdp"), ("off", "userspace")):
            h.vmlab("daemon", "stop", check=False)
            h.run(["vmlab", "daemon", "start"], env={"VMLAB_FASTPATH": mode})
            done.append(one_tier(h, tier, lines, patterns, block, stand, host))

    try:
        # First of all: from here on no packet for the range can leave.
        for net in [str(block)] + beside:
            h.run(["ip", "route", "add", "local", net, "dev", "lo"])
            routed.append(net)
        stand = StandIns(str(block[0x040404]), host, "www." + patterns[0])
        config.parent.mkdir(parents=True, exist_ok=True)
        config.write_text(f'import <vmlab-host.wcl>\n\nhost {{\n  dns_upstream = "127.0.0.1:{DNS_PORT}"\n}}\n')
        if h.check(FEATURE, tiers):
            h.ok(FEATURE, True, "; ".join(done) + "; no name and no packet for the range left the segment")
    finally:
        h.vmlab("daemon", "stop", check=False)
        if before is None:
            config.unlink(missing_ok=True)
        else:
            config.write_text(before)
        if stand:
            stand.close()
        for net in routed:
            h.run(["ip", "route", "del", "local", net, "dev", "lo"], check=False)
        h.vmlab("daemon", "start")
