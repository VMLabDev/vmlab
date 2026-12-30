"""Checks of the script that makes the base disk of the macos-m1 boots (card #2962). No Apple file and no guest:
the guest is a small program of the test that speaks the agent's frames and ends as vmlab-hv does."""

import base64
import contextlib
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import plistlib
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import threading
from types import SimpleNamespace
import unittest
from unittest import mock


SPEC = importlib.util.spec_from_file_location("macos_m1_base", Path(__file__).with_name("macos-m1-base.py"))
BASE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(BASE)

# In the place of vmlab-hv: it answers hello, gives samples whose CPU time stops growing after the third, and at
# the shutdown does what FAKE_END says. It changes the disk and the state of the security chip, as a boot does.
FAKE = """#!{python}
import json, os, socket, struct, sys, threading, time
desc = json.load(open(sys.argv[sys.argv.index("--machine") + 1])); end = os.environ["FAKE_END"]
if os.environ.get("FAKE_NAME"): open(os.environ["FAKE_NAME"], "a").write(desc.get("apple_pmp_clpc_name", "none") + "\\n")
open(desc["disks"][0]["path"], "ab").write(b"booted")
open(desc["apple_sep_state"], "ab").write(b"booted")
if end == "early": open(desc["serial_log"], "w").write("panic(cpu 0"); time.sleep(60)
s = socket.socket(socket.AF_UNIX); s.bind(desc["ports"][0]["socket"]); s.listen(1)
typed = []
def keys(k):
    d = k.accept()[0].makefile("rb"); down = []
    while len(head := d.read(8)) == 8:
        size, kind, _ = struct.unpack("<IHH", head); body = d.read(size - 8)
        if kind != 8: continue
        name = body[8:].decode()
        if struct.unpack("<I", body[:4])[0]: down.append(name); typed.append("+".join(down))
        else: down.remove(name)
# As in vmlab-hv, the display socket is there before the guest runs, so before its agent answers.
if desc.get("usb_keyboard"):
    time.sleep(float(os.environ.get("FAKE_DISPLAY_LATE", 0)))
    k = socket.socket(socket.AF_UNIX); k.bind(os.path.join(os.path.dirname(desc["ports"][0]["socket"]), "display.sock"))
    k.listen(1); threading.Thread(target=keys, args=(k,), daemon=True).start()
c, _ = s.accept()
def send(kind, channel, body): c.sendall(b"VMLB" + struct.pack("<IBI", len(body), kind, channel) + body)
buf = b""; n = 0
while True:
    data = c.recv(65536)
    if not data: sys.exit(1)
    buf += data
    while len(buf) >= 13:
        ln, kind, ch = struct.unpack("<IBI", buf[4:13])
        if len(buf) < 13 + ln: break
        if kind == 1:
            open(os.environ["FAKE_STDIN"], "ab").write(buf[13:13 + ln]); buf = buf[13 + ln:]; continue
        m = json.loads(buf[13:13 + ln]); buf = buf[13 + ln:]
        if m["cmd"] == "hello": send(0, 0, json.dumps({{"features": []}}).encode())
        if m["cmd"] != "open_exec": continue
        said = m["argv"][2]
        if "pmset" in said:
            code = int(end == "sleeps")
            send(0, 0, json.dumps({{"event": "exited", "id": m["id"], "code": code}}).encode()); continue
        if "DiagnosticReports" in said:
            send(1, m["id"], b"  11 309\\n   1 409\\n")
            code = int(end == "reports stay")
            send(0, 0, json.dumps({{"event": "exited", "id": m["id"], "code": code}}).encode()); continue
        if m["argv"][0] == "/sbin/shutdown":
            if end == "panic": open(desc["serial_log"], "w").write("panic(cpu 0"); time.sleep(60)
            if end == "hang": time.sleep(60)
            if end in ("off", "no window", "stuck window"): print("the SMC powers the machine off", flush=True)
            sys.exit(0)
        if "KeyboardSetupAssistant" in said:
            # The window takes its keys after the first page is there, so the first round of them is lost.
            through = end != "stuck window" and typed.count("slash") >= 2 and typed[-4:] == ["ret", "z", "slash", "ret"]
            if through: json.dump(typed, open(os.environ["FAKE_KEYS"], "w"))
            # Without -ww, ps of macOS cuts its lines at 79 columns, and the end of this path is not in them.
            seen = "ps -axww" in said and end != "no window" and not through
            code = int(not through) if "keyboardtype" in said or "launchctl" in said else int(not seen)
            send(0, 0, json.dumps({{"event": "exited", "id": m["id"], "code": code}}).encode()); continue
        if "/dev/console" in said or "pgrep" in said:
            # The login window takes the second password: the first comes before it is there.
            done = end != "locked" and typed.count("ret") >= 2
            done = done and not (end == "no desktop" and "pgrep" in said)
            if done: json.dump(typed, open(os.environ["FAKE_KEYS"], "w"))
            send(0, 0, json.dumps({{"event": "exited", "id": m["id"], "code": int(not done)}}).encode()); continue
        if m["argv"][-1] == "lab":
            send(1, m["id"], b"a secret line")
            code = int(end == "refused" and "authonly" in said)
            send(0, 0, json.dumps({{"event": "exited", "id": m["id"], "code": code}}).encode()); continue
        n += 1
        text = "%d\\nPID TIME COMM\\n1 0:%02d.00 one\\n" % (1000 + 20 * n, 20 * min(n, 3) - 1)
        send(1, m["id"], text.encode()); send(0, 0, json.dumps({{"event": "exited", "id": m["id"], "code": 0}}).encode())
"""


