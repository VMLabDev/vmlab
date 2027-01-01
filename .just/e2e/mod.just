# The end-to-end suite: vmlab built from this checkout, run in a privileged
# container with /dev/kvm, exercising every feature in e2e/features.py.
#
# A named volume keeps vmlab's downloaded artefacts (the Alpine cloud image)
# between runs, so only the first run downloads it. It covers `artefacts/`
# alone: build staging has to share a filesystem with the template store.

set working-directory := '../..'

import '../shared.just'

# Override per checkout (VMLAB_E2E_IMAGE) when several worktrees run the suite at once.
image := env('VMLAB_E2E_IMAGE', 'vmlab-e2e')
build_image := env('VMLAB_BUILD_IMAGE', 'vmlab-build')
cache := 'vmlab-e2e-cache'

[default, private]
main:
	@just --list e2e

[private]
require-docker:
	@command -v docker > /dev/null 2>&1 || (echo 'docker is required for the e2e suite' && exit 1)
	@test -c /dev/kvm || (echo '/dev/kvm is required for the e2e suite' && exit 1)

# Build the e2e image from this checkout
# Local toolchain attestations change its image ID and invalidate firmware caches.
[group('e2e')]
image-build: require-docker
	#!/usr/bin/env bash
	set -eu
	./guest/build-asset.sh --cache-packages x86_64
	./guest/build-asset.sh --check-upstream x86_64
	apk_cache="$(./guest/build-asset.sh --package-cache-dir)"
	DOCKER_BUILDKIT=1 docker build --provenance=false -f build/Dockerfile -t {{quote(build_image)}} .
	DOCKER_BUILDKIT=1 docker build --build-arg VMLAB_BUILD_IMAGE={{quote(build_image)}} \
		--build-arg VMLAB_ALPINE_MIRROR --build-context "apk-cache=$apk_cache" -f e2e/Dockerfile -t {{quote(image)}} .

[private]
require-legacy-store:
	@if [ -n "${VMLAB_E2E_LEGACY_STORE:-}" ] && [ ! -d "$VMLAB_E2E_LEGACY_STORE" ]; then echo "VMLAB_E2E_LEGACY_STORE is not a directory: $VMLAB_E2E_LEGACY_STORE (give an absolute path; a quoted ~ does not expand)" >&2; exit 1; fi

# Run the suite (arguments go to e2e/run.py: `--only core dev`, `--keep`, `--list`, `--hypervisor vmlab`)
[group('e2e')]
run *args: require-legacy-store image-build
	mkdir -p e2e/results
	weave="${VMLAB_CONFIG_WEAVE_DIR:-/usr/local/lib/vmlab/current/config-weave}"; \
	if [ -z "${VMLAB_CONFIG_WEAVE_DIR:-}" ] && [ ! -d "$weave" ]; then weave="${XDG_DATA_HOME:-$HOME/.local/share}/config-weave/bin"; fi; \
	if [ ! -d "$weave" ]; then weave=""; fi; \
	legacy="${VMLAB_E2E_LEGACY_STORE:+$(realpath "$VMLAB_E2E_LEGACY_STORE")}"; \
	macos="${VMLAB_E2E_MACOS_STORE:+$(realpath "$VMLAB_E2E_MACOS_STORE")}"; \
	asahi="${VMLAB_E2E_ASAHI_M1N1:+$(realpath "$VMLAB_E2E_ASAHI_M1N1")}"; \
	asahi_gpu="${VMLAB_E2E_ASAHI_GPU_M1N1:+$(realpath "$VMLAB_E2E_ASAHI_GPU_M1N1")}"; \
	asahi_reference="${VMLAB_E2E_ASAHI_GPU_REFERENCE:+$(realpath "$VMLAB_E2E_ASAHI_GPU_REFERENCE")}"; \
	asahi_gz20="${VMLAB_E2E_ASAHI_GPU_GZ20_REFERENCE:+$(realpath "$VMLAB_E2E_ASAHI_GPU_GZ20_REFERENCE")}"; \
	docker run --rm --init --privileged --device /dev/kvm --memory 24g --memory-swap 24g --shm-size 2g \
		-e VMLAB_E2E_RENDER_NODE -e VMLAB_E2E_APPLE_SMC_OSK \
		-v {{cache}}:/root/.local/share/vmlab/cache/artefacts \
		-v "$PWD/e2e:/e2e:ro" \
		-v "$PWD/examples:/examples:ro" \
		-v "$PWD/hv/crates/vmlab-hv-tests/tests/audio_alsa.py:/audio_alsa.py:ro" -e VMLAB_E2E_SOUND_SECS -e VMLAB_E2E_SOUND_LINK \
		-v "$PWD/e2e/results:/results" \
		${weave:+-v "$weave:/opt/config-weave:ro" -e VMLAB_CONFIG_WEAVE_DIR=/opt/config-weave} \
		${legacy:+-v "$legacy:/legacy-store:ro" -e VMLAB_E2E_LEGACY_STORE=/legacy-store} \
		${macos:+-v "$macos:/macos-store:ro" -e VMLAB_E2E_MACOS_STORE=/macos-store} \
		${asahi:+-v "$asahi:/asahi/m1n1.macho:ro" -e VMLAB_E2E_ASAHI_M1N1=/asahi/m1n1.macho} \
		${asahi_gpu:+-v "$asahi_gpu:/asahi/gpu.macho:ro" -e VMLAB_E2E_ASAHI_GPU_M1N1=/asahi/gpu.macho} \
		${asahi_reference:+-v "$asahi_reference:/asahi/gz11-reference.ppm:ro" -e VMLAB_E2E_ASAHI_GPU_REFERENCE=/asahi/gz11-reference.ppm} \
		${asahi_gz20:+-v "$asahi_gz20:/asahi/gz20-reference.ppm:ro" -e VMLAB_E2E_ASAHI_GPU_GZ20_REFERENCE=/asahi/gz20-reference.ppm} \
		{{image}} {{args}}

# Drop the download cache volume
[group('e2e')]
cache-clean: require-docker
	docker volume rm {{cache}}
