"""Server mode (PRD §23, unfinished): the installation on a server with two
accounts, `vmlab status` from a client machine, and the server's restart, after
which it answers with nobody logged in there.

Both machines are Debian 13, because the server needs systemd. The template is
copied from `VMLAB_E2E_LEGACY_STORE`, as the legacy guests are.
"""

import json
import shutil

from harness import ScenarioFailed
from scenarios.legacy import stage_template

TEMPLATE = "x86_64/debian-13/13.20261001.1"
SERVER, CLIENT = "server", "client"
ADDRESS = "10.79.0.10:8655"
FEATURES = ["server.install", "server.status", "server.messages", "server.restart", "server.uninstall"]
# The lab of dana, which runs on the server in the account of alice. The same file is in
# the home folder there too.
LAB = 'import <vmlab.wcl>\nlab "web" {\n  segment "lan" { subnet = "10.5.0.0/24" }\n}\n'


# The folder of dana's lab as the server has it.
MOUNTED = "~/.local/state/vmlab/clients/*/root/home/dana/web"


class Machines:
    def __init__(self, h, lab):
        self.h, self.lab = h, lab

    def sh(self, machine: str, script: str, user: str | None = None, check: bool = True, timeout: float = 120):
        # A login session of the account, as `ssh` or a console would open it.
        words = ["runuser", "-l", user, "-c", script] if user else ["sh", "-c", script]
        return self.h.vmlab("exec", machine, "--", *words, cwd=self.lab, check=check, timeout=timeout)

    def server(self, script: str, user: str | None = None, **kw):
        return self.sh(SERVER, script, user, **kw)

    def client(self, words: str, check: bool = True):
        """`vmlab` in the folder of the lab on the client."""
        return self.sh(CLIENT, f"cd ~/web && vmlab {words}", "dana", check=check)

    def wait_for_status(self, words: str = "status", timeout: float = 90):
        def works():
            result = self.client(words, check=False)
            return result if result.code == 0 else None
        return self.h.wait_until(works, timeout=timeout, interval=2, what="`vmlab status` over the server")


def want(condition: bool, text: str) -> None:
    if not condition:
        raise ScenarioFailed(text)


def prepare(m: Machines) -> None:
    # The network setup in the template is for the MAC address of its build only.
    network = "[Match]\\nName=en*\\n[Network]\\nDHCP=yes\\n"
    for machine, address in ((SERVER, "10.79.0.10"), (CLIENT, "10.79.0.20")):
        m.sh(machine, f"printf '{network}' > /etc/systemd/network/10-lab.network && networkctl reload")
        m.h.wait_until(lambda: address in m.sh(machine, "ip -4 -o address").out, timeout=60,
                       what=f"the address of {machine}")
    for machine in (SERVER, CLIENT):
        for program in ("vmlab", "vmlab-port"):
            path = shutil.which(program)
            want(path is not None, f"{program} is not in this image")
            m.h.vmlab("cp", path, f"{machine}:/usr/local/bin/{program}", cwd=m.lab)
        m.sh(machine, "chown root:root /usr/local/bin/vmlab* && chmod 755 /usr/local/bin/vmlab*")
    m.server("useradd -m -s /bin/bash alice && useradd -m -s /bin/bash bob")
    m.sh(CLIENT, "useradd -m -s /bin/bash dana && useradd -m -s /bin/bash eve")
    for machine, user in ((SERVER, "alice"), (CLIENT, "dana"), (CLIENT, "eve")):
        m.sh(machine, f"mkdir -p ~/web && cat > ~/web/vmlab.wcl <<'END'\n{LAB}END\n", user)