class Rules(unittest.TestCase):
    def test_a_time_of_ps_is_its_seconds(self):
        self.assertEqual(BASE.cpu_seconds("1:02.50"), 62.5)
        self.assertEqual(BASE.cpu_seconds("2:00:01"), 7201)
        self.assertEqual(BASE.cpu_seconds("1-00:00:01"), 86401)

    def test_a_work_without_an_end_ends_at_its_longest_time_with_the_busy_name(self):
        # G1612: 27.3.1 has such a time, 13.5 has none and goes on.
        self.assertNotIn(BASE.FIRST, BASE.LONGEST)
        clock = [0.0]

        def run(argv, seconds):
            clock[0] += 20
            return "a sample"

        agent = SimpleNamespace(run=run)
        for longest, going, kept in ((100, lambda: True, True), (None, lambda: clock[0] < 400, False)):
            clock[0], facts, said = 0.0, {}, io.StringIO()
            with mock.patch.object(BASE, "parse_sample", lambda _: (int(clock[0]), {("7", "/a/endless"): clock[0]})), \
                    mock.patch.object(BASE.time, "sleep"), contextlib.redirect_stdout(said):
                self.assertIs(BASE.first_boot(agent, going, lambda: clock[0], facts, longest), kept)
            self.assertEqual(facts.get("still_busy"), ("endless", 1.0) if kept else None)
            self.assertEqual("NOT over at 100.0 s, endless" in said.getvalue(), kept)

    def test_the_load_is_that_of_the_busiest_name_but_for_the_steady_ones(self):
        before = BASE.parse_sample("100\nPID TIME COMM\n1 0:10.00 /a/one\n2 0:05.00 a name\n4 0:00.00 WindowServer\n")
        after = BASE.parse_sample(
            "120\nPID TIME COMM\n1 0:14.00 /a/one\n2 0:09.00 a name\n3 0:02.00 /b/one\n4 0:20.00 /c/WindowServer\n"
        )
        self.assertEqual(BASE.busiest(before, after), ("one", 0.3))
        self.assertEqual(BASE.busiest(before, before)[1], float("inf"))
        self.assertEqual(BASE.busiest((1, {}), (2, {})), ("", 0.0))

    def test_the_work_is_over_only_after_quiet_samples_in_a_row(self):
        quiet = [("a", 0.1)] * (BASE.QUIET - 1)
        self.assertFalse(BASE.settled(quiet))
        self.assertFalse(BASE.settled([("a", 0.1), ("b", BASE.BUSY)] + quiet))
        self.assertTrue(BASE.settled([("b", 9.0), ("a", 0.1)] + quiet))

    def test_only_the_power_off_that_was_asked_for_makes_a_base(self):
        log = "x: " + BASE.POWER_OFF
        self.assertIsNone(BASE.clean_end(0, log, b"", True))
        for end in [(0, log, b"", False), (0, log, b"panic(cpu 1", True), (None, log, b"", True), (1, log, b"", True),
                    (0, "", b"", True)]:
            self.assertIsNotNone(BASE.clean_end(*end), end)

    def test_the_machine_has_the_gpu_that_is_named_or_none(self):
        display = lambda render: BASE.machine("/set", "/disk", "/run", render)["display"]
        self.assertEqual(display("/dev/dri/renderD129")["render_node"], "/dev/dri/renderD129")
        self.assertEqual(display("software")["render_device"], "software")
        self.assertNotIn("gpu", display("none"))

    def test_git_failure_refuses_the_folder_with_the_diagnostic(self):
        error = "fatal: detected dubious ownership in repository"
        with mock.patch.object(subprocess, "run", return_value=subprocess.CompletedProcess([], 128, stderr=error)):
            self.assertIn(error, BASE.folder_refusal(Path.cwd()))

    def test_the_step_for_no_sleep_reads_the_settings_back(self):
        with tempfile.TemporaryDirectory() as name:
            tool = Path(name) / "pmset"
            tool.write_text('#!/bin/sh\n[ "$1" = -g ] && printf "System:\\n SleepDisabled\t\t$OFF\\n sleep\t$IDLE (x)\\n"\n:\n')
            tool.chmod(0o700)
            for off, idle, code in [("1", "0", 0), ("0", "0", 1), ("1", "10", 1), ("", "", 1)]:
                path = {**os.environ, "PATH": f"{name}:{os.environ['PATH']}", "OFF": off, "IDLE": idle}
                self.assertEqual(subprocess.run(BASE.AWAKE, env=path).returncode, code, (off, idle))

    def test_the_step_for_no_updates_reads_the_settings_back(self):
        with tempfile.TemporaryDirectory() as name:
            tool = Path(name) / "defaults"
            tool.write_text('#!/bin/sh\necho "$1 $3" >> "$SEEN"\n[ "$1" = write ] || echo "$BACK"\n')
            tool.chmod(0o700)
            seen = Path(name) / "seen"
            for back, code in [("0", 0), ("1", 1)]:
                path = {**os.environ, "PATH": f"{name}:{os.environ['PATH']}", "SEEN": str(seen), "BACK": back}
                self.assertEqual(subprocess.run(BASE.UPDATES_OFF, env=path).returncode, code)
            self.assertIn("write AutomaticDownload", seen.read_text())

    def test_the_disk_lies_in_no_cache_and_in_no_tracked_folder(self):
        self.assertIsNotNone(BASE.folder_refusal(Path("/var/build/cache/x")))
        with tempfile.TemporaryDirectory() as name:
            tree = Path(name)
            self.assertIsNone(BASE.folder_refusal(tree / "new"))
            subprocess.run(["git", "init", "-q", tree], check=True)
            self.assertIsNotNone(BASE.folder_refusal(tree / "work"))
            (tree / ".gitignore").write_text("/work\n")
            self.assertIsNone(BASE.folder_refusal(tree / "work"))


