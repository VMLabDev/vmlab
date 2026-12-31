"""Tests of scripts/apple_assets.py and scripts/check_apple_assets.py.

Every Apple file here is made-up bytes with the header magic, never a real
Apple file (PRD §22.9, rule C2).
"""
import io
import pathlib
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
import zipfile

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import apple_assets  # noqa: E402
import check_apple_assets  # noqa: E402

ROOT = pathlib.Path(__file__).resolve().parent.parent
SCRIPT = ROOT / 'scripts/check_apple_assets.py'


def image4(tag, body=b'fake payload, not Apple bytes'):
    """A DER SEQUENCE opening with the IA5String `tag`, as an Image4 does."""
    inner = b'\x16\x04' + tag + body
    if len(inner) < 0x80:
        return b'\x30' + bytes([len(inner)]) + inner
    return b'\x30\x82' + len(inner).to_bytes(2, 'big') + inner


def udif():
    return b'\x00' * 4096 + b'koly' + b'\x00' * 508


def apfs():
    return b'\x00' * 32 + b'NXSB' + b'\x00' * 64


def ipsw():
    data = io.BytesIO()
    with zipfile.ZipFile(data, 'w') as archive:
        archive.writestr('BuildManifest.plist', '<plist>fake</plist>')
        archive.writestr('Firmware/readme.txt', 'fake')
    return data.getvalue()


def plain_zip():
    data = io.BytesIO()
    with zipfile.ZipFile(data, 'w') as archive:
        archive.writestr('notes.txt', 'nothing of Apple here')
    return data.getvalue()


class SignatureTest(unittest.TestCase):
    def test_image4_tags_are_found_with_short_and_long_lengths(self):
        for tag in (b'IMG4', b'IM4P', b'IM4M', b'IM4R'):
            self.assertIsNotNone(apple_assets.image4_tag(image4(tag)), tag)
            self.assertIsNotNone(apple_assets.image4_tag(image4(tag, b'x' * 300)), tag)

    def test_other_der_and_text_are_not_image4(self):
        self.assertIsNone(apple_assets.image4_tag(b'\x30\x06\x16\x04ABCD'))
        self.assertIsNone(apple_assets.image4_tag(b'\x30\x82\x01\x00\x02\x01\x00'))
        self.assertIsNone(apple_assets.image4_tag(b'IMG4 in plain text'))

    def test_disk_images_are_found(self):
        self.assertIn('UDIF', apple_assets.signature(b'', udif()[-512:]))
        self.assertIn('APFS', apple_assets.signature(apfs()[:64], b''))

    def test_ordinary_bytes_have_no_signature(self):
        self.assertIsNone(apple_assets.signature(b'\x7fELF' + b'\x00' * 60, b'\x00' * 512))
        self.assertIsNone(apple_assets.signature(b'QFI\xfb', b''))

    def test_extensions_are_refused_in_any_case(self):
        for name in ('a/restore.ipsw', 'x.IM4P', 'k.img4', 'ap.im4m', 'static.trustcache'):
            self.assertIsNotNone(apple_assets.name_refusal(name), name)
        self.assertIsNone(apple_assets.name_refusal('docs/ipsw.md'))

    def test_the_mark_of_a_template_made_from_apple_files_is_refused(self):
        # Phase macos-m1, A3: the release refuses by the mark.
        for name in ('apple-derived', 'store/aarch64/mac/1/apple-derived'):
            self.assertIn('apple-derived', apple_assets.name_refusal(name), name)
        self.assertIsNone(apple_assets.name_refusal('docs/apple-derived.md'))


