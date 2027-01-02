"""install.sh for the whole machine (docs/plans/machine-install/DESIGN.md, sections 1, 2 and 9).

Each test has a machine of its own in bubblewrap: /usr/local, /var/lib, /etc and /run are folders
of the test, and a user namespace gives root in it. One account is all that such a namespace has,
so the tools that change accounts and capabilities are stand-ins here. machine_install_accounts.py
runs the same script with real accounts in a container. Cosign is a stand-in too.
"""
from concurrent.futures import ThreadPoolExecutor
import fcntl
import hashlib
import io
import os
from pathlib import Path
import pty
import re
import select
import shutil
import subprocess
import tarfile
import tempfile
import termios
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
INSTALL = ROOT / 'install.sh'
LIB = 'usr/local/lib/vmlab'
STORE = 'var/lib/vmlab/templates'
UNIT = 'usr/local/lib/systemd/user/vmlab-daemon.service'
LINKS = ('vmlab', 'vmlab-hv', 'vmlab-hv-viewer', 'config-weave')
NEW, NEXT, OLD = '1.2.3', '1.3.0', '1.1.0'
# The one that an install from before the upgrade takes first.
BETWEEN = '0.53.0-alpha'

# The group vmlab gets the number 0, the only one that the namespace has. Root has another one.
TOOLS = {
    'groupadd': 'echo "$2:x:0:" >> /etc/group',
    'groupdel': 'sed -i "/^$1:/d" /etc/group',
    'gpasswd': 'sed -i -e "/^$3:/s/[^:]\\$/&,/" -e "/^$3:/s/\\$/$2/" /etc/group',
    'setcap': '[ "$1" = cap_bpf,cap_net_admin+ep ]\n[ ! -e /etc/no-caps ] || { echo "not supported" >&2; exit 1; }\n'
              'stat -c %i:%W "$2" >> /etc/caps',
    'getcap': 'if grep -qxF "$(stat -c %i:%W "$1")" /etc/caps 2>/dev/null; then echo "$1 cap_bpf,cap_net_admin=ep"; fi',
    'setpriv': 'echo "$*" >> /etc/setpriv.log\n'
               'while :; do case "$1" in --reuid|--regid) shift 2 ;; --*) shift ;; *) break ;; esac; done\nexec "$@"',
    'sudo': 'echo "$*" | head -c 300 >> /etc/sudo.log\nexec unshare -r "$@"',
    'findmnt': 'cat /etc/mount-options 2>/dev/null || echo rw,relatime',
    'systemctl': 'echo "$*" >> /etc/systemctl.log',
    'loginctl': 'echo "$*" >> /etc/systemctl.log',
    'cosign': 'if [ "$1" = version ]; then echo "GitVersion: $(cat /etc/cosign-version 2>/dev/null || echo v2.6.1)"; exit; fi\n'
              '[ "$1 $2" = "verify-blob --key" ] && [ -s "$3" ] && [ ! -e /etc/bad-signature ]',
    'curl': '''url=$4; file=$3
echo "$url" >> /etc/urls
name=${url##*/}; version=${url%/*}; version=${version##*/v}
case "$url" in */config-weave/*) from=/release/weave ;; *) from=/release/$version ;; esac
[ -f "$from/$name" ] || { printf 404; exit 22; }
cat "$from/$name" > "$file"''',
}
# What changes the disk, for the test that ends the installer at each step.
STEPS = ('mv', 'ln', 'mkdir', 'cp', 'chmod', 'chown', 'rm', 'rmdir', 'mktemp', 'sync', 'tar', 'groupadd', 'gpasswd',
         'setcap', 'systemctl')


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def archive(files: dict) -> bytes:
    out = io.BytesIO()
    with tarfile.open(fileobj=out, mode='w:gz') as tar:
        for name, (data, mode) in files.items():
            info = tarfile.TarInfo(name)
            # An owner and a mode that must not reach the machine.
            info.size, info.mode, info.uid = len(data), mode, 4711
            tar.addfile(info, io.BytesIO(data))
    return out.getvalue()


def program(words: str) -> bytes:
    return f'#!/bin/sh\necho "{words}"\n'.encode()


def vmlab(version: str) -> bytes:
    """It says its version, and writes down how the installer starts the upgrade of an account."""
    return f'''#!/bin/sh
[ "$1" = account ] || {{ echo "vmlab {version}+abc"; exit; }}
echo "$*" >> "$HOME/account.log"
case "$*" in
  *--check*) [ ! -e /etc/too-old ] || {{ echo "Error: too old. Nothing was changed." >&2; exit 1; }} ;;
  *) [ ! -t 0 ] || {{ printf 'Move? [y/N] '; read -r answer; echo "moved: $answer"; }}
     [ ! -e /etc/bad-upgrade ] || exit 1
     echo "upgrade of $USER in $HOME with $XDG_DATA_HOME." ;;
esac
'''.encode()


def hypervisor(version: str) -> bytes:
    return f'''#!/bin/sh
[ ! -e /etc/no-libraries ] || {{ echo "libEGL.so.1: cannot open shared object file" >&2; exit 127; }}
echo "vmlab-hv {version}"
'''.encode()


