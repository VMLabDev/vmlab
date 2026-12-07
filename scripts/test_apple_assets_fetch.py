"""Tests of scripts/apple_assets_fetch.py (`just apple-assets::fetch`,
`::verify` and `::link`).

Every download comes from a local HTTP server on 127.0.0.1 that serves
made-up bytes, never an Apple file, and never Apple's URL (PRD §22.9, rule C2).
"""
import hashlib
import http.server
import os
import pathlib
import shutil
import stat
import subprocess
import sys
import tempfile
import threading
import unittest

ROOT = pathlib.Path(__file__).resolve().parent.parent
SCRIPT = ROOT / 'scripts/apple_assets_fetch.py'
DATA = bytes(range(256)) * 4096 + b'made-up bytes, not an Apple file'


class Handler(http.server.BaseHTTPRequestHandler):
    data = DATA
    honor_range = True
    requests = []

    def do_GET(self):
        wanted = self.headers.get('Range')
        type(self).requests.append(wanted)
        start = 0
        if wanted and self.honor_range:
            start = int(wanted.removeprefix('bytes=').split('-')[0])
            if start >= len(self.data):
                self.send_response(416)
                self.send_header('Content-Length', '0')
                self.end_headers()
                return
            self.send_response(206)
            self.send_header('Content-Range', f'bytes {start}-{len(self.data) - 1}/{len(self.data)}')
        else:
            self.send_response(200)
        body = self.data[start:]
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


