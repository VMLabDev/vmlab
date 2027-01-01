"""The daemon of each user as one systemd unit of the machine
(docs/plans/machine-install/DESIGN.md, section 7), in a Debian 13 VM, and the
start without systemd in the container of the suite.

vmlab is laid out by hand as the installer will do it: one folder for the version, and
links to it. The template is copied from `VMLAB_E2E_LEGACY_STORE`, as the
legacy guests are.
"""

import os
import shutil
import subprocess
import tempfile

from harness import ScenarioFailed
from scenarios.legacy import stage_template
from scenarios.server import LAB, SERVER, TEMPLATE, Machines, want

UNIT = "vmlab-daemon.service"
UNIT_FILE = "/usr/share/vmlab/e2e/vmlab-daemon.service"
VERSION = "/usr/local/lib/vmlab/0.0.0-00000000"
MARK = "# Written by `vmlab server`, which replaces it. Unfinished."
IN_VM = ["daemon.unit.boot", "daemon.unit.race", "daemon.unit.stop", "daemon.unit.group", "daemon.unit.takeover"]
# ann and bea are members of the group, carl is not. All three start with the machine.
USERS = ("ann", "bea", "carl")


class Server(Machines):
    def units(self, words: str, user: str, **kw):
        return self.server(f"XDG_RUNTIME_DIR=/run/user/$(id -u) systemctl --user {words}", user, **kw)

    def supervisors(self, user: str) -> list[str]:
        return self.server(f"pgrep -u {user} -f '[_]_supervisord'", check=False).out.split()

    def one(self, user: str) -> str:
        """The only supervisor of `user`, in a scope of its own. Those that lost a race take a
        moment to end."""
        def found():
            pids = self.supervisors(user)
            return pids if len(pids) == 1 else None
        found = self.h.wait_until(found, timeout=30, what=f"one daemon of {user}")
        group = self.server(f"cat /proc/{found[0]}/cgroup").out.strip()
        want(group.endswith(".scope") and UNIT not in group, f"the daemon of {user} is in {group}")
        return found[0]


def prepare(m: Server) -> None:
    m.server(f"mkdir -p {VERSION}/bin /usr/local/lib/systemd/user")
    for program in ("vmlab", "vmlab-port"):
        m.h.vmlab("cp", shutil.which(program), f"{SERVER}:{VERSION}/bin/{program}", cwd=m.lab)
    m.h.vmlab("cp", UNIT_FILE, f"{SERVER}:/usr/local/lib/systemd/user/{UNIT}", cwd=m.lab)
    m.h.vmlab("cp", "/usr/bin/fusermount3", f"{SERVER}:/usr/bin/fusermount3", cwd=m.lab)
    m.server("chown root:root /usr/bin/fusermount3 && chmod 4755 /usr/bin/fusermount3\n"
             f"chown -R root:root /usr/local/lib/vmlab /usr/local/lib/systemd && chmod 755 {VERSION}/bin/*\n"
             f"chmod 644 /usr/local/lib/systemd/user/{UNIT}\n"
             f"ln -s {VERSION.rsplit('/', 1)[1]} /usr/local/lib/vmlab/current\n"
             "ln -s /usr/local/lib/vmlab/current/bin/vmlab /usr/local/bin/vmlab\n"
             "groupadd --system vmlab\n"
             f"systemctl --global enable {UNIT}")
    m.server(f"XDG_RUNTIME_DIR=/run systemd-analyze verify --user /usr/local/lib/systemd/user/{UNIT}")
    for user in USERS:
        m.server(f"useradd -m -s /bin/bash {user} && loginctl enable-linger {user}")
        m.server(f"mkdir -p ~/web && cat > ~/web/vmlab.wcl <<'END'\n{LAB.replace('web', 'web-' + user, 1)}END\n", user)
    m.server("usermod -aG vmlab ann && usermod -aG vmlab bea")