def make_release(folder: Path, version: str, system=True) -> None:
    hv = f'vmlab-hv-{version}-linux-x86_64'
    icon = 'share/icons/hicolor/16x16/apps/dev.vmlab.viewer.png'
    # The port service is a real program, so that a process can run from the folder of a version.
    files = {
        f'vmlab-{version}-linux-x86_64': vmlab(version),
        f'vmlab-fastpath-{version}-linux-x86_64': program(f'helper {version}'),
        f'vmlab-port-{version}-linux-x86_64': Path(shutil.which('sleep')).resolve().read_bytes(),
        f'vmlab-guest-{version}.tar.gz': archive({'agent/BUILD': (version.encode(), 0o600),
                                                  'x86_64/vmlinuz': (b'kernel', 0o666)}),
        f'{hv}.tar.gz': archive({f'{hv}/bin/vmlab-hv': (hypervisor(version), 0o755),
                                 f'{hv}/bin/vmlab-hv-viewer': (program('viewer'), 0o755),
                                 f'{hv}/share/applications/dev.vmlab.viewer.desktop': (b'entry', 0o644),
                                 f'{hv}/{icon}': (version.encode(), 0o644)}),
    }
    if system:
        unit = (ROOT / 'build/vmlab-daemon.service').read_bytes()
        files[f'vmlab-system-{version}.tar.gz'] = archive({'vmlab-daemon.service': (unit, 0o644)})
    folder.mkdir(parents=True)
    for name, data in files.items():
        (folder / name).write_bytes(data)
    (folder / 'SHA256SUMS').write_text(''.join(f'{sha(data)}  {name}\n' for name, data in files.items()))
    (folder / 'SHA256SUMS.key.bundle').write_text('signature')


def make_fixtures(folder: Path) -> Path:
    """The releases, and the installer with the checksums of their config-weave."""
    for version in (NEW, NEXT):
        make_release(folder / 'release' / version, version)
    for version in (OLD, BETWEEN):
        make_release(folder / 'release' / version, version, system=False)
    weave = folder / 'release/weave'
    weave.mkdir()
    text = INSTALL.read_text()
    for platform, name in (('LINUX', 'config-weave-linux-x86_64'), ('WINDOWS', 'config-weave-windows-x86_64.exe')):
        (weave / name).write_bytes(program(name))
        text, count = re.subn(rf'WEAVE_{platform}_SHA=[a-f0-9]{{64}}', f'WEAVE_{platform}_SHA={sha(program(name))}', text)
        assert count == 1
    script = folder / 'install.sh'
    script.write_text(text)
    return script


class Machine:
    """The disk of a machine, which lasts from one command to the next."""

    def __init__(self, root: Path, releases: Path, script: Path):
        self.root, self.releases, self.script = root, releases, script
        for name in ('usr/local/bin', 'usr/local/lib', 'usr/local/sbin', 'usr/local/share', 'var/lib', 'etc', 'run', 'tmp',
                     'home/ann/.local/bin', 'root'):
            (root / name).mkdir(parents=True)
        self.write('etc/passwd', 'root:x:0:99::/root:/bin/sh\nann:x:1001:1001::/home/ann:/bin/sh\nbea:x:1002:1002::/home/bea:/bin/sh\n')
        self.write('etc/group', 'root:x:99:\nkvm:x:78:\nann:x:1001:\n')
        for name, body in TOOLS.items():
            self.tool(name, body)

    def write(self, name: str, text: str) -> Path:
        path = self.root / name
        path.write_text(text)
        return path

    def read(self, name: str) -> str:
        path = self.root / name
        return path.read_text() if path.exists() else ''

    def tool(self, name: str, body: str, folder='usr/local/sbin') -> None:
        path = self.root / folder / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(f'#!/bin/sh\nset -eu\n{body}\n')
        path.chmod(0o755)

    def command(self, script: str, uid=0) -> list[str]:
        words = ['bwrap', '--unshare-user', '--unshare-pid', '--uid', str(uid), '--gid', str(uid), '--die-with-parent',
                 '--dir', '/usr', '--proc', '/proc', '--dev', '/dev', '--ro-bind', '/usr/bin', '/usr/bin', '--ro-bind', '/usr/lib', '/usr/lib']
        for folder in ('/usr/sbin', '/usr/lib64', '/bin', '/sbin', '/lib', '/lib64'):
            path = Path(folder)
            if path.is_symlink():
                words += ['--symlink', os.readlink(path), folder]
            elif path.is_dir():
                words += ['--ro-bind', folder, folder]
        for name in ('usr/local', 'var/lib', 'etc', 'run', 'tmp', 'home', 'root'):
            words += ['--bind', str(self.root / name), f'/{name}']
        if Path('/etc/alternatives').is_dir():
            words += ['--ro-bind', '/etc/alternatives', '/etc/alternatives']
        return [*words, '--ro-bind', str(self.releases), '/release', '--ro-bind', str(self.script), '/install.sh',
                '--chdir', '/', 'sh', '-c', script]

    def run(self, script: str, uid=0, **env) -> subprocess.CompletedProcess:
        return subprocess.run(self.command(script, uid), env=self.env(uid, env), stdin=subprocess.DEVNULL,
                              capture_output=True, text=True, start_new_session=True, timeout=60)

    def env(self, uid, more) -> dict:
        home = '/home/ann' if uid else '/root'
        return {'PATH': '/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin', 'HOME': home, **more}

    def install(self, version=NEW, *args, uid=0, before='', **env) -> subprocess.CompletedProcess:
        if not uid:
            env = {'SUDO_USER': 'ann', 'SUDO_UID': '1001', **env}
        words = ['--version', version] if version else []
        return self.run(f'{before}\nsh /install.sh {" ".join([*words, "--skip-checks", *args])}', uid, **env)

    def at_terminal(self, script: str, answers: str) -> tuple[int, str]:
        """Run with a terminal and give one answer to each question."""
        master, slave = pty.openpty()

        def own_it():
            os.setsid()
            fcntl.ioctl(slave, termios.TIOCSCTTY, 0)
        child = subprocess.Popen(self.command(script), env=self.env(0, {}), stdin=slave, stdout=slave, stderr=slave, preexec_fn=own_it)
        os.close(slave)
        said, left, end = '', list(answers), time.monotonic() + 60
        while time.monotonic() < end:
            if not select.select([master], [], [], 1)[0]:
                continue
            try:
                said += os.read(master, 4096).decode(errors='replace')
            except OSError:  # The other end is closed.
                break
            if said.endswith('[y/N] '):
                os.write(master, (left.pop(0) if left else 'n').encode() + b'\n')
        os.close(master)
        return child.wait(timeout=30), said

    def builds(self) -> set:
        """The build that each way into the install leads to: the programs and the guest files."""
        found = set()
        for part in ('usr/local/bin/vmlab', 'usr/local/bin/vmlab-hv', f'{LIB}/current/guest/agent/BUILD'):
            path = self.follow(part)
            if path is not None:
                found.add(re.search(r'\d+\.\d+\.\d+', path.read_text())[0])
        return found

    def follow(self, name: str) -> Path | None:
        """A path of the machine with the links in it, which lead to other paths of the machine."""
        parts, at = Path(name).parts, self.root
        for index, part in enumerate(parts):
            at = at / part
            if at.is_symlink():
                target = os.readlink(at)
                base = target.lstrip('/') if target.startswith('/') else str(at.parent.relative_to(self.root) / target)
                return self.follow(str(Path(base, *parts[index + 1:])))
        return at if at.exists() else None

    def state(self) -> dict:
        """Each file that an install makes, in a way that shows each change."""
        found = {}
        for top in ('usr/local', 'var/lib'):
            for path in (self.root / top).rglob('*'):
                facts = path.lstat()
                link = os.readlink(path) if path.is_symlink() else ''
                changed = 0 if path.is_dir() and not path.is_symlink() else facts.st_ctime_ns
                found[str(path.relative_to(self.root))] = (facts.st_ino, facts.st_mode, changed, link)
        return found

    def versions(self) -> list[str]:
        return sorted(p.name for p in (self.root / LIB).iterdir() if not p.is_symlink())


