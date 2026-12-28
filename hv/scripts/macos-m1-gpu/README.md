# The GPU of the emulated M1 against a real one (card #3630)

Two programs of our own ask Metal the same things on a real M1 Mac and in a macOS guest of vmlab, and a script compares the
answers. They use the public Metal interface only. The report is `hv/docs/plans/phase-macos-m1/reports/card-3630.md`.

| File | What it is |
|---|---|
| `features.c` | asks for each GPU family, feature, limit, pixel format and counter, and makes a test object where there is no query |
| `pictures.c`, `shaders.metal` | draws small pictures offscreen, each for one thing, or takes the time of each |
| `metal.h` | Metal from plain C, through the Objective-C runtime |
| `compare.py` | the comparison, with the allowed difference of each picture and its reason (`LIMITS`) |
| `mac` | the pictures of a real M1 for the scenes that the emulated GPU refuses or draws otherwise, packed with xz. All are shapes of our own |
| `build.sh` | builds both programs on Linux with zig, for macOS 13.0 on arm64. One file runs on every later version |

```
./build.sh OUT                                 # then copy OUT/features and OUT/pictures to both sides
features > answers.tsv
pictures draw FOLDER [PART...]                 # PART is the start of a scene's name; `pictures list` has them all
pictures time 30 [PART...] > times.tsv         # speed_ is the work that is large enough to compare
./compare.py features MAC.tsv GUEST.tsv...
./compare.py pictures MAC GUEST --again MAC2   # MAC2 is a second set of the Mac
./compare.py pictures mac GUEST                # against the pictures in the repo, one or more for each stop of the report
./compare.py times MAC.tsv GUEST.tsv
```

Nothing is installed, and no login or administrator is needed. The programs do not ask for a serial number, a registry
identifier or the name of the machine. A question or a scene that ends the process is told in the output, and a new process
goes on behind it. The guest's shader translator needs seconds for a program, so a whole set takes minutes there and a
second on the Mac.

A first run (`time`) is cold for the caches of Metal and of the host, for the shaders that use `JITTER`: each process has
other numbers in them.