def boot(m: Server) -> None:
    """A1, A2, A3 and A10: nobody logs in after the start of the machine."""
    m.h.vmlab("vm", "restart", SERVER, cwd=m.lab, timeout=300)
    m.h.wait_ready(m.lab, SERVER)
    pids = {user: m.one(user) for user in ("ann", "bea")}
    sessions = m.server("loginctl list-sessions --no-legend | grep -v manager", check=False).out
    want(not any(user in sessions for user in USERS), f"somebody is logged in: {sessions}")
    m.h.wait_until(lambda: "active" == m.units("is-active default.target", "carl", check=False).out.strip(),
                   timeout=60, what="the systemd of carl")
    want(not m.supervisors("carl"), "an account outside of the group has a daemon")
    for user, pid in pids.items():
        owner = m.server(f"stat -c %U /proc/{pid}").out.strip()
        want(owner == user, f"the daemon of {user} runs as {owner}")
        said = m.server("vmlab daemon status", user).out
        want("started by its systemd unit" in said and "starts with the machine: yes" in said, said)
        want(m.one(user) == pid, f"a look at the daemon of {user} started another one")
    said = m.server("vmlab daemon status", "carl").out
    want("not running" in said and "carl is not in it" in said, said)
    said = m.server("vmlab doctor", "ann", check=False).out
    want("note: vmlabd runs, started by its systemd unit" in said
         and "note: vmlabd starts with the machine: yes" in said, said)
    # It works for carl too, with the first command.
    m.server("vmlab daemon start", "carl")
    m.one("carl")
    said = m.server("vmlab daemon status", "carl").out
    want("started by a command" in said, said)


def race(m: Server) -> None:
    """A4: 20 first commands and the unit at the same moment. Half of the commands have the
    variable of a session, and half have none, as in a shell of `su` or `sudo`."""
    script = f"""
vmlab daemon stop > /dev/null
run=/run/user/$(id -u)
XDG_RUNTIME_DIR=$run systemctl --user restart {UNIT} & pids=$!
for i in $(seq 10); do
  XDG_RUNTIME_DIR=$run vmlab daemon start > /dev/null & pids="$pids $!"
  env -u XDG_RUNTIME_DIR -u DBUS_SESSION_BUS_ADDRESS vmlab daemon start > /dev/null & pids="$pids $!"
done
failed=0; for pid in $pids; do wait $pid || failed=$((failed + 1)); done
echo failed $failed"""
    for _ in range(3):
        said = m.server(script, "ann").out
        want("failed 0" in said, f"not all of them succeed: {said}")
        m.one("ann")


def stop(m: Server) -> None:
    """A5: the unit stops, starts and is replaced while a lab runs."""
    before = m.one("ann")
    # The starts of the race count for the limit of systemd, 5 in 10 seconds.
    m.units(f"reset-failed {UNIT}", "ann")
    m.server("cd ~/web && vmlab up", "ann")
    lab = m.server("pgrep -u ann -f '[_]_labd'").out
    for words in (f"stop {UNIT}", f"start {UNIT}", f"restart {UNIT}", "daemon-reload"):
        m.units(words, "ann")
    want(m.one("ann") == before, "the supervisor is another one")
    want(m.server("pgrep -u ann -f '[_]_labd'").out == lab, "the daemon of the lab is another one")
    want("web-ann" in m.server("vmlab daemon status", "ann").out, "the lab is not there")
    m.server("systemctl restart user@$(id -u ann).service")
    after = m.one("ann")
    want(after != before, "a restart of the systemd of the account leaves the supervisor")
    m.server("cd ~/web && vmlab down", "ann", check=False)


