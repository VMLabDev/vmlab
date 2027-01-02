# The merge bar: everything a change must pass before it can be merged.
#
# `ci::check` runs before each merge. Pre-releases add the small e2e set.
# Full releases add hv-gate followed by the whole e2e suite.
#
# The gate is self-sufficient from a clean checkout. External tooling is
# guarded by the require-* helpers in ../shared.just, so a missing tool reports
# as a missing tool rather than as a confusing build failure.
#
# The agent's Windows and macOS code is inside the bar: `guest-windows-check`
# and `guest-macos-check` lint it for x86_64-pc-windows-gnu and both
# apple-darwin targets, which need those rustup targets and no linker.
# `guest-macos-cross-build` links and signs the Apple-silicon agent with zig
# and cargo-zigbuild, which uv fetches pinned, and no Apple SDK, then checks
# the binary's ad-hoc signature (the Apple-silicon kernel runs no unsigned
# arm64 code).
#
# Deliberately outside the bar: the privileged fast-path tests
# (`just fastpath-test` — sudo, CAP_BPF, an XDP-capable kernel), the guest asset
# build (`just guest-build` — pulls an Alpine rootfs). Linux cross-builds run in the
# strict guest package build for each local release.

# Recipes run from the project root, not from .just/ci.
set working-directory := '../..'

import '../shared.just'

[default, private]
main:
	@just --list ci

# Everything a change must pass before it can merge
[group('ci')]
check: path-check apple-assets shell-paths docs firmware-fetch-test ci-runner-test release-version release-dry-run guest-install-test windows-install-test guest-apk-test kvm-policy-test e2e-unit-test asahi-proxy-test fmt-check hv-fmt-check lint test tap-test guest-check guest-windows-check windows-command-check guest-macos-check guest-macos-cross-build ebpf-verify agent-conformance hv-desktop-test hv-lint (hv-test 'fast') win3d-check
	@python3 -c 'import pathlib, sys; root = pathlib.Path(sys.argv[1]); [print("Test results:", root / "test-results" / (name + ".json")) for name in sys.argv[2:]]' {{quote(test_result_root)}} main hv tap guest-cinit-proto guest-cinit guest-agent-proto guest-agent windows-command agent-conformance

# Render the website and manual with the same wcl as publishing
[group('ci')]
docs: require-cargo
	bash scripts/docs-build-pinned.sh

# Run the long emulator differential and stress suites in the full group test
[group('ci')]
slow: (hv-test 'slow')

# Prove the firmware scripts cache a source archive only after its digest matches (firmware review N5), with a fake curl
[group('ci')]
firmware-fetch-test:
	python3 -m unittest discover -s guest/tests -p 'test_firmware_fetch.py'

# Test the CI runner's evidence handling and test partitioning
[group('ci')]
ci-runner-test:
	python3 -m unittest discover -s scripts -p 'test_ci_test.py'

# Prove absent-device skip and required-device failure without booting a guest
[group('ci')]
kvm-policy-test: require-cargo require-bwrap
	python3 -m unittest discover -s scripts -p 'test_kvm_policy.py'

# Test the e2e harness without booting guests
[group('ci')]
e2e-unit-test:
	python3 -m unittest discover -s e2e -p 'test_*.py'
	python3 -m unittest discover -s hv/docs/plans/apps-console/measure/c8-c11 -p 'test_drive.py'

# Test the Asahi proxy transport with fake peers, the reuse of a pinned download across the Asahi stages, the scripts of the macos-m1 base disk and of the disk of one boot, the layout tool of the SEP trace, the tool that finds the breaks of a tone, and the tool that finds the latency of clicks
[group('ci')]
asahi-proxy-test:
	python3 -m unittest discover -s hv/scripts -p 'test_asahi_proxy_p4.py'
	python3 -m unittest discover -s hv/scripts -p 'test_asahi_fetch.py'
	python3 -m unittest discover -s hv/scripts -p 'test_macos_m1_base.py'
	python3 -m unittest discover -s hv/scripts -p 'test_macos_m1_disk.py'
	python3 -m unittest discover -s hv/scripts -p 'test_agx_render.py'
	python3 -m unittest discover -s hv/scripts -p 'test_sep_layout.py'
	python3 -m unittest discover -s hv/scripts -p 'test_macos_m1_pictures.py'
	python3 -m unittest discover -s hv/scripts -p 'test_macos_m1_gpu.py'
	uv run --no-project --with numpy==2.3.5 python -m unittest discover -s hv/scripts -p 'test_tone_breaks.py'
	python3 -m unittest discover -s hv/scripts -p 'test_click_latency.py'

