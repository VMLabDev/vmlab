"""One template store for the members of a group (sections 3 and 4 of
`docs/plans/machine-install/DESIGN.md`).

`anna` and `ben` are members, `carl` is not, and `dora` becomes one while her
daemon runs. Anna has the umask 077 and ben 022, and they change places
halfway. The store is the real one, /var/lib/vmlab/templates, so this
scenario makes it after the other scenarios have run and removes it at its end.
"""

import contextlib
import grp
import http.server
import json
import os
import pathlib
import shutil
import signal
import stat
import subprocess
import threading
import time
import urllib.error
import urllib.request

from harness import E2E, WORK, ScenarioFailed
from scenarios.template import ensure_base

FEATURES = ["template.shared.modes", "template.shared.together", "template.shared.break",
            "template.shared.private", "template.shared.refused", "template.shared.lab",
            "template.shared.link", "template.shared.backing", "template.shared.script",
            "template.shared.uses", "template.shared.uses.kept"]
GROUP = "vmlab"
STORE = pathlib.Path("/var/lib/vmlab/templates")
USERS = ["anna", "ben", "carl", "dora", "emil"]
BASE = "x86_64/e2e-alpine@1.0.0"
REPO = "e2e/store-accounts"
ARCHIVE = "/tmp/store-accounts.tar.zst"
LAB = """import <vmlab.wcl>

lab "e2e-shared-store" {
  vm "one" { template = "x86_64/e2e-variants" }
}
"""
NEXT = "x86_64/e2e-alpine@1.0.1"
VARIANTS = "x86_64/e2e-variants@1.0.0"
USES_LAB = """import <vmlab.wcl>

lab "hidden-name" {
  vm "guest-a" { template = "x86_64/e2e-alpine@1.0.0" }
  vm "guest-b" { template = "x86_64/e2e-variants@1.0.0" }
}
"""


def want(condition, text: str) -> None:
    if not condition:
        raise ScenarioFailed(text)


class SlowRegistry(http.server.ThreadingHTTPServer):
    """The registry on port 5000 again, which stops in the middle of a large
    blob until `go` is set."""

    daemon_threads = True

    def __init__(self):
        self.go, self.waiting = threading.Event(), threading.Event()
        super().__init__(("127.0.0.1", 5001), Forward)
        threading.Thread(target=self.serve_forever, daemon=True).start()


