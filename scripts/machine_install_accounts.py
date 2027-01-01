"""install.sh for the whole machine with real accounts, sudo, groups and capabilities, in containers
that are thrown away: `just ci::install-accounts-test [image...]`. It needs docker and a network for
the packages. test_machine_install.py is the part that runs in the merge bar.

ann calls sudo, bea is another account, and eve becomes a member later and attacks the store.
"""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import traceback
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parent))
import test_machine_install as fixture  # noqa: E402

IMAGES = ('debian:trixie', 'ubuntu:24.04', 'ubuntu:26.04', 'fedora:44', 'archlinux:latest')
NEW, NEXT = fixture.NEW, fixture.NEXT
LIB, STORE = f'/{fixture.LIB}', f'/{fixture.STORE}'
PREPARE = '''set -eu
if command -v apt-get >/dev/null; then
  export DEBIAN_FRONTEND=noninteractive
  apt-get -qq update && apt-get -qq install -y --no-install-recommends sudo libcap2-bin >/dev/null 2>&1
elif command -v dnf >/dev/null; then
  dnf -q -y install sudo libcap util-linux util-linux-script findutils diffutils systemd-udev >/dev/null 2>&1
else
  pacman -Syu --noconfirm --needed sudo diffutils >/dev/null 2>&1
fi
getent group kvm >/dev/null || groupadd --system kvm
for name in ann bea eve; do useradd -m -s /bin/sh $name; done
echo 'ann ALL=(ALL) NOPASSWD: ALL' > /etc/sudoers.d/ann
chmod 0440 /etc/sudoers.d/ann
mkdir -p /home/ann/.local/bin
cp /fixture/curl /usr/local/bin/curl
cp /fixture/cosign /home/ann/.local/bin/cosign
chmod 0755 /usr/local/bin/curl /home/ann/.local/bin/cosign
chown -R ann: /home/ann
'''
# The download is slow, so that an attack has time.
CURL = f'#!/bin/sh\nset -eu\nsleep 0.1\n{fixture.TOOLS["curl"]}\n'.replace('echo "$url" >> /etc/urls\n', '')
COSIGN = '''#!/bin/sh
[ "$1" != version ] || { echo "GitVersion: v2.6.1"; exit 0; }
[ "$(id -u)" -ne 0 ] || touch /root/cosign-ran-as-root
id -u > /tmp/cosign-uid-$$
cat "$3" > /dev/null || exit 1
for file in "$5" "$7"; do ! echo evil 2>/dev/null >> "$file" || touch /tmp/cosign-could-write; done
'''
# What ann's other programs can do while the installer runs: change each file of ann, try each one
# of root, and answer for cosign. A new file in a folder that the installer deletes would only end it
# with an error, so the attack makes none there.
ATTACK = '''
while :; do
  for dir in /tmp/tmp.*; do
    [ ! -d "$dir" ] || printf '%064d  vmlab-1.2.3-linux-x86_64\\n%064d  vmlab-system-1.2.3.tar.gz\\n' 0 0 |
      dd of="$dir/SHA256SUMS" conv=nocreat status=none
  done 2>/dev/null
  for file in /usr/local/lib/vmlab/.new-*/download/* /usr/local/lib/vmlab/.new-*/version/bin/*; do
    { echo evil > "$file"; mv -f "$file" /tmp/evil; ln -sf /tmp/evil "$file"; } 2>/dev/null
  done
  printf '#!/bin/sh\\n[ "$1" != version ] || echo "GitVersion: v2.6.1"\\n' > ~/.local/bin/new
  printf '[ "$(id -u)" -ne 0 ] || touch /root/evil-ran\\n' >> ~/.local/bin/new
  chmod 0755 ~/.local/bin/new && mv -f ~/.local/bin/new ~/.local/bin/cosign
  # A link to the cosign of root, which root may run, and then the file above again.
  ln -s /opt/cosign ~/.local/bin/link && mv -fT ~/.local/bin/link ~/.local/bin/cosign
done
'''