# The excluded TAP helper is not swept by host tests
[group('ci')]
tap-test: require-cargo
	{{ if _target_root == '' { '' } else { 'CARGO_TARGET_DIR=' + quote(_target_root / 'tap') + ' ' } }}python3 scripts/ci_test.py tap --manifest-path tap/Cargo.toml

# Refuse tracked paths that Windows cannot check out (: * ? " < > | \, trailing dot or space)
[group('ci')]
path-check:
	python3 -m unittest discover -s scripts -p 'test_check_paths.py'
	python3 scripts/check_paths.py

# Refuse a tracked Apple file: anything in hv/apple-assets beyond its README, manifest and .gitignore, an Apple extension or container signature anywhere, a workflow caching the directory or a gate fetching into it, docs that do not name the manifest (PRD §22.9, C2 and C3; the tests of the check and of the fetch, against a local server, come first)
[group('ci')]
apple-assets:
	python3 -m unittest discover -s scripts -p 'test_*apple_assets*.py'
	python3 scripts/check_apple_assets.py

# Refuse shell scripts and just recipes that copy, move or remove a variable path
# that is not guarded, or that run without errexit (VML-88; the check's own tests come first)
[group('ci')]
shell-paths:
	python3 -m unittest discover -s scripts -p 'test_check_shell_paths.py'
	python3 scripts/check_shell_paths.py

# Test the release version calculation of `just release::local`: the command line and the trailers, promotion of a pre-release, bumps, and 0.x breaking changes (VML-104)
[group('ci')]
release-version:
	python3 -m unittest discover -s scripts -p 'test_release_version.py'

# Offline dry-run of the local release: the public key of the repo against the one of install.sh, manifest, provenance, both signing ways and the installer through a cosign stub, the key recipes, the upload command
[group('ci')]
release-dry-run: require-uv require-bwrap
	./scripts/release-trust.sh --check
	uv run --no-project --with pytest==8.4.2 python -m pytest -p no:cacheprovider scripts/test_machine_install.py scripts/test_release_assets.py scripts/test_release_workflow.py scripts/test_release_display.py scripts/test_release_key.py --junitxml={{quote(release_report)}}

# Test source installation with prebuilt guest assets
[group('ci')]
guest-install-test:
	python3 -m unittest discover -s scripts -p 'test_guest_install.py'

# Check what of install.ps1 needs no Windows: its pins, packages and shape, the test copies, and with PowerShell its parts that decide
[group('ci')]
windows-install-test:
	python3 -m unittest discover -s scripts -p 'test_windows_install.py'

# Exercise pinned APK fetching, upstream detection, and repinning offline
[group('ci')]
guest-apk-test:
	python3 -m unittest discover -s scripts -p 'test_guest_apk.py'

# Run clippy with warnings as errors
[group('ci')]
lint: require-cargo
	{{host_target_env}}cargo clippy --all-targets --all-features -- -D warnings

# Verify formatting without changing files
[group('ci')]
fmt-check: require-cargo
	cargo fmt --check

# Run the test suite
[group('ci')]
test: require-cargo require-bwrap
	{{host_target_env}}python3 scripts/ci_test.py main --all-features

# Run the Linux agent against the required protocol contract
[group('ci')]
agent-conformance: require-cargo require-bwrap require-waypipe
	cargo build --manifest-path guest/agent/Cargo.toml --target-dir {{quote(agent_target)}}
	{{host_target_env}}VMLAB_CONFORMANCE_AGENT={{quote(agent_target / 'debug/vmlab-agent')}} VMLAB_CONFORMANCE_TIER=full python3 scripts/ci_test.py agent-conformance --lib external_agent -- --ignored --nocapture --test-threads=1

