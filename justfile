import '.just/shared.just'

# The merge bar: everything a change must pass before it can merge (`just ci::check`)
mod ci '.just/ci'

# End-to-end suite in a KVM container (every feature, see e2e/features.py)
mod e2e '.just/e2e'

# Release artefacts built in the vmlab-build container (binary, guest bundle, BPF objects)
mod buildbox '.just/buildbox'

# A release built on this host in the build container, and its upload (`just release::local`)
mod release '.just/release'

# The Apple files of hv/apple-assets/MANIFEST.toml, fetched on this machine by its user, never in CI (`just apple-assets` lists the recipes)
mod apple-assets '.just/apple-assets'

[default, private]
main:
	@just --list

# Build the project (debug)
[group('build')]
build:
	cargo build

# Build the release profile (a version for publishing is `just release::local`)
[group('build')]
build-release:
	cargo build --release

# Run the test suite
[group('test')]
test: ci::test

# Bounded parser fuzzing for the release gate or nightly (seconds per target).
[group('test')]
fuzz seconds='60':
	./scripts/fuzz.sh {{seconds}}

# Format the codebase (the fixer for `just ci::fmt-check`)
[group('check')]
fmt:
	cargo fmt

# Install the vmlab binary into the user profile (~/.cargo/bin)
[group('build')]
install:
	cargo install --path . --locked

# Build the container micro-VM guest asset (kernel + initramfs, PRD §18)
[group('build')]
guest-build arch='x86_64 aarch64':
	./guest/build-asset.sh {{arch}}

# Update an Alpine guest package pin and cache the APKs for both architectures
[group('build')]
assets-repin package='linux-virt':
	bash guest/repin-asset.sh {{quote(package)}}

# Build the vmlab-agent guest binaries (all targets; missing toolchains skip)
[group('build')]
agent-build target='':
	./guest/build-agent.sh {{target}}

# Build the legacy C agent for NT/9x/DOS guests (all targets; missing toolchains skip)
[group('build')]
agent-legacy-build target='':
	./guest/build-agent-legacy.sh {{target}}

# Rewrite the generated protocol reference (ADR-0007)
[group('build')]
proto-generate:
	VMLAB_WRITE_PROTOCOL_DOCS=1 cargo test --lib proto::report::tests::generated_artefacts_are_current

# Refresh the guest agent's generated message and field tables
[group('docs')]
agent-proto-generate: require-cargo
	VMLAB_WRITE_AGENT_PROTOCOL=1 cargo test --manifest-path guest/agent-proto/Cargo.toml --test report generated_tables_are_current

# Drive an agent executable (pty or listen) through the production client
[group('test')]
agent-conformance agent transport='pty' tier='auto': require-cargo require-bwrap
	VMLAB_CONFORMANCE_AGENT={{quote(agent)}} VMLAB_CONFORMANCE_TRANSPORT={{quote(transport)}} VMLAB_CONFORMANCE_TIER={{quote(tier)}} cargo test --lib external_agent -- --ignored --nocapture --test-threads=1

# Drive an already-listening Unix socket (power and clock mutations skipped)
[group('test')]
agent-socket-conformance socket root tier='auto': require-cargo
	VMLAB_CONFORMANCE_SOCKET={{quote(socket)}} VMLAB_CONFORMANCE_ROOT={{quote(root)}} VMLAB_CONFORMANCE_TIER={{quote(tier)}} cargo test --lib external_agent -- --ignored --nocapture --test-threads=1