class Box:
    def __init__(self, image: str, fixtures: Path, *options: str):
        # Root of a machine may see what others run, and root of a container only with SYS_PTRACE.
        self.name = f'vmlab-install-{uuid.uuid4().hex[:12]}'
        subprocess.run(['docker', 'run', '-d', '--rm', '--init', '--cap-add', 'SYS_PTRACE', '--name', self.name, *options, '-v', f'{fixtures}/release:/release:ro',
                        '-v', f'{fixtures}:/fixture:ro', image, 'sleep', '900'], check=True, capture_output=True)

    def __enter__(self):
        self.ok(PREPARE, timeout=300)
        return self

    def __exit__(self, *_):
        subprocess.run(['docker', 'kill', self.name], capture_output=True)

    def run(self, script: str, user='root', timeout=120):
        words = ['sh', '-c', script] if user == 'root' else ['su', '-', user, '-c', script]
        return subprocess.run(['docker', 'exec', self.name, *words], capture_output=True, text=True, timeout=timeout)

    def ok(self, script: str, user='root', timeout=120) -> str:
        result = self.run(script, user, timeout)
        want(result.returncode == 0, f'{script[:80]}: exit {result.returncode}\n{result.stdout}{result.stderr}')
        return result.stdout + result.stderr

    def install(self, version: str, words='', user='ann') -> str:
        return self.ok(f'PATH=$PATH:~/.local/bin; sh /fixture/install.sh --version {version} --skip-checks {words}', user)

    def can(self, user: str, script: str) -> bool:
        return self.run(script, user).returncode == 0


def want(right: bool, why: str) -> None:
    if not right:
        raise AssertionError(why)


def clean(box: Box, image: str) -> None:
    """I2 to I4, M5 and G1: a clean install while a program of ann attacks it."""
    if image.startswith('debian'):
        # The account that the Debian template has: its own group has the name of ours.
        box.ok('useradd -m vmlab')
    box.ok(f"cat > /tmp/attack <<'END'\n{ATTACK}\nEND\nchmod 0755 /tmp/attack")
    box.ok('install -m 0755 /fixture/cosign /opt/cosign')
    attack = subprocess.Popen(['docker', 'exec', box.name, 'su', '-', 'ann', '-c', 'sh /tmp/attack'], stdout=subprocess.DEVNULL,
                              stderr=subprocess.DEVNULL)
    try:
        said = box.install(NEW)
    finally:
        box.run('pkill -f /tmp/attac[k] || for p in /proc/[0-9]*; do ! grep -qa /tmp/attac[k] $p/cmdline || kill ${p#/proc/}; done 2>/dev/null')
        attack.wait(timeout=20)
    want(not box.can('root', 'ls /root/evil-ran'), 'root ran the cosign of ann')
    want('is installed for the whole machine' in said and 'ann is in the group vmlab' in said, said)
    want(('own group of the account vmlab' in said) == image.startswith('debian'), said)
    for name in ('vmlab', 'vmlab-fastpath', 'vmlab-port'):
        box.ok(f'cmp /release/{NEW}/{name}-{NEW}-linux-x86_64 {LIB}/current/bin/{name}')
    strangers = box.ok(f"find {LIB} ! -user root -o ! -type l -perm /022").strip()
    want(not strangers, f'not of root alone: {strangers}')
    want(box.ok(f'stat -c "%U:%G %a" {LIB}/current/bin/vmlab-fastpath').strip() == 'root:vmlab 750', 'the helper')
    want('cap_bpf' in box.ok(f'getcap {LIB}/current/bin/vmlab-fastpath'), 'no capabilities')
    want(box.ok(f'stat -c "%U:%G %a" {STORE} {STORE}/.lock').split('\n')[:2] == ['root:vmlab 2770', 'root:vmlab 660'], 'the store')
    want({'vmlab', 'kvm'} <= set(box.ok('id -nG ann').split()), 'the groups of ann')
    want('render' not in box.ok('id -nG ann').split() or image.startswith(('debian', 'ubuntu')), 'a group that is not needed')
    want(box.can('ann', f'{LIB}/current/bin/vmlab-fastpath && touch {STORE}/x && rm {STORE}/x'), 'a member cannot use it')
    want(not box.can('bea', f'{LIB}/current/bin/vmlab-fastpath') and not box.can('bea', f'ls {STORE}'), 'an outsider can use it')


def cosign(box: Box) -> None:
    """I2: a cosign of the account runs as the account, and can only read."""
    box.ok('rm -f /home/ann/.local/bin/cosign /tmp/cosign-uid-* /root/cosign-ran-as-root')
    box.ok('install -m 0755 /fixture/cosign /home/ann/.local/bin/cosign')
    # Started with sudo, so root has to find it in the home.
    # Only root can read the key where it is.
    box.ok('chmod 0700 /root && echo key > /root/test.pub')
    box.ok(f'sudo sh /fixture/install.sh --version {NEW} --skip-checks --release-key /root/test.pub', 'ann')
    uids = set(box.ok('cat /tmp/cosign-uid-*').split())
    want(uids == {box.ok('id -u ann').strip()}, f'cosign ran as {uids}')
    want(not box.can('root', 'ls /root/cosign-ran-as-root /tmp/cosign-could-write'), 'cosign had the rights of root')


