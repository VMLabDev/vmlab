"""One install for the whole machine with the real install.sh
(docs/plans/machine-install/DESIGN.md, sections 1, 9 and 10), in the container of the suite.

The release is made of the programs of this image. It has no signature: the other tests of
install.sh cover that. `mia` and `noa` are members, `leo` is not. Before the install, the template
folder of mia is a link to one of noa, and it has a template of each (V7). The container has no
systemd, so a first command starts each daemon; `daemon_unit` covers the unit.
"""

import functools
import hashlib
import http.server
import os
import pathlib
import shutil
import stat
import tarfile
import threading
import time

from harness import ScenarioFailed

from scenarios.template import ensure_base

FEATURES = ["machine.install", "machine.upgrade.link", "machine.update", "machine.uninstall"]
USERS = ("mia", "noa", "leo")
IMAGE_BIN, AWAY = pathlib.Path("/usr/local/bin"), pathlib.Path("/opt/e2e-programs")
PROGRAMS = ("vmlab", "vmlab-fastpath", "vmlab-port", "vmlab-hv", "vmlab-hv-viewer")
LIB = pathlib.Path("/usr/local/lib/vmlab")
STORE = pathlib.Path("/var/lib/vmlab/templates")
RELEASE = pathlib.Path("/tmp/e2e-release")
ARCHIVE = "/tmp/e2e-machine.tar.zst"
BASE, OWN = "x86_64/e2e-alpine@1.0.0", "x86_64/e2e-alpine@1.0.1"
FOLDER = pathlib.Path("/home/noa/store")
LAB = """import <vmlab.wcl>

lab "of-%s" {
  segment "lan" { subnet = "10.%d.0.0/24" }
  vm "guest" {
    template = "%s"
    cpus = 1
    memory = 512MiB
    nic { segment = "lan" }
  }
}
"""


def want(condition, text: str) -> None:
    if not condition:
        raise ScenarioFailed(text)


class Accounts:
    def __init__(self, h, port: int):
        self.h, self.port, self.version = h, port, ""

    def words(self, user: str, *words: str) -> list[str]:
        # As a login: the groups of now and no variable of this process.
        return ["setpriv", "--reuid", user, "--regid", user, "--init-groups", "env", "-i", f"HOME=/home/{user}",
                f"USER={user}", "PATH=/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin", *words]

    def run(self, user: str, *words: str, **kw):
        kw.setdefault("cwd", pathlib.Path(f"/home/{user}"))
        return self.h.run(self.words(user, *words), **kw)

    def lab(self, user: str, *words: str, **kw):
        return self.run(user, "vmlab", *words, cwd=pathlib.Path(f"/home/{user}/lab"), **kw)

    def installer(self, *words: str, **kw):
        """install.sh as root, without a terminal."""
        env = {"VMLAB_RELEASE_BASE_URL": f"http://127.0.0.1:{self.port}"}
        return self.h.run(["setsid", "-w", "sh", "/e2e-install.sh", *words], env=env, timeout=300, **kw)

    def install(self, *words: str):
        return self.installer("--version", self.version, "--insecure-skip-signature", "--skip-checks", *words)

    def write_lab(self, user: str, net: int, template: str) -> None:
        folder = pathlib.Path(f"/home/{user}/lab")
        folder.mkdir()
        (folder / "vmlab.wcl").write_text(LAB % (user, net, template))
        self.h.run(["chown", "-R", f"{user}:{user}", str(folder)])

    def ready(self, user: str) -> None:
        self.h.wait_until(lambda: self.lab(user, "exec", "guest", "--", "true", check=False).code == 0,
                          timeout=120, interval=1, what=f"the machine of {user}")

    def hypervisor(self, user: str) -> int:
        found = self.h.run(["pgrep", "-u", user, "-f", "vmlab-hv --machine"], check=False).out.split()
        want(len(found) == 1, f"{user} has the machines {found}")
        return int(found[0])

    def stop(self, user: str) -> None:
        self.lab(user, "down", timeout=120)
        self.run(user, "vmlab", "daemon", "stop")


def pack(path: pathlib.Path, *parts: tuple[pathlib.Path, str]) -> None:
    with tarfile.open(path, "w:gz", compresslevel=1) as archive:
        for source, name in parts:
            archive.add(source, name)