# Test server mode with real accounts: the port service, `vmlab server allow` and a link daemon in each account, as root in a container without a network that is thrown away (outside the bar: it needs docker, /dev/fuse, `fusermount3` and an image with a glibc as new as the host's)
[group('ci')]
server-accounts-test image='archlinux:latest': require-cargo
	#!/usr/bin/env bash
	set -euo pipefail
	{{host_target_env}}cargo build -p vmlab-port -p vmlab
	tests=$({{host_target_env}}cargo test -p vmlab --test server_accounts --no-run --message-format=json | python3 -c 'import json, sys; print([m["executable"] for m in map(json.loads, sys.stdin) if m.get("executable") and m["target"]["name"] == "server_accounts"][-1])')
	[ -n "$tests" ] && [ -x "$tests" ] || exit 1
	target={{ if _target_root == '' { quote(justfile_directory() / 'target') } else { quote(_target_root / 'host') } }}
	fusermount=$(command -v fusermount3) || { echo "the package fuse3 is missing" >&2; exit 1; }
	docker run --rm --network none --sysctl net.ipv6.bindv6only=1 --init --device /dev/fuse --cap-add SYS_ADMIN --security-opt apparmor=unconfined -v "$fusermount:/usr/bin/fusermount3:ro" -v "$target:$target:ro" -e VMLAB_PORT_BIN="$target/debug/vmlab-port" {{quote(image)}} "$tests" --ignored --nocapture

# Test the fast-path helper and the device rights with real accounts: two members of the group vmlab and one account outside it, as root in a container without a network that is thrown away (outside the bar: it needs docker, /dev/net/tun and an image with a glibc as new as the host's)
[group('ci')]
fastpath-accounts-test image='archlinux:latest': require-cargo
	#!/usr/bin/env bash
	set -euo pipefail
	{{host_target_env}}cargo build -p vmlab --bins
	tests=$({{host_target_env}}cargo test -p vmlab --test fastpath_accounts --no-run --message-format=json | python3 -c 'import json, sys; print([m["executable"] for m in map(json.loads, sys.stdin) if m.get("executable") and m["target"]["name"] == "fastpath_accounts"][-1])')
	[ -n "$tests" ] && [ -x "$tests" ] || exit 1
	target={{ if _target_root == '' { quote(justfile_directory() / 'target') } else { quote(_target_root / 'host') } }}
	docker run --rm --network none --init --device /dev/net/tun --cap-add NET_ADMIN --cap-add BPF -v "$target:$target:ro" {{quote(image)}} "$tests" --ignored --nocapture --test-threads=1

# Test the install for the whole machine with real accounts, sudo and capabilities, in a container of each distribution that is thrown away (outside the bar: it needs docker and a network)
[group('ci')]
install-accounts-test *images:
	python3 scripts/machine_install_accounts.py {{images}}

# Format check, lint and test one guest-side crate
[group('ci')]
guest-crate-check crate: require-cargo
	cargo fmt --check --manifest-path guest/{{crate}}/Cargo.toml
	{{ if _target_root == '' { '' } else { 'CARGO_TARGET_DIR=' + quote(_target_root / ('guest-' + crate)) + ' ' } }}cargo clippy --all-targets --manifest-path guest/{{crate}}/Cargo.toml -- -D warnings
	{{ if _target_root == '' { '' } else { 'CARGO_TARGET_DIR=' + quote(_target_root / ('guest-' + crate)) + ' ' } }}python3 scripts/ci_test.py guest-{{crate}} --manifest-path guest/{{crate}}/Cargo.toml {{ if crate == 'cinit' { '--bins --tests' } else if crate == 'agent' { '--bins --tests' } else { '' } }}

# Check every guest-side crate (standalone workspaces the host build never sweeps in)
[group('ci')]
guest-check: (guest-crate-check 'cinit-proto') (guest-crate-check 'cinit') (guest-crate-check 'agent-proto') (guest-crate-check 'agent')

# Lint the agent's Windows code (type-checks without a Windows linker)
[group('ci')]
guest-windows-check: require-cargo (require-rust-target 'x86_64-pc-windows-gnu')
	{{agent_target_env}}cargo clippy --target x86_64-pc-windows-gnu --manifest-path guest/agent/Cargo.toml -- -D warnings

