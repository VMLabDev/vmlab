"""What can be checked of install.ps1 without Windows (docs/plans/windows-install/DESIGN.md).

Its parts that decide are tested in scripts/test_windows_install.ps1, which runs here when
PowerShell is installed, and by hand in Windows PowerShell 5.1. The steps need a Windows VM, with
the copies of scripts/windows_install_copy.py.
"""

import pathlib
import re
import shutil
import subprocess
import unittest

import windows_install_copy

ROOT = pathlib.Path(__file__).resolve().parent.parent
SCRIPT = (ROOT / "install.ps1").read_bytes()
TEXT = SCRIPT.decode("ascii")
INSTALL = (ROOT / "install.sh").read_text()
HERE = re.compile(r"@'\n(.*?)\n'@", re.S)
LINUX = [text for text in HERE.findall(TEXT) if "$ErrorActionPreference" not in text]


def constant(name: str) -> str:
    found = re.findall(rf"^    \${name} = '([^']*)'$", TEXT, re.M)
    assert len(found) == 1, f"{name}: {found}"
    return found[0]


class WindowsInstall(unittest.TestCase):
    def test_a_download_that_was_cut_off_does_nothing(self):
        """Outside of the one function are only its options and the last line, which calls it."""
        outside = [line for line in HERE.sub("''", TEXT).splitlines() if line and not line.startswith((" ", "#"))]
        self.assertEqual(outside[:4], ["param(", ")", "function Install-Vmlab {", "}"])
        self.assertEqual(len(outside), 5)
        self.assertTrue(outside[4].startswith("Install-Vmlab "))
        self.assertEqual(TEXT.splitlines()[-1], outside[4])
        self.assertNotIn(b"\r", SCRIPT)

    def test_it_never_ends_the_window(self):
        own = HERE.sub("''", TEXT)
        self.assertEqual(re.findall(r"^(?!\s*#).*\bexit\b.*$", own, re.M), [TEXT.splitlines()[-1]])

    def test_t3_the_cosign_is_the_one_of_the_releases(self):
        pin = (ROOT / "scripts/install-cosign.sh").read_text()
        version = re.search(r"^VERSION=(.+)$", pin, re.M)[1]
        self.assertEqual(constant("cosignSha"), re.search(r"^SHA256=(.+)$", pin, re.M)[1])
        self.assertEqual(constant("cosignUrl"), re.search(r'^URL="(.+)"$', pin, re.M)[1].replace("$VERSION", version))
        self.assertIn(f"required_cosign={version}\n", INSTALL)

    def test_t2_each_pin_is_a_checksum_and_an_address_of_its_maker(self):
        for name, maker in {"wsl": "github.com/microsoft/WSL", "ubuntu": "releases.ubuntu.com", "cosign": "github.com/sigstore"}.items():
            self.assertRegex(constant(f"{name}Sha"), r"^[0-9a-f]{64}$")
            self.assertTrue(constant(f"{name}Url").startswith(f"https://{maker}/"))
        self.assertIn(f"/{constant('wslVersion')}/wsl.{constant('wslVersion')}.", constant("wslUrl"))

    def test_t3_the_script_never_skips_the_signature(self):
        # B4 only names the option, in the way back that it prints for a version without one.
        way_back = re.search(r"^    function Get-WayBackInside\(.*?^    }$", TEXT, re.M | re.S)[0]
        self.assertNotRegex(way_back, r"Invoke-")
        self.assertEqual(way_back.count("insecure-skip-signature"), 1)
        self.assertNotIn("insecure-skip-signature", TEXT.replace(way_back, ""))

    def test_d3_the_packages_have_what_install_sh_asks_for(self):
        listed = set("".join(re.findall(r"'([^']*)'", re.search(r"\$packages = (.*?)\n\n", TEXT, re.S)[1])).split())
        tools = set(re.findall(r"\bapt=([a-z0-9.-]+);", INSTALL))
        self.assertGreater(len(tools), 8)
        libraries = set(re.search(r"apt-get install -y (libegl1 [^\"]+)\"", INSTALL)[1].split())
        # Its name in Ubuntu 24.04.
        libraries = {name.replace("libpipewire-0.3-0", "libpipewire-0.3-0t64") for name in libraries}
        self.assertEqual((tools | libraries) - listed, set())
        self.assertIn("libxkbcommon-x11-0", listed)

    def test_the_parts_for_linux_parse(self):
        self.assertEqual(len(LINUX), 4)
        for text in LINUX:
            subprocess.run(["sh", "-n"], input=f"main() {{\n{text}\n}}\nmain </dev/null\n", text=True, check=True)

    def test_each_step_can_be_broken_in_a_copy(self):
        steps = windows_install_copy.steps(TEXT)
        self.assertIn("imported", steps)
        self.assertEqual({name for name, linux in steps.items() if linux}, {"mark", "packages", "account", "cosign", "vmlab"})
        for name in steps:
            copy = windows_install_copy.windows(TEXT, "http://a", "http://a/r", True, name, "http://a/dl")
            self.assertNotIn(f"# step: {name}\n", copy)
            self.assertNotIn("https://vmlab.io'", copy)
        self.assertIn("RELEASE_KEY='KEY'", windows_install_copy.linux(INSTALL, "KEY\n"))

    @unittest.skipUnless(shutil.which("pwsh"), "PowerShell is not installed: run scripts/test_windows_install.ps1 in Windows")
    def test_the_parts_that_decide(self):
        run = subprocess.run(["pwsh", "-NoProfile", "-File", ROOT / "scripts/test_windows_install.ps1"], capture_output=True, text=True)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)


if __name__ == "__main__":
    unittest.main()