def update(box: Box) -> None:
    """L5, I3 and I5: an update while programs of two accounts run, and the next member."""
    said = box.ok('sudo sh /fixture/install.sh --user bea', 'ann')
    want('bea is in the group vmlab' in said and 'vmlab' in box.ok('id -nG bea').split(), said)
    for user in ('ann', 'bea'):
        box.ok(f'nohup {LIB}/current/bin/vmlab-port 300 >/dev/null 2>&1 & echo started', user)
    said = box.install(NEXT)
    want('It still runs for: ann, bea' in said, said)
    want(box.ok('vmlab').strip().endswith(f'{NEXT}+abc'), 'the program is the old one')
    want(len(box.ok(f'ls -d {LIB}/1.*').split()) == 2, 'the version that runs is gone')
    want(box.can('bea', f'ls -l /proc/*/exe 2>/dev/null | grep -q "{NEW}-[0-9a-f]*/bin/vmlab-port$"'), 'the file of a running program')
    refused = box.run('sh /fixture/install.sh --uninstall')
    want(refused.returncode != 0 and 'still runs for: ann, bea' in refused.stderr, refused.stderr)
    box.ok('for p in /proc/[0-9]*; do case "$(readlink $p/exe)" in */vmlab-port*) kill ${p#/proc/} ;; esac; done; sleep 1')
    box.install(NEXT)
    want(len(box.ok(f'ls -d {LIB}/1.*').split()) == 1, 'the old version stays')
    want('cap_bpf' in box.ok(f'getcap {LIB}/current/bin/vmlab-fastpath'), 'no capabilities after an update')


def removal(box: Box, image: str) -> None:
    """I6 and W3: a member swaps folders of the store for links while root has it deleted."""
    box.ok('sh /fixture/install.sh --user eve')
    box.ok('mkdir -p /srv/keep/deep && echo keep > /srv/keep/deep/file && chmod -R 0777 /srv/keep && cp -a /srv/keep /etc/keep')
    box.ok(f'''umask 007; cd {STORE}
for i in $(seq 300); do mkdir -p x86_64/t$i/1; echo disk > x86_64/t$i/1/disk; done
mkdir -p .uses/x86_64/t1/1 && : > .uses/x86_64/t1/1/$(id -u) && mkdir closed && chmod 0700 closed && touch closed/file''', 'bea')
    box.ok(f"""cat > /tmp/swap <<'END'
cd {STORE} && while :; do
  for i in $(seq 300); do mv x86_64/t$i/1 x86_64/t$i/old && ln -s /etc/keep x86_64/t$i/1; done
done 2>/dev/null
END""")
    attack = subprocess.Popen(['docker', 'exec', box.name, 'su', '-', 'eve', '-c', 'timeout 20 sh /tmp/swap'], stdout=subprocess.DEVNULL,
                              stderr=subprocess.DEVNULL)
    time.sleep(0.5)
    said = box.ok('(for i in 1 2; do sleep 2; echo y; done) | script -qec "sh /fixture/install.sh --uninstall" /dev/null')
    attack.wait(timeout=30)
    want('labs that need some of them: bea' in said, said)
    want(box.ok('cat /etc/keep/deep/file /srv/keep/deep/file').split() == ['keep', 'keep'], 'the removal followed a link')
    want(not box.can('root', f'ls -d {LIB} /usr/local/bin/vmlab'), 'the programs are there')
    want(not box.can('root', f'ls -d {STORE}'), said)
    left = box.can('root', 'getent group vmlab')
    want(left == image.startswith('debian'), f'the group: {said}')


def nosuid(image: str, fixtures: Path) -> None:
    """I4."""
    with Box(image, fixtures, '--tmpfs', '/usr/local/lib:exec,nosuid') as box:
        said = box.install(NEW)
        want('warning: the eBPF fast path' in said and 'nosuid' in said, said)
        want(box.ok('vmlab').strip().endswith(f'{NEW}+abc'), said)


def check(image: str, fixtures: Path) -> bool:
    started = time.monotonic()
    try:
        with Box(image, fixtures) as box:
            clean(box, image)
            cosign(box)
            update(box)
            removal(box, image)
        if image in ('debian:trixie', 'fedora:44'):
            nosuid(image, fixtures)
    except Exception:
        print(f'{image}: FAILED\n{traceback.format_exc()[-3000:]}', flush=True)
        return False
    print(f'{image}: ok in {time.monotonic() - started:.0f} s', flush=True)
    return True


def main(images: list[str]) -> int:
    with tempfile.TemporaryDirectory() as tmp:
        fixtures = Path(tmp)
        fixtures.chmod(0o755)
        fixture.make_fixtures(fixtures)
        for name, text in (('curl', CURL), ('cosign', COSIGN)):
            (fixtures / name).write_text(text)
        with ThreadPoolExecutor(len(images)) as pool:
            return 0 if all(list(pool.map(lambda image: check(image, fixtures), images))) else 1


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:] or list(IMAGES)))
