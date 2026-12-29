#!/usr/bin/env python3
"""bits.py --mac COMMAND --decoder BITS [--list] [CASE...]: changes single bits of our own compiled shaders and compares
what a real M1 computes. COMMAND runs the zsh script on its standard input on the Mac, in a folder that holds `probe`.
BITS is the example `bits` of the crate vmlab-hv-agx. README.md says what the cases are for."""
import argparse, os, re, subprocess, tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
HEAD = "#include <metal_stdlib>\nusing namespace metal;\n"
# The bit of each instruction that ends the helper pixels, by name and bytes.
HELPERS = {(op, 6): 46 for op in "mov ldimm fadd fmul hadd hmul and andn1 floor rcp shuffle dfdx dfdy".split()}
HELPERS |= {("mov", 4): 30, ("ldimm", 8): 62, ("ffma", 8): 62, ("hfma", 8): 62, ("shr", 8): 62, ("csel", 10): 78}
HELPERS |= {("iter", 8): 52, ("iterproj", 8): 52, ("ldcf", 8): 52, ("smpf", 12): 69}


def cases():
    text = open(os.path.join(HERE, "cases.metal")).read()
    part = re.split(r"^// case (\S+) (\S+)(.*)\n", text, flags=re.M)
    return {part[i]: (part[i + 1], part[i + 2].split(), HEAD + part[0] + part[i + 3]) for i in range(1, len(part), 4)}


class Lab:
    def __init__(self, mac, decoder):
        # Metal keeps what it compiled by the name of the function, so each program has a name of its own, all of one length,
        # which keeps the offsets in the archive.
        self.mac, self.decoder, self.names, self.run_id = mac, decoder, 0, os.getpid()

    def script(self, text):
        run = subprocess.run(self.mac, shell=True, input=text, capture_output=True, text=True)
        return (run.stdout + run.stderr).splitlines()

    def source(self, case, file):
        self.names += 1
        name = f"case_{self.run_id:07}_{self.names:05}"
        return name, f"cat > {file}.metal <<'END'\n{case[2].replace('FN', name)}\nEND\n"

    def compiled(self, found):
        """The instructions of the main program of each case: offset in the archive, bytes, text."""
        text = ""
        for name, case in found.items():
            f, put = self.source(case, name)
            text += put + f"echo '@ {name}'; ./probe make {case[0]} {name}.metal {f} {name}.arc && ./probe text {name}.arc\n"
        code, now = {}, None
        for line in self.script(text):
            if line.startswith("@ "):
                now = line[2:]
            elif line.startswith("T "):
                _, _, at, data = line.split()
                code[now] = self.decode(int(at), bytes.fromhex(data))
            else:
                print(now, line)
        return code

    def decode(self, at, data):
        with tempfile.NamedTemporaryFile() as f:
            f.write(data)
            f.flush()
            lines = subprocess.run([self.decoder, "dis", f.name], capture_output=True, text=True, check=True).stdout
        found = []
        for line in lines.splitlines():
            m = re.match(r"\s*([0-9a-f]+): ([0-9a-f]+)\s+(.*)", line)
            if m and not m[3].startswith(("trap", "jmp_incomplete 0")):
                found.append((at + int(m[1], 16), bytes.fromhex(m[2]), re.sub(" +", " ", m[3])))
        return found


def changes(todo, ins):
    """The changes that `todo` asks of the instruction `ins`: a name and the word that each makes of it."""
    at, data, text = ins
    op, word = text.split()[0], int.from_bytes(data, "little")
    if todo == "helpers":
        bit = HELPERS.get((op, len(data)))
        # The 6-byte `ldimm` of 32 bits has its value there.
        if bit is not None and not (op == "ldimm" and len(data) == 6 and data[1] & 1):
            yield f"bit {bit} {'off' if word >> bit & 1 else 'on'}", word ^ 1 << bit
        return
    name, change = todo.split(":", 1)
    if name != op:
        return
    what = []
    for one in change.split("+"):
        bits, _, value = one.partition("=")
        low, _, high = bits.partition("..")
        low, high = int(low), int(high or low)
        if high >= len(data) * 8:
            return
        if value:
            word = word & ~((1 << high + 1) - (1 << low)) | int(value) << low
            what.append(f"bits {low} to {high} = {value}")
        else:
            word ^= 1 << low
            what.append(f"bit {low} {'on' if word >> low & 1 else 'off'}")
    yield ", ".join(what), word


def main():
    ask = argparse.ArgumentParser(description=__doc__)
    ask.add_argument("--mac", required=True)
    ask.add_argument("--decoder", required=True)
    ask.add_argument("--list", action="store_true", help="print the instructions and change nothing")
    ask.add_argument("cases", nargs="*", help="the start of a case's name")
    args = ask.parse_args()
    every = cases()
    wanted = [n for n in every if not args.cases or n.startswith(tuple(args.cases))]
    others = {t.split("~")[1] for n in wanted for t in every[n][1] if "~" in t}
    lab = Lab(args.mac, args.decoder)
    code = lab.compiled({n: every[n] for n in every if n in wanted or n in others})
    if args.list:
        for name in wanted:
            print(f"# {name}")
            for at, data, text in code.get(name, []):
                print(f"  {data.hex():24} {text}")
        return
    scripts = {}
    for name in [n for n in every if n in others or n in wanted]:
        case = every[name]
        f, put = lab.source(case, name)
        run = f"./probe run {case[0]} {name}.metal {f} {name}.arc"
        scripts[name] = put + f"rm -f {name}.arc; ./probe make {case[0]} {name}.metal {f} {name}.arc && {run} {name}.out && {run} {name}.again\n"
        scripts[name] += f"echo -n '{name}: the same program again:'; ./probe cmp {name}.out {name}.again 1\n"
    text = "".join(scripts.values())
    for name in wanted:
        kind, todos, _ = every[name]
        for todo in todos:
            todo, _, other = todo.partition("~")
            for ins in code.get(name, []):
                for what, word in changes(todo, ins):
                    new = word.to_bytes(len(ins[1]), "little")
                    patch = ",".join(f"{ins[0] + i}:{a ^ b:x}" for i, (a, b) in enumerate(zip(ins[1], new)) if a != b)
                    f, put = lab.source(every[name], "v")
                    say = f"{name}: {ins[2].split(' UNREAD')[0][:60]}: {what}, against {other or 'as compiled'}:"
                    text += put + f"rm -f v.out; ./probe make {kind} v.metal {f} v.arc && ./probe run {kind} v.metal {f} v.arc v.out {patch}\n"
                    text += f"echo -n {quoted(say)}; ./probe cmp {other or name}.out v.out 1\n"
    print("\n".join(lab.script(text)))


def quoted(text):
    return "'" + text.replace("'", " ") + "'"


if __name__ == "__main__":
    main()