class Pages(unittest.TestCase):
    """The setup pages of 27.3.1. The screen is one of the test: its text, and the choices that are on."""

    def setUp(self):
        self.text, self.on, self.clicks, self.deaf = "", set(), [], False
        self.choices = {(x, y) for page in BASE.PAGES["27.3.1"] for x, y, _ in page[2]}
        keyboard = SimpleNamespace(click=self.click)
        clock = mock.patch.object(BASE.time, "monotonic", lambda: self.now)
        self.now = 1000.0
        for patch in [clock, mock.patch.object(BASE.time, "sleep", self.sleep),
                      mock.patch.object(BASE, "picture", lambda _: None),
                      mock.patch.object(BASE, "words", lambda _: self.text),
                      mock.patch.object(BASE, "is_on", lambda _, x, y: (x, y) in self.on),
                      contextlib.redirect_stdout(io.StringIO())]:
            patch.__enter__()
            self.addCleanup(patch.__exit__, None, None, None)
        self.pages = BASE.Pages(BASE.PAGES["27.3.1"], keyboard, None, lambda: 0.0)

    def sleep(self, seconds):
        self.now += seconds

    def click(self, x, y):
        self.clicks.append((x, y))
        if (x, y) in self.choices and not self.deaf:
            self.on ^= {(x, y)}

    def test_only_a_choice_in_the_wrong_state_is_pressed_before_the_button(self):
        self.text = "x Analytics x Continue"
        self.on = {(744, 608)}
        self.assertEqual(self.pages.step(), "analytics")
        self.assertEqual(self.clicks, [(744, 608), (1276, 797)])
        self.assertEqual(self.on, set())

    def test_a_choice_that_stays_wrong_never_reaches_the_button(self):
        self.text, self.deaf = "My computer does not connect to the internet", True
        with self.assertRaises(BASE.PageError):
            self.pages.step()
        self.assertNotIn((1276, 797), self.clicks)

    def test_a_page_that_stays_gets_its_button_again_only_after_a_time(self):
        self.text = "FileVault"
        self.assertEqual([self.pages.step(), self.pages.step()], ["FileVault", None])
        self.now += BASE.PAGE_AGAIN
        self.assertEqual(self.pages.step(), "FileVault")
        self.assertEqual(len(self.clicks), 2)

    def test_the_question_over_a_page_comes_first_and_an_unknown_screen_gets_nothing(self):
        self.text = "a page that nobody knows"
        self.assertIsNone(self.pages.step())
        self.assertEqual(self.clicks, [])
        self.text = "FileVault FileVault? Not Now"
        self.assertEqual(self.pages.step(), "FileVault, sure")

    def test_13_5_has_no_pages(self):
        self.assertNotIn(BASE.FIRST, BASE.PAGES)


