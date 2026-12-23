"""The layout of the requests and answers of a SEP service, and no value of one.

Card #3037. A trace of a real key store holds key bags, so nothing of a buffer
may leave the machine that read it. This tool takes the buffers and says for
each field its offset, its size and its class:

  constant        the same in every message of the command
  one sample      the command came once, so nothing can be compared
  = input NAME    equal to an input that the caller names (a user number, the
                  length of a password, or the bytes of one)
  runs with NAME  the input plus one number that is the same in every message
  size of ...     the byte count of the message, of what follows, or of a part
  looks random    16 bytes or more that have the spread of random bytes
  as in ...       the same bytes as an earlier message of another kind
  changes         another value in each message
  varies          neither constant nor another one each time

The report has offsets, sizes, counts, command numbers and the names of inputs.
It has no value of a field, no digest of one and no byte. The test
`test_the_report_does_not_depend_on_the_values` holds it to that.
"""

from collections import namedtuple

WORD = 4
WINDOW = 8
RANDOM_MIN = 16
MAX_DEPTH = 3

# `kind` is "request" or "answer". `inputs` maps a name to an int or to bytes.
Message = namedtuple("Message", "command kind data inputs event status", defaults=({}, "", None))
Field = namedtuple("Field", "offset size classes")


def _word(data, offset, order="little"):
    return int.from_bytes(data[offset : offset + WORD], order)


def _pad(size):
    return (size + WORD - 1) & ~(WORD - 1)


def looks_random(data):
    """Whether bytes have the spread of random ones. Too few bytes never do."""
    if len(data) < RANDOM_MIN:
        return False
    expected = 256 * (1 - (255 / 256) ** len(data))
    high = sum(b >> 7 for b in data) / len(data)
    return len(set(data)) >= 0.8 * expected and 0.2 <= high <= 0.8


def chain(data, start, head, order):
    """The parts from `start` to the exact end, each a head whose last word is
    the size of the bytes behind it, padded to a word. None if they do not fit."""
    parts, at = [], start
    while at < len(data):
        if at + head > len(data):
            return None
        size = _word(data, at + head - WORD, order)
        if at + head + size > len(data):
            return None
        parts.append((at, at + head, size))
        at += head + _pad(size)
        if at > len(data):
            # the last part may end the message without its padding
            at = len(data)
    return parts


def find_chain(blocks):
    """The first place from which every block is a chain of the same number of
    parts, as (start, head, order, parts of each block). One part to the end is
    taken only where there is no chain of more: its size is then one word more
    of the head, and is named there."""
    shortest = min(len(b) for b in blocks)
    single = None
    for start in range(0, shortest - WORD + 1, WORD):
        for head, order in ((4, "little"), (8, "big"), (8, "little")):
            found = [chain(b, start, head, order) for b in blocks]
            if any(not p for p in found) or len({len(p) for p in found}) != 1:
                continue
            # Zeros are a chain of empty parts, and a small number may fit once
            # by chance: every part must be used, and by more than a word.
            columns = list(zip(*found))
            if all(any(size for _, _, size in c) for c in columns) and any(
                size > WORD for c in columns for _, _, size in c
            ):
                if len(columns) > 1:
                    return start, head, order, found
                if single is None or head < single[1]:
                    single = start, head, order, found
    return single


class _Origins:
    """Where each window of bytes was seen first, by command, kind and offset."""

    def __init__(self):
        self.first = {}

    def add(self, message):
        for at in range(0, len(message.data) - WINDOW + 1, WORD):
            window = bytes(message.data[at : at + WINDOW])
            if len(set(window)) >= 5:
                self.first.setdefault(window, (message.command, message.kind, at))

    def find(self, message, at):
        origin = self.first.get(bytes(message.data[at : at + WINDOW]))
        return None if origin is None or origin[:2] == (message.command, message.kind) else origin


def _runs(offsets):
    run = []
    for at in offsets:
        if run and at != run[-1] + WORD:
            yield run
            run = []
        run.append(at)
    if run:
        yield run