def make_release(h) -> str:
    """The files that a release has, from what is in this image."""
    version = h.vmlab("--version").out.split()[1].split("+")[0]
    folder, suffix = RELEASE / f"v{version}", "linux-x86_64"
    folder.mkdir(parents=True)
    for name in ("vmlab", "vmlab-fastpath", "vmlab-port"):
        shutil.copy(IMAGE_BIN / name, folder / f"{name}-{version}-{suffix}")
    bundle = f"vmlab-hv-{version}-{suffix}"
    pack(folder / f"{bundle}.tar.gz", *((IMAGE_BIN / name, f"{bundle}/bin/{name}") for name in ("vmlab-hv", "vmlab-hv-viewer")))
    guest = pathlib.Path("/usr/share/vmlab/guest")
    parts = [(path, path.name) for path in guest.iterdir() if path.name not in ("firmware", "vdisplay-windows")]
    pack(folder / f"vmlab-guest-{version}.tar.gz", *parts, (guest / "firmware/x86_64", "firmware/x86_64"))
    pack(folder / f"vmlab-system-{version}.tar.gz",
         (pathlib.Path("/usr/share/vmlab/e2e/vmlab-daemon.service"), "vmlab-daemon.service"))
    (folder / "provenance.json").write_text("first")
    write_sums(folder)
    return version


def write_sums(folder: pathlib.Path) -> None:
    lines = []
    for path in sorted(folder.iterdir()):
        if path.name != "SHA256SUMS":
            with path.open("rb") as file:
                lines.append(f"{hashlib.file_digest(file, 'sha256').hexdigest()}  {path.name}\n")
    (folder / "SHA256SUMS").write_text("".join(lines))


def before(h, accounts: Accounts) -> None:
    """Two accounts that share a folder by hand, with the vmlab of the image."""
    ensure_base(h)
    h.vmlab("template", "export", BASE, ARCHIVE)
    os.chmod(ARCHIVE, 0o644)
    h.run(["sh", "-c", "getent group kvm > /dev/null || groupadd --system kvm; chown root:kvm /dev/kvm; chmod 660 /dev/kvm"])
    for user in USERS:
        h.run(["useradd", "-m", "-s", "/bin/sh", user])
    h.run(["chmod", "755", "/home/noa"])
    h.run(["usermod", "-aG", "kvm", "mia"])
    accounts.run("noa", "mkdir", "-p", str(FOLDER), "/home/noa/.local/share/vmlab")
    accounts.run("noa", "ln", "-s", str(FOLDER), "/home/noa/.local/share/vmlab/templates")
    accounts.run("noa", "vmlab", "template", "import", ARCHIVE)
    accounts.run("noa", "vmlab", "daemon", "stop")
    accounts.run("noa", "chmod", "-R", "a+rwX", str(FOLDER))
    accounts.run("mia", "mkdir", "-p", "/home/mia/.local/share/vmlab")
    accounts.run("mia", "ln", "-s", str(FOLDER), "/home/mia/.local/share/vmlab/templates")
    # The second template is of mia.
    old, new = (FOLDER / "x86_64/e2e-alpine" / name for name in ("1.0.0", "1.0.1"))
    accounts.run("mia", "cp", "-r", str(old), str(new))
    accounts.run("mia", "sed", "-i", 's/"1.0.0"/"1.0.1"/', str(new / "template.wcl"))
    accounts.write_lab("mia", 91, BASE)
    text = (LAB % ("mia", 91, BASE)).replace("\n}\n", f'\n  vm "second" {{ template = "{OWN}" memory = 512MiB }}\n}}\n')
    pathlib.Path("/home/mia/lab/vmlab.wcl").write_text(text)
    accounts.lab("mia", "up", timeout=300)
    accounts.ready("mia")
    accounts.stop("mia")


