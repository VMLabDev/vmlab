# vmlab-vpx

VP9 in 4:4:4 for the console of server mode (unfinished): rule V6 in
[t2-console.md](../../docs/plans/server-mode/t2-console.md). The server packs an area of the
picture that changes all the time, and the client unpacks it.

`vendor/libvpx` is the source of libvpx 1.17.0 (BSD licence, and the patent grant in `PATENTS`),
unchanged but without VP8, the programs, the tests and the code for other processors.
[vendor.sh](vendor.sh) puts it there from the release, whose SHA-256 it names. `build.rs` builds
it with its own `configure` and `make`, which need `make`, `perl` and `nasm`.

## Known faults

libvpx reads data that another computer sent, so its version is on the list of the dependencies
that are checked for known faults: section 2.8 of
[DESIGN.md](../../docs/plans/server-mode/DESIGN.md). No tool does this check, because the
RustSec database has no C libraries.