def _classes_of_words(blocks, totals, bases, inputs, echoes):
    """The classes of each word of blocks that have one length."""
    length = len(blocks[0])
    many = len(blocks) > 1
    classes = {}
    for at in range(0, length - WORD + 1, WORD):
        values = [_word(b, at) for b in blocks]
        found = []
        if not many:
            found.append("one sample")
        elif len(set(values)) == 1:
            found.append("constant")
        elif len(set(values)) == len(values):
            found.append("changes")
        else:
            found.append("varies")
        names = sorted(set().union(*inputs))
        for name in names:
            pairs = [(v, i[name]) for v, i in zip(values, inputs) if isinstance(i.get(name), int)]
            if pairs and all(v == i & 0xFFFFFFFF for v, i in pairs):
                found.append(f"= input {name} ({len(pairs)} of {len(blocks)})")
            elif len(pairs) > 2 and len({i for _, i in pairs}) > 2 and len({(v - i) & 0xFFFFFFFF for v, i in pairs}) == 1:
                found.append(f"runs with input {name} ({len(pairs)} of {len(blocks)})")
        if all(v == t for v, t in zip(values, totals)):
            found.append("size of the whole message")
        if all(v and v == t - b - at - WORD for v, t, b in zip(values, totals, bases)):
            found.append("size of all that follows")
        classes[at] = found
    # Bytes that look random, constant ones and others apart, split at words
    # that are mostly zeros.
    for constant in (True, False):
        words = [
            at
            for at in classes
            if ("constant" in classes[at]) == constant
            and sum(b[at : at + WORD].count(0) >= 2 for b in blocks) * 2 <= len(blocks)
        ]
        for run in _runs(words):
            if all(looks_random(b[run[0] : run[-1] + WORD]) for b in blocks):
                for at in run:
                    classes[at] = [classes[at][0], "looks random"]
    for at in classes:
        sources = {e.get(at) for e in echoes}
        if None not in sources and len(sources) <= 3:
            for command, kind, offset in sorted(sources):
                classes[at].append(f"as in {kind} {command:#04x} at +{offset:#x}")
    return classes


def _merge(classes, base, tail):
    """Neighbours of one class as one field. An echo goes on when its offset does."""
    fields = []
    previous = None
    for at in sorted(classes):
        key = tuple(
            c if not c.startswith("as in ") else (c.rsplit("+", 1)[0], int(c.rsplit("+", 1)[1], 16) - at)
            for c in classes[at]
        )
        alone = any(c.startswith(("= input", "runs with", "size of")) for c in classes[at])
        if fields and key == previous and not alone:
            fields[-1] = fields[-1]._replace(size=fields[-1].size + WORD)
        else:
            fields.append(Field(base + at, WORD, tuple(classes[at])))
        previous = key
    if tail:
        fields.append(Field(base + tail[0], tail[1], ("the rest, less than a word",)))
    return fields


def _echoes(messages, origins, bases, length):
    """For each message, the origin of each word of its block."""
    result = []
    for message, base in zip(messages, bases):
        found = {}
        for at in range(0, length - WINDOW + 1, WORD):
            origin = origins[id(message)].get(base + at) if (base % WORD) == 0 else None
            if origin:
                for step in range(0, WINDOW, WORD):
                    found.setdefault(at + step, (origin[0], origin[1], origin[2] + step))
        result.append(found)
    return result


def _describe(messages, blocks, bases, origins, depth, lines, indent):
    lengths = sorted({len(b) for b in blocks})
    found = find_chain(blocks) if depth < MAX_DEPTH and min(lengths) >= WORD else None
    fixed = found[0] if found else min(lengths)
    pad = "  " * indent
    if fixed:
        heads = [b[:fixed] for b in blocks]
        classes = _classes_of_words(
            heads,
            [len(m.data) for m in messages],
            bases,
            [m.inputs for m in messages],
            _echoes(messages, origins, bases, fixed),
        )
        odd = fixed % WORD
        base = bases[0] if len(set(bases)) == 1 else 0
        for f in _merge(classes, base, (fixed - odd, odd) if odd else None):
            lines.append(f"{pad}+{f.offset:#x} size {f.size}: {', '.join(f.classes)}")
    if not found:
        if len(lengths) > 1:
            lines.append(f"{pad}then bytes to the end, whose count differs: the message is {lengths} bytes")
            _by_length(messages, blocks, bases, origins, depth, lines, indent)
        return
    start, head, order, parts = found
    for number, column in enumerate(zip(*parts), 1):
        sizes = sorted({size for _, _, size in column})
        what = "its size" if head == WORD else f"a word and its size ({order}-endian)"
        places = sorted({b + at for b, (at, _, _) in zip(bases, column)})
        place = f"+{places[0]:#x}" if len(places) == 1 else "behind the part before it,"
        lines.append(f"{pad}{place} size {head}: part {number}: {what}, then its bytes: {sizes}")
        names = _inputs_of(messages, blocks, column)
        if names:
            lines.append(f"{pad}  {', '.join(names)}")
        kept = [
            (m, b[at : at + size], base + at)
            for m, b, base, (_, at, size) in zip(messages, blocks, bases, column)
            if size
        ]
        if kept:
            _describe(*map(list, zip(*kept)), origins, depth + 1, lines, indent + 1)