# Build + install the guest asset and agent binaries into ~/.local/share/vmlab/guest
[group('build')]
guest-install: guest-build agent-build agent-legacy-build
	#!/usr/bin/env bash
	set -eu
	parent="${HOME:?}/.local/share/vmlab"
	dest="$parent/guest"
	[ "$dest" != / ] && [ -n "$dest" ] || exit 1
	if [ -L "$dest" ] || { [ -e "$dest" ] && { [ ! -d "$dest" ] || [ ! -O "$dest" ]; }; }; then
		printf 'Refusing to replace symlink or non-owned guest directory: %s\n' "$dest" >&2
		exit 1
	fi
	mkdir -p -- "$parent"
	stage=$(mktemp -d "$parent/.vmlab-guest.XXXXXX")
	[ "$stage" != / ] && [ -n "$stage" ] || exit 1
	# Keep the backup if the swap fails and the old directory cannot be restored.
	trap 'if [ ! -e "$stage/old" ] && [ ! -L "$stage/old" ]; then rm -rf -- "$stage"; fi' EXIT
	mkdir -- "$stage/new"
	cp -r -- guest/dist/* "$stage/new/"
	if [ -d "$dest" ]; then
		mv -T -- "$dest" "$stage/old"
	fi
	if ! mv -T -- "$stage/new" "$dest"; then
		if [ -e "$stage/old" ] && ! mv -T -- "$stage/old" "$dest"; then
			printf 'Previous guest directory saved at %s\n' "$stage/old" >&2
		fi
		exit 1
	fi
	rm -rf -- "$stage"
	trap - EXIT

# Build every guest target and pack the release bundle (version defaults to Cargo.toml's; a missing toolchain fails it)
[group('build')]
guest-package version='':
	./guest/package.sh {{version}}

# The eBPF fast-path programs (ebpf/ workspace) need the nightly pinned in
# ebpf/rust-toolchain.toml plus bpf-linker built against that same toolchain
# (its LLVM proxy dlopens the toolchain's libLLVM — a mismatched install
# falls back to whatever LLVM the host has, breaking reproducibility).

# Install the pinned bpf-linker for the ebpf toolchain (one-time setup)
[group('build')]
ebpf-tools: require-rustup
	./scripts/guest-toolchains.sh ebpf

# `ebpf-build` is imported from .just/shared.just (the gate needs it, and a
# module cannot depend on a root recipe); `ebpf-verify` is now `ci::ebpf-verify`.

# Run the privileged fast-path integration tests (kernel splice + XDP; sudo
# prompts once). The tier is a per-process singleton, so each tier gets its
# own invocation of the test binary with VMLAB_FASTPATH forced.
[group('test')]
fastpath-test:
	#!/usr/bin/env bash
	set -euo pipefail
	bin=$(cargo test --lib --no-run 2>&1 | sed -n 's|.*Executable unittests src/lib.rs (\(.*\))$|\1|p')
	[ -n "$bin" ] || { echo "could not locate the test binary"; exit 1; }
	sudo VMLAB_FASTPATH=sockmap "$bin" fastpath_sockmap --ignored --test-threads=1 --nocapture
	sudo VMLAB_FASTPATH=afxdp "$bin" fastpath_afxdp --ignored --test-threads=1 --nocapture

# A/B throughput smoke: the same frame pump with the fast path off vs on
[group('test')]
fastpath-bench:
	#!/usr/bin/env bash
	set -euo pipefail
	bin=$(cargo test --release --lib --no-run 2>&1 | sed -n 's|.*Executable unittests src/lib.rs (\(.*\))$|\1|p')
	[ -n "$bin" ] || { echo "could not locate the test binary"; exit 1; }
	echo "--- userspace ---"
	VMLAB_FASTPATH=off "$bin" fastpath_bench_ab --ignored --nocapture --test-threads=1
	echo "--- sockmap (skipped without CAP_BPF/CAP_NET_ADMIN) ---"
	sudo VMLAB_FASTPATH=sockmap "$bin" fastpath_bench_ab --ignored --nocapture --test-threads=1

# Bring a lab up (a VNC viewer opens per VM when the lab sets `gui = true`)
[group('lab')]
lab-up dir='examples/mixed-lab': build-release
	cd {{dir}} && {{justfile_directory()}}/target/release/vmlab up

# Stop a running lab gracefully (clones retained)
[group('lab')]
lab-down dir='examples/mixed-lab': build-release
	cd {{dir}} && {{justfile_directory()}}/target/release/vmlab down

# Tear a lab down completely: stop + delete clones and lab-local state
[group('lab')]
lab-destroy dir='examples/mixed-lab': build-release
	cd {{dir}} && {{justfile_directory()}}/target/release/vmlab destroy

# Launch the winsrv-desktop example (opens the WS2025 guest window)
[group('lab')]
winsrv-desktop: (lab-up 'examples/winsrv-desktop')

# The website and the manual are authored in wdoc and rendered by the `wcl`
# CLI. Install it from https://wcl.dev (or `cargo install --git …/wcl wcl`).

# Validate the manual's WCL without rendering it
[group('docs')]
manual-check:
	wcl check docs/manual/main.wcl

# Build the manual alone to docs/_site/manual
[group('docs')]
manual-build:
	wcl wdoc build docs/manual/main.wcl --out docs/_site/manual

# Serve the manual locally with live reload (`just manual-serve 9090` pins a port)
[group('docs')]
manual-serve port="auto":
	wcl wdoc serve docs/manual/main.wcl --addr {{ if port == "auto" { "auto" } else { "127.0.0.1:" + port } }}

# Build the documentation website to docs/_site (landing at /, the manual at /manual/)
[group('docs')]
docs-build:
	wcl wdoc build docs/main.wcl --out docs/_site
	wcl wdoc build docs/manual/main.wcl --out docs/_site/manual

# Publish vmlab.io from the merged main checkout on helios
[group('docs')]
docs-deploy:
	@bash scripts/docs-deploy.sh

# Serve the website locally with live reload; pass `true` to enable comment review mode, and a port to pin one (`just docs-serve true 9090`). Default `auto` picks the first free port near 8080 and prints the URL
[group('docs')]
docs-serve comment="false" port="auto":
	wcl wdoc serve docs/main.wcl --addr {{ if port == "auto" { "auto" } else { "127.0.0.1:" + port } }} {{ if comment == "true" { "--comment" } else { "" } }}

# Remove the generated site
[group('docs')]
docs-clean:
	rm -rf docs/_site