class Forward(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        ask = urllib.request.Request(f"http://127.0.0.1:5000{self.path}",
                                     headers={"Accept": self.headers.get("Accept", "*/*")})
        try:
            answer = urllib.request.urlopen(ask)
        except urllib.error.HTTPError as error:
            answer = error
        body = answer.read()
        self.send_response(answer.status)
        for name in ("Content-Type", "Docker-Content-Digest"):
            if answer.headers.get(name):
                self.send_header(name, answer.headers[name])
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        with contextlib.suppress(OSError):
            half = len(body) // 2 if len(body) > 1 << 20 else len(body)
            self.wfile.write(body[:half])
            if half < len(body):
                self.wfile.flush()
                self.server.waiting.set()
                self.server.go.wait(300)
                self.wfile.write(body[half:])

    do_HEAD = do_GET


class Members:
    def __init__(self, h):
        self.h = h
        self.umask = {user: "022" for user in USERS}

    def words(self, user: str, *words: str) -> list[str]:
        return ["setpriv", "--reuid", user, "--regid", user, "--init-groups", "env", "-u", "XDG_RUNTIME_DIR",
                "-u", "XDG_DATA_HOME", f"HOME=/home/{user}",
                "sh", "-c", f'umask {self.umask[user]}; exec "$@"', "sh", *words]

    def run(self, user: str, *words: str, **kw):
        kw.setdefault("cwd", pathlib.Path(f"/home/{user}"))
        return self.h.run(self.words(user, *words), **kw)

    def vmlab(self, user: str, *words: str, **kw):
        return self.run(user, "vmlab", *words, **kw)

    def start(self, user: str, *words: str, cwd: str | None = None) -> subprocess.Popen:
        return self.h.background(self.words(user, "vmlab", *words), cwd=pathlib.Path(cwd or f"/home/{user}"))

    def set_umask(self, user: str, umask: str) -> None:
        """The daemon of the user writes the store, so it starts again."""
        self.vmlab(user, "daemon", "stop", check=False)
        self.umask[user] = umask

    def rows(self, user: str) -> list[dict]:
        return json.loads(self.vmlab(user, "template", "list", "--json").out)

    def refs(self, user: str) -> list[str]:
        return [row["ref"] for row in self.rows(user)]

    def daemon(self, user: str) -> int:
        found = self.h.run(["pgrep", "-u", user, "-f", "vmlab __supervisord"], check=False).out.split()
        want(len(found) == 1, f"{user} has the supervisors {found}")
        return int(found[0])


def check_modes(what: str, owners: set[str] | None = None) -> None:
    """M1: each folder 2770, each file 0440, the lock 0660, all of the group."""
    gid = grp.getgrnam(GROUP).gr_gid
    seen = set()
    for folder, _, files in os.walk(STORE):
        for path in [folder, *(os.path.join(folder, name) for name in files)]:
            found = os.lstat(path)
            mode = 0o2770 if stat.S_ISDIR(found.st_mode) else 0o660 if path.endswith("/.lock") else 0o440
            want(found.st_gid == gid and stat.S_IMODE(found.st_mode) == mode,
                 f"{what}: {path} has the group {found.st_gid} and the mode {stat.S_IMODE(found.st_mode):04o}")
            if path.endswith(("disk.qcow2", "template.wcl")):
                seen.add(found.st_uid)
    if owners is not None:
        import pwd
        names = {pwd.getpwuid(uid).pw_name for uid in seen}
        want(names == owners, f"{what}: the files are of {names}, not of {owners}")


def in_progress() -> list[pathlib.Path]:
    return [*STORE.glob(".staging-*"), *STORE.glob(".oci-pull/op-*"), *STORE.glob("*/*/.next-*"), *STORE.glob("*/*/.old-*")]


def make_store(h) -> None:
    """As the installer will do it."""
    h.run(["install", "-d", "-o", "root", "-g", "root", "-m", "755", str(STORE.parent)])
    h.run(["install", "-d", "-o", "root", "-g", GROUP, "-m", "2770", str(STORE)])


def run(h):
    members = Members(h)
    try:
        ensure_base(h)
        h.vmlab("template", "export", BASE, ARCHIVE)
        os.chmod(ARCHIVE, 0o644)
        h.vmlab("template", "push", BASE, f"localhost:5000/{REPO}", timeout=900)
        h.run(["groupadd", "--system", GROUP])
        for user in USERS:
            h.run(["useradd", "-m", "-s", "/bin/sh", user])
        for user in ("anna", "ben", "emil"):
            h.run(["usermod", "-aG", GROUP, user])
        # In the step of anna without a store of the machine.
        members.umask["anna"] = "077"
        h.check("template.shared.private", lambda: private(h, members))
        h.check("template.shared.modes", lambda: modes(h, members))
        h.check("template.shared.together", lambda: together(h, members))
        h.check("template.shared.break", lambda: a_break(h, members))
        h.check("template.shared.lab", lambda: a_lab(h, members))
        with Attack(h, members) as attack:
            h.check("template.shared.link", lambda: a_link(h, members, attack))
            h.check("template.shared.backing", lambda: a_backing_file(h, members, attack))
            h.check("template.shared.script", lambda: a_script(h, members, attack))
        h.check("template.shared.uses", lambda: uses(h, members))
        h.check("template.shared.uses.kept", lambda: uses_kept(h, members))
        h.check("template.shared.refused", lambda: refused(h, members))
    finally:
        tear_down(h, members)
        for feature in FEATURES:
            if feature not in h.results:
                h.ok(feature, False, "not reached: the scenario stopped before this step")


def private(h, members) -> None:
    """Without a store of the machine all is as before. With one, the
    template of the account stays in use beside it and is marked (S3)."""
    members.vmlab("anna", "template", "import", ARCHIVE)
    own = pathlib.Path("/home/anna/.local/share/vmlab/templates/x86_64/e2e-alpine/1.0.0/disk.qcow2")
    want(own.is_file() and stat.S_IMODE(own.stat().st_mode) != 0o440, f"{own} is not as before")
    want(all("private" not in row for row in members.rows("anna")), "a store of one account marks nothing")

    make_store(h)
    [row] = members.rows("anna")
    want(row["ref"] == BASE and row["private"] is True, f"anna's own template is not marked: {row}")
    want("private" in members.vmlab("anna", "template", "list").out, "`template list` does not mark it")
    want(members.refs("ben") == [], "ben sees the private template of anna")
    doctor = members.vmlab("anna", "doctor", check=False).out
    want(f"ok: template store {STORE} (the store of this machine" in doctor, f"doctor names no store: {doctor}")
    members.vmlab("anna", "template", "rm", BASE)
    want(members.refs("anna") == [], "the private template stays after its removal")


def modes(h, members) -> None:
    """Import, pull, build, variants and metadata, each with both umasks, and
    each thing that one member makes is read and removed by the other."""
    for first, second in (("anna", "ben"), ("ben", "anna")):
        for what in (["template", "import", ARCHIVE], ["template", "pull", f"localhost:5000/{REPO}:1.0.0"]):
            members.vmlab(first, *what, timeout=900)
            check_modes(f"{what[1]} by {first} with {members.umask[first]}", {first})
            members.vmlab(second, "template", "export", BASE, f"/home/{second}/read.tar.zst")
            members.run(second, "rm", "-f", f"/home/{second}/read.tar.zst")
            members.vmlab(second, "template", "rm", BASE)
            want(not (STORE / "x86_64").exists(), f"{second} did not remove all of the template of {first}")
    members.vmlab("ben", "template", "import", ARCHIVE)
    for user in ("anna", "ben"):
        shutil.copytree(E2E / "templates" / "variants", f"/home/{user}/variants")
        h.run(["chown", "-R", f"{user}:{user}", f"/home/{user}/variants"])
    # The base and two variants, each of which writes the metadata again.
    members.vmlab("anna", "template", "build", "--version", "1.0.0", cwd=pathlib.Path("/home/anna/variants"), timeout=1200)
    check_modes("a build by anna with 077", {"anna", "ben"})


def together(h, members) -> None:
    """Two pulls of one version, and a removal during a build on it."""
    members.set_umask("anna", "022")
    members.set_umask("ben", "077")
    reference = f"localhost:5000/{REPO}:1.0.0"
    members.vmlab("anna", "template", "rm", BASE, "--force")
    pulls = [members.start(user, "template", "pull", reference) for user in ("anna", "ben")]
    codes = [pull.wait(timeout=900) for pull in pulls]
    want(codes == [0, 0], f"two pulls at once end with {codes}")
    for user in ("anna", "ben"):
        want(members.refs(user).count(BASE) == 1, f"{user} does not see the one version")
    want(in_progress() == [], f"the pulls left {in_progress()}")
    check_modes("two pulls at once")

    # Ben builds a variant of anna's version again: a folder of hers goes, and
    # one of his comes, and the metadata is his.
    variant = "x86_64/e2e-variants@1.0.0"
    before = (STORE / "x86_64/e2e-variants/1.0.0/variants/extra/disk.qcow2").stat().st_uid
    build = members.start("ben", "template", "build", "e2e-variants", "--variant", "extra", cwd="/home/ben/variants")
    h.wait_until(lambda: "e2e-variants" in members.vmlab("ben", "template", "status", check=False).out
                 and list(pathlib.Path("/home/ben/.local/share/vmlab/cache/builds").glob("*/vmlab.wcl")),
                 timeout=120, interval=0.5, what="the build of ben to start its machine")
    removal = members.vmlab("anna", "template", "rm", variant, "--force", check=False)
    want(removal.code != 0 and "in use by a variant build" in removal.text, f"anna removes it: {removal}")
    want(build.wait(timeout=900) == 0, "the build of ben failed")
    check_modes("a variant by ben with 077")
    after = (STORE / "x86_64/e2e-variants/1.0.0/variants/extra/disk.qcow2").stat().st_uid
    want(before != after, "the variant is not the one of ben")


def a_break(h, members) -> None:
    """A pull of anna is killed halfway: nobody sees a template of it, and the
    daemon of ben removes the rest, but not while the pull still runs."""
    members.set_umask("anna", "077")
    members.vmlab("ben", "template", "rm", BASE, "--force")
    registry = SlowRegistry()
    try:
        pull = members.start("anna", "template", "pull", f"127.0.0.1:5001/{REPO}:1.0.0")
        h.wait_until(registry.waiting.is_set, timeout=120, interval=0.2, what="the pull to be halfway")
        [work] = in_progress()
        folders = [work, *(path for path in work.rglob("*") if path.is_dir())]
        wrong = [str(path) for path in folders if stat.S_IMODE(path.stat().st_mode) != 0o2770]
        want(len(folders) > 1 and not wrong, f"{wrong} of {len(folders)} folders are closed to the group")
        want(BASE not in members.refs("ben"), "ben sees half a template")

        members.vmlab("ben", "daemon", "stop")
        members.vmlab("ben", "daemon", "start")
        want(work.exists(), "the daemon of ben removed a pull that runs")
        os.kill(members.daemon("anna"), signal.SIGKILL)
        pull.wait(timeout=60)
        # What a break between making a folder and opening it to the group
        # leaves, and a link to the home of ben, which the sweep must not follow.
        members.run("anna", "mkdir", "-m", "700", str(STORE / ".staging-closed"))
        members.run("anna", "mkdir", "-m", "2770", str(STORE / ".staging-deep"))
        members.run("anna", "mkdir", "-m", "700", str(STORE / ".staging-deep/closed"))
        members.run("anna", "ln", "-s", "/home/ben", str(STORE / ".staging-deep/home"))
        members.run("anna", "ln", "-s", "/home/ben", str(STORE / ".staging-link"))
        home = [os.stat("/home/ben").st_mode, sorted(os.listdir("/home/ben"))]
        members.vmlab("ben", "daemon", "stop")
        members.vmlab("ben", "daemon", "start")
        h.wait_until(lambda: not work.exists(), timeout=20, what="the daemon of ben to remove the rest")
        h.wait_until(lambda: not list(STORE.glob(".staging-[cd]*")), timeout=20, what="the daemon of ben to remove the closed folders")
        want([os.stat("/home/ben").st_mode, sorted(os.listdir("/home/ben"))] == home, "the sweep followed a link into the home of ben")
        (STORE / ".staging-link").unlink()

        # The same link in place of the folder for pulls.
        members.run("ben", "mkdir", "/home/ben/op-notes")
        members.run("ben", "touch", "/home/ben/op-notes/note")
        members.run("anna", "mv", str(STORE / ".oci-pull"), str(STORE / "away"))
        members.run("anna", "ln", "-s", "/home/ben", str(STORE / ".oci-pull"))
        members.run("anna", "mkdir", "-m", "2770", str(STORE / ".staging-last"))
        members.vmlab("ben", "daemon", "stop")
        members.vmlab("ben", "daemon", "start")
        h.wait_until(lambda: not (STORE / ".staging-last").exists(), timeout=20, what="the sweep of the daemon of ben")
        pulled = members.vmlab("ben", "template", "pull", f"localhost:5000/{REPO}:1.0.0", check=False, timeout=900)
        want(pulled.code != 0, "ben pulls through a link of anna")
        want(pathlib.Path("/home/ben/op-notes/note").is_file(), "the sweep deleted a folder in the home of ben")
        members.run("anna", "rm", str(STORE / ".oci-pull"))
        members.run("anna", "mv", str(STORE / "away"), str(STORE / ".oci-pull"))
    finally:
        registry.go.set()
        registry.shutdown()

    # The break of a replacement: the version of anna set aside.
    members.vmlab("anna", "template", "pull", f"localhost:5000/{REPO}:1.0.0", timeout=900)
    version = STORE / "x86_64/e2e-alpine/1.0.0"
    version.rename(version.with_name(".old-1.0.0"))
    want(BASE in members.refs("ben"), "ben does not get the version back")
    want(in_progress() == [], f"{in_progress()} stays")
    check_modes("after the breaks")


def a_lab(h, members) -> None:
    """Anna runs a machine on files that belong to ben and that she may only read."""
    lab = pathlib.Path("/home/anna/lab")
    lab.mkdir()
    (lab / "vmlab.wcl").write_text(LAB)
    h.run(["chown", "-R", "anna:anna", str(lab)])
    try:
        members.vmlab("anna", "up", cwd=lab, timeout=600)
        h.wait_until(lambda: members.vmlab("anna", "exec", "one", "--", "true", cwd=lab, check=False).code == 0,
                     timeout=300, interval=2, what="the machine on the shared template")
        check_modes("a lab of anna")
    finally:
        members.vmlab("anna", "destroy", cwd=lab, check=False, timeout=300)


class Attack:
    """Anna changes the files of a template by hand, and ben has a lab on it
    and a private file."""

    version = STORE / "x86_64/e2e-variants/1.0.0"
    lab = pathlib.Path("/home/ben/lab")
    secret = pathlib.Path("/home/ben/secret")
    clone = lab / ".vmlab/vms/one"

    def __init__(self, h, members):
        self.h, self.members = h, members

    def __enter__(self):
        self.lab.mkdir()
        (self.lab / "vmlab.wcl").write_text(LAB)
        self.h.run(["chown", "-R", "ben:ben", str(self.lab)])
        self.members.run("ben", "sh", "-c", f"umask 077; head -c 1M /dev/urandom > {self.secret}")
        return self

    def __exit__(self, *_):
        self.ben("destroy", check=False, timeout=300)

    def ben(self, *words: str, **kw):
        return self.members.vmlab("ben", *words, cwd=self.lab, **kw)

    def anna(self, script: str) -> None:
        self.members.run("anna", "sh", "-ec", script)

    def refused(self, said: str, what: str, *words: str) -> None:
        answer = self.ben(*(words or ("up",)), check=False, timeout=600)
        # A report with a place in the lab file wraps its lines.
        text = " ".join(answer.text.replace("\u2502", " ").split())
        want(answer.code != 0 and said in text, f"{what}: {answer}")

    def no_clone(self, what: str) -> None:
        disks = list(self.clone.glob("*.qcow2"))
        want(disks == [], f"{what}: {disks} was made")

    def runs(self) -> None:
        self.ben("up", timeout=600)
        self.h.wait_until(lambda: self.ben("exec", "one", "--", "true", check=False).code == 0,
                          timeout=300, interval=2, what="the machine of ben")

    @contextlib.contextmanager
    def instead(self, name: str, make: str):
        """`make` puts something in place of `name` of the version."""
        path = pathlib.Path(os.path.normpath(self.version / name))
        self.anna(f"mv {path} /var/lib/vmlab/templates/kept")
        try:
            self.anna(make.format(path=path))
            yield
        finally:
            self.anna(f"rm -f {path}; mv /var/lib/vmlab/templates/kept {path}")


def a_link(h, members, attack) -> None:
    """T1."""
    for name in ("disk.qcow2", "template.wcl", "variants/standard/disk.qcow2"):
        with attack.instead(name, f"ln -s {attack.secret} {{path}}"):
            attack.refused("is a link or behind one", name)
            attack.no_clone(name)
            attack.refused("is a link or behind one", f"export with {name}",
                           "template", "export", "x86_64/e2e-variants@1.0.0", "/home/ben/stolen.tar.zst")
    for name in ("variants/standard", "variants", "."):
        name = str((attack.version / name).relative_to(attack.version.parent))
        with attack.instead(f"../{name}", f"ln -s {STORE}/kept {{path}}"):
            attack.refused("is a link or behind one", name)
            attack.no_clone(name)
    # Files that nobody checks for a link unless they are there.
    for name in ("OVMF_VARS.fd", "bootsplash.jpg"):
        path = attack.version / name
        attack.anna(f"ln -s {attack.secret} {path}")
        try:
            attack.refused("is a link or behind one", name)
        finally:
            attack.anna(f"rm {path}")


def a_backing_file(h, members, attack) -> None:
    """T2."""
    disk, said = "variants/standard/disk.qcow2", "must have the backing file ../../disk.qcow2"
    evil = f"qemu-img create -q -u -f qcow2 -b {attack.secret} -F raw {{path}} 10G && chmod 440 {{path}}"
    def with_tool(tool: str) -> None:
        # The daemon makes the clone, so it starts again with the tool.
        attack.ben("down", check=False, timeout=300)
        attack.ben("daemon", "stop")
        members.run("ben", "env", f"VMLAB_IMAGE_TOOL={tool}", "vmlab", "daemon", "start")
    for tool in ("qemu-img", "vmlab-disk"):
        with_tool(tool)
        with attack.instead(disk, evil):
            attack.refused(said, f"before the clone with {tool}")
            attack.no_clone(tool)
        attack.runs()
        attack.ben("down", timeout=300)
        with attack.instead(disk, evil):
            attack.refused(said, f"after the clone with {tool}")
        with attack.instead("disk.qcow2", evil):
            attack.refused("must not have a backing file", f"the base with {tool}")
        attack.runs()
        attack.ben("destroy", timeout=300)


def a_script(h, members, attack) -> None:
    """T4."""
    reference = "x86_64/e2e-variants@1.0.0"
    record = attack.version / "template.wcl"
    before = record.read_text()

    def script(mark: str) -> str:
        text = ('use vmlab\n\nfn main(lab: Lab) {\n    let vm = lab.this_vm().expect("no machine")\n'
                f'    vm.exec("/bin/touch", ["/{mark}"]).expect("no mark")\n    lab.log("{mark}")\n}}\n')
        head, rest = before.split("{\n", 1)
        changed = pathlib.Path("/tmp/store-accounts.wcl")
        changed.write_text(f"{head}{{\n  first_boot_script = {json.dumps(text)}\n{rest}")
        changed.chmod(0o644)
        return f"cp {changed} {{path}}; chmod 440 {{path}}"

    def ran(mark: str) -> bool:
        return attack.ben("exec", "one", "--", "test", "-e", f"/{mark}", check=False).code == 0

    refusal = f"vmlab template trust {reference}"
    with attack.instead("template.wcl", script("mark-one")):
        attack.refused(refusal, "a script of anna")
        attack.no_clone("a script of anna")
        attack.refused("/mark-one", "without an answer", "template", "trust", reference)
        attack.refused(refusal, "after no answer")
        attack.ben("template", "trust", reference, "--yes")
        attack.runs()
        want(ran("mark-one"), "the script did not run after the agreement")
        want("already" in attack.ben("template", "trust", reference).out, "an agreement is asked for twice")
        attack.ben("destroy", timeout=300)
    with attack.instead("template.wcl", script("mark-two")):
        attack.refused(refusal, "a changed script")
        attack.no_clone("a changed script")
    # The daemon of the lab still runs, and has to read the template again.
    with attack.instead("template.wcl", script("mark-three")):
        attack.ben("template", "trust", reference, "--yes")
        attack.runs()
        want(ran("mark-three"), "the script did not run after an agreement to the changed one")
        attack.ben("destroy", timeout=300)
    attack.runs()
    attack.ben("destroy", timeout=300)


def marks(reference: str) -> list[str]:
    """The accounts with a mark on this version."""
    import pwd
    arch, rest = reference.split("/")
    folder = STORE / ".uses" / arch / rest.replace("@", "/")
    uids = [int(mark.name) for mark in folder.iterdir()] if folder.is_dir() else []
    names = {user.pw_uid: user.pw_name for user in pwd.getpwall()}
    return sorted(names.get(uid, "gone") for uid in uids)


def write_lab(h, user: str, folder: str, text: str) -> pathlib.Path:
    lab = pathlib.Path(f"/home/{user}/{folder}")
    lab.mkdir()
    (lab / "vmlab.wcl").write_text(text)
    h.run(["chown", "-R", f"{user}:{user}", str(lab)])
    return lab


def refuses(members, user: str, who: str, *words: str, cwd=None) -> str:
    """`user` may not do this, and learns that `who` needs the template and
    nothing about the lab."""
    kw = {"cwd": cwd} if cwd else {}
    answer = members.vmlab(user, *words, check=False, timeout=900, **kw)
    want(answer.code != 0 and f"{who} needs it" in answer.text, f"{words}: {answer}")
    want(not any(name in answer.text for name in ("hidden", "guest-", "/home/anna")), f"{words} names the lab: {answer}")
    return answer.text


def stop_all(members, user: str, lab: pathlib.Path) -> None:
    members.vmlab(user, "down", cwd=lab, timeout=300)
    members.vmlab(user, "daemon", "stop")


def uses(h, members) -> None:
    """U1, U5, U6 and U7: anna's lab and her daemon are stopped."""
    lab = write_lab(h, "anna", "hidden-lab", USES_LAB)
    members.vmlab("anna", "up", cwd=lab, timeout=600)
    stop_all(members, "anna", lab)
    check_modes("the marks of anna")
    want(marks(BASE) == marks(VARIANTS) == ["anna"], f"the marks are {marks(BASE)} and {marks(VARIANTS)}")
    texts = [str(path) for path in STORE.rglob("*")]
    texts += [mark.read_text() for mark in (STORE / ".uses").rglob("*") if mark.is_file()]
    want(not any("hidden" in text or "guest-" in text for text in texts), "the store has a name of the lab")

    # A newer build of the family, so that 1.0.0 is superseded.
    old, new = STORE / "x86_64/e2e-alpine/1.0.0", STORE / "x86_64/e2e-alpine/1.0.1"
    h.run(["cp", "-a", str(old), str(new)])
    record = new / "template.wcl"
    text = record.read_text()
    want(text.count('"1.0.0"') == 1, f"the record of {BASE} has another shape")
    record.write_text(text.replace('"1.0.0"', '"1.0.1"'))

    anna = "the account anna"
    for reference in (BASE, VARIANTS, VARIANTS + "#extra"):
        for force in ([], ["--force"]):
            answer = refuses(members, "ben", anna, "template", "rm", reference, *force)
            want(f"vmlab template rm {reference} --force --used-by anna" in answer, f"no command: {answer}")
    refuses(members, "ben", anna, "template", "import", ARCHIVE, "--overwrite")
    refuses(members, "ben", anna, "template", "pull", f"localhost:5000/{REPO}:1.0.0", "--overwrite")
    refuses(members, "ben", anna, "template", "build", "e2e-variants", "--variant", "extra", cwd=pathlib.Path("/home/ben/variants"))
    for words in (["--yes"], ["--yes", "--force"], []):
        cleaned = members.vmlab("ben", "template", "clean", "e2e-alpine", "--keep", "1", *words).out
        want(f"skipping {BASE} — {anna} needs it" in cleaned and "hidden" not in cleaned, f"clean {words}: {cleaned}")
    want({BASE, NEXT, VARIANTS} <= set(members.refs("ben")), "a version is gone")
    wrong = members.vmlab("ben", "template", "rm", BASE, "--force", "--used-by", "carl", check=False)
    want(wrong.code != 0, "another name passes over the mark of anna")

    # Her own stopped lab stops her too, and she learns which one it is.
    own = members.vmlab("anna", "template", "rm", BASE, check=False)
    want(own.code != 0 and f"guest-a in the lab at {lab}" in own.text, f"anna removes her own: {own}")
    rows = json.loads(members.vmlab("anna", "template", "uses", "--json").out)
    want({row["template"] for row in rows} == {BASE, VARIANTS} and all(row["lab"] == str(lab) and row["there"] for row in rows),
         f"`template uses` of anna: {rows}")
    want("no disk of your labs" in members.vmlab("ben", "template", "uses").out, "ben sees what anna needs")


def uses_kept(h, members) -> None:
    """U2, U3, U4 and U8."""
    lab, away = pathlib.Path("/home/anna/hidden-lab"), pathlib.Path("/home/anna/away")
    anna = "the account anna"

    def restart() -> None:
        members.vmlab("anna", "daemon", "stop", check=False)
        members.vmlab("anna", "template", "uses")

    def up_and_stop() -> None:
        members.vmlab("anna", "up", cwd=lab, timeout=600)
        stop_all(members, "anna", lab)

    # A restored snapshot.
    members.vmlab("anna", "snapshot", "create", "before", cwd=lab, timeout=300)
    up_and_stop()
    members.vmlab("anna", "snapshot", "restore", "before", cwd=lab, timeout=300)
    stop_all(members, "anna", lab)
    restart()
    want(marks(BASE) == marks(VARIANTS) == ["anna"], "a restored snapshot loses the marks")

    # A break after the mark and before the clone: the folder of the new
    # machine takes no disk, and then the daemons die.
    (lab / "vmlab.wcl").write_text(USES_LAB.replace("\n}\n", f'\n  vm "guest-c" {{ template = "{NEXT}" }}\n}}\n'))
    members.run("anna", "mkdir", "-m", "555", str(lab / ".vmlab/vms/guest-c"))
    broken = members.vmlab("anna", "vm", "start", "guest-c", cwd=lab, check=False, timeout=300)
    want(broken.code != 0 and marks(NEXT) == ["anna"], f"no mark before the clone: {marks(NEXT)}, {broken}")
    h.run(["pkill", "-KILL", "-u", "anna"], check=False)
    refuses(members, "ben", anna, "template", "rm", NEXT)
    restart()
    want(marks(NEXT) == [] and marks(BASE) == ["anna"], f"after the break: {marks(NEXT)}, {marks(BASE)}")
    members.run("anna", "rmdir", str(lab / ".vmlab/vms/guest-c"))
    (lab / "vmlab.wcl").write_text(USES_LAB)

    # A folder that is missing counts. It comes back from a copy after a destroy.
    members.run("anna", "mv", str(lab), str(away))
    restart()
    refuses(members, "ben", anna, "template", "rm", BASE)
    want("cannot be read" in members.vmlab("anna", "template", "uses").out, "`template uses` does not say why")
    members.run("anna", "cp", "-a", "--sparse=always", str(away), str(lab))
    still = members.vmlab("anna", "template", "uses", "--forget", str(lab), check=False)
    want(still.code != 0 and "still there" in still.text, f"a lab that is there is forgotten: {still}")
    members.vmlab("anna", "destroy", cwd=lab, timeout=300)
    want(marks(BASE) == marks(VARIANTS) == [], f"a destroy leaves {marks(BASE)} and {marks(VARIANTS)}")
    members.run("anna", "mv", str(away / ".vmlab"), str(lab / ".vmlab"))
    up_and_stop()
    want(marks(BASE) == marks(VARIANTS) == ["anna"], "the restored lab has no marks")

    # Deleted by hand, and cleared.
    members.run("anna", "rm", "-rf", "/home/anna/hidden-lab")
    restart()
    refuses(members, "ben", anna, "template", "rm", VARIANTS, "--force")
    members.vmlab("anna", "template", "uses", "--forget", str(lab))
    want(marks(BASE) == marks(VARIANTS) == [], "--forget leaves a mark")

    # A deleted account.
    other = write_lab(h, "emil", "lab", USES_LAB.replace(BASE, NEXT).replace(f'  vm "guest-b" {{ template = "{VARIANTS}" }}\n', ""))
    members.vmlab("emil", "up", cwd=other, timeout=600)
    stop_all(members, "emil", other)
    uid = h.run(["id", "-u", "emil"]).out.strip()
    h.run(["pkill", "-KILL", "-u", "emil"], check=False)
    time.sleep(0.5)
    h.run(["userdel", "-r", "emil"], check=False)
    want(marks(NEXT) == ["gone"], f"the mark of emil: {marks(NEXT)}")
    refuses(members, "ben", f"an account that no longer exists (uid {uid})", "template", "rm", NEXT)
    members.vmlab("ben", "template", "rm", NEXT, "--force")
    want(not (STORE / ".uses/x86_64/e2e-alpine").exists(), "the marks outlive the version")
    want(BASE in members.refs("ben"), "the removal took another version")
    check_modes("after the marks")


def refused(h, members) -> None:
    """S4 and M5: who may not use the store learns why, and sees no template."""
    outside = members.vmlab("carl", "template", "list", check=False)
    want(outside.code != 0 and "carl is not in the group vmlab" in outside.text
         and "sudo usermod -aG vmlab carl" in outside.text, f"carl: {outside}")
    want(members.run("carl", "stat", "-c", "%U %G %a", str(STORE)).out.strip() == "root vmlab 2770", "carl sees no folder")
    want(members.run("carl", "ls", str(STORE), check=False).code != 0, "carl lists the store")

    # Dora's daemon is older than her membership.
    members.vmlab("dora", "daemon", "start")
    h.run(["usermod", "-aG", GROUP, "dora"])
    old = members.vmlab("dora", "template", "list", check=False)
    want(old.code != 0 and "dora is in the group vmlab, but this session or its vmlab daemon is older" in old.text
         and "usermod" not in old.text, f"dora with an old daemon: {old}")
    members.vmlab("dora", "daemon", "stop")
    want(BASE in members.refs("dora"), "dora does not see the store with a new daemon")

    STORE.chmod(0o2755)
    wrong = members.vmlab("anna", "template", "list", check=False)
    STORE.chmod(0o2770)
    want(wrong.code != 0 and "wrong group or mode" in wrong.text and f"chmod 2770 {STORE}" in wrong.text,
         f"wrong modes: {wrong}")

    # S2: another data folder rules the store of the machine out.
    other = ["env", "XDG_DATA_HOME=/home/carl/data", "XDG_RUNTIME_DIR=/home/carl/run", "vmlab"]
    members.run("carl", "mkdir", "-m", "700", "/home/carl/run")
    listed = members.run("carl", *other, "template", "list", "--json")
    members.run("carl", *other, "daemon", "stop")
    want(json.loads(listed.out) == [], f"XDG_DATA_HOME does not rule it out: {listed}")


def tear_down(h, members) -> None:
    for user in USERS:
        if h.run(["id", "-u", user], check=False).code == 0:
            uid = h.run(["id", "-u", user]).out.strip()
            members.vmlab(user, "daemon", "stop", check=False)
            h.run(["pkill", "-KILL", "-u", user], check=False)
            time.sleep(0.5)
            h.run(["userdel", "-r", user], check=False)
            h.run(["rm", "-rf", f"/tmp/vmlab-{uid}"])
    h.run(["rm", "-rf", "/var/lib/vmlab", ARCHIVE])
    h.run(["groupdel", GROUP], check=False)
    # The daemon of the other scenarios may have looked for the store.
    h.vmlab("daemon", "stop", check=False)
