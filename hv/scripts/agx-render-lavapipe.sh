#!/usr/bin/env bash
# MD15 keeps software Vulkan off the host. No host devices or guest assets.
set -euo pipefail
tests=${1:?give the vmlab-hv-devices test binary}
if [[ ! -f "$tests" || ! -x "$tests" ]]; then
	printf 'agx-render: missing or non-executable test binary: %s\n' "$tests" >&2
	exit 1
fi
tests=$(realpath "$tests")
if ! virgl=$(realpath -- "${2:?give the virgl lib directory}" 2>/dev/null) || [[ ! -d "$virgl" ]]; then
	printf 'agx-render: missing or inaccessible virgl lib directory: %s\n' "$2" >&2
	exit 1
fi

# The image kernels read fixtures via CARGO_MANIFEST_DIR/../vmlab-hv-agx.
# Create the manifest directory in the container so that .. resolves.
crates=$(realpath hv/crates)
corpus="$crates/vmlab-hv-agx/tests/corpus"
docker run --rm -w "$crates/vmlab-hv-devices" -v "$corpus:$corpus:ro" \
	-v "$tests:/in/devices:ro" -v "$virgl:/virgl:ro" \
	archlinux:latest bash -euc '
pacman -Sy --noconfirm --needed vulkan-swrast vulkan-icd-loader libepoxy libdrm mesa \
	libpulse libpipewire libx11 libva >/dev/null
pacman -Q vulkan-swrast vulkan-icd-loader
icds=(/usr/share/vulkan/icd.d/lvp_icd*.json)
[[ -f "${icds[0]}" ]] || { echo "no lavapipe ICD" >&2; exit 1; }
cd /tmp
LD_LIBRARY_PATH=/virgl VK_DRIVER_FILES="${icds[0]}" VMLAB_HV_TEST_REQUIRE_VULKAN=1 \
	/in/devices apple::agx::render_tests:: --show-output --test-threads 1
' 2>&1 | awk '
	BEGIN {
		# Only the 2x subcases may skip. The same tests also exercise 4x.
		prefix = "apple::agx::render_tests::"
		pass = "a render pass of 2 samples, which"
		expected[prefix "a_multisampled_render_pass_clears_and_loads_every_sample"] = pass
		expected[prefix "a_layered_multisampled_render_pass_clears_and_loads_every_sample_of_every_layer"] = pass
		expected[prefix "a_multisampled_depth_and_stencil_buffer_is_loaded_drawn_and_stored_sample_by_sample"] = pass
		expected[prefix "a_draw_fetches_every_sample_of_a_multisampled_texture"] = "SKIP x2:"
	}
	/^---- .* stdout ----$/ { name = $2 }
	/^SKIP/ {
		skipped[++n] = name ": " $0
		if (name in expected && index($0, expected[name])) {
			delete expected[name]
		} else {
			print "agx-render: unexpected skip: " skipped[n] > "/dev/stderr"
			failed = 1
		}
	}
	/^agx render test on / { if (opened++) next }
	{ print }
	END {
		print "agx-render: " n+0 " listed capability skips within tests"
		for (i = 1; i <= n; i++) print skipped[i]
		for (test in expected)
			print "agx-render: expected 2x skip no longer seen: " test
		if (!opened) {
			print "agx-render: no render test opened a device" > "/dev/stderr"
			failed = 1
		}
		if (failed) exit 1
	}
'