class FileTest(unittest.TestCase):
    def setUp(self):
        self.dir = pathlib.Path(tempfile.mkdtemp(prefix='apple-assets-'))
        self.addCleanup(shutil.rmtree, self.dir)
        self.entries = apple_assets.load_manifest()

    def write(self, name, data):
        path = self.dir / name
        path.write_bytes(data)
        return path

    def test_each_container_is_refused_whatever_its_name(self):
        for name, data in (('a.bin', image4(b'IM4P')), ('b.bin', udif()),
                           ('c.bin', apfs()), ('d.zip', ipsw())):
            self.assertIsNotNone(apple_assets.file_refusal(self.write(name, data), self.entries),
                                 name)

    def test_a_plain_zip_passes(self):
        self.assertIsNone(apple_assets.file_refusal(self.write('a.zip', plain_zip()),
                                                    self.entries))

    def test_a_manifest_digest_is_refused(self):
        data = b'stand-in for a known Apple file'
        entry = dict(self.entries[0], version='99.0', size=len(data),
                     sha256=__import__('hashlib').sha256(data).hexdigest())
        why = apple_assets.file_refusal(self.write('renamed.bin', data), [entry])
        self.assertIn('restore-image', why)
        self.assertIsNone(apple_assets.file_refusal(self.write('other.bin', b'x' * len(data)),
                                                    [entry]))

    def test_tar_members_are_refused(self):
        path = self.dir / 'bundle.tar.gz'
        with tarfile.open(path, 'w:gz') as archive:
            for name, data in (('ok.txt', b'fine'), ('fw/kernel.bin', image4(b'IMG4')),
                               ('fw/static.trustcache', b'x'), ('fw/x.zip', ipsw())):
                info = tarfile.TarInfo(name)
                info.size = len(data)
                archive.addfile(info, io.BytesIO(data))
        found = dict(apple_assets.release_refusals([path], self.entries))
        self.assertEqual(sorted(found), ['bundle.tar.gz:fw/kernel.bin',
                                         'bundle.tar.gz:fw/static.trustcache',
                                         'bundle.tar.gz:fw/x.zip'])

    def test_require_skips_naming_the_path(self):
        # An empty root: a checkout where the user has linked the file (F5)
        # must still pass this test.
        with self.assertRaises(unittest.SkipTest) as caught:
            apple_assets.require('restore-image', root=self.dir)
        self.assertIn('hv/apple-assets/macos/', str(caught.exception))
        manifest = self.dir / 'MANIFEST.toml'
        manifest.write_text(apple_assets.MANIFEST.read_text().replace('version = "13.5"',
                                                                      'version = "99.0"'))
        with self.assertRaises(unittest.SkipTest) as caught:
            apple_assets.require('restore-image', manifest=manifest, root=self.dir)
        self.assertIn('hv/apple-assets/macos/99.0/restore.ipsw', str(caught.exception))
        found = self.dir / 'hv/apple-assets/macos/99.0/restore.ipsw'
        found.parent.mkdir(parents=True)
        found.write_bytes(b'stand-in')
        self.assertEqual(apple_assets.require('restore-image', manifest=manifest,
                                              root=self.dir), found)


class ManifestTest(unittest.TestCase):
    def test_the_repository_manifest_loads(self):
        entries = apple_assets.load_manifest()
        self.assertTrue(entries)

    def test_malformed_manifests_are_refused(self):
        good = apple_assets.MANIFEST.read_text()
        for bad in (good.replace('schema = 1', 'schema = 2'),
                    good.replace('stage = "template build"', 'stage = "ci"'),
                    good.replace('path = "macos/{version}/restore.ipsw"', 'path = "../x"'),
                    good.replace('path = "macos/{version}/restore.ipsw"', 'path = "x.ipsw"')
                        .replace('version = "13.5"', 'version = ""'),
                    re.sub(r'sha256 = "[0-9a-f]*"', 'sha256 = "ABC"', good),
                    re.sub(r'(sha256 = "[0-9a-f]*")', r'\1\nmirror = "x"', good),
                    good.replace('sha1 = "', 'sha1 = "0'),
                    re.sub(r'size = \d+\n', '', good)):
            with tempfile.NamedTemporaryFile('w', suffix='.toml') as file:
                file.write(bad)
                file.flush()
                with self.assertRaises(ValueError):
                    apple_assets.load_manifest(file.name)


class WorkflowTest(unittest.TestCase):
    def test_cache_paths_inline_and_block(self):
        text = ('    with:\n      path: .ci-cache/virgl-*\n'
                '  - with:\n      path: |\n        ~/.cargo\n        hv\n      key: x\n')
        self.assertEqual(check_apple_assets.cache_paths(text), ['.ci-cache/virgl-*', '~/.cargo', 'hv'])

    def test_what_covers_the_directory(self):
        for path in ('.', 'hv', 'hv/', 'hv/**', './hv/apple-assets/macos', '**'):
            self.assertTrue(check_apple_assets.covers_assets(path), path)
        for path in ('.ci-cache/virgl-*', 'hv/target', '~/.cargo'):
            self.assertFalse(check_apple_assets.covers_assets(path), path)


