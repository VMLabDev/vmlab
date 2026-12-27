"""click-latency.py finds made-up latencies through two clocks and an uneven round trip (card #3523)."""

import contextlib
import importlib.util
import io
from pathlib import Path
import unittest

spec = importlib.util.spec_from_file_location("click_latency", Path(__file__).with_name("click-latency.py"))
tool = importlib.util.module_from_spec(spec)
spec.loader.exec_module(tool)

MS = 1_000_000
# The clock of the guest is so far behind that of the host.
BEHIND = 7_000_000 * MS


def ping(host, there, back):
    """A round trip that starts at `host`, with the ways there and back in ms."""
    return f"PING {host} {host + int(there * MS) - BEHIND} {host + int((there + back) * MS)}"


def click(n, host, *parts):
    """Click `n`, called at `host`, with the IOProc and the time of macOS so many ms later."""
    return f"CLICK {n} " + " ".join(str(host - BEHIND + int(ms * MS)) for ms in (0, *parts))


def heard(host, ms):
    return f"CLICK 1700000000000000000 17 {host + int(ms * MS)}"


class Clicks(unittest.TestCase):
    calls = [10_000 * MS + n * 450 * MS for n in range(5)]
    pings = [ping(9_000 * MS, 9.0, 2.0), ping(9_100 * MS, 0.6, 0.4), ping(9_200 * MS, 1.0, 30.0)]

    def test_the_latency_is_found_within_the_half_of_the_shortest_round_trip(self):
        latencies = [20, 25, 27, 31, 48]
        log = [*self.pings, "SET 512", *(click(n, c, 5, 16) for n, c in enumerate(self.calls))]
        tap = ["TAP-READY", *(heard(c, ms) for c, ms in zip(self.calls, latencies))]
        ((frames, clicks),), error = tool.read("\n".join(log), "\n".join(tap))
        self.assertEqual((frames, error), (512, MS // 2))
        least, middle, largest = tool.spread([c[3] - c[0] for c in clicks])
        for found, true in ((least, 20), (middle, 27), (largest, 48)):
            # The shortest round trip was 0.6 ms there and 0.4 ms back: 0.1 ms wrong.
            self.assertAlmostEqual(found, true + 0.1, places=6)
        self.assertAlmostEqual(tool.spread([c[2] - c[1] for c in clicks])[1], 11)

    def test_a_click_that_is_not_heard_is_not_counted_and_said(self):
        log = [*self.pings, "SET 128", *(click(n, c, 1, 4) for n, c in enumerate(self.calls))]
        tap = [heard(c, 20) for c in self.calls if c != self.calls[2]]
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            self.assertEqual(tool.report("\n".join(log), "\n".join(tap)), 1)
        self.assertIn("buffer of 128 frames: 5 clicks, 4 heard", out.getvalue())
        self.assertIn("largest  20.10 ms", out.getvalue())

    def test_the_clicks_of_two_sets_stay_apart(self):
        log = [*self.pings]
        for n, (frames, c) in enumerate(zip((512, 128), self.calls)):
            log += [f"SET {frames}", click(0, c, 1, 2)]
        tap = [heard(c, ms) for c, ms in zip(self.calls, (30, 15))]
        sets, _ = tool.read("\n".join(log), "\n".join(tap))
        self.assertEqual([(f, round((c[0][3] - c[0][0]) / MS)) for f, c in sets], [(512, 30), (128, 15)])


if __name__ == "__main__":
    unittest.main()