def install(h, accounts: Accounts) -> None:
    """The one command, and then a member starts an x86 VM on the fast path without root."""
    said = accounts.install("--user", "mia").text
    want("is installed for the whole machine" in said, said)
    accounts.installer("--user", "noa")
    helper = (LIB / "current/bin/vmlab-fastpath").stat()
    gid = int(h.run(["getent", "group", "vmlab"]).out.split(":")[2])
    want((helper.st_uid, helper.st_gid, stat.S_IMODE(helper.st_mode)) == (0, gid, 0o750), f"the helper is {helper}")
    want("cap_bpf" in h.run(["getcap", str(LIB / "current/bin/vmlab-fastpath")]).out, "the helper has no capabilities")
    for program in ("vmlab", "vmlab-hv"):
        real = (IMAGE_BIN / program).resolve()
        want(real.is_relative_to((LIB / "current").resolve()), f"{program} is {real}")

    template = f"{BASE.rsplit('@', 1)[0]}@1.0.0"
    accounts.run("noa", "rm", "/home/noa/.local/share/vmlab/templates")
    accounts.run("noa", "vmlab", "template", "import", ARCHIVE)
    accounts.write_lab("noa", 92, template)
    tier = accounts.run("noa", "vmlab", "fastpath").out
    want("afxdp" in tier.splitlines()[0], f"the fast path is off: {tier}")
    accounts.lab("noa", "up", timeout=300)
    accounts.ready("noa")
    machine = accounts.hypervisor("noa")
    program = pathlib.Path(f"/proc/{machine}/exe").resolve()
    want(program.is_relative_to((LIB / "current").resolve()), f"the machine runs {program}")
    taps = [fd for fd in pathlib.Path(f"/proc/{machine}/fd").iterdir() if os.readlink(fd) == "/dev/net/tun"]
    want(taps, "the machine of noa has no tap")
    refused = accounts.run("leo", "vmlab", "template", "list", check=False)
    want(refused.code != 0 and "leo is not in the group vmlab" in refused.text, f"leo: {refused}")


def upgrade_link(h, accounts: Accounts) -> None:
    """V7: the folder is a link to one of another account, with a template of each."""
    theirs, mine = (FOLDER / "x86_64/e2e-alpine" / name for name in ("1.0.0", "1.0.1"))

    def facts() -> list:
        return [(str(path), path.lstat().st_uid, path.lstat().st_mode, path.lstat().st_mtime_ns, path.lstat().st_ino)
                for path in [theirs, *sorted(theirs.rglob("*"))]]

    untouched = facts()
    command = " ".join(accounts.words("mia", "vmlab", "account", "upgrade"))
    said = h.pty(command, "y\n", cwd=pathlib.Path("/home/mia"))
    want(said.code == 0, f"the upgrade: {said}")
    want(f"Your templates are in {FOLDER} (1 version" in said.out, f"it does not name the real folder: {said.out}")
    want("it belongs to another account" in said.out, f"it does not name the template of noa: {said.out}")
    want(facts() == untouched, "the template of noa is changed")
    want(mine.is_symlink() and mine.resolve() == STORE / "x86_64/e2e-alpine/1.0.1", f"{mine} is no link")
    want((STORE / "x86_64/e2e-alpine/1.0.1").stat().st_uid == mine.lstat().st_uid, "the moved version has another owner")
    accounts.lab("mia", "up", timeout=300)
    accounts.ready("mia")
    h.wait_until(lambda: accounts.lab("mia", "exec", "second", "--", "true", check=False).code == 0,
                 timeout=120, interval=1, what="the machine on the moved template")


def update(h, accounts: Accounts) -> None:
    """Another build while the labs of two accounts run. Both go on, and change when they want to."""
    accounts.lab("mia", "vm", "stop", "second")
    old = (LIB / "current").resolve()
    machines = {user: accounts.hypervisor(user) for user in ("mia", "noa")}
    accounts.lab("noa", "exec", "guest", "--", "touch", "/root/in-the-snapshot")
    accounts.lab("noa", "snapshot", "create", "before", "--vm", "guest", timeout=120)
    accounts.lab("noa", "exec", "guest", "--", "rm", "/root/in-the-snapshot")
    folder = RELEASE / f"v{accounts.version}"
    (folder / "provenance.json").write_text("second")
    write_sums(folder)
    said = accounts.install("--user", "mia").text
    now = (LIB / "current").resolve()
    want(now != old and old.is_dir(), f"{old} and {now}")
    want("mia, noa" in said and "vmlab daemon stop" in said, f"it does not name the accounts: {said}")
    want({user: accounts.hypervisor(user) for user in machines} == machines, "an update stops a machine")
    for user in machines:
        want(accounts.h.run(["pgrep", "-u", user, "-f", "vmlab __supervisord"]).out.split(), f"no daemon of {user}")
    # The daemon of noa still has the files of its own version.
    accounts.run("noa", str(old / "bin/vmlab"), "vm", "restart", "guest", cwd=pathlib.Path("/home/noa/lab"), timeout=120)
    accounts.run("noa", "vmlab", "daemon", "stop")
    accounts.lab("noa", "up", timeout=300)
    accounts.ready("noa")
    program = pathlib.Path(f"/proc/{accounts.hypervisor('noa')}/exe").resolve()
    want(program.is_relative_to(now), f"the machine of noa runs {program}")
    # The firmware has another path now, and the machine is the same one.
    accounts.lab("noa", "snapshot", "restore", "before", "--vm", "guest", timeout=120)
    accounts.ready("noa")
    accounts.lab("noa", "exec", "guest", "--", "test", "-e", "/root/in-the-snapshot")