# Format check, lint and test `vmlab.exe`, the command on Windows (the tests need no Windows, and the Windows code type-checks without a linker)
[group('ci')]
windows-command-check: require-cargo (require-rust-target 'x86_64-pc-windows-gnu')
	cargo fmt --check --manifest-path windows/Cargo.toml
	{{windows_target_env}}cargo clippy --locked --all-targets --manifest-path windows/Cargo.toml -- -D warnings
	{{windows_target_env}}cargo clippy --locked --target x86_64-pc-windows-gnu --manifest-path windows/Cargo.toml -- -D warnings
	{{windows_target_env}}python3 scripts/ci_test.py windows-command --manifest-path windows/Cargo.toml

# Build `vmlab.exe`, the command on Windows, to this path (needs mingw-w64, as the Windows agents do)
[group('ci')]
windows-command-build out='target/windows/vmlab.exe': require-cargo (require-rust-target 'x86_64-pc-windows-gnu')
	CARGO_TARGET_DIR={{quote(windows_target)}} cargo build --release --locked --target x86_64-pc-windows-gnu --manifest-path windows/Cargo.toml
	built={{quote(windows_target / 'x86_64-pc-windows-gnu/release/vmlab.exe')}} out={{quote(out)}}; [ -n "$built" ] && [ -n "$out" ] && install -D -m 0644 "$built" "$out"

# Lint the agent's macOS code for Intel and Apple silicon (type-checks without zig or an Apple SDK)
[group('ci')]
guest-macos-check: require-cargo (require-rust-target 'x86_64-apple-darwin') (require-rust-target 'aarch64-apple-darwin')
	{{agent_target_env}}cargo clippy --target x86_64-apple-darwin --manifest-path guest/agent/Cargo.toml -- -D warnings
	{{agent_target_env}}cargo clippy --target aarch64-apple-darwin --manifest-path guest/agent/Cargo.toml -- -D warnings

# Cross-build the Apple-silicon agent and check its ad-hoc signature (zig and cargo-zigbuild from uv, no Apple SDK)
[group('ci')]
guest-macos-cross-build: require-cargo require-uv (require-rust-target 'aarch64-apple-darwin')
	python3 -m unittest discover -s scripts -p 'test_macho_signature.py'
	{{agent_target_env}}VMLAB_AGENT_DIST_DIR={{quote(agent_dist)}} VMLAB_REQUIRE_ALL_TARGETS=0 uv run --no-project --with ziglang=={{zig_version}} --with cargo-zigbuild=={{cargo_zigbuild_version}} ./guest/build-agent.sh macos-aarch64
	python3 scripts/macho_signature.py {{quote(agent_dist / 'macos-aarch64' / 'vmlab-agent')}} --arch arm64

# Verify the committed BPF objects match the ebpf/ sources
[group('ci')]
ebpf-verify: ebpf-build
	cmp {{quote(ebpf_output)}}/fastpath_sockmap.bpf.o src/net/fastpath/bpf/fastpath_sockmap.bpf.o
	cmp {{quote(ebpf_output)}}/xdp_switch.bpf.o src/net/fastpath/bpf/xdp_switch.bpf.o
	git diff --exit-code src/net/fastpath/bpf/

# Install the hypervisor's native build dependencies on Ubuntu
[group('ci')]
hv-native-deps-install: require-uv
	uv run --no-project python build/hv.py native-deps-install

# Test the viewer's release payload and per-user icon installer
[group('ci')]
hv-desktop-test: require-uv
	uv run --no-project python -m unittest discover -s build -p 'test_*.py'

# Build virglrenderer with Venus and its render server outside target/
[group('ci')]
hv-virgl-build: require-uv
	uv run --no-project --with meson --with PyYAML python build/hv.py virgl-build

# Build and check the in-tree hypervisor release bundle in target/dist/
[group('ci')]
hv-package version='': require-cargo hv-virgl-build
	uv run --no-project --with meson --with PyYAML python build/hv.py package {{quote(version)}}

# Check formatting across the root workspace, including the host and hypervisor
[group('ci')]
hv-fmt-check: require-cargo
	cargo fmt --all --check