class MachineInstall(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        tmp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(tmp.cleanup)
        cls.shared = Path(tmp.name)
        cls.script = make_fixtures(cls.shared)

    def setUp(self):
        self.m = self.machine()

    def machine(self) -> Machine:
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        return Machine(Path(tmp.name), self.shared / 'release', self.script)

    def ok(self, result) -> str:
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        return result.stdout + result.stderr

    def refused(self, result, *words) -> str:
        """It says why, and nothing is there."""
        said = result.stdout + result.stderr
        self.assertNotEqual(result.returncode, 0, said)
        for word in words:
            self.assertIn(word, said)
        return said

    def untouched(self, m=None):
        m = m or self.m
        self.assertEqual(list((m.root / 'usr/local/lib').iterdir()), [])
        self.assertEqual(list((m.root / 'var/lib').iterdir()), [])
        self.assertNotIn('vmlab', m.read('etc/group'))

    def mode(self, name: str) -> str:
        return oct((self.m.root / name).lstat().st_mode & 0o7777)

    # ── A clean install ──────────────────────────────────────────────────────

    def test_a_clean_install_has_everything_in_its_place(self):
        said = self.ok(self.m.install())
        folder = self.m.versions()[0]
        digest = sha((self.shared / 'release' / NEW / 'SHA256SUMS').read_bytes())
        self.assertEqual(self.m.versions(), [f'{NEW}-{digest[:8]}'])
        self.assertEqual(os.readlink(self.m.root / LIB / 'current'), folder)
        for name in LINKS:
            self.assertTrue(os.readlink(self.m.root / 'usr/local/bin' / name).startswith(f'/{LIB}/current/'), name)
            self.assertIsNotNone(self.m.follow(f'usr/local/bin/{name}'), name)
        self.assertEqual(self.m.builds(), {NEW})
        at = f'{LIB}/{folder}'
        for name, mode in {'': 0o755, '/bin/vmlab': 0o755, '/bin/vmlab-port': 0o755, '/bin/vmlab-fastpath': 0o750,
                           '/guest/agent/BUILD': 0o644, '/guest/x86_64/vmlinuz': 0o644, '/hv/bin/vmlab-hv': 0o755,
                           '/config-weave/config-weave-linux-x86_64': 0o755}.items():
            self.assertEqual(self.mode(at + name), oct(mode), name)
        self.assertEqual(self.mode(STORE), '0o2770')
        self.assertEqual(self.mode(f'{STORE}/.lock'), '0o660')
        self.assertEqual(self.mode('var/lib/vmlab'), '0o755')
        self.assertEqual(self.m.read(UNIT), (ROOT / 'build/vmlab-daemon.service').read_text())
        self.assertIn('--global --quiet enable vmlab-daemon.service', self.m.read('etc/systemctl.log'))
        for file in ('applications/dev.vmlab.viewer.desktop', 'icons/hicolor/16x16/apps/dev.vmlab.viewer.png'):
            self.assertIsNotNone(self.m.follow(f'usr/local/share/{file}'))
        self.assertIn('vmlab:x:0:ann', self.m.read('etc/group'))
        self.assertIn('kvm:x:78:ann', self.m.read('etc/group'))
        caps = self.m.run(f'getcap /{at}/bin/vmlab-fastpath').stdout
        self.assertIn('cap_bpf', caps)
        self.assertIn(f'vmlab {NEW} is installed for the whole machine', said)
        self.assertIn('ann is in the group vmlab (added now: vmlab, kvm', said)
        # No program of ann runs, so there is nothing that waits for the group.
        self.assertNotIn('restart the computer', said)
        self.assertEqual(self.m.root.joinpath('tmp').stat().st_nlink, 2)

    def test_it_names_what_is_missing(self):
        # /usr/share is not there, so the VGA ROMs are not.
        said = self.ok(self.m.run(f'sh /install.sh --version {NEW}', SUDO_USER='ann', SUDO_UID='1001'))
        self.assertIn('seavgabios ', said)

    def test_it_names_the_libraries_of_the_hypervisor(self):
        self.m.write('etc/no-libraries', '')
        self.m.tool('apt-get', ':')
        said = self.ok(self.m.install())
        self.assertIn('libEGL.so.1: cannot open shared object file', said)
        line = next(line for line in said.splitlines() if 'apt-get install -y libegl1' in line).split()
        # libepoxy opens this one only when a machine has a GPU, and vmlab-hv ends without it.
        self.assertIn('libopengl0', line)
        readme = (ROOT / 'build/hv.py').read_text()
        for package in line[line.index('libegl1'):]:
            self.assertRegex(readme, rf'(?m)^  .*\b{re.escape(package)}\b')

    def test_root_without_a_home_can_install(self):
        self.ok(self.m.install(before='unset HOME'))

    def test_a_umask_of_the_caller_changes_no_mode(self):
        self.ok(self.m.install(before='umask 077'))
        self.assertEqual(self.mode('usr/local/lib/vmlab'), '0o755')
        self.assertEqual(self.mode(UNIT), '0o644')
        self.assertEqual(self.mode(STORE), '0o2770')

    def test_a_second_install_changes_no_file(self):
        self.ok(self.m.install())
        before = self.m.state()
        self.m.write('etc/urls', '')
        said = self.ok(self.m.install())
        self.assertEqual(self.m.state(), before)
        self.assertIn('in place already', said)
        self.assertNotIn('vmlab-guest', self.m.read('etc/urls'))
        self.assertEqual(self.m.read('etc/group').count('ann'), 3)

    def test_an_account_asks_sudo_one_time(self):
        said = self.ok(self.m.install(uid=1001))
        self.assertEqual(self.m.builds(), {NEW})
        self.assertIn('which needs root', said)
        self.assertEqual(self.m.read('etc/sudo.log').count('env -i'), 1)
        self.assertIn('vmlab:x:0:ann', self.m.read('etc/group'))

    def test_root_gets_no_variable_of_the_account(self):
        for name in ('VMLAB_RELEASE_BASE_URL', 'VMLAB_RELEASE_KEY', 'VMLAB_INSECURE_SKIP_SIGNATURE'):
            result = self.m.install(uid=1001, **{name: '1'})
            self.refused(result, name, 'sudo')
        self.untouched()
        self.assertEqual(self.m.read('etc/sudo.log'), '')
        self.ok(self.m.install(uid=1001, EVIL='of-the-account'))
        self.assertNotIn('of-the-account', self.m.read('etc/sudo.log'))

    def test_root_itself_adds_nobody_and_says_how(self):
        said = self.ok(self.m.install(SUDO_USER='', SUDO_UID=''))
        self.assertIn('vmlab:x:0:\n', self.m.read('etc/group'))
        self.assertIn('--user <name>', said)

    def test_user_adds_another_account(self):
        self.ok(self.m.install(NEW, '--user', 'bea'))
        self.assertIn('vmlab:x:0:bea\n', self.m.read('etc/group'))
        before = self.m.state()
        self.m.write('etc/urls', '')
        said = self.ok(self.m.install('', '--user', 'ann'))
        self.assertIn('ann is in the group vmlab', said)
        self.assertIn('vmlab:x:0:bea,ann\n', self.m.read('etc/group'))
        self.assertEqual((self.m.state(), self.m.read('etc/urls')), (before, ''))
        for name in ('nobody-here', 'root', '1001', '-x', 'a/b'):
            self.refused(self.m.install('', f'--user={name}'), 'error:')

    def test_a_running_session_is_told_the_steps(self):
        start = 'sleep 60 & '
        said = self.ok(self.m.install(NEW, '--user', 'zed', before=f'echo "zed:x:0:5::/root:/bin/sh" >> /etc/passwd; {start}'
                                      .replace('zed:x:0:5', 'zed:x:65534:5')))
        self.assertNotIn('Log in again', said)
        # Programs of uid 0 stand for those of an account that is in no list of the group.
        text = self.script.read_text().replace('$1 == "Uid:" {mine = ($2 == uid && $3 == uid)}', '$1 == "Uid:" {mine = 1}').replace(
            'if ($i == gid) has = 1;', '')
        script = self.m.root / 'other.sh'
        script.write_text(text)
        self.m.script = script
        said = self.ok(self.m.install())
        self.assertIn('Log out and log in again', said)
        (self.m.root / 'run/systemd/system').mkdir(parents=True)
        said = self.ok(self.m.install())
        self.assertIn('sudo systemctl restart user@1001.service', said)
        self.assertIn('enable-linger ann\nstart user@1001.service\n', self.m.read('etc/systemctl.log'))

    def test_a_new_session_is_not_called_old(self):
        text = self.script.read_text().replace('cat /proc/[0-9]*/status', 'cat /etc/processes')
        self.m.script = self.m.root / 'other.sh'
        self.m.script.write_text(text)
        manager = 'Uid:\t1001\t1001\nGroups:\t0 1001\nUid:\t1001\t1001\nGroups:\t\nUid:\t1001\t0\nGroups:\t5\n'
        for processes, is_old in ((manager, False), (manager + 'Uid:\t1001\t1001\nGroups:\t1001\n', True)):
            (self.m.root / 'etc/processes').write_text(processes)
            said = self.ok(self.m.install())
            self.assertEqual('older than that' in said or 'log in again' in said, is_old, said)

    def test_the_upgrade_of_the_account_is_the_last_step(self):
        """Root starts it as the account, and only the account itself is asked."""
        said = self.ok(self.m.install(NEW, '--old-bin-dir', 'opt/old', '--old-guest-dir=/opt/guest', XDG_DATA_HOME='/of/root'))
        self.assertTrue(said.rstrip().endswith('upgrade of ann in /home/ann with .'), said)
        self.assertEqual(self.m.read('home/ann/account.log').splitlines(), [
            'account upgrade --check --from-installer --old-bin-dir /opt/old',
            'account upgrade --from-installer --old-bin-dir /opt/old --old-guest-dir /opt/guest'])
        self.assertFalse((self.m.root / 'root/account.log').exists())
        self.assertRegex(self.m.read('etc/setpriv.log'), r'--reuid 1001 .* account upgrade --from-installer')
        start = f'sh /install.sh --version {NEW} --skip-checks'
        for before, asked in (('SUDO_USER=ann SUDO_UID=1001', True), ('SUDO_USER=bea SUDO_UID=1002', False), ('', False)):
            code, said = self.m.at_terminal(f'{before} {start} --user ann', 'y')
            self.assertEqual(code, 0, said)
            self.assertEqual('moved: y' in said, asked, said)
        # What fails there does not undo the install.
        self.m.write('etc/bad-upgrade', '')
        self.assertIn('as ann: vmlab account upgrade', self.ok(self.m.install()))

    def test_an_account_with_a_too_old_vmlab_changes_nothing(self):
        self.m.write('etc/too-old', '')
        self.refused(self.m.install(), 'too old')
        self.untouched()
        (self.m.root / 'etc/too-old').unlink()
        self.ok(self.m.install())
        self.m.write('etc/too-old', '')
        groups = self.m.read('etc/group')
        self.refused(self.m.install(None, '--user', 'bea'), 'too old')
        self.assertEqual(self.m.read('etc/group'), groups)
        # The step in between goes into the home, also beside an install of the machine.
        old = self.m.root / 'home/ann/.local/bin/vmlab'
        for version, taken in (('0.50.0-alpha', True), ('0.9.1', True), ('0.51.0-alpha', False), ('0.53.0-alpha', False)):
            old.write_bytes(program(f'vmlab {version}'))
            old.chmod(0o755)
            result = self.m.install(BETWEEN, '--no-fastpath --no-guest', uid=1001)
            self.assertEqual(result.returncode == 0, taken, f'{version}: {result.stderr}')
        self.refused(self.m.install(OLD, uid=1001), '--uninstall')

    # ── Updates and breaks ───────────────────────────────────────────────────

    def test_an_update_keeps_what_runs_and_removes_the_rest(self):
        self.ok(self.m.install())
        old = self.m.versions()[0]
        said = self.ok(self.m.install(NEXT, before=f'/{LIB}/current/bin/vmlab-port 50 &'))
        self.assertEqual(self.m.builds(), {NEXT})
        self.assertIn(old, self.m.versions())
        self.assertIn('It still runs for: root', said)
        self.assertIn('vmlab daemon stop', said)
        self.assertIn(f'/{LIB}/{old}/bin/vmlab\n', said)
        said = self.ok(self.m.install(NEXT))
        self.assertEqual([name[:5] for name in self.m.versions()], [NEXT])
        self.assertNotIn('still runs', said)

    def kill_at(self, m: Machine, step: int) -> bool:
        """End the installer hard before its change number `step`. False when it has fewer."""
        count = 'n=$(($(cat /tmp/count 2>/dev/null || echo 0) + 1)); echo $n > /tmp/count; [ "$n" -ne "$KILL_AT" ] || kill -KILL 0\n'
        for name in STEPS:
            real = TOOLS.get(name) or f'exec /usr/bin/{name} "$@"'
            m.tool(name, count.replace('$KILL_AT', str(step)) + real)
        m.write('tmp/count', '0')
        result = m.install(m.next)
        for name in STEPS:
            (m.root / 'usr/local/sbin' / name).unlink()
            if name in TOOLS:
                m.tool(name, TOOLS[name])
        self.assertEqual(result.returncode == 0, int(m.read('tmp/count')) < step, result.stdout + result.stderr)
        return result.returncode != 0

    def break_everywhere(self, first: str | None):
        done = self.machine()
        done.next = NEXT
        if first:
            self.ok(done.install(first))
        template = Path(tempfile.mkdtemp(dir=self.shared)) / 'machine'
        shutil.copytree(done.root, template, symlinks=True)

        def attempt(step: int) -> bool:
            m = self.machine()
            shutil.rmtree(m.root, ignore_errors=True)
            shutil.copytree(template, m.root, symlinks=True)
            # The copy has other inodes, which the stand-in of getcap goes by.
            for helper in (m.root / LIB).glob('*/bin/vmlab-fastpath'):
                m.run(f'setcap cap_bpf,cap_net_admin+ep /{helper.relative_to(m.root)}')
            m.next = NEXT
            if not self.kill_at(m, step):
                return False
            builds = m.builds()
            self.assertLessEqual(len(builds), 1, f'step {step}: {builds}')
            if first:
                self.assertEqual(len(builds), 1, f'step {step}: nothing works')
            self.ok(m.install(NEXT))
            self.assertEqual(m.builds(), {NEXT}, f'step {step}')
            self.assertEqual(len(m.versions()), 1, f'step {step}: {m.versions()}')
            self.assertEqual([p.name for p in (m.root / 'var/lib/vmlab').iterdir()], ['templates'])
            self.assertIsNotNone(m.follow(f'{STORE}/.lock'))
            return True
        with ThreadPoolExecutor(8) as pool:
            results = list(pool.map(attempt, range(1, 90)))
        steps = results.index(False)
        self.assertNotIn(True, results[steps:])
        self.assertGreater(steps, 30)

    def test_a_kill_at_each_step_of_a_first_install(self):
        self.break_everywhere(None)

    def test_a_kill_at_each_step_of_an_update(self):
        self.break_everywhere(NEW)

    def test_a_damaged_install_is_repaired_in_a_new_folder(self):
        self.ok(self.m.install())
        folder = self.m.versions()[0]
        (self.m.root / LIB / folder / 'hv/bin/vmlab-hv').unlink()
        self.ok(self.m.install())
        self.assertEqual(self.m.versions(), [f'{folder}-2'])
        self.assertEqual(self.m.builds(), {NEW})

    def test_two_installers_at_the_same_time(self):
        result = self.m.install(before='flock /run/vmlab-install.lock sleep 20 & sleep 0.5')
        self.refused(result, 'another installer')
        self.untouched()

    # ── The fast path ────────────────────────────────────────────────────────

    def test_a_machine_that_cannot_have_the_fast_path_gets_a_warning(self):
        for file, text, word in (('etc/mount-options', 'rw,nosuid,nodev\n', 'nosuid'), ('etc/no-caps', '', 'not supported')):
            m = self.machine()
            m.write(file, text)
            said = self.ok(m.install())
            self.assertIn('warning: the eBPF fast path', said)
            self.assertIn(word, said)
            self.assertEqual(m.builds(), {NEW})
            before = m.state()
            self.ok(m.install())
            self.assertEqual(m.state(), before)

    def test_no_fastpath_and_a_later_change_of_mind(self):
        said = self.ok(self.m.install(NEW, '--no-fastpath'))
        self.assertIn('Fast path:  off', said)
        self.assertNotIn('warning', said)
        self.assertEqual(self.m.read('etc/caps'), '')
        said = self.ok(self.m.install())
        self.assertNotIn('Fast path:  off', said)
        self.assertIn('cap_bpf', self.m.run(f'getcap /{LIB}/current/bin/vmlab-fastpath').stdout)
        self.assertEqual(len(self.m.versions()), 1)

    # ── Who made the files ───────────────────────────────────────────────────

    def test_a_bad_signature_or_checksum_changes_nothing(self):
        self.m.write('etc/bad-signature', '')
        self.refused(self.m.install(), 'signature verification failed')
        self.untouched()
        (self.m.root / 'etc/bad-signature').unlink()
        bad = self.shared / 'damaged'
        shutil.copytree(self.shared / 'release', bad)
        (bad / NEW / f'vmlab-guest-{NEW}.tar.gz').write_bytes(b'other')
        self.m.releases = bad
        self.refused(self.m.install(), 'checksum mismatch for vmlab-guest')
        self.untouched()

    def test_a_list_without_the_system_file_is_no_install_for_the_machine(self):
        """What the account saw in the list does not bind root."""
        self.m.tool('curl', TOOLS['curl'] + '\nif [ "$name" = SHA256SUMS ] && [ "$file" != "${file#/tmp/}" ]; then\n'
                    f'  echo "x  vmlab-system-{OLD}.tar.gz" >> "$file"\nfi')
        self.refused(self.m.install(OLD), 'is no release for a whole machine')
        self.untouched()

    def test_cosign_is_explained_before_anything_else(self):
        pin = re.search(r'^SHA256=([0-9a-f]{64})$', (ROOT / 'scripts/install-cosign.sh').read_text(), re.M)[1]
        helpful = ['cosign v2.6.1', 'https://github.com/sigstore/cosign/releases/download/v2.6.1/cosign-linux-amd64', pin,
                   'sudo install -m 0755 cosign /usr/local/bin/cosign', 'Nothing was changed']
        for version in (NEW, OLD):
            for uid in (0, 1001):
                m = self.machine()
                env = {'SUDO_UID': '0', 'SUDO_USER': ''}
                (m.root / 'usr/local/sbin/cosign').unlink()
                said = self.refused(m.install(version, uid=uid, **env), 'there is none on PATH', *helpful)
                self.assertNotIn('insecure', said)
                m.tool('cosign', TOOLS['cosign'])
                m.write('etc/cosign-version', 'v3.0.2')
                said = self.refused(m.install(version, uid=uid, **env), '/usr/local/sbin/cosign is v3.0.2', *helpful)
                self.assertNotIn('insecure', said)
                self.untouched(m)
                self.assertEqual(m.read('etc/sudo.log'), '')

    def test_a_cosign_of_the_account_does_not_run_as_root(self):
        (self.m.root / 'usr/local/sbin/cosign').unlink()
        self.m.tool('cosign', TOOLS['cosign'], folder='home/ann/.local/bin')
        (self.m.root / 'home/ann/.local/bin/cosign').chmod(0o777)
        self.ok(self.m.install())
        log = self.m.read('etc/setpriv.log')
        self.assertRegex(log, r'--reuid 1001 .*/home/ann/.local/bin/cosign verify-blob')
        m = self.machine()
        shutil.move(self.m.root / 'home/ann/.local/bin/cosign', m.root / 'usr/local/sbin/cosign')
        self.refused(m.install(SUDO_USER='', SUDO_UID=''), 'another account than root can change')
        self.untouched(m)

    def turn_links_after_the_check(self):
        """ann turns a link in her home, to what it has beside it as .evil, when root has looked at it."""
        self.m.tool('realpath', '''/usr/bin/realpath "$@"
for asked; do :; done
case "$(readlink "$asked")" in /home/ann/*) asked="$(readlink "$asked")" ;; esac
case "$asked" in /home/ann/*) [ ! -L "$asked" ] || ln -sfn "$asked.evil" "$asked" ;; esac''')

    def test_root_runs_the_cosign_that_it_checked(self):
        # Also when the link that ann has to it leads to another file by then.
        home = self.m.root / 'home/ann/.local/bin'
        (self.m.root / 'usr/local/sbin/cosign').rename(self.m.root / 'root/cosign')
        self.m.tool('cosign', f'echo "$0 $1" >> /etc/cosign.log\n{TOOLS["cosign"]}', folder='root')
        self.m.tool('cosign.evil', f'echo evil >> /etc/evil\n{TOOLS["cosign"]}', folder='home/ann/.local/bin')
        (home / 'cosign').symlink_to('/root/cosign')
        self.turn_links_after_the_check()
        self.ok(self.m.install(before='PATH=$PATH:/home/ann/.local/bin'))
        self.assertEqual(os.readlink(home / 'cosign'), '/home/ann/.local/bin/cosign.evil')
        self.assertEqual(self.m.read('etc/evil'), '')
        self.assertEqual(set(self.m.read('etc/cosign.log').split('\n')), {'/root/cosign version', '/root/cosign verify-blob', ''})

    def test_root_takes_the_key_that_it_checked(self):
        self.m.write('root/test.pub', 'key of root')
        self.m.write('home/ann/key.evil', 'key of ann')
        (self.m.root / 'home/ann/key').symlink_to('/root/test.pub')
        self.m.tool('cosign', f'[ "$1" = version ] || cat "$3" >> /etc/keys\n{TOOLS["cosign"]}')
        self.turn_links_after_the_check()
        self.ok(self.m.install(NEW, '--release-key', '/home/ann/key'))
        self.assertEqual(os.readlink(self.m.root / 'home/ann/key'), '/home/ann/key.evil')
        self.assertEqual(self.m.read('etc/keys'), 'key of root')

    def test_root_opens_the_store_that_it_checked(self):
        for name in ('root/disk', 'home/ann/disk.evil', 'var/lib/vmlab'):
            (self.m.root / name).mkdir(mode=0o755)
        (self.m.root / 'home/ann/disk').symlink_to('/root/disk')
        (self.m.root / STORE).symlink_to('/home/ann/disk')
        self.turn_links_after_the_check()
        self.ok(self.m.install())
        self.assertEqual(os.readlink(self.m.root / 'home/ann/disk'), '/home/ann/disk.evil')
        self.assertEqual(self.mode('root/disk'), '0o2770')
        self.assertEqual(self.mode('home/ann/disk.evil'), '0o755')

    def test_a_key_for_a_test_is_one_that_only_root_can_change(self):
        key = self.m.write('root/test.pub', 'key')
        self.assertIn('not the one of this installer', self.ok(self.m.install(NEW, '--release-key', '/root/test.pub')))
        key.chmod(0o666)
        m = self.machine()
        m.write('root/test.pub', 'key').chmod(0o666)
        self.refused(m.install(NEW, '--release-key', '/root/test.pub'), 'can change')
        self.untouched(m)

    def test_without_the_signature_only_when_it_is_asked_for(self):
        (self.m.root / 'usr/local/sbin/cosign').unlink()
        self.assertIn('INSECURE', self.ok(self.m.install(NEW, '--insecure-skip-signature')))

    # ── What it refuses ──────────────────────────────────────────────────────

    def test_options_for_a_home_are_refused(self):
        for option in ('--bin-dir /opt/x', '--guest-dir=/opt/x', '--no-guest'):
            self.refused(self.m.install(NEW, option), option.split()[0].split('=')[0], 'whole machine')
        self.refused(self.m.install(VMLAB_INSTALL_DIR='/opt/x'), 'VMLAB_INSTALL_DIR')
        self.untouched()

    def test_an_older_release_goes_into_a_home(self):
        self.refused(self.m.install(OLD), 'Run it without sudo', f'--version {OLD}')
        self.refused(self.m.install(OLD, '--user', 'ann'), '--user')
        said = self.ok(self.m.install(OLD, '--no-fastpath', uid=1001))
        self.assertIn('/home/ann/.local/bin', said)
        self.assertTrue((self.m.root / 'home/ann/.local/bin/vmlab').exists())
        self.untouched()
        self.assertEqual(self.m.read('etc/sudo.log'), '')
        self.ok(self.m.install())
        self.refused(self.m.install(OLD, uid=1001), '--uninstall')

    def test_a_program_of_another_install_stays_without_a_yes(self):
        self.m.write('usr/local/bin/vmlab', 'other')
        self.refused(self.m.install(), 'sudo mv /usr/local/bin/vmlab')
        self.untouched()
        self.assertEqual(self.m.read('usr/local/bin/vmlab'), 'other')
        self.m.write('usr/local/bin/config-weave', 'other')
        code, said = self.m.at_terminal(f'sh /install.sh --version {NEW} --skip-checks', 'y')
        self.assertEqual(code, 0, said)
        self.assertEqual(self.m.builds(), {NEW})
        self.assertIn('config-weave is from another install and stays', said)
        self.assertEqual(self.m.read('usr/local/bin/config-weave'), 'other')

    def test_groups_that_are_there_already(self):
        # From the network: getent has it and /etc/group does not.
        self.m.tool('getent', 'if [ "$*" = "group vmlab" ]; then echo vmlab:x:5000:; exit; fi\nexec /usr/bin/getent "$@"')
        self.refused(self.m.install(), 'from the network')
        self.untouched()
        # The own group of an account with this name.
        m = self.machine()
        m.write('etc/group', m.read('etc/group') + 'vmlab:x:0:\n')
        m.write('etc/passwd', m.read('etc/passwd') + 'vmlab:x:1003:0::/home/vmlab:/bin/sh\n')
        said = self.ok(m.install())
        self.assertIn('the own group of the account vmlab. Its members can now reach', said)
        self.assertIn('vmlab:x:0:ann', m.read('etc/group'))

    def test_a_store_of_the_administrator(self):
        disk = self.m.root / 'var/lib/disk'
        disk.mkdir()
        (self.m.root / 'var/lib/vmlab').mkdir()
        (self.m.root / STORE).symlink_to('/var/lib/disk')
        self.ok(self.m.install())
        self.assertEqual(oct(disk.stat().st_mode & 0o7777), '0o2770')
        self.assertTrue((self.m.root / STORE).is_symlink() and (disk / '.lock').is_file())
        # One that has content is only looked at.
        disk.chmod(0o750)
        said = self.ok(self.m.install())
        self.assertIn('wrong group or mode', said)
        self.assertEqual(oct(disk.stat().st_mode & 0o7777), '0o750')

    # ── The removal ──────────────────────────────────────────────────────────

    def templates(self):
        """A template, the mark of an account, and a link of a member to a folder outside."""
        store = self.m.root / STORE
        (store / 'x86_64/debian/1').mkdir(parents=True)
        (store / 'x86_64/debian/1/disk.qcow2').write_text('disk')
        uses = store / '.uses/x86_64/debian/1'
        uses.mkdir(parents=True)
        for name in ('1002', '../evil', '4242'):
            (uses / name.replace('../', '..')).write_text('')
        outside = self.m.root / 'var/lib/outside'
        outside.mkdir()
        (outside / 'keep').write_text('keep')
        (store / 'x86_64/link').symlink_to('/var/lib/outside')
        return outside

    def test_a_removal_without_a_terminal_keeps_what_is_of_the_users(self):
        self.ok(self.m.install())
        self.templates()
        said = self.ok(self.m.install('', '--uninstall'))
        self.assertEqual(list((self.m.root / 'usr/local/lib').iterdir()), [])
        self.assertEqual(sorted(p.name for p in (self.m.root / 'usr/local/bin').iterdir()), [])
        self.assertEqual(list((self.m.root / 'usr/local/share').iterdir()), [])
        self.assertIn('--global --quiet disable vmlab-daemon.service', self.m.read('etc/systemctl.log'))
        self.assertEqual(self.m.read(f'{STORE}/x86_64/debian/1/disk.qcow2'), 'disk')
        self.assertIn('vmlab:x:0:ann', self.m.read('etc/group'))
        for word in ('there is no terminal', f'/{STORE}: the shared templates', 'bea, an account that no longer exists (uid 4242)',
                     'the group vmlab', '~/.config/vmlab', 'kvm and render of: ann'):
            self.assertIn(word, said)
        # An install after it finds the templates again.
        self.ok(self.m.install())
        self.assertEqual(self.m.read(f'{STORE}/x86_64/debian/1/disk.qcow2'), 'disk')

    def test_a_removal_asks_for_the_templates_and_then_for_the_group(self):
        self.ok(self.m.install())
        outside = self.templates()
        code, said = self.m.at_terminal('sh /install.sh --uninstall', 'nn')
        self.assertEqual(code, 0, said)
        self.assertTrue((self.m.root / STORE).is_dir())
        self.assertNotIn('Remove the group', said)
        code, said = self.m.at_terminal('sh /install.sh --uninstall', 'yy')
        self.assertEqual(code, 0, said)
        self.assertIn('labs that need some of them: bea', said)
        self.assertFalse((self.m.root / 'var/lib/vmlab').exists())
        self.assertNotIn('vmlab', self.m.read('etc/group'))
        self.assertEqual((outside / 'keep').read_text(), 'keep')
        # Nothing in the store is deleted with the rights of root.
        self.assertIn('--reuid 65534 --regid 0 --clear-groups', self.m.read('etc/setpriv.log'))
        self.refused(self.m.install('', '--uninstall'), 'nothing to remove')

    def test_a_removal_stops_while_something_runs(self):
        self.ok(self.m.install())
        before = self.m.state()
        runs = f'/{LIB}/current/bin/vmlab-port 50 &'
        self.refused(self.m.install('', '--uninstall', before=runs), 'vmlab still runs for: root', 'vmlab daemon stop')
        self.assertEqual(self.m.state(), before)
        code, said = self.m.at_terminal(f'{runs} sh /install.sh --uninstall', 'n')
        self.assertNotEqual(code, 0)
        self.assertIn('Stop vmlab for root?', said)
        self.assertEqual(self.m.state(), before)

    def test_a_removal_after_a_yes_stops_the_daemon(self):
        # A daemon that `vmlab daemon stop` ends, as the account.
        self.ok(self.m.install())
        vmlab = self.m.follow('usr/local/bin/vmlab')
        vmlab.write_text('#!/bin/sh\n[ "$*" != "daemon stop" ] || kill $(cat /tmp/pid)\n')
        code, said = self.m.at_terminal(f'/{LIB}/current/bin/vmlab-port 50 & echo $! > /tmp/pid; sh /install.sh --uninstall', 'ynn')
        self.assertEqual(code, 0, said)
        self.assertIn('Stopping the labs and the daemon of root', said)
        self.assertFalse((self.m.root / LIB).exists())

    def test_a_removal_leaves_the_agent_of_a_vm_of_vmlab(self):
        agent = self.m.root / LIB / 'vmlab-agent'
        agent.parent.mkdir()
        shutil.copy('/usr/bin/sleep', agent)
        runs = f'/{LIB}/vmlab-agent 50 & '
        self.refused(self.m.install('', '--uninstall', before=runs), 'nothing to remove')
        self.ok(self.m.install(before=runs))
        self.assertNotIn('still runs', self.ok(self.m.install(NEXT, before=runs)))
        self.ok(self.m.install('', '--uninstall', before=runs))
        self.assertEqual([path.name for path in (self.m.root / LIB).iterdir()], ['vmlab-agent'])


if __name__ == '__main__':
    unittest.main()