def group(m: Server) -> None:
    """A6: a new member, whose systemd is older than that."""
    gid = m.server("getent group vmlab | cut -d: -f3").out.strip()

    def groups() -> list[str]:
        return m.server(f"grep ^Groups: /proc/{m.one('carl')}/status").out.split()[1:]

    m.server("vmlab daemon stop", "carl")
    m.server("usermod -aG vmlab carl")
    m.units(f"restart {UNIT}", "carl")
    want(not m.supervisors("carl"), "the unit starts before the systemd of the account knows the group")
    # A terminal of a desktop can be a child of the systemd of the account. A new login is not.
    m.server("XDG_RUNTIME_DIR=/run/user/$(id -u) systemd-run --user --quiet vmlab daemon start", "carl")
    want(gid not in groups(), "a child of the old systemd has the group")
    m.server("vmlab daemon stop && vmlab daemon start", "carl")
    want(gid in groups(), "a daemon from a new login does not have the group")
    m.server("vmlab daemon stop", "carl")
    m.server("systemctl restart user@$(id -u carl).service")
    want(gid in groups(), "the daemon does not have the group after the steps")
    said = m.server("vmlab daemon status", "carl").out
    want("started by its systemd unit" in said and "starts with the machine: yes" in said, said)


def pair(m: Server, user: str) -> str:
    m.server("rm -f ~/pair; setsid vmlab server pair > ~/pair 2>&1 < /dev/null &", user)
    m.h.wait_until(lambda: "vmlab server add" in m.server(f"cat /home/{user}/pair", check=False).out,
                   timeout=60, what=f"a pairing of {user}")
    m.server("vmlab server pair --cancel", user)
    return m.server(f"cat /home/{user}/pair").out


def takeover(m: Server) -> None:
    """A7 and L6: the two units of an older vmlab, and a unit of the user."""
    m.server("vmlab server install --yes --address 10.78.0.2:8655 && vmlab server allow bea && vmlab server allow ann")
    folder = "~/.config/systemd/user"
    m.server(f"""mkdir -p {folder} ~/old ~/big
cp /usr/local/bin/vmlab ~/old/vmlab
for unit in link daemon; do
  start="daemon start"; [ $unit = daemon ] || start=__linkd
  kind="Type=oneshot\\nRemainAfterExit=yes"; [ $unit = daemon ] || kind="Restart=always\\nRestartSec=10"
  printf '%s\\n[Unit]\\nDescription=old\\n\\n[Service]\\n%b\\nExecStart="%s" %s\\nEnvironment="PATH=%s"\\nEnvironment="VMLAB_WORK_DIR=%s"\\nEnvironment="XDG_DATA_HOME=%s"\\n\\n[Install]\\nWantedBy=default.target\\n' \\
    '{MARK}' "$kind" ~/old/vmlab "$start" "$HOME/old:/usr/local/bin:/usr/bin:/bin" ~/big ~/.local/share > {folder}/vmlab-$unit.service
done""", "bea")
    m.units("daemon-reload", "bea")
    m.units("enable vmlab-link.service vmlab-daemon.service", "bea")
    before = m.one("bea")
    said = pair(m, "bea")
    left = m.server(f"cd {folder} && find . -type f -o -type l | sort", "bea").out.split()
    want(left == ["./default.target.wants/vmlab-link.service", f"./{UNIT}.d/account.conf", "./vmlab-link.service"],
         f"{left}: {said}")
    drop_in = m.server(f"cat {folder}/{UNIT}.d/account.conf", "bea").out
    want("VMLAB_WORK_DIR=/home/bea/big" in drop_in and "PATH=/home/bea/old:" in drop_in
         and "XDG_DATA_HOME" not in drop_in, drop_in)
    link = m.server(f"cat {folder}/vmlab-link.service", "bea").out
    want('ExecStart="/usr/local/bin/vmlab" __linkd' in link, link)
    shown = m.units(f"show -p FragmentPath -p Environment -p UnitFileState {UNIT}", "bea").out
    want(f"/usr/local/lib/systemd/user/{UNIT}" in shown and "VMLAB_WORK_DIR=/home/bea/big" in shown
         and "UnitFileState=enabled" in shown, shown)
    want(m.one("bea") == before, "the change of the unit stops the daemon")
    pair(m, "bea")
    want(m.server(f"cat {folder}/{UNIT}.d/account.conf", "bea").out == drop_in, "a second pairing changes the drop-in")
    m.server("vmlab daemon stop", "bea")
    pair(m, "bea")
    environment = m.server(f"tr '\\0' '\\n' < /proc/{m.one('bea')}/environ").out
    want("VMLAB_WORK_DIR=/home/bea/big" in environment, environment)
    want("started by its systemd unit" in m.server("vmlab daemon status", "bea").out, "a pairing starts it in another way")
    # A unit that ann wrote.
    m.server(f"mkdir -p {folder} && printf '[Service]\\nExecStart=/bin/true\\n' > {folder}/{UNIT}", "ann")
    said = pair(m, "ann")
    want("vmlab did not write it" in said and "ExecStart=/bin/true" in m.server(f"cat {folder}/{UNIT}", "ann").out, said)
    m.units("is-active vmlab-link.service", "ann")
    said = m.server("vmlab daemon status", "ann").out
    want("starts with the machine: not known" in said, said)
    # Taken back: only the unit of the machine is left.
    said = m.server("vmlab server uninstall --yes", "bea").out
    left = m.server(f"find {folder} -type f -o -type l", "bea", check=False).out
    want(not left.strip() and "The unit of this machine still starts" in said, f"{left}: {said}")
    want("starts with the machine: yes" in m.server("vmlab daemon status", "bea").out, "the unit of the machine is off")