def install(m: Machines) -> None:
    refused = m.server("vmlab server install --yes", check=False)
    want(refused.code != 0 and "fuse3" in refused.text, f"it does not name fuse3: {refused.text}")
    # What the package has, without a download.
    m.h.vmlab("cp", "/usr/bin/fusermount3", f"{SERVER}:/usr/bin/fusermount3", cwd=m.lab)
    m.server("chown root:root /usr/bin/fusermount3 && chmod 4755 /usr/bin/fusermount3")
    refused = m.server("vmlab server install --yes", "alice", check=False)
    want(refused.code != 0 and "root" in refused.text, f"alice may install: {refused.text}")
    # Nobody can answer, and then somebody says no.
    for script in ("vmlab server install", "echo n | script -qec 'vmlab server install' /dev/null"):
        asked = m.server(script, check=False)
        want("/etc/systemd/system/vmlab-port.service" in asked.out, f"it does not say what it will do: {asked.text}")
        left = m.server("ls /usr/local/libexec/vmlab-port; getent passwd vmlab-port", check=False).out
        want(not left.strip(), f"it did something without a yes: {left}")
    first = m.server(f"vmlab server install --yes --address {ADDRESS}").text
    for part in ("/usr/local/libexec/vmlab-port", "/etc/systemd/system/vmlab-port.service",
                 "account vmlab-port", "TCP port 8655", "changes no firewall"):
        want(part in first, f"the installation does not name {part}: {first}")
    before = m.server("systemctl show -p MainPID vmlab-port").out
    again = m.server("vmlab server install --yes").text
    want("in place already" in again, f"a second installation does something: {again}")
    want(m.server("systemctl show -p MainPID vmlab-port").out == before, "it started the service again")
    m.server("systemctl disable vmlab-port")
    m.server("vmlab server install --yes")
    want(m.server("systemctl is-enabled vmlab-port", check=False).out.strip() == "enabled",
         "a second installation does not turn the start with the machine on again")
    want("--address" in m.server("cat /etc/systemd/system/vmlab-port.service").out, "the address is lost")
    account = m.server("ps -o user= -C vmlab-port; stat -c '%U %a' /usr/local/libexec/vmlab-port").out.split()
    want(account == ["vmlab-p+", "root", "755"] or account == ["vmlab-port", "root", "755"],
         f"the service or its program has another owner: {account}")
    m.server("vmlab server allow alice && vmlab server allow bob")


def pair(m: Machines, account: str, user: str) -> None:
    """Pairs `user` of the client machine with `account` of the server."""
    m.server("rm -f ~/pair; setsid vmlab server pair > ~/pair 2>&1 < /dev/null &", account)

    def command():
        lines = m.server(f"cat /home/{account}/pair", check=False).out.splitlines()
        return next((line.strip() for line in lines if line.strip().startswith("vmlab server add ")), None)

    words = m.h.wait_until(command, timeout=60, what=f"the command of {account}'s `vmlab server pair`")
    m.sh(CLIENT, f"{words} --as {account} --name laptop-{user}", user)


def status(m: Machines) -> None:
    pair(m, "alice", "dana")
    pair(m, "bob", "eve")
    # Another shell has another PATH, which must not end the work of the clients.
    link = "XDG_RUNTIME_DIR=/run/user/$(id -u) systemctl --user show -p MainPID vmlab-link"
    before = m.server(link, "alice").out
    m.server("rm -f ~/pair; PATH=$PATH:/opt/other setsid vmlab server pair > ~/pair 2>&1 < /dev/null &", "alice")
    m.h.wait_until(lambda: "vmlab server add" in m.server("cat /home/alice/pair", check=False).out,
                   timeout=60, what="a second pairing of alice")
    want(m.server(link, "alice").out == before, "a pairing from another shell starts the link daemon again")
    m.server("vmlab server pair --cancel", "alice")
    m.client("server use alice")
    m.wait_for_status()
    m.client("up")
    want("vmlab.wcl" in m.sh(CLIENT, "ls -A ~/web", "dana").out.split(), "the folder of the lab is not there")
    want("alice" not in m.sh(CLIENT, "cat ~/web/vmlab.wcl", "dana").out, "the choice is in vmlab.wcl")
    m.wait_for_status()
    for words in ("status", "status -v", "status --json"):
        there = m.server(f"cd {MOUNTED} && vmlab {words}", "alice").out
        here = m.client(words).out
        if "--json" in words:
            there, here = json.loads(there), json.loads(here)
        want(here == there, f"`vmlab {words}` differs: {here!r} here, {there!r} on the server")
    # Two at the same time, and the other account has its own labs.
    both = m.sh(CLIENT, "cd ~/web; vmlab status > ~/1 & vmlab status > ~/2; wait $! && cmp ~/1 ~/2 && cat ~/1", "dana")
    want("web" in both.out, f"two at the same time: {both.text}")
    other = m.sh(CLIENT, "cd ~/web && vmlab --server bob status", "eve").out
    want("not running" in other, f"bob sees a lab of alice: {other}")
    programs = m.sh(CLIENT, "pgrep -u dana -cf __clientd").out.strip()
    want(programs == "1", f"{programs} client programs run")
    update(m, link)


