"""Exercise AGX render preflight without building virgl or running Docker."""

import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]


class AgxRender(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.bin = Path(folder.name)
        self.env = dict(os.environ, PATH=f"{self.bin}:{os.environ['PATH']}")
        (self.bin / "docker").symlink_to("/bin/false")

    def test_recipe_drains_cargo_and_uses_first_match(self):
        # More than a pipe buffer follows the first match. An early reader exit
        # breaks the writer and pipefail stops the recipe before the binary check.
        cargo = self.bin / "cargo"
        cargo.write_text(f"#!{sys.executable}\n" + """
import json
for name in ["first", "second"]:
    print(json.dumps({"target": {"name": "vmlab_hv_devices"}, "executable": name}))
print("{}\\n" * 500000, end="")
""")
        cargo.chmod(0o700)
        result = subprocess.run(["just", "--no-deps", "ci::agx-render"], cwd=ROOT, env=self.env,
                                capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("agx-render: missing or non-executable test binary: first", result.stderr)

    def test_missing_virgl_directory_names_the_input(self):
        for path in [self.bin / "missing", self.bin / "missing/lib", self.bin / "docker"]:
            with self.subTest(path=path):
                result = subprocess.run(["bash", "hv/scripts/agx-render-lavapipe.sh", sys.executable, path],
                                        cwd=ROOT, env=self.env, capture_output=True, text=True)
                self.assertEqual(result.returncode, 1)
                self.assertIn(f"agx-render: missing or inaccessible virgl lib directory: {path}", result.stderr)