# Lint every other crate of the workspace (the hypervisor and server mode) without enabling guest-boot tests
[group('ci')]
hv-lint: require-cargo hv-virgl-build
	{{hv_target_env}}PKG_CONFIG_PATH="{{ci_cache}}/{{hv_virgl_key}}/lib/pkgconfig" RUSTFLAGS="--cfg vmlab_ci_no_kvm --cfg vmlab_ci_no_host_assets" cargo clippy --workspace --exclude vmlab --all-targets -- -D warnings

# Run the tests of the hypervisor and server mode crates (all, fast, or slow) without KVM guests and host assets
[group('ci')]
hv-test partition='all': require-cargo hv-virgl-build hv-ipxe-build
	{{hv_target_env}}PKG_CONFIG_PATH="{{ci_cache}}/{{hv_virgl_key}}/lib/pkgconfig" LD_LIBRARY_PATH="{{ci_cache}}/{{hv_virgl_key}}/lib" RENDER_SERVER_EXEC_PATH="{{ci_cache}}/{{hv_virgl_key}}/libexec/virgl_render_server" RUSTFLAGS="--cfg vmlab_ci_no_kvm --cfg vmlab_ci_no_host_assets" RUST_TEST_THREADS=2 python3 scripts/ci_test.py {{ if partition == 'slow' { 'hv-slow' } else { 'hv' } }} --hv-partition {{quote(partition)}} --workspace --exclude vmlab

# Build the hypervisor's pinned iPXE option ROMs for non-guest tests
[group('ci')]
hv-ipxe-build: require-uv
	uv run --no-project python guest/ipxe/build.py --profile hv

# Run before full release e2e or by hand (see docs/agents/hv-gate.md)
[group('ci')]
hv-gate: require-cargo hv-virgl-build hv-ipxe-build
	rootfs=$(python3 scripts/hv_gate_guest.py {{quote(ci_cache / 'hv-guest')}}) && \
	raspi=$(bash hv/scripts/raspi-images.sh {{quote(ci_cache / 'raspi-images')}}) && \
	./guest/build-agent.sh linux-aarch64 && \
	asahi=$(bash hv/scripts/asahi-g1.sh {{quote(ci_cache / 'asahi-g1')}} "$PWD/guest/dist/agent/linux-aarch64/vmlab-agent") && \
	{{hv_gate_target_env}}cargo build --release -p vmlab-hv && \
	{{hv_gate_target_env}}VMLAB_HV_TEST_RASPI_HV_BIN={{quote(hv_gate_target / 'release' / 'vmlab-hv')}} \
	VMLAB_HV_TEST_RASPIOS_IMAGE="$raspi/raspios.img" VMLAB_HV_TEST_RASPIOS_DESKTOP_IMAGE="$raspi/raspios-desktop.img" \
	VMLAB_HV_TEST_UBUNTU_RASPI_IMAGE="$raspi/ubuntu.img" VMLAB_HV_TEST_RASPI_AGENT="$PWD/guest/dist/agent/linux-aarch64/vmlab-agent" \
	VMLAB_HV_TEST_APPLE_M1N1="$asahi/m1n1.macho" VMLAB_HV_TEST_APPLE_PROXYCLIENT="$asahi/proxyclient" \
	VMLAB_HV_TEST_APPLE_P4="uv run --no-project --with pyserial==3.5 --with construct==2.10.70 python3 -I $PWD/hv/scripts/asahi-proxy-p4.py" \
	VMLAB_HV_TEST_APPLE_LINUX="$asahi/linux.macho" VMLAB_HV_TEST_APPLE_LINUX16K="$asahi/linux16k.macho" VMLAB_HV_TEST_APPLE_Z6_LINUX="$asahi/linux-z6.macho" VMLAB_HV_TEST_APPLE_Z13_LINUX="$asahi/linux-z13.macho" VMLAB_HV_TEST_APPLE_Z12_LINUX="$asahi/linux-z12.macho" VMLAB_HV_TEST_APPLE_Z14_LINUX="$asahi/linux-z14.macho" VMLAB_HV_TEST_APPLE_Z17_LINUX="$asahi/linux-z17.macho" VMLAB_HV_TEST_APPLE_UBOOT="$asahi/uboot.macho" VMLAB_HV_TEST_APPLE_Z8_LINUX="$asahi/linuxz8.macho" VMLAB_HV_TEST_APPLE_Z20_LINUX="$asahi/linux-z20.macho" VMLAB_HV_TEST_APPLE_Z21_LINUX="$asahi/linux-z21.macho" VMLAB_HV_TEST_APPLE_Z23_LINUX="$asahi/linux-z23.macho" VMLAB_HV_TEST_APPLE_Z24_LINUX="$asahi/linux-z24.macho" VMLAB_HV_TEST_APPLE_Z26_LINUX="$asahi/linux-z26.macho" VMLAB_HV_TEST_APPLE_GZ2_LINUX="$asahi/linux-gz2.macho" \
	VMLAB_HV_TEST_APPLE_Z11_LINUX="$asahi/linux-z11.macho" VMLAB_HV_TEST_APPLE_Z11_ROOT="$asahi/root-z11.img" VMLAB_HV_TEST_APPLE_FEDORA="$asahi/fedora" \
	VMLAB_HV_TEST_ROOTFS="$rootfs" VMLAB_REQUIRE_GUEST_ASSETS=1 VMLAB_REQUIRE_KVM=1 \
	PKG_CONFIG_PATH="{{ci_cache}}/{{hv_virgl_key}}/lib/pkgconfig" LD_LIBRARY_PATH="{{ci_cache}}/{{hv_virgl_key}}/lib" RENDER_SERVER_EXEC_PATH="{{ci_cache}}/{{hv_virgl_key}}/libexec/virgl_render_server" RUST_TEST_THREADS="{{hv_gate_test_threads}}" python3 scripts/ci_test.py hv-gate --workspace --exclude vmlab -- --show-output && \
	just ci::hv-gate-gz11 "$asahi" && \
	just ci::agx-render