def _by_length(messages, blocks, bases, origins, depth, lines, indent):
    """Messages whose parts differ in number: the parts of each length alone."""
    for length in sorted({len(b) for b in blocks}):
        some = [i for i, b in enumerate(blocks) if len(b) == length]
        if depth < MAX_DEPTH and length >= WORD and find_chain([blocks[i] for i in some]):
            lines.append(f"{'  ' * indent}those of {length} bytes, {len(some)}:")
            _describe(*([x[i] for i in some] for x in (messages, blocks, bases)), origins, depth, lines, indent + 1)


def _inputs_of(messages, blocks, column):
    """The inputs that a part, or the size of a part, is equal to."""
    found = []
    for name in sorted(set().union(*(m.inputs for m in messages))):
        same, size, seen = 0, 0, 0
        for message, block, (_, at, count) in zip(messages, blocks, column):
            value = message.inputs.get(name)
            if value is None:
                continue
            seen += 1
            same += isinstance(value, bytes) and block[at : at + count].rstrip(b"\0") == value
            size += isinstance(value, int) and value == count
        if seen and same == seen:
            found.append(f"the bytes = input {name} ({seen} of {len(messages)})")
        if seen and size == seen:
            found.append(f"the size = input {name} ({seen} of {len(messages)})")
    return found


def _held_inputs(messages):
    """The places where the bytes of an input lie in a message, at any offset."""
    places = {}
    for message in messages:
        for name, value in message.inputs.items():
            if isinstance(value, bytes) and len(value) >= 4:
                at = bytes(message.data).find(value)
                if at >= 0:
                    places.setdefault((name, at), []).append(len(value))
    return [
        f"  holds input {name} at +{at:#x}, in {len(sizes)} of {len(messages)} messages"
        for (name, at), sizes in sorted(places.items())
    ]


def report(messages):
    """The layout of each command and kind over all messages, as lines."""
    origins, seen = {}, _Origins()
    for message in messages:
        origins[id(message)] = {
            at: origin
            for at in range(0, len(message.data) - WINDOW + 1, WORD)
            if (origin := seen.find(message, at))
        }
        seen.add(message)
    groups = {}
    for message in messages:
        groups.setdefault((message.command, message.kind), []).append(message)
    lines = []
    for (command, kind), group in sorted(groups.items(), key=lambda g: (g[0][0], g[0][1] != "request")):
        sizes = sorted({len(m.data) for m in group})
        lines.append(f"{kind} {command:#04x}: {len(group)} messages, sizes {sizes}")
        full = [m for m in group if m.data]
        if not full:
            continue
        lines.extend(_held_inputs(full))
        _describe(full, [bytes(m.data) for m in full], [0] * len(full), origins, 0, lines, 1)
    return lines


def timeline(messages):
    """For each event its commands in order, with the sizes and the statuses."""
    lines, event = [], None
    for message in messages:
        if message.event != event:
            event = message.event
            lines.append(f"event {event or 'none'}:")
        status = "" if message.status is None else f" status {message.status:#04x}"
        text = f"  {message.kind} {message.command:#04x} size {len(message.data)}{status}"
        if lines[-1].split(" x")[0] == text:
            count = int(lines[-1].split(" x")[1]) if " x" in lines[-1] else 1
            lines[-1] = f"{text} x{count + 1}"
        else:
            lines.append(text)
    return lines
