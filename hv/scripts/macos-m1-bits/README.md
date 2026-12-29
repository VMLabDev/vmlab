# Single bits of shader instructions on a real M1 (card #3680)

The Metal compiler of a real M1 compiles our own small shaders. `bits.py` then changes one bit of one instruction in the
compiled program, runs it on the M1, and compares what it computes with the program as it was compiled, or with a second
program that computes the expected rule in whole numbers. It uses the public Metal interface only. The report is
`hv/docs/plans/phase-macos-m1/reports/card-3680.md`.

| File | What it is |
|---|---|
| `cases.metal` | the shaders, each with the changes that it is for |
| `probe.c` | compiles a shader into an archive, runs an archive with some bytes changed, compares two results. It uses `../macos-m1-gpu/metal.h` |
| `bits.py` | finds the instructions of each case, makes the changes and prints what differs |

```
uvx --from ziglang==0.17.1 python-zig cc -target aarch64-macos.13.0 -O2 -s -I ../macos-m1-gpu -o probe probe.c
cargo build --release -p vmlab-hv-agx --example bits      # in hv/, the decoder
./bits.py --mac 'ssh MAC "cd FOLDER && zsh -s"' --decoder BITS --list CASE     # the instructions of a case
./bits.py --mac 'ssh MAC "cd FOLDER && zsh -s"' --decoder BITS [CASE...]       # CASE is the start of a name
```

`FOLDER` on the Mac holds `probe`, and the run leaves its shaders and results there. Nothing is installed. `probe` runs
a changed program only from its archive (Metal fails where it would have to compile the shader again), so a result is
that of the changed bits. Each case also runs twice without a change, which has to give `D 0`. Two runs at the same time
need two folders.

`D N of M` says how many of the M words of the result differ, with the first of them in front.

| Cases | What a run shows |
|---|---|
| `half`, `satsrc`, `satmods`, `clamp_*` | the last bit of a half source clamps it to 0 to 1 (G2831). `clamp_*` with bit 39 (`clamp_uniform`: 27) equal their rule on all 65,536 halves |
| `pow_*` | bit 52 of `ffma` ends a power (G2830). `pow_table` equals `pow_rule` on 2,304 combinations of special values |
| `div_half`, `tie` | bit 47 of `fmul` rounds a quotient of halves (G2832). `tie` equals `tie_rule`. `div_half` meets no such product and is 0 |
| `blk_*` | bits 67 and 68 of `imgwblk` say what its tile offset is (G2833) |
| `help_*`, `before_*` | the bit that ends the helper pixels. Clear or set behind the last derivative or sample: 0. Set in front of one: some pixels of the edge |
| `elide_*` | bits 22 and 46 of `iter`, 46 of `ldcf`: 0 |
| `smpf_*` | bits 30, 46 and 86 of `smpf`: 0 |
| `load_*`, `group_*` | bits 26 and 46 of `load`, 47 of `lload` and `lstore`: 0 |
