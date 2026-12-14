"""Exercise the guest-install recipe with prebuilt fixture assets."""
import os
import shutil
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]


class WindowsTemplateTest(unittest.TestCase):
    def test_balloon_media_requires_driver_and_service(self):
        template = ROOT / 'examples/templates/windows-server-2025'
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            shutil.copy(template / 'fetch-deps.sh', root)
            iso = root / 'virtio-win.iso'
            iso.touch()
            # Supply an extracted ISO fixture at the bsdtar boundary.
            command = """
                set -eu
                bsdtar() {
                    mkdir -p "$4"/{NetKVM,viostor,Balloon}/2k25/amd64
                    touch "$4"/{NetKVM,viostor}/2k25/amd64/driver.inf
                    touch "$4/virtio-win-gt-x64.msi" "$4/Balloon/2k25/amd64/balloon.inf"
                    if [[ $service == yes ]]; then
                        touch "$4/Balloon/2k25/amd64/blnsvr.exe"
                    fi
                }
                source ./fetch-deps.sh
            """
            for service in ('yes', 'no'):
                result = subprocess.run(
                    ['bash', '-c', command], cwd=root, capture_output=True, text=True,
                    env=dict(os.environ, VIRTIO_ISO=str(iso), service=service),
                )
                if service == 'yes':
                    self.assertEqual(result.returncode, 0, result.stderr)
                    drivers = root / 'unattend/drivers/balloon'
                    for name in ('balloon.inf', 'blnsvr.exe'):
                        self.assertTrue((drivers / name).is_file())
                else:
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn('blnsvr.exe', result.stderr)


class GuestInstallTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.home = self.root / 'home'
        self.dest = self.home / '.local/share/vmlab/guest'
        self.dest.parent.mkdir(parents=True)
        dist = self.root / 'guest/dist'
        dist.mkdir(parents=True)
        (dist / 'current-asset').write_text('current')

    def install(self):
        return subprocess.run(
            ['just', '--justfile', str(ROOT / 'justfile'), '--working-directory',
             str(self.root), '--no-deps', 'guest-install'],
            env=dict(os.environ, HOME=str(self.home)), capture_output=True, text=True,
        )

    def test_replaces_old_guest_directory(self):
        stale = self.dest / 'agent/old-target/vmlab-agent'
        stale.parent.mkdir(parents=True)
        stale.write_text('old')

        result = self.install()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(stale.exists(), f'Stale guest asset survived: {stale}')
        self.assertEqual((self.dest / 'current-asset').read_text(), 'current')

    def test_refuses_symlinked_guest_directory(self):
        target = self.root / 'unrelated'
        target.mkdir()
        self.dest.symlink_to(target, target_is_directory=True)

        result = self.install()

        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn('symlink', result.stderr)
        self.assertTrue(self.dest.is_symlink())
        self.assertEqual(list(target.iterdir()), [])