class Screen(unittest.TestCase):
    def test_the_picture_is_the_buffer_that_the_frame_names(self):
        with tempfile.TemporaryDirectory() as name, socket.socket(socket.AF_UNIX) as server:
            server.bind(name + "/display.sock")
            server.listen(1)
            # Two buffers of 2 x 2 pixels with a stride of 12: the frame names the second.
            buffers = [os.memfd_create("buffer") for _ in range(2)]
            for number, buffer in enumerate(buffers):
                os.write(buffer, bytes([number]) * 24)

            def serve():
                client = server.accept()[0]
                self.hello = client.recv(64)
                body = struct.pack("<QIIII", 7, 2, 2, 0, 12)
                socket.send_fds(client, [struct.pack("<IHH", len(body) + 8, 2, 0) + body], buffers)
                body = struct.pack("<QIQQ", 7, 1, 1, 0)
                client.sendall(struct.pack("<IHH", len(body) + 8, 3, 0) + body)
                client.close()

            thread = threading.Thread(target=serve)
            thread.start()
            image = BASE.picture(name + "/display.sock")
            thread.join()
            for buffer in buffers:
                os.close(buffer)
        self.assertEqual(self.hello, struct.pack("<IHHII", 16, 1, 0, 1, 257))
        self.assertEqual(image, (2, 2, 12, b"\x01" * 24))

    def test_the_picture_that_tesseract_gets_is_twice_as_large_with_the_values_between(self):
        self.assertEqual(BASE.between(bytes([0, 255, 10]), bytes([100, 255, 21])), bytes([50, 254, 15]))
        # Two pixels in two rows, of which only the green part counts, with 4 bytes behind each row.
        rows = [bytes([9, 0, 9, 9, 9, 100, 9, 9, 7, 7, 7, 7]), bytes([9, 200, 9, 9, 9, 40, 9, 9, 7, 7, 7, 7])]
        done = subprocess.CompletedProcess([], 0, stdout=b" Not\n\nNow \n")
        with mock.patch.object(BASE.subprocess, "run", return_value=done) as run:
            self.assertEqual(BASE.words((2, 2, 12, b"".join(rows))), "Not Now")
        self.assertEqual(run.call_args.kwargs["input"], b"P5\n4 4\n255\n" + bytes(
            [0, 50, 100, 100, 0, 50, 100, 100, 100, 85, 70, 70, 200, 120, 40, 40]))

    def test_a_choice_is_on_when_it_is_blue(self):
        grey, blue = bytes([200, 200, 200, 0]), bytes([250, 120, 20, 0])
        for pixel, on in [(grey, False), (blue, True)]:
            self.assertIs(BASE.is_on((40, 40, 160, pixel * 1600), 20, 20), on)