def uninstall(h, accounts: Accounts) -> None:
    """Without a yes nothing goes. With it the programs go, and the templates only after their own yes."""
    refused = accounts.installer("--uninstall", check=False)
    # The refused `template list` of leo started a daemon too.
    want(refused.code != 0 and all(user in refused.text for user in USERS), f"it goes on: {refused}")
    want((IMAGE_BIN / "vmlab").exists() and accounts.hypervisor("mia"), "something is gone without a yes")
    for user in USERS:
        accounts.run(user, str(old_program(h, user)) if user == "mia" else "vmlab", "daemon", "stop")
    said = accounts.installer("--uninstall").text
    want(not (IMAGE_BIN / "vmlab").is_symlink() and not (LIB / "current").exists(), f"vmlab is still there: {said}")
    want((STORE / "x86_64/e2e-alpine/1.0.1/disk.qcow2").is_file(), "the shared templates are gone without a yes")
    want(pathlib.Path("/home/mia/lab/.vmlab").is_dir(), "a lab is gone")
    want(h.run(["getent", "group", "vmlab"], check=False).code == 0, "the group is gone before the templates")


def old_program(h, user: str) -> pathlib.Path:
    """The program of the daemon that runs."""
    pid = h.run(["pgrep", "-u", user, "-f", "vmlab __supervisord"]).out.split()[0]
    return pathlib.Path(os.readlink(f"/proc/{pid}/exe"))


def tear_down(h) -> None:
    for user in USERS:
        if h.run(["id", "-u", user], check=False).code == 0:
            uid = h.run(["id", "-u", user]).out.strip()
            h.run(["pkill", "-KILL", "-u", user], check=False)
            time.sleep(0.5)
            h.run(["userdel", "-r", user], check=False)
            h.run(["rm", "-rf", f"/tmp/vmlab-{uid}"])
    h.run(["rm", "-rf", "/var/lib/vmlab", ARCHIVE, str(RELEASE)])
    h.run(["groupdel", "vmlab"], check=False)
    if AWAY.is_dir():
        for name in PROGRAMS:
            shutil.move(AWAY / name, IMAGE_BIN / name)
        AWAY.rmdir()


class Quiet(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *_):
        pass


def run(h):
    handler = functools.partial(Quiet, directory=str(RELEASE))
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    accounts = Accounts(h, server.server_port)
    try:
        accounts.version = make_release(h)
        before(h, accounts)
        # /usr/local/bin is the place of the new one.
        h.vmlab("daemon", "stop", check=False)
        AWAY.mkdir()
        for name in PROGRAMS:
            shutil.move(IMAGE_BIN / name, AWAY / name)
        h.check("machine.install", lambda: install(h, accounts),
                "one command, and a member starts an x86 VM on the fast path without root")
        h.check("machine.upgrade.link", lambda: upgrade_link(h, accounts),
                "the template of the account moves, the one of the other stays, and the lab starts")
        h.check("machine.update", lambda: update(h, accounts), "two running labs go on over an update, and an online snapshot restores after it")
        h.check("machine.uninstall", lambda: uninstall(h, accounts), "the programs go, and templates and labs stay")
    finally:
        server.shutdown()
        tear_down(h)
        for feature in FEATURES:
            if feature not in h.results:
                h.ok(feature, False, "not reached: the scenario stopped before this step")