def without_systemd() -> None:
    """A8, in the container of the suite, which has no systemd."""
    want(not os.path.isdir("/run/systemd/system"), "systemd runs here")
    with tempfile.TemporaryDirectory() as folder:
        env = {**os.environ, "HOME": folder, "XDG_RUNTIME_DIR": f"{folder}/run"}
        os.mkdir(env["XDG_RUNTIME_DIR"])
        vmlab = lambda *words: subprocess.run(["vmlab", *words], env=env, capture_output=True, text=True, timeout=90)
        try:
            first = [subprocess.Popen(["vmlab", "daemon", "start"], env=env, stdout=subprocess.PIPE,
                                      stderr=subprocess.STDOUT, text=True) for _ in range(20)]
            said = [process.communicate(timeout=90)[0] for process in first]
            want(all(process.returncode == 0 for process in first), f"not all of them succeed: {said}")
            mine = f"XDG_RUNTIME_DIR={env['XDG_RUNTIME_DIR']}".encode()
            found = [pid for pid in filter(str.isdigit, os.listdir("/proc")) if is_supervisor(pid, mine)]
            want(len(found) == 1, f"{len(found)} supervisors run")
            said = vmlab("daemon", "status").stdout
            want("started by a command" in said and "systemd does not run here" in said, said)
        finally:
            vmlab("daemon", "stop")


def is_supervisor(pid: str, variable: bytes) -> bool:
    try:
        with open(f"/proc/{pid}/cmdline", "rb") as words, open(f"/proc/{pid}/environ", "rb") as environment:
            return b"__supervisord" in words.read().split(b"\0") and variable in environment.read().split(b"\0")
    except OSError:
        return False


def run(h):
    h.check("daemon.unit.none", without_systemd, "20 first commands give one daemon, which says how it started")
    try:
        stage_template(h, TEMPLATE)
    except ScenarioFailed as error:
        for feature in IN_VM:
            h.ok(feature, False, str(error))
        return
    with h.lab("daemon-unit") as lab:
        m = Server(h, lab)
        h.vmlab("up", cwd=lab, timeout=600)
        h.wait_ready(lab, SERVER)
        prepare(m)
        steps = {
            "daemon.unit.boot": (boot, "two members have one daemon each with nobody logged in, and a third account has none"),
            "daemon.unit.race": (race, "the unit and 20 first commands give one daemon, and all succeed"),
            "daemon.unit.stop": (stop, "the daemon and the lab are the same after a stop and a restart of the unit"),
            "daemon.unit.group": (group, "the printed steps give the daemon of a new member the group"),
            "daemon.unit.takeover": (takeover, "`server pair` turns to the unit of the machine and keeps what the user set"),
        }
        for feature, (step, detail) in steps.items():
            if not h.check(feature, lambda: step(m), detail):
                m.server("journalctl -b -n 80 --no-pager _COMM=vmlab + _COMM=systemd", check=False)