class RepoTest(unittest.TestCase):
    """The check run on a scratch repository built from the real one's
    directory, manifest and docs."""

    def setUp(self):
        self.repo = pathlib.Path(tempfile.mkdtemp(prefix='check-apple-assets-'))
        self.addCleanup(shutil.rmtree, self.repo)
        subprocess.run(['git', '-C', str(self.repo), 'init', '-q'], check=True)
        for name in (*(f'hv/apple-assets/{n}' for n in apple_assets.TRACKED),
                     check_apple_assets.MANUAL, check_apple_assets.PRD):
            target = self.repo / name
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / name, target)
        self.add('.')

    def add(self, *names, force=False):
        args = ['git', '-C', str(self.repo), 'add'] + (['-f'] if force else []) + ['--', *names]
        subprocess.run(args, check=True)

    def write(self, name, data):
        path = self.repo / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)

    def check(self):
        return subprocess.run([sys.executable, str(SCRIPT), str(self.repo)],
                              capture_output=True, text=True)

    def test_clean_repository_passes(self):
        result = self.check()
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_a_tracked_fake_ipsw_fails(self):
        self.write('firmware/restore.ipsw', ipsw())
        self.add('firmware/restore.ipsw')
        result = self.check()
        self.assertEqual(result.returncode, 1)
        self.assertIn('firmware/restore.ipsw', result.stderr)

    def test_an_ipsw_renamed_or_a_header_is_found_by_content(self):
        self.write('data/archive.zip', ipsw())
        self.write('data/blob.bin', image4(b'IM4P'))
        self.write('data/disk.img', udif())
        self.add('data')
        result = self.check()
        self.assertEqual(result.returncode, 1)
        for name in ('data/archive.zip', 'data/blob.bin', 'data/disk.img'):
            self.assertIn(name, result.stderr)

    def test_a_file_in_the_asset_directory_is_ignored_and_fails_when_forced(self):
        self.write('hv/apple-assets/macos/99.0/restore.ipsw', b'stand-in')
        self.write('hv/apple-assets/notes.txt', b'harmless but not allowed')
        self.add('hv/apple-assets')
        self.assertEqual(self.check().returncode, 0)
        self.add('hv/apple-assets/notes.txt', force=True)
        result = self.check()
        self.assertEqual(result.returncode, 1)
        self.assertIn('notes.txt', result.stderr)

    def test_a_workflow_caching_the_directory_fails(self):
        self.assertEqual(check_apple_assets.workflow_problems(self.repo), [])
        self.write('.github/workflows/cache-fixture.yml',
                   b'jobs:\n  a:\n    steps:\n      - uses: actions/cache@v4\n'
                   b'        with:\n          path: hv\n')
        result = self.check()
        self.assertEqual(result.returncode, 1)
        self.assertIn("path 'hv'", result.stderr)

    def test_a_gate_recipe_calling_the_fetch_fails(self):
        self.write('.just/ci/mod.just', b"check:\n\tjust apple-assets::fetch\n")
        self.write('.just/apple-assets/mod.just', b"fetch:\n\tpython3 scripts/apple_assets_fetch.py fetch\n")
        self.add('.just')
        result = self.check()
        self.assertEqual(result.returncode, 1)
        self.assertIn('.just/ci/mod.just: calls apple-assets::', result.stderr)
        self.assertNotIn('.just/apple-assets/mod.just', result.stderr)

    def test_a_fetch_script_without_the_ci_refusal_fails(self):
        self.write(check_apple_assets.FETCH_SCRIPT, b'print("fetching")\n')
        self.add(check_apple_assets.FETCH_SCRIPT)
        result = self.check()
        self.assertEqual(result.returncode, 1)
        self.assertIn('does not refuse to run when CI is set', result.stderr)
        shutil.copyfile(ROOT / check_apple_assets.FETCH_SCRIPT,
                        self.repo / check_apple_assets.FETCH_SCRIPT)
        self.assertEqual(self.check().returncode, 0, self.check().stderr)

    def test_docs_that_do_not_name_the_manifest_fail(self):
        (self.repo / check_apple_assets.MANUAL).write_text('nothing here\n')
        result = self.check()
        self.assertEqual(result.returncode, 1)
        self.assertIn('MANIFEST.toml', result.stderr)


if __name__ == '__main__':
    unittest.main()