def update(m: Machines, link: str) -> None:
    """A new version of vmlab writes another unit. The link daemon goes on while a lab of a
    client runs (W8), and starts again without one."""
    unit = "~/.config/systemd/user/vmlab-link.service"

    def paired_again() -> tuple[bool, str]:
        m.server(f"cp {unit} ~/unit && sed -i s/RestartSec=10/RestartSec=9/ {unit}", "alice")
        before = m.server(link, "alice").out
        m.server("rm -f ~/pair; setsid vmlab server pair > ~/pair 2>&1 < /dev/null &", "alice")
        m.h.wait_until(lambda: "vmlab server add" in m.server("cat /home/alice/pair", check=False).out,
                       timeout=60, what="a pairing with the new unit")
        m.server(f"vmlab server pair --cancel; cmp {unit} ~/unit", "alice")
        return m.server(link, "alice").out == before, m.server("cat /home/alice/pair").out

    is_same, said = paired_again()
    want(is_same and "still runs as before" in said and "web" in said, f"with a lab: same {is_same}, {said}")
    m.wait_for_status()
    m.client("down")
    is_same, said = paired_again()
    want(not is_same and "still runs" not in said, f"without a lab: same {is_same}, {said}")
    m.wait_for_status()
    m.client("up")


def restart(m: Machines) -> None:
    before = m.server("cat /proc/sys/kernel/random/boot_id").out
    m.h.vmlab("vm", "restart", SERVER, cwd=m.lab, timeout=300)
    m.h.wait_ready(m.lab, SERVER)
    want(m.server("cat /proc/sys/kernel/random/boot_id").out != before, "the server did not restart")
    m.wait_for_status()
    m.h.wait_until(lambda: m.sh(CLIENT, "cd ~/web && vmlab --server bob status", "eve", check=False).code == 0,
                   timeout=60, interval=2, what="the server for bob")
    users = m.server("loginctl list-sessions --no-legend | awk '$3 == \"alice\" || $3 == \"bob\"' | grep -v manager",
                     check=False).out
    want(not users.strip(), f"somebody is logged in: {users}")


def messages(m: Machines) -> None:
    def fails(why: str, *parts: str, words: str = "status"):
        result = m.client(words, check=False)
        want(result.code != 0 and all(part in result.text for part in parts), f"{why}: {result.text}")

    fails("a server that is not known", "not paired", words="--server other status")
    fails("a command without a way to the server", "does not work with a server yet", words="worktree export out")
    alice = "XDG_RUNTIME_DIR=/run/user/$(id -u) systemctl --user"
    m.server(f"{alice} stop vmlab-link", "alice")
    fails("the daemon of the account does not run", "The daemon of your account does not run", "vmlab-link.service")
    m.server(f"{alice} start vmlab-link", "alice")
    m.wait_for_status()
    m.server("systemctl stop vmlab-port")
    fails("the port service does not run", "is not reachable")
    m.server("systemctl start vmlab-port")
    m.wait_for_status()
    m.server("vmlab server remove laptop-dana", "alice")
    fails("a client that was removed", "does not know this machine")


def uninstall(m: Machines) -> None:
    text = m.server("vmlab server uninstall --all --yes").text
    want("disable-linger alice" in text, f"it does not name the accounts: {text}")
    left = m.server("ls -d /usr/local/libexec/vmlab-port /etc/systemd/system/vmlab-port.service "
                    "/var/lib/vmlab-port /run/vmlab-port 2>/dev/null; getent passwd vmlab-port", check=False)
    want(not left.out.strip(), f"something is left: {left.out}")
    m.server("vmlab server uninstall --yes", "alice")
    left = m.server("ls ~/.config/systemd/user/vmlab-*.service 2>/dev/null; pgrep -u alice -f __linkd",
                    "alice", check=False).out
    want(not left.strip(), f"something of alice is left: {left}")
    # The restart of the server has ended the lab, so it can be in this list or not.
    want(m.server("vmlab lab list", "alice").out.strip(), "vmlab does not work there any more")


def run(h):
    try:
        stage_template(h, TEMPLATE)
    except ScenarioFailed as error:
        for feature in FEATURES:
            h.ok(feature, False, str(error))
        return
    with h.lab("server") as lab:
        m = Machines(h, lab)
        h.vmlab("up", cwd=lab, timeout=600)
        h.wait_ready(lab, SERVER, CLIENT)
        prepare(m)
        steps = {
            "server.install": (install, "the port service in its own account, once, with each part named"),
            "server.status": (status, "the output of the server, two at the same time, two accounts"),
            "server.restart": (restart, "the status after a restart of the server with nobody logged in"),
            "server.messages": (messages, "each reason that the server is not there has its message"),
            "server.uninstall": (uninstall, "nothing of the port service and of the units is left"),
        }
        for feature, (step, detail) in steps.items():
            if not h.check(feature, lambda: step(m), detail):
                m.server("journalctl -u vmlab-port -n 40 --no-pager; "
                         "journalctl _COMM=vmlab -n 60 --no-pager", check=False)
                m.sh(CLIENT, "cat /home/dana/.local/state/vmlab/clientd.log", check=False)
