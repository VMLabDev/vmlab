import hashlib
from http.server import BaseHTTPRequestHandler, HTTPServer
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
from threading import Thread
import unittest


GUEST = Path(__file__).resolve().parents[1] / "guest"
ASSET_SCRIPT = GUEST / "build-asset.sh"
VERSION = "6.12.999-r0"
PACKAGE = f"linux-virt-{VERSION}.apk"
DATA = b"fixture APK"
SHA = hashlib.sha256(DATA).hexdigest()


class InitramfsTest(unittest.TestCase):
    def test_balloon_module_and_cinit_load_list(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "root"
            (root / "etc").mkdir(parents=True)
            kernel = Path(tmp) / "6.12-virt"
            kernel.mkdir()
            module = "virtio_balloon.ko.gz"
            (kernel / module).touch()
            (kernel / "modules.dep").write_text(f"{module}:\n")
            # Model every other requested driver as built in.
            subprocess.run([
                "bash", "-c", """
                set -eu
                source "$1"
                printf '%s.ko\\n' "${WANTED_MODULES[@]}" >"$3/modules.builtin"
                stage_modules x86_64 "$2" "$4" "$3"
                """, "bash", ASSET_SCRIPT, root, kernel, tmp,
            ], check=True)
            self.assertTrue((root / "lib/modules" / kernel.name / module).is_file())
            self.assertEqual((root / "etc/vmlab-modules").read_text(), "virtio_balloon\n")


class GuestApkTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.cache = self.root / "cache"
        self.cache.mkdir()
        self.apk = self.cache / f"x86_64--{PACKAGE}"
        self.requests = []
        self.responses = {}

        class Mirror(BaseHTTPRequestHandler):
            def do_GET(handler):
                self.requests.append(handler.path)
                body = self.responses.get(handler.path)
                handler.send_response(404 if body is None else 200)
                handler.end_headers()
                if body is not None:
                    handler.wfile.write(body)

            def log_message(self, *args):
                pass

        server = HTTPServer(("127.0.0.1", 0), Mirror)
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        self.addCleanup(server.server_close)
        self.addCleanup(thread.join)
        self.addCleanup(server.shutdown)
        self.env = {
            **os.environ,
            "VMLAB_APK_CACHE_DIR": str(self.cache),
            "VMLAB_ALPINE_MIRROR": f"http://127.0.0.1:{server.server_port}",
            "NO_PROXY": "127.0.0.1",
            "no_proxy": "127.0.0.1",
        }

    def run_bash(self, *args):
        return subprocess.run(
            ["bash", *args], env=self.env, capture_output=True, text=True, timeout=30
        )

    def fetch(self):
        return self.run_bash(
            "-c", 'set -eu; source "$1"; fetch_pkg main linux-virt "$2" "$3" x86_64',
            "bash", ASSET_SCRIPT, VERSION, SHA,
        )

    def test_cache_hit_with_missing_upstream_apk(self):
        self.apk.write_bytes(DATA)
        result = self.fetch()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.strip(), str(self.apk))
        self.assertEqual(self.requests, [])

        self.apk.unlink()
        result = self.fetch()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("404", result.stderr)
        self.assertEqual(list(self.cache.iterdir()), [])

    def test_corrupt_cache_hit_fails_without_downloading(self):
        self.apk.write_bytes(b"corrupt")
        result = self.fetch()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("sha256 mismatch", result.stderr)
        self.assertEqual(self.requests, [])

    def test_default_cache_is_shared_across_branch_target_roots(self):
        del self.env["VMLAB_APK_CACHE_DIR"]
        self.env["XDG_CACHE_HOME"] = str(self.cache)
        self.env["VMLAB_TARGET_ROOT"] = str(self.root / "first-branch")
        self.responses[f"/v3.22/main/x86_64/{PACKAGE}"] = DATA
        expected = self.cache / "vmlab" / "alpine-apk" / self.apk.name
        first = self.fetch()
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertEqual(first.stdout.strip(), str(expected))
        self.assertEqual(expected.read_bytes(), DATA)

        self.env["VMLAB_TARGET_ROOT"] = str(self.root / "second-branch")
        self.responses.clear()
        self.requests.clear()
        second = self.fetch()
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertEqual(second.stdout.strip(), str(expected))
        self.assertEqual(self.requests, [])

    def test_download_is_verified_before_publication(self):
        url = f"/v3.22/main/x86_64/{PACKAGE}"
        self.responses[url] = b"corrupt"
        result = self.fetch()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("sha256 mismatch", result.stderr)
        self.assertEqual(list(self.cache.iterdir()), [])

        self.responses[url] = DATA
        result = self.fetch()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.apk.read_bytes(), DATA)

    def test_busybox_repin_and_offline_fetch_with_different_revisions(self):
        asset = self.root / ASSET_SCRIPT.name
        repin = self.root / "repin-asset.sh"
        shutil.copyfile(ASSET_SCRIPT, asset)
        shutil.copyfile(GUEST / repin.name, repin)
        packages = {
            "x86_64": "busybox-static-1.99.0-r2.apk",
            "aarch64": "busybox-static-1.99.0-r1.apk",
        }
        for arch, package in packages.items():
            index = f"/v3.22/main/{arch}/"
            self.responses[index] = f'<a href="{package}">{package}</a>'.encode()
            self.responses[index + package] = arch.encode()

        result = self.run_bash(repin, "busybox-static")
        self.assertEqual(result.returncode, 0, result.stderr)
        check = self.run_bash(asset, "--check-upstream")
        self.assertEqual(check.returncode, 0, check.stderr)
        self.assertNotIn("warning:", check.stderr)
        self.responses.clear()
        self.requests.clear()
        for arch, package in packages.items():
            result = self.run_bash(
                "-c", 'set -eu; source "$1"; fetch_busybox "$2"', "bash", asset, arch,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            cached = Path(result.stdout.strip())
            self.assertEqual(cached, self.cache / f"{arch}--{package}")
            self.assertEqual(cached.read_bytes(), arch.encode())
        self.assertEqual(self.requests, [])

    def test_upstream_warning_and_deliberate_repin(self):
        asset = self.root / ASSET_SCRIPT.name
        repin = self.root / "repin-asset.sh"
        shutil.copyfile(ASSET_SCRIPT, asset)
        shutil.copyfile(GUEST / repin.name, repin)
        original = asset.read_text()
        old_pin = next(line for line in original.splitlines() if '"main|linux-virt|' in line)
        for arch in ("x86_64", "aarch64"):
            index = f"/v3.22/main/{arch}/"
            self.responses[index] = (
                f'<a href="{PACKAGE}">{PACKAGE}</a>\n'
                '<a href="linux-virt-headers-9.0-r0.apk">headers</a>\n'
            ).encode()
            self.responses[index + PACKAGE] = arch.encode()

        check = self.run_bash(asset, "--check-upstream")
        self.assertEqual(check.returncode, 0, check.stderr)
        self.assertEqual(check.stderr.count("warning:"), 1)
        self.assertIn(f"linux-virt-{VERSION}", check.stderr)
        self.assertEqual(asset.read_text(), original)

        result = self.run_bash(repin)
        self.assertEqual(result.returncode, 0, result.stderr)
        digests = []
        for arch in ("x86_64", "aarch64"):
            cached = (self.cache / f"{arch}--{PACKAGE}").read_bytes()
            self.assertEqual(cached, arch.encode())
            digests.append(hashlib.sha256(cached).hexdigest())
        new_pin = f'  "main|linux-virt|{VERSION}|{"|".join(digests)}"'
        self.assertEqual(asset.read_text(), original.replace(old_pin, new_pin))