class Boots(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        fake = self.root / "hv"
        fake.write_text(FAKE.format(python=sys.executable))
        fake.chmod(0o700)
        (self.root / "disk").write_bytes(b"composed")
        self.args = SimpleNamespace(release="13.5", work=self.root / "work", hv=fake, set=self.root,
                                    disk=self.root / "disk", render="none", lock=None, limit=30.0, tries=1,
                                    host_config=None, user=False, warm=False)
        # The file system of the test may share no blocks.
        plain = lambda source, target: Path(target).write_bytes(Path(source).read_bytes())
        for name, value in [("AGENT_FROM", 0.0), ("EVERY", 0.02), ("SHUTDOWN", 1.0), ("copy", plain),
                            ("LOGIN_FROM", 0.0), ("LOGIN_AGAIN", 0.3), ("LOGIN_POLL", 0.02), ("KEY", 0.0),
                            ("SETUP_FROM", 5.0), ("SETUP_DRAWS", 0.3), ("SETUP_PAGE", 0.0)]:
            patch = mock.patch.object(BASE, name, value)
            patch.start()
            self.addCleanup(patch.stop)

    def make(self, end):
        with mock.patch.dict(os.environ, FAKE_END=end), contextlib.redirect_stdout(io.StringIO()):
            return BASE.make(self.args)

    def test_each_output_must_be_ignored_before_writing(self):
        subprocess.run(["git", "init", "-q", self.root], check=True)
        self.args.render = "/dev/dri/renderD9"
        ignore = self.root / ".gitignore"
        for name in ["base.img", "making.img", "base.json", "making/", "base.sep-state", "making.sep-state"]:
            with self.subTest(name=name):
                ignore.write_text(f"/work/*\n!/work/{name}\n")
                self.assertIn(name, BASE.make(self.args))
                self.assertFalse(self.args.work.exists())
        ignore.write_text("/work/making/\n")
        self.assertIsNone(BASE.folder_refusal(self.args.work, ["making/"]))
        self.args.work.mkdir()
        (self.args.work / "base.img").write_bytes(b"fake")
        self.args.out = self.args.work / "custom.img"
        ignore.write_text("/work/*\n!/work/custom.img\n")
        self.assertIn("custom.img", BASE.use(self.args))
        self.assertFalse(self.args.out.exists())
        ignore.write_text("/work/custom.img\n")
        self.assertIn("custom.sep-state", BASE.use(self.args))
        ignore.write_text("/work/custom.*\n")
        self.assertIsNone(BASE.use(self.args))

    def test_a_panic_before_the_agent_answers_is_named(self):
        output = io.StringIO()
        with mock.patch.dict(os.environ, FAKE_END="early"), contextlib.redirect_stdout(output):
            self.assertIn("no boot made a base", BASE.make(self.args))
        self.assertIn("the guest panicked", output.getvalue())
        self.assertNotIn("the agent answered", output.getvalue())

    def test_a_guest_that_powers_off_leaves_a_base_that_a_run_copies(self):
        self.assertIsNone(self.make("off"))
        base = self.root / "work/base.img"
        self.assertEqual(base.read_bytes(), b"composedbooted")
        self.assertEqual(base.stat().st_mode & 0o777, 0o400)
        self.assertEqual((self.root / "disk").read_bytes(), b"composed")
        facts = json.loads((self.root / "work/base.json").read_text())
        loads = facts["loads"]
        self.assertEqual(loads, [["one", 1.0]] * 2 + [["one", 0.0]] * BASE.QUIET)
        self.assertIsNotNone(self.make("off"), "a base is not written over")
        self.args.out = self.root / "run.img"
        self.assertIsNone(BASE.use(self.args))
        self.assertEqual(self.args.out.read_bytes(), base.read_bytes())

    def test_the_state_of_the_security_chip_goes_with_the_disk(self):
        # Card #3704: a disk without it loses what the guest sealed. The fake vmlab-hv adds a line in each boot.
        work, state = self.root / "work", lambda name: (self.root / name).read_bytes()
        self.assertIsNone(self.make("off"))
        self.assertIsNone(self.make_user("off")[0])
        self.assertEqual((state("work/base.sep-state"), state("work/user.sep-state")), (b"booted", b"bootedbooted"))
        self.args.out, self.args.user = self.root / "run.img", True
        self.assertIsNone(BASE.use(self.args))
        self.assertEqual(state("run.sep-state"), b"bootedbooted")
        for path in [work / "base.sep-state", work / "user.sep-state", self.root / "run.sep-state"]:
            self.assertEqual(path.stat().st_mode & 0o777, 0o600, path)
        self.assertEqual(len(list(work.glob("*.sep-state"))), 2)
        # A disk of an older run has none, and a boot that failed leaves none.
        self.args.out, self.args.user = self.root / "old.img", False
        (work / "base.sep-state").unlink()
        self.assertIsNone(BASE.use(self.args))
        self.assertFalse((self.root / "old.sep-state").exists())
        self.args.work = self.root / "failed"
        self.assertIn("no boot made a base", self.make("panic"))
        self.assertEqual(list(self.args.work.glob("*.sep-state")), [])

    def test_each_boot_has_the_gpu_so_that_the_window_server_leaves_no_problem_report(self):
        # Card #3050: without a GPU the window server aborts again and again, and the disk keeps the reports.
        self.args.render, self.args.lock = "/dev/dri/renderD9", self.root / "lock"
        held = []
        lock = BASE.lock

        def watched(path):
            held.append(path)
            return lock(path)

        with mock.patch.object(BASE, "lock", watched):
            self.assertIsNone(self.make("off"))
            self.assertIsNone(self.make_user("off")[0])
        self.assertEqual(held, [self.args.lock] * 2)
        work = self.root / "work"
        self.assertEqual((work / "base.img").read_bytes(), b"composedbooted")
        logs = sorted(work.glob("making*/*/machine.json"))
        self.assertEqual([log.parent.name for log in logs], ["make-1", "user-1"])
        for log in logs:
            self.assertEqual(json.loads(log.read_text())["display"]["render_node"], "/dev/dri/renderD9", log)

    def test_the_problem_reports_of_the_making_are_counted_and_do_not_stay_on_the_disk(self):
        self.assertIsNone(self.make("off"))
        facts = json.loads((self.root / "work/base.json").read_text())
        self.assertEqual(facts["window_server_reports"], {"309": 11, "409": 1})
        self.args.work = self.root / "stay"
        self.assertIn("no boot made a base", self.make("reports stay"))
        # The script itself, on a folder of the test.
        reports = self.root / "reports"
        script = BASE.REPORTS[2].replace("/Library/Logs/DiagnosticReports", str(reports))
        run = lambda: subprocess.run(["sh", "-c", script], capture_output=True, text=True)
        self.assertEqual((run().returncode, run().stdout), (0, ""))
        (reports / "Retired").mkdir(parents=True)
        for name, kind in [("WindowServer-1.ips", 309), ("Retired/WindowServer-2.ips", 309),
                           ("WindowServer_3.ips", 409), ("configd-4.ips", 309)]:
            (reports / name).write_text(f'{{"app_name":"x","bug_type":"{kind}","os_version":"y"}}\n{{}}\n')
        (reports / "WindowServer_5.spin").write_text("text\n")
        done = run()
        self.assertEqual((done.returncode, done.stdout.split()), (0, ["2", "309", "1", "409"]))
        self.assertEqual([path.name for path in reports.rglob("*") if path.is_file()], ["configd-4.ips"])

    def test_the_verbs_that_boot_take_a_gpu(self):
        common = ["--work", "w", "--hv", "h", "--set", "s"]
        seen = {}
        for verb, more in [("make", ["--disk", "d"]), ("user", []), ("warm", ["--render", "software"])]:
            keep = lambda args, verb=verb: seen.update({verb: args.render})
            with mock.patch.object(BASE, verb, keep), mock.patch.object(sys, "argv", ["base", verb, *common, *more]):
                BASE.main()
        self.assertEqual(seen, {"make": "software", "user": "software", "warm": "software"})

    def test_the_private_name_reaches_the_boot_with_a_gpu_and_no_file_or_output(self):
        self.args.render, self.args.host_config = "/dev/dri/renderD9", self.root / "host.wcl"
        self.args.host_config.write_text('host {\n  # pmp_clpc_name = "XXX"\n  apple { pmp_clpc_name = "ZQZ" }\n}\n')
        seen, output = self.root / "seen", io.StringIO()
        with mock.patch.dict(os.environ, FAKE_END="off", FAKE_NAME=str(seen)), contextlib.redirect_stdout(output):
            self.assertIsNone(BASE.make(self.args))
        self.assertEqual(seen.read_text().split(), ["ZQZ"])
        self.assertNotIn("ZQZ", output.getvalue())
        left = [path for path in (self.root / "work").rglob("*") if path.is_file()]
        self.assertIn("machine.json", [path.name for path in left])
        for path in left:
            self.assertNotIn(b"ZQZ", path.read_bytes(), path)
        self.args.host_config.write_text('host { apple { pmp_clpc_name = "ZQZZ" } }')
        with self.assertRaises(SystemExit) as error:
            BASE.private_name(self.args.host_config)
        self.assertNotIn("ZQZ", str(error.exception))

    def test_a_boot_of_27_3_1_has_its_monitors_and_the_value_of_its_display(self):
        old = BASE.machine("/set", "/disk", "/run", "software", True)
        new = BASE.machine("/set", "/disk", "/run", "software", True, "27.3.1")
        self.assertEqual([key for key in old if old[key] != new[key]], ["boot"])
        self.assertNotIn("release", old["boot"])
        self.assertEqual({key: new["boot"][key] for key in new["boot"] if new["boot"][key] != old["boot"].get(key)}, {
            "release": "27.3.1", "stop_at_unknown": False,
            "monitors": {"sptm": "/set/macos-sptm.im4p", "txm": "/set/macos-txm.im4p"}})
        config = self.root / "host.wcl"
        config.write_text('host { apple {\n pmp_clpc_name = "ZQZ"\n dcp_interface = "12ab34cd"\n} }')
        self.assertEqual(BASE.private_values(config, "13.5"), {"apple_pmp_clpc_name": "ZQZ"})
        self.assertEqual(BASE.private_values(config, "27.3.1"),
                         {"apple_pmp_clpc_name": "ZQZ", "apple_dcp_interface": "12ab34cd"})
        config.write_text('host { apple {\n pmp_clpc_name = "ZQZ"\n dcp_interface = "12ab34cd9"\n} }')
        with self.assertRaises(SystemExit) as error:
            BASE.private_values(config, "27.3.1")
        self.assertNotIn("12ab34cd9", str(error.exception))
        # Without the GPU or the values the machine has no display, so the verb says so and boots nothing.
        verb = ["base", "user", "--work", "w", "--hv", "h", "--set", "s", "--release", "27.3.1"]
        for more in [[], ["--host-config", "c", "--render", "none"]]:
            with mock.patch.object(BASE, "user") as user, mock.patch.object(sys, "argv", verb + more):
                self.assertRaises(SystemExit, BASE.main)
            user.assert_not_called()

    def make_user(self, end):
        output, stdin = io.StringIO(), self.root / "stdin"
        with mock.patch.dict(os.environ, FAKE_END=end, FAKE_STDIN=str(stdin)), contextlib.redirect_stdout(output):
            why = BASE.user(self.args)
        return why, output.getvalue(), stdin

    def test_the_disk_with_the_user_comes_from_the_base_and_has_the_known_password(self):
        self.assertIn("run make first", self.make_user("off")[0])
        self.assertIsNone(self.make("off"))
        why, output, stdin = self.make_user("off")
        self.assertIsNone(why)
        work = self.root / "work"
        made, word = work / "user.img", work / "user.pw"
        self.assertEqual(made.read_bytes(), b"composedbootedbooted")
        self.assertEqual((work / "base.img").read_bytes(), b"composedbooted")
        self.assertEqual([path.stat().st_mode & 0o777 for path in [made, word]], [0o400, 0o600])
        password = word.read_text().strip()
        self.assertEqual(password, "vmlab123!")
        # Each step gets the hash of the record and the password.
        lines = stdin.read_text().split()
        self.assertEqual(lines[1::2], [password] * len(BASE.ACCOUNT))
        record = plistlib.loads(base64.b64decode(lines[0]))["SALTED-SHA512-PBKDF2"]
        self.assertEqual(record["entropy"], hashlib.pbkdf2_hmac(
            "sha512", password.encode(), record["salt"], record["iterations"], 128))
        self.assertNotIn("a secret line", output)
        self.args.out, self.args.user = self.root / "run.img", True
        self.assertIsNone(BASE.use(self.args))
        self.assertEqual(self.args.out.read_bytes(), made.read_bytes())
        self.assertIn("there already", self.make_user("off")[0])
        self.assertEqual(word.read_text().strip(), password)

    def test_a_user_that_failed_leaves_no_disk_and_no_password(self):
        self.assertIsNone(self.make("off"))
        for end in ["refused", "exit"]:
            why, output, _ = self.make_user(end)
            self.assertIn("no boot made the user", why)
            left = sorted(path.name for path in (self.root / "work").iterdir())
            self.assertEqual(left, ["base.img", "base.json", "base.sep-state", "making", "making-user"], end)
            shutil.rmtree(self.root / "work/making-user")
        self.assertIn("the step check of the account ended with 0", output)

    def make_warm(self, end):
        output, keys = io.StringIO(), self.root / "keys"
        self.args.render = "/dev/dri/renderD9"
        with mock.patch.dict(os.environ, FAKE_END=end, FAKE_KEYS=str(keys)), contextlib.redirect_stdout(output):
            why = BASE.warm(self.args)
        return why, output.getvalue(), keys

    def test_the_warm_disk_is_that_of_the_user_after_a_login_by_the_keyboard(self):
        self.assertIn("run user first", self.make_warm("off")[0])
        self.args.render = "none"
        self.assertIsNone(self.make("off"))
        self.assertIsNone(self.make_user("off")[0])
        work = self.root / "work"
        self.args.render = "none"
        self.assertIn("needs the GPU", BASE.warm(self.args))
        self.args.lock, self.args.limit = self.root / "lock", 90.0
        why, output, keys = self.make_warm("off")
        self.assertIsNone(why)
        made = work / "user-warm.img"
        self.assertEqual(made.read_bytes(), (work / "user.img").read_bytes() + b"booted")
        self.assertEqual(made.stat().st_mode & 0o777, 0o400)
        # The "!" is Shift and 1: no key has its name.
        login = ["meta_l", "meta_l+a", "backspace", *"vmlab123", "shift", "shift+1", "ret"]
        # The window for the type of the keyboard gets its keys until it is through.
        self.assertEqual(json.loads(keys.read_text()), login * 2 + ["ret", "z", "slash", "ret"] * 2)
        facts = json.loads((work / "user-warm.json").read_text())
        self.assertLessEqual(facts["return"], facts["login"])
        self.assertLessEqual(facts["login"], facts["desktop"])
        self.assertLessEqual(facts["desktop"], facts["settled"])
        self.assertIs(facts["keyboard_type"], True)
        self.args.out, self.args.warm = self.root / "run.img", True
        self.assertIsNone(BASE.use(self.args))
        self.assertEqual(self.args.out.read_bytes(), made.read_bytes())
        self.assertIn("there already", self.make_warm("off")[0])

    def test_a_disk_of_an_older_run_keeps_its_own_password(self):
        # The disks of 13.5 that exist have a random one in user.pw.
        self.assertIsNone(self.make("off"))
        self.assertIsNone(self.make_user("off")[0])
        (self.root / "work/user.pw").write_text("abc7\n")
        self.args.limit = 90.0
        why, _, keys = self.make_warm("off")
        self.assertIsNone(why)
        self.assertEqual(json.loads(keys.read_text())[2:8], ["backspace", *"abc7", "ret"])

    def test_a_login_without_the_window_for_the_keyboard_gets_no_keys_for_it(self):
        self.assertIsNone(self.make("off"))
        self.assertIsNone(self.make_user("off")[0])
        self.args.limit = 90.0
        why, _, keys = self.make_warm("no window")
        self.assertIn("keyboard setup did not finish", why)
        self.assertEqual(list((self.root / "work").glob("*warm.*")), [])
        self.assertNotIn("slash", json.loads(keys.read_text()))

    def test_a_keyboard_window_that_stays_open_leaves_no_warm_disk(self):
        self.assertIsNone(self.make("off"))
        self.assertIsNone(self.make_user("off")[0])
        self.args.limit = 90.0
        why, output, _ = self.make_warm("stuck window")
        self.assertIn("keyboard setup did not finish", why)
        self.assertIn("keyboard is through: False", output)
        self.assertEqual(list((self.root / "work").glob("*warm.*")), [])

    def test_a_display_socket_that_comes_late_is_there_before_the_agent_answers(self):
        self.assertIsNone(self.make("off"))
        self.assertIsNone(self.make_user("off")[0])
        with mock.patch.dict(os.environ, FAKE_DISPLAY_LATE="1"):
            why, output, _ = self.make_warm("locked")
        self.assertIn("no boot logged the user in", why)
        self.assertEqual(output.count("Return are sent"), BASE.LOGINS)

    def test_a_login_that_never_comes_leaves_no_warm_disk(self):
        self.assertIsNone(self.make("off"))
        self.assertIsNone(self.make_user("off")[0])
        why, output, _ = self.make_warm("locked")
        self.assertIn("no boot logged the user in", why)
        self.assertEqual(output.count("Return are sent"), BASE.LOGINS)
        self.assertEqual(list((self.root / "work").glob("*warm.*")), [])

    def test_a_display_that_gives_no_picture_costs_one_try(self):
        # N1 of the review of card #3262: a time limit or a socket that is gone ended the script and left its VM.
        self.assertIsNone(self.make("off"))
        self.assertIsNone(self.make_user("off")[0])
        self.args.tries, self.args.release, self.args.limit = 2, "27.3.1", 90.0
        for error in [TimeoutError("timed out"), FileNotFoundError("display.sock")]:
            with self.subTest(error=error), mock.patch.object(BASE, "picture", side_effect=error) as picture, \
                    mock.patch.object(BASE.shutil, "which", return_value="/usr/bin/tesseract"), \
                    contextlib.redirect_stderr(io.StringIO()):
                why, output, _ = self.make_warm("no desktop")
                self.assertIn("no boot logged the user in", why)
                self.assertEqual((picture.call_count, output.count("the disk is not kept")), (2, 2))
                self.assertEqual(list((self.root / "work").glob("*warm.*")), [])
                shutil.rmtree(self.root / "work/making-warm")

    def test_a_host_without_tesseract_is_refused_before_a_boot(self):
        # N2 of the same review.
        self.assertIsNone(self.make("off"))
        self.assertIsNone(self.make_user("off")[0])
        self.args.release = "27.3.1"
        with mock.patch.object(BASE.shutil, "which", return_value=None):
            why, output, _ = self.make_warm("off")
        self.assertIn("this host has no tesseract", why)
        self.assertEqual(output, "")
        self.assertFalse((self.root / "work/making-warm").exists())

    def test_the_scripts_of_the_account_are_shell(self):
        for name, _, script in BASE.ACCOUNT:
            self.assertEqual(subprocess.run(["sh", "-n", "-c", script[2]]).returncode, 0, name)

    def test_a_guest_that_was_cut_off_leaves_no_disk(self):
        self.args.tries = 2
        for end in ["exit", "panic", "hang", "sleeps", "reports stay"]:
            self.args.work = self.root / end
            self.assertIn("no boot made a base", self.make(end))
            logs = sorted(log.name for log in (self.args.work / "making").iterdir())
            self.assertEqual(logs, ["make-1", "make-2"])
            self.assertEqual(list(self.args.work.glob("*.img")), [], end)


if __name__ == "__main__":
    unittest.main()