# Run the AGX model's render tests on lavapipe without a guest or host GPU
[group('ci')]
agx-render: require-cargo hv-virgl-build
	#!/usr/bin/env bash
	set -euo pipefail
	export PKG_CONFIG_PATH="{{ci_cache}}/{{hv_virgl_key}}/lib/pkgconfig"
	# Drain cargo's JSON stream before selecting the binary to avoid a broken pipe.
	tests=$({{hv_gate_target_env}}cargo test -p vmlab-hv-devices --lib --no-run --message-format=json | python3 -c 'import json, sys; matches = [m["executable"] for m in map(json.loads, sys.stdin) if m.get("executable") and m["target"]["name"] == "vmlab_hv_devices"]; print(matches[0] if matches else "")')
	[[ -n "$tests" ]] || { echo "agx-render: cargo reported no vmlab-hv-devices test binary" >&2; exit 1; }
	bash hv/scripts/agx-render-lavapipe.sh "$tests" "{{ci_cache}}/{{hv_virgl_key}}/lib"

# Run the seams of asahi GZ11, GZ20 and GZ29 and the sample of GZ28 on lavapipe in a container (cards GZ11b, GZ20, GZ29 and GZ28, MD15): the known picture of Mesa's asahi, the proof scene of GS2 (a compute shader, transform feedback and tessellation) and the known picture through Vulkan of GS3 (Mesa's honeykrisp) on the agx GPU's software render_device match their references, and the fixed sample of the dEQP-VK baseline passes; inputs is the directory of hv/scripts/asahi-g1.sh, else its --gz11 inputs are built into the gate's cache; the log goes to test-results/gz11/seam.log
[group('ci')]
hv-gate-gz11 inputs='': require-cargo hv-virgl-build
	#!/usr/bin/env bash
	set -euo pipefail
	inputs={{quote(inputs)}}
	if [ -z "$inputs" ]; then
		inputs=$(bash hv/scripts/asahi-g1.sh --gz11 {{quote(ci_cache / 'asahi-g1')}})
	fi
	[ -n "$inputs" ] && [ -d "$inputs" ] || exit 1
	export PKG_CONFIG_PATH="{{ci_cache}}/{{hv_virgl_key}}/lib/pkgconfig" VMLAB_REQUIRE_KVM=1
	{{hv_gate_target_env}}cargo build --release -p vmlab-hv
	tests=$({{hv_gate_target_env}}cargo test -p vmlab-hv-tests --test s1_apple --no-run --message-format=json | python3 -c 'import json, sys; print([m["executable"] for m in map(json.loads, sys.stdin) if m.get("reason") == "compiler-artifact" and m.get("executable") and m["target"]["name"] == "s1_apple"][-1])')
	[ -n "$tests" ] && [ -x "$tests" ] || exit 1
	bash hv/scripts/asahi-gz11-lavapipe.sh "$inputs" {{quote(hv_gate_target / 'release' / 'vmlab-hv')}} "$tests" "{{ci_cache}}/{{hv_virgl_key}}/lib" {{quote(test_result_root / 'test-results' / 'gz11')}}

