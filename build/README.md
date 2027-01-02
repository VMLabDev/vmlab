# vmlab-build: the build container

`build/Dockerfile` is an Ubuntu 24.04 image holding every toolchain the release
artefacts need: stable Rust with the four musl targets,
`x86_64-apple-darwin` and `aarch64-apple-darwin`, the pinned nightly with `rust-src`, mingw-w64 and the
msvcrt CRT, OpenWatcom v2, `gcc-multilib`, zig with `cargo-zigbuild` and
`rcodesign` for the macOS agent, `bpf-linker`, `just`, and the pinned `uv` runner
for the reproducible Secure Boot VARS build. It also holds what
`just ci::check` needs: rustfmt, clippy, the `x86_64-pc-windows-gnu` target,
and the QEMU and helper packages
the tests probe for. It holds none of the checkout. The toolchains come from
`scripts/guest-toolchains.sh`, one stage per layer, so editing the source never
rebuilds a toolchain.

The Windows indirect display driver uses Clang and lld in this container with
hash-locked SDK, WDK, and CRT packages. Catalog generation and test-signing run
in the pinned Windows build lab. Before `buildbox::dist` or `guest-package`,
stage its signed package from the host:

```sh
cargo build --bin vmlab
python3 guest/vdisplay-windows/rebuild.py --route container
```

This requires Docker, the local Windows 11 `standard` template, and config-weave's
Windows executable. See `guest/vdisplay-windows/README.md` for the pinned build
lab and the MSVC alternative. Guest packaging refuses a missing or stale signed
package. `VMLAB_VDISPLAY_PACKAGE_DIR` selects a separately built package.
GitHub builds no version any more: `just release::local --display rebuild` runs
that rebuild before the build.

A version for publishing is `just release::local`, which wraps `buildbox::dist`:
it calculates the version, builds here, and puts the six assets with
`SHA256SUMS`, `provenance.json` and the signature into a release directory.
`just release::publish` uploads that directory. The image also holds the
pinned cosign that signs and verifies a release (`scripts/install-cosign.sh`
is the pin, `scripts/release-cosign.sh` runs it), so a build machine needs
none. See `docs/agents/release-gate.md`.

```sh
just buildbox::image          # build the image (tag: $VMLAB_BUILD_IMAGE, default vmlab-build)
just buildbox::dist [version] # build every release artefact into target/dist/
just buildbox::shell          # open a shell in the same container setup
```

`buildbox::dist` writes the following into `target/dist/`. The version defaults
to the one in `Cargo.toml`.

| File | Built by |
| --- | --- |
| `vmlab-<version>-linux-x86_64` | `cargo build --release --bin vmlab`, named as CI names the release asset |
| `vmlab-fastpath-<version>-linux-x86_64` | `cargo build --release --bin vmlab-fastpath`: the eBPF fast path's privileged helper, the only binary `install.sh` grants CAP_BPF and CAP_NET_ADMIN |
| `vmlab-port-<version>-linux-x86_64` | `cargo build --release -p vmlab-port`: the port service of server mode (unfinished), which `vmlab server install` copies to where root owns it |
| `vmlab-windows-<version>-x86_64.exe` | `just ci::windows-command-build`, from `windows/`: the command on Windows that runs vmlab in WSL (unfinished), with the toolchain of the Windows agents and without a signature. No release has it yet |
| `vmlab-guest-<version>.tar.gz` and `.sha256` | `just guest-package`, which fails if any target is missing |
| `vmlab-hv-<version>-linux-x86_64.tar.gz` and `.sha256` | `just ci::hv-package`, using the in-tree `hv/` crates and root `Cargo.lock` |
| `vmlab-system-<version>.tar.gz` and `.sha256` | `build/dist.sh`, from `build/vmlab-daemon.service`: the systemd unit of the daemon, for an install for the whole machine |
| `bpf/fastpath_sockmap.bpf.o`, `bpf/xdp_switch.bpf.o` | `just ebpf-build` |

The run leaves tracked files as it found them. If you pass a version other than
the one in `Cargo.toml`, it is written into `Cargo.toml` for the binary build
and put back afterwards. The BPF objects are rebuilt into `target/dist/bpf/`
and compared with the committed copies. A difference fails the run, the same
way `just ci::ebpf-verify` would, and `src/net/fastpath/bpf/` is left as it
was.

## How it runs

To build only the hypervisor bundle, rebuild the image after native dependency
changes, then use the recipe of the release build:

```sh
just buildbox::image
./build/run.sh just ci::hv-package
```

