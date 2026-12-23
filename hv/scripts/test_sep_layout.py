"""Tests of the SEP layout tool. Every buffer here is made up by the test."""

import random
import re
import struct
import unittest

import sep_layout
from sep_layout import Message, report, timeline


def words(*values):
    return struct.pack(f"<{len(values)}I", *values)


def part(data):
    return words(len(data)) + data + bytes(-len(data) % 4)


def session(seed):
    """Six requests and answers of a service of our own: a head of a constant,
    a counter, a user and the size, then a secret, then a block that an answer
    of another command gave. Only `seed` changes the values."""
    rng = random.Random(seed)
    constant = rng.randrange(0x01010101, 0xFFFFFFFF)
    counters = rng.sample(range(0x01010101, 0xFFFFFFFF), 6)
    messages = []
    for i, length in enumerate((8, 11, 8, 13, 11, 13)):
        user = rng.randrange(0x01000000, 0x7FFFFFFF)
        secret = bytes(rng.randrange(1, 255) for _ in range(length))
        inputs = {"user": user, "password length": length, "password": secret}
        bag = rng.randbytes(64)
        messages.append(Message(0x31, "answer", words(constant ^ 1) + bag, inputs, f"e{i}", 0))
        body = part(secret) + part(bag)
        data = words(constant, counters[i], user, 20 + len(body)) + words(len(body)) + body
        messages.append(Message(0x32, "request", data, inputs, f"e{i}"))
        messages.append(Message(0x32, "answer", b"", inputs, f"e{i}", 0xFF))
    return messages


class LayoutTests(unittest.TestCase):
    def lines(self, messages, title):
        lines = report(messages)
        start = next(i for i, line in enumerate(lines) if line.startswith(title))
        end = next((i for i in range(start + 1, len(lines)) if not lines[i].startswith(" ")), len(lines))
        return lines[start:end]

    def test_each_class_is_named_at_its_offset(self):
        text = "\n".join(self.lines(session(1), "request 0x32"))
        self.assertRegex(text, r"\+0x0 size 4: constant")
        self.assertRegex(text, r"\+0x4 size 4: changes")
        self.assertRegex(text, r"\+0x8 size 4: changes, = input user \(6 of 6\)")
        self.assertRegex(text, r"\+0xc size 4: .*size of the whole message")
        self.assertRegex(text, r"\+0x10 size 4: .*size of all that follows")

    def test_the_parts_have_their_sizes_and_the_input_they_equal(self):
        text = "\n".join(self.lines(session(1), "request 0x32"))
        self.assertIn("part 1: its size, then its bytes: [8, 11, 13]", text)
        self.assertIn("the size = input password length (6 of 6)", text)
        self.assertIn("the bytes = input password (6 of 6)", text)
        self.assertIn("part 2: its size, then its bytes: [64]", text)

    def test_a_block_of_an_earlier_answer_is_named(self):
        text = "\n".join(self.lines(session(1), "request 0x32"))
        self.assertRegex(text, r"size 64: changes, looks random, as in answer 0x31 at \+0x4")

    def test_an_answer_without_bytes_has_no_field(self):
        self.assertEqual(self.lines(session(1), "answer 0x32"), ["answer 0x32: 6 messages, sizes [0]"])

    def test_one_message_is_not_called_constant(self):
        text = "\n".join(report([Message(5, "request", words(7, 9))]))
        self.assertIn("one sample", text)
        self.assertNotIn("constant", text)

    def test_big_endian_parts_with_a_tag_are_found(self):
        def record(tag, data):
            return tag + struct.pack(">I", len(data)) + data + bytes(-len(data) % 4)

        rng = random.Random(3)
        messages = [
            Message(6, "answer", record(b"AAAA", rng.randbytes(20)) + record(b"BBBB", rng.randbytes(40)))
            for _ in range(3)
        ]
        text = "\n".join(report(messages))
        self.assertIn("part 1: a word and its size (big-endian), then its bytes: [20]", text)
        self.assertIn("part 2: a word and its size (big-endian), then its bytes: [40]", text)

    def test_messages_with_another_number_of_parts_are_told_by_their_length(self):
        rng = random.Random(6)
        messages = [
            Message(7, "answer", words(0) + b"".join(part(rng.randbytes(20)) for _ in range(count)))
            for count in (2, 3, 2, 3)
        ]
        text = "\n".join(report(messages))
        self.assertIn("those of 52 bytes, 2:", text)
        self.assertIn("those of 76 bytes, 2:", text)
        self.assertEqual(text.count("part 3: its size"), 1)

    def test_a_number_that_runs_with_an_input_is_named(self):
        start = 0x5A5A1234
        messages = [Message(8, "request", words(9, start + n), {"message number": n}) for n in (1, 4, 5, 9)]
        text = "\n".join(report(messages))
        self.assertIn("+0x4 size 4: changes, runs with input message number (4 of 4)", text)
        self.assertNotIn(str(start), text)

    def test_the_spread_of_bytes(self):
        rng = random.Random(4)
        for size in (16, 32, 64, 1024):
            hits = sum(sep_layout.looks_random(rng.randbytes(size)) for _ in range(200))
            self.assertGreaterEqual(hits, 180, size)
        self.assertFalse(sep_layout.looks_random(bytes(64)))
        self.assertFalse(sep_layout.looks_random(b"a plain line of text, no more..."))
        self.assertFalse(sep_layout.looks_random(rng.randbytes(8)))

    def test_the_report_does_not_depend_on_the_values(self):
        first = report(session(1)) + timeline(session(1))
        for seed in range(2, 12):
            self.assertEqual(first, report(session(seed)) + timeline(session(seed)), seed)

    def test_no_value_is_in_the_report(self):
        messages = session(1)
        text = "\n".join(report(messages) + timeline(messages)).lower()
        numbers = {int(n, 0) for n in re.findall(r"0x[0-9a-f]+|\b\d+\b", text)}
        limit = max(len(m.data) for m in messages)
        self.assertLessEqual(max(numbers), max(limit, 0xFF))
        for message in messages:
            for at in range(0, len(message.data) - 3, 4):
                block = message.data[at : at + 4]
                if len(set(block)) == 4:
                    self.assertNotIn(block.hex(), text)
                    self.assertNotIn(block[::-1].hex(), text)

    def test_any_bytes_give_a_report(self):
        rng = random.Random(5)
        for _ in range(200):
            messages = [
                Message(rng.randrange(3), rng.choice(("request", "answer")), rng.randbytes(rng.randrange(0, 90)))
                for _ in range(rng.randrange(1, 6))
            ]
            report(messages)
            small = [m._replace(data=bytes(b & 3 for b in m.data)) for m in messages]
            report(small)

    def test_the_timeline_has_the_order_of_each_event(self):
        lines = timeline(session(1)[:3])
        self.assertEqual(
            lines,
            [
                "event e0:",
                "  answer 0x31 size 68 status 0x00",
                "  request 0x32 size 100",
                "  answer 0x32 size 0 status 0xff",
            ],
        )


if __name__ == "__main__":
    unittest.main()
