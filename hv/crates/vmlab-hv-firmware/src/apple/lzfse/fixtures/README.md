# LZFSE fixtures (card #1699)

Streams that the reference encoder made from made-up bytes, for the tests of
`../../lzfse.rs`. No Apple file and no byte of one: the inputs are
`make-input.py`'s, and the encoder is the open reference implementation
`lzfse/lzfse` at `e634ca5` (BSD-3-Clause), built from its source.

| File | Input | Blocks |
|---|---|---|
| `lzvn.lzfse` | `make-input.py text 1 3000` | one `bvxn` |
| `fse.lzfse` | `make-input.py text 2 120000` | two `bvx2` |
| `raw.lzfse` | `make-input.py noise 3 3000` | one `bvx-` |
| `run.lzfse` | `make-input.py run 0 100000` | one `bvx2` whose matches overlap their source |

To make them again, each into this directory:

```sh
cc -O2 -o lzfse path/to/lzfse/src/*.c
python3 make-input.py text 1 3000 > input && ./lzfse -encode -i input -o lzvn.lzfse
```

The `bvx1` form, which the reference encoder never writes, is made by the
tests from `fse.lzfse`: each header rewritten as `bvx1`, the payloads kept.