The bundle contains both hypervisor and viewer, virglrenderer 1.3.0 and its
Venus render server. The build verifies the SHA256 of the
sources in the archive (`tree-sha256` in `build/hv-pins.toml`: each path below
the top directory, its type, executable bit and content) before compiling. The
server may change the compression and the name of the top directory, but not
the sources. The verified tar stays
on the host in `${XDG_CACHE_HOME:-$HOME/.cache}/vmlab/sources`, or in
`VMLAB_SOURCE_CACHE_DIR`. Every checkout, the build container and a dist build
use it, and check it against the pin each time. `.ci-cache/virglrenderer-<version>-<tree-sha256>-<patches>-<options>/`
holds the installed native library outside `target/`, so Rust cache restores
cannot overwrite it. The name holds the version, the SHA256 of the sources, the patch
set and the meson options. Its `.complete` file is the manifest of the tree
that the build left, and a tree that differs from it is built again. That
finds a damaged tree, and it is no proof against code that can write the
cache. So `build/dist.sh` sets `VMLAB_HV_VIRGL=fresh`: the bundle of a dist
build takes its virglrenderer from a build of that run in `target/hv-virgl/`,
which is emptied first and removed afterwards, and reads nothing from
`.ci-cache/`. CI keys its cache on the same name and the build script. Rust output lives
under `target/hv/`. `readelf -d` checks relative RUNPATHs and `ldd` checks that
the hypervisor and server resolve the bundled library before packaging.
The archive has normalized ownership and timestamps, using `SOURCE_DATE_EPOCH`
or the checkout commit's timestamp.

The extracted `bin/vmlab-hv` launcher selects `libexec/virgl_render_server`
through virglrenderer's `RENDER_SERVER_EXEC_PATH` override. Without it, Venus
would use the absolute server path compiled into the library. The ELF binaries
use `$ORIGIN/../lib`; the library uses `$ORIGIN`. Firmware remains in the
existing guest bundle. The archive's `README` lists the remaining host runtime
libraries. glibc, Mesa and GPU drivers stay on the host.

`build/run.sh` starts the container and builds the image first if its tag is
missing. Set `VMLAB_BUILD_IMAGE` to use another tag, or an image id
(`sha256:...`). An existing image is not
rebuilt automatically; use `just buildbox::image` after toolchain changes.
The tag is one name for the whole docker host, and `buildbox::image` from any
checkout moves it. `scripts/release-local.sh` therefore builds the image
itself, takes the id of that build, and starts every container of the release
by the id.

`just guest-build` and `just guest-install` build the kernel and initramfs on
the host, then run firmware fetching, OVMF, iPXE, and SeaBIOS through
`build/run.sh`. Docker must be available to your user. To build only firmware:

```sh
bash guest/build-firmware.sh x86_64
```

The image and `build/run.sh` set `VMLAB_BUILD_ENV=1`. Firmware runs directly
when that marker is present, so `buildbox::dist` does not start a nested
container. A host with the toolchains installed directly can set the same
marker.

The container setup:

- It bind-mounts the checkout at its own absolute path, and also the git common
  directory when the checkout is a worktree, so git works inside the container.
- It runs the command as your uid and gid, so nothing in the checkout ends up
  owned by root. The container starts as root only long enough to give the
  volume roots to that uid, then drops to it with `setpriv`.
- It keeps build state in named volumes. `vmlab-build-cargo` holds the cargo
  registry and git cache and is shared by every checkout. Each checkout gets its
  own `vmlab-build-<hash>-*` volumes, mounted over `target/debug`,
  `target/release`, `target/hv`, `guest/*/target` and `ebpf/target`. These volumes shadow
  your host build directories without touching them, so a host build and a
  container build never invalidate each other. Remove the volumes with
  `docker volume rm` to start from cold.
- `VMLAB_BUILD_VOLUMES` replaces the prefix `vmlab-build` of every volume. Code
  that a build runs can write to its volumes, and so to the shared cargo home.
  `scripts/release-local.sh` therefore gives each release new volumes
  (`vmlab-release-<random>-*`) and removes them when it ends.

All of a user's checkouts share the Alpine APK cache at
`${XDG_CACHE_HOME:-$HOME/.cache}/vmlab/alpine-apk` by default. Set
`VMLAB_APK_CACHE_DIR` to override it. The build container mounts the same
cache, and the e2e image recipe seeds it on the host before passing it to
Docker. Every read checks the pinned SHA-256. Seed both architectures with
`guest/build-asset.sh --cache-packages`.

Cached APKs can be used offline. Native builds and the e2e image recipe
check the mirror listing separately for superseded pins. Set
`VMLAB_APK_CHECK_UPSTREAM=0` to skip the check for a native build. Run
`just assets-repin` to deliberately update the kernel pin, or pass another
pinned package name.

This image is not `e2e/Dockerfile`. That image is the end-to-end runtime: it
runs vmlab against KVM, and you start it with `just e2e::run`.
