"""Checks of the script that puts the disk of a macos-m1 boot into memory (card #3053), with small files of our own.
Each run is a process of its own, with a folder of the test in the place of /dev/shm/vmlab-m1."""

import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest


SCRIPT = Path(__file__).with_name("macos-m1-disk.py")
# The script with the folder, the memory and the patience of the test.
START = """
import importlib.util, pathlib, sys
spec = importlib.util.spec_from_file_location("disk", sys.argv[1]); disk = importlib.util.module_from_spec(spec)
spec.loader.exec_module(disk)
disk.FOLDER, disk.MEMINFO = pathlib.Path(sys.argv[2]), pathlib.Path(sys.argv[3]); disk.PATIENCE = 2.0
sys.exit(disk.main(sys.argv[4:]))
"""
# A boot: it opens its disk, writes the path into the file `at`, and stays until the file `go` is there.
BOOT = 'exec 9<>"$DISK"; echo "$DISK" > "$0.part"; mv "$0.part" "$0"; while [ ! -e "$1" ]; do sleep 0.02; done'


class Disk(unittest.TestCase):
    def setUp(self):
        self.top = Path(tempfile.mkdtemp(dir="/dev/shm"))
        self.addCleanup(shutil.rmtree, self.top)
        self.folder, self.work, self.meminfo = self.top / "vmlab-m1", self.top / "work", self.top / "meminfo"
        self.work.mkdir()
        self.base = self.top / "base.img"
        with self.base.open("wb") as file:
            file.write(b"disk")
            file.truncate(1 << 20)
        self.memory(100)

    def memory(self, gigabytes):
        self.meminfo.write_text(f"MemTotal: 1 kB\nMemAvailable:   {gigabytes * 10**9 // 1024} kB\n")

    def start(self, boot, *command):
        words = [sys.executable, "-c", START, SCRIPT, self.folder, self.meminfo, "--card", "1", "--boot", boot]
        words += ["--from", self.base, "--work", self.work, "--", *command]
        child = subprocess.Popen(words, stderr=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        self.addCleanup(self.finish, child)
        return child

    @staticmethod
    def finish(child):
        if child.poll() is None:
            child.kill()
        child.communicate()

    def boot(self, name):
        """A boot that runs: its process and the path of its disk."""
        child = self.start(name, "bash", "-c", BOOT, str(self.top / f"{name}.at"), str(self.top / f"{name}.go"))
        self.addCleanup((self.top / f"{name}.go").touch)
        self.wait(lambda: (self.top / f"{name}.at").exists())
        return child, Path((self.top / f"{name}.at").read_text().strip())

    def go(self, name, child):
        (self.top / f"{name}.go").touch()
        errors = child.communicate(timeout=20)[1]
        self.assertEqual(child.returncode, 0, errors)
        return errors

    def wait(self, done):
        until = time.monotonic() + 20
        while not done():
            self.assertLess(time.monotonic(), until, "nothing came in 20 s")
            time.sleep(0.02)

    def copies(self):
        return sorted(path.name for path in [*self.folder.glob("*.img"), *self.work.glob("*.img")])

    def test_the_copy_is_in_memory_for_the_life_of_the_command(self):
        child, disk = self.boot("a")
        self.assertEqual(disk, self.folder / "1-a.0.img")
        self.assertEqual(disk.read_bytes(), self.base.read_bytes())
        self.assertLess(disk.stat().st_blocks * 512, 1 << 20)
        self.assertEqual((self.folder.stat().st_mode & 0o777, disk.stat().st_mode & 0o777), (0o700, 0o600))
        self.assertIn("100.0 GB of memory available", self.go("a", child))
        self.assertEqual(self.copies(), [])

    def test_the_state_of_the_security_chip_goes_with_the_copy(self):
        # Card #3704: beside the copy, private, and gone with it, in memory and in the work folder.
        state = self.base.with_suffix(".sep-state")
        state.write_bytes(b"sealed")
        state.chmod(0o644)
        for memory, folder, name in [(100, self.folder, "1-a.0"), (80, self.work, "1-a")]:
            with self.subTest(name):
                (self.top / "a.at").unlink(missing_ok=True)
                (self.top / "a.go").unlink(missing_ok=True)
                self.memory(memory)
                child, _ = self.boot("a")
                copy = folder / f"{name}.sep-state"
                self.assertEqual((copy.read_bytes(), copy.stat().st_mode & 0o777), (b"sealed", 0o600))
                copy.write_bytes(b"changed")
                self.go("a", child)
                self.assertEqual((copy.exists(), state.read_bytes()), (False, b"sealed"))
        # A base without one gives the place all the same, and what is made there goes away too.
        state.unlink()
        self.memory(100)
        child = self.start("b", "bash", "-c", 'test ! -e "$SEP_STATE" && echo made > "$SEP_STATE" && echo "$SEP_STATE"')
        said = child.communicate(timeout=20)[0]
        self.assertEqual((child.returncode, said.strip()), (0, str(self.folder / "1-b.0.sep-state")))
        self.assertEqual(list(self.folder.glob("*.sep-state")), [])

    def test_too_little_memory_puts_the_copy_into_the_work_folder(self):
        self.memory(89)
        child, disk = self.boot("a")
        self.assertEqual(disk, self.work / "1-a.img")
        self.assertIn("89.0 GB of memory are available, and 90 GB are needed", self.go("a", child))
        self.assertEqual(self.copies(), [])

    def test_the_memory_is_read_again_for_the_second_copy(self):
        first, _ = self.boot("a")
        self.memory(80)
        second, disk = self.boot("b")
        self.assertEqual(disk.parent, self.work)
        self.go("a", first)
        self.go("b", second)

    def test_a_disk_larger_than_the_room_goes_into_the_work_folder(self):
        with self.base.open("r+b") as file:
            file.truncate(1 << 42)
        child, disk = self.boot("a")
        self.assertEqual(disk.parent, self.work)
        self.assertIn("has room for", self.go("a", child))

    def test_a_third_copy_goes_into_the_work_folder(self):
        runs = {name: self.boot(name) for name in "abc"}
        self.assertEqual([runs[name][1].parent for name in "abc"], [self.folder, self.folder, self.work])
        self.assertIn("2 copies are there", self.go("c", runs["c"][0]))
        self.go("a", runs["a"][0])
        child, disk = self.boot("d")
        self.assertEqual(disk, self.folder / "1-d.0.img")
        self.go("d", child)
        self.go("b", runs["b"][0])
        self.assertEqual(self.copies(), [])

    def test_runs_that_start_together_get_two_copies_in_memory(self):
        names = "abcdef"
        children = [self.start(n, "bash", "-c", BOOT, f"{self.top}/{n}.at", f"{self.top}/go") for n in names]
        self.addCleanup((self.top / "go").touch)
        self.wait(lambda: all((self.top / f"{n}.at").exists() for n in names))
        self.assertEqual(len(list(self.folder.glob("*.img"))), 2)
        self.assertEqual(len(list(self.work.glob("*.img"))), 4)
        (self.top / "go").touch()
        for child in children:
            child.communicate(timeout=20)
        self.assertEqual(self.copies(), [])

    def test_a_failed_command_leaves_no_copy_and_gives_its_code(self):
        child = self.start("a", "bash", "-c", 'test -s "$DISK" && exit 7')
        child.communicate(timeout=20)
        self.assertEqual((child.returncode, self.copies()), (7, []))
        child = self.start("a", self.top / "no-such-command")
        child.communicate(timeout=20)
        self.assertEqual((child.returncode, self.copies()), (1, []))

    def test_a_stopped_run_ends_its_boot_and_leaves_no_copy(self):
        for number in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
            with self.subTest(number):
                (self.top / "a.at").unlink(missing_ok=True)
                child, _ = self.boot("a")
                child.send_signal(number)
                child.communicate(timeout=20)
                self.assertEqual((child.returncode, self.copies()), (128 + number, []))

    def test_a_process_that_the_command_leaves_behind_is_stopped(self):
        child = self.start("a", "bash", "-c", '(exec 9<>"$DISK"; exec sleep 60) >/dev/null 2>&1 & sleep 0.3')
        child.communicate(timeout=20)
        self.assertEqual((child.returncode, self.copies()), (0, []))

    def test_the_copy_of_a_killed_run_stays_while_it_is_used_and_goes_after_that(self):
        self.base.with_suffix(".sep-state").write_bytes(b"sealed")
        killed, disk = self.boot("a")
        killed.kill()
        killed.wait()
        # The boot goes on: its slot is taken, and the next run has the other one.
        child, other = self.boot("b")
        self.assertEqual((disk.exists(), other), (True, self.folder / "1-b.1.img"))
        self.go("b", child)
        (self.top / "a.go").touch()
        killed.communicate(timeout=20)
        self.assertTrue(disk.exists())
        child, other = self.boot("c")
        self.assertEqual((disk.exists(), other), (False, self.folder / "1-c.0.img"))
        self.assertFalse(disk.with_suffix(".sep-state").exists())
        self.assertIn("removed 1-a.0.img, which a killed run left", self.go("c", child))

    def test_an_open_copy_without_a_lock_is_not_removed(self):
        self.folder.mkdir(mode=0o700)
        left = [self.folder / f"9-x.{number}.img" for number in (0, 1)]
        for path in left:
            path.write_bytes(b"x")
        with left[0].open("rb"):
            child, disk = self.boot("a")
            self.assertEqual((left[0].exists(), left[1].exists(), disk.name), (True, False, "1-a.1.img"))
            self.go("a", child)
        child, _ = self.boot("b")
        self.assertFalse(left[0].exists())
        self.go("b", child)

    def test_a_folder_that_others_can_read_is_not_used(self):
        self.folder.mkdir()
        self.folder.chmod(0o755)
        child, disk = self.boot("a")
        self.assertEqual(disk.parent, self.work)
        self.assertIn("is not a folder of this account with mode 700", self.go("a", child))


if __name__ == "__main__":
    unittest.main()