# Check guest pins, documentation, Python packaging and shell scripts without building drivers
[group('ci')]
win3d-check: require-uv
	python3 guest/win3d/scripts/pins-table.py --check
	python3 guest/win3d/scripts/check-docs.py
	python3 -m unittest discover -s guest/win3d/scripts -p 'test_*.py'
	uv run --no-project --with shellcheck-py==0.11.0.1 python guest/win3d/scripts/check-shell.py

# Target dirs under VMLAB_TARGET_ROOT (see shared.just), one per cargo workspace
# and RUSTFLAGS set: `host` is the root workspace with default flags, `hv` the
# same workspace with the vmlab_ci_no_* cfgs of hv-lint and hv-test, and
# `guest-<crate>` each standalone guest workspace. Each *_env is a
# `CARGO_TARGET_DIR=... ` prefix, empty when VMLAB_TARGET_ROOT is unset.
host_target_env := if _target_root == '' { '' } else { 'CARGO_TARGET_DIR=' + quote(_target_root / 'host') + ' ' }
test_result_root := if _target_root == '' { 'target' } else { _target_root }
hv_target_env := if _target_root == '' { '' } else { 'CARGO_TARGET_DIR=' + quote(_target_root / 'hv') + ' ' }
hv_gate_target_env := if _target_root == '' { '' } else { 'CARGO_TARGET_DIR=' + quote(_target_root / 'hv-gate') + ' ' }
hv_gate_target := if _target_root == '' { justfile_directory() / 'target' } else { _target_root / 'hv-gate' }
agent_target := if _target_root == '' { 'guest/agent/target' } else { _target_root / 'guest-agent' }
windows_target := if _target_root == '' { 'windows/target' } else { _target_root / 'windows-command' }
windows_target_env := 'CARGO_TARGET_DIR=' + quote(windows_target) + ' '
agent_target_env := if _target_root == '' { '' } else { 'CARGO_TARGET_DIR=' + quote(agent_target) + ' ' }
# Where guest-macos-cross-build puts the agent it builds: out of guest/dist,
# which holds what a developer built, and out of the checkout under VMLAB_TARGET_ROOT.
# agent_assets has the layout of guest/dist (agent/<os>-<arch>/), so
# VMLAB_GUEST_ASSET_DIR can name it: a macOS M1 build on the build host takes
# the agent of the gate from there (card MC14a).
agent_assets := if _target_root == '' { 'target/ci-agent-dist' } else { _target_root / 'ci-agent-dist' }
agent_dist := agent_assets / 'agent'
# The zig and cargo-zigbuild of scripts/guest-toolchains.sh, as PyPI packages.
zig_version := `sed -n 's/^ZIG_VERSION="\(.*\)"/\1/p' scripts/guest-toolchains.sh`
cargo_zigbuild_version := `sed -n 's/^CARGO_ZIGBUILD_VERSION="\(.*\)"/\1/p' scripts/guest-toolchains.sh`

hv_virgl_key := `python3 build/hv.py cache-key | cut -d= -f2`

# Test threads for hv-gate: the caller's RUST_TEST_THREADS, else 2. VMLAB_HV_TEST_VM_LIMIT
# passes through to vmlab-hv-tests, which defaults it to 2 own test VMs.
hv_gate_test_threads := env('RUST_TEST_THREADS', '2')