class FetchTest(unittest.TestCase):
    def setUp(self):
        self.dir = pathlib.Path(tempfile.mkdtemp(prefix='apple-assets-fetch-'))
        self.addCleanup(self.remove_dir)
        Handler.data = DATA
        Handler.honor_range = True
        Handler.requests = []
        self.server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Handler)
        thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        thread.start()
        self.addCleanup(thread.join)
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)
        self.url = f'http://127.0.0.1:{self.server.server_address[1]}/restore.ipsw'
        self.assets = self.dir / 'assets'
        self.target = self.assets / 'macos/99.0/restore.ipsw'
        self.part = self.target.with_name('restore.ipsw.part')
        self.manifest(DATA)

    def remove_dir(self):
        # The fetched file and its directory are read-only or not: make them
        # writable so that the temporary tree can go.
        for path in self.dir.rglob('*'):
            if not path.is_symlink():
                path.chmod(path.stat().st_mode | stat.S_IWUSR)
        shutil.rmtree(self.dir)

    def manifest(self, data, size=None, sha1=None, sha256=''):
        self.manifest_path = self.dir / 'MANIFEST.toml'
        self.manifest_path.write_text(f'''schema = 1

[[asset]]
name = "restore-image"
file = "a stand-in for the restore image"
source = "the local test server"
path = "macos/{{version}}/restore.ipsw"
version = "99.0"
stage = "template build"
size = {len(data) if size is None else size}
sha256 = "{sha256}"
url = "{self.url}"
sha1 = "{hashlib.sha1(data).hexdigest() if sha1 is None else sha1}"
''')

    def run_script(self, *args, env=None):
        environment = {k: v for k, v in os.environ.items()
                       if k not in ('CI', 'VMLAB_APPLE_ASSETS')}
        environment.update(env or {})
        command = [sys.executable, '-I', str(SCRIPT), *args, '--manifest', str(self.manifest_path)]
        if '--root' not in args:
            command += ['--root', str(self.dir / 'checkout')]
        return subprocess.run(command, capture_output=True, text=True, env=environment)

    def fetch(self, **kwargs):
        return self.run_script('fetch', '--dir', str(self.assets), **kwargs)

    def test_a_fetch_downloads_checks_renames_and_makes_read_only(self):
        result = self.fetch()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.target.read_bytes(), DATA)
        self.assertFalse(self.part.exists())
        self.assertEqual(self.target.stat().st_mode & 0o222, 0)
        self.assertIn(f'sha256 {hashlib.sha256(DATA).hexdigest()}', result.stdout)
        self.assertEqual(Handler.requests, [None])

    def test_a_correct_file_is_left_alone(self):
        self.assertEqual(self.fetch().returncode, 0)
        result = self.fetch()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('already there and correct', result.stdout)
        self.assertEqual(Handler.requests, [None])

    def test_a_part_file_is_resumed(self):
        half = len(DATA) // 2
        self.part.parent.mkdir(parents=True)
        self.part.write_bytes(DATA[:half])
        result = self.fetch()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f'resuming at byte {half}', result.stdout)
        self.assertEqual(Handler.requests, [f'bytes={half}-'])
        self.assertEqual(self.target.read_bytes(), DATA)

    def test_a_server_that_does_not_resume_starts_over(self):
        Handler.honor_range = False
        self.part.parent.mkdir(parents=True)
        self.part.write_bytes(b'garbage at the start')
        result = self.fetch()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('starting over', result.stdout)
        self.assertEqual(self.target.read_bytes(), DATA)

    def test_a_complete_part_file_is_checked_and_renamed(self):
        self.part.parent.mkdir(parents=True)
        self.part.write_bytes(DATA)
        result = self.fetch()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(Handler.requests, [f'bytes={len(DATA)}-'])
        self.assertEqual(self.target.read_bytes(), DATA)

    def test_a_longer_file_than_the_manifest_size_is_refused_and_removed(self):
        self.manifest(DATA, size=len(DATA) - 10)
        result = self.fetch()
        self.assertEqual(result.returncode, 1)
        self.assertIn(f'size {len(DATA)}', result.stderr)
        self.assertFalse(self.part.exists())
        self.assertFalse(self.target.exists())

    def test_a_short_download_is_kept_for_a_resume(self):
        self.manifest(DATA, size=len(DATA) + 10)
        result = self.fetch()
        self.assertEqual(result.returncode, 1)
        self.assertIn('run fetch again to resume', result.stderr)
        self.assertEqual(self.part.read_bytes(), DATA)
        self.assertFalse(self.target.exists())

    def test_a_wrong_sha1_is_refused_and_removed(self):
        self.manifest(DATA, sha1='0' * 40)
        result = self.fetch()
        self.assertEqual(result.returncode, 1)
        self.assertIn('SHA-1', result.stderr)
        self.assertFalse(self.part.exists())
        self.assertFalse(self.target.exists())

    def test_a_wrong_sha256_is_refused_once_the_manifest_has_one(self):
        self.manifest(DATA, sha256='0' * 64)
        result = self.fetch()
        self.assertEqual(result.returncode, 1)
        self.assertIn('SHA-256', result.stderr)
        self.assertFalse(self.target.exists())

    def test_too_little_free_space_is_refused_before_a_request(self):
        self.manifest(DATA, size=1 << 62)
        result = self.fetch()
        self.assertEqual(result.returncode, 1)
        self.assertIn('bytes free', result.stderr)
        self.assertEqual(Handler.requests, [])

    def test_every_command_refuses_under_ci(self):
        for command in ('fetch', 'verify', 'link'):
            result = self.run_script(command, '--dir', str(self.assets), env={'CI': 'true'})
            self.assertEqual(result.returncode, 2, command)
            self.assertIn('CI is set', result.stderr)
        self.assertEqual(Handler.requests, [])
        self.assertFalse(self.assets.exists())

    def test_the_directory_comes_from_the_environment(self):
        result = self.run_script('fetch', env={'VMLAB_APPLE_ASSETS': str(self.assets)})
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.target.read_bytes(), DATA)

    def test_verify_checks_a_file_already_there(self):
        result = self.run_script('verify', '--dir', str(self.assets))
        self.assertEqual(result.returncode, 1)
        self.assertIn('absent', result.stderr)
        self.target.parent.mkdir(parents=True)
        self.target.write_bytes(DATA)
        result = self.run_script('verify', '--dir', str(self.assets))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f'sha256 {hashlib.sha256(DATA).hexdigest()}', result.stdout)
        self.target.write_bytes(DATA[:-1] + b'!')
        result = self.run_script('verify', '--dir', str(self.assets))
        self.assertEqual(result.returncode, 1)
        self.assertIn('SHA-1', result.stderr)
        self.assertEqual(Handler.requests, [])

    def test_link_points_the_checkout_at_the_shared_directory(self):
        checkout = self.dir / 'checkout'
        place = checkout / 'hv/apple-assets/macos/99.0/restore.ipsw'
        env = {'VMLAB_APPLE_ASSETS': str(self.assets)}
        result = self.run_script('link', env=env)
        self.assertEqual(result.returncode, 1)
        self.assertIn('absent', result.stderr)
        self.assertEqual(self.fetch().returncode, 0)
        result = self.run_script('link', env=env)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(place.is_symlink())
        self.assertEqual(place.resolve(), self.target.resolve())
        self.assertEqual(place.read_bytes(), DATA)
        result = self.run_script('link', env=env)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('already there', result.stdout)
        place.unlink()
        place.write_bytes(b'a file of its own')
        result = self.run_script('link', env=env)
        self.assertEqual(result.returncode, 1)
        self.assertIn('a file is there', result.stderr)

    def test_link_without_a_shared_directory_refuses(self):
        result = self.run_script('link')
        self.assertEqual(result.returncode, 1)
        self.assertIn('VMLAB_APPLE_ASSETS is not set', result.stderr)


if __name__ == '__main__':
    unittest.main()
