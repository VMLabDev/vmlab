# syntax=docker/dockerfile:1.7
#
# The end-to-end test image: vmlab, its container guest asset and the Linux
# agent and vmlab-hv built from this checkout, beside every host tool
# vmlab drives. Run it
# privileged with /dev/kvm passed through (`just e2e::run`).

ARG VMLAB_BUILD_IMAGE=vmlab-build
# Only firmware inputs invalidate this stage. VMLAB_BUILD_ENV=1 is inherited
# from the release toolchains, so no nested Docker invocation is needed.
FROM ${VMLAB_BUILD_IMAGE} AS firmware
WORKDIR /src
COPY guest/build-firmware.sh guest/build-ovmf.sh guest/build-aavmf.sh guest/build-riscv-virt.sh \
     guest/build-secureboot.sh guest/fetch-firmware.sh guest/build-seabios.sh \
     guest/enroll-secureboot.py guest/enroll-secureboot.py.lock guest/
COPY guest/ovmf/boot-without-waits.patch guest/ovmf/host-resolution.patch \
     guest/ovmf/reproducible-iscsi-pcd.patch guest/ovmf/reproducible-debug-path.patch \
     guest/ovmf/reproducible-source-path.patch guest/ovmf/test-genfw-reproducible.py guest/ovmf/
COPY guest/aavmf/reproducible-source-path.patch guest/aavmf/
COPY guest/riscv-virt/reproducible-source-path.patch guest/riscv-virt/
COPY guest/edk2/boot-logo-fw-cfg.patch guest/edk2/
COPY guest/secureboot/microsoft-2023.json guest/secureboot/
COPY guest/logo/Logo.bmp guest/logo/
COPY guest/seabios/* guest/seabios/
COPY guest/ipxe/build.py guest/ipxe/upstream.json guest/ipxe/
COPY guest/ipxe/config/ guest/ipxe/config/
# Cache verified downloads. Keep iPXE's checkout in the layer itself so a
# changed upstream pin starts with a fresh checkout rather than a stale cache.
RUN --mount=type=cache,id=vmlab-e2e-firmware-deb,target=/src/guest/.cache/deb,sharing=locked \
    --mount=type=cache,id=vmlab-e2e-firmware-edk2,target=/src/guest/.cache/edk2,sharing=locked \
    --mount=type=cache,id=vmlab-e2e-firmware-seabios,target=/src/guest/.cache/seabios,sharing=locked \
    --mount=type=cache,id=vmlab-e2e-firmware-secureboot,target=/src/guest/.cache/secureboot,sharing=locked \
    --mount=type=cache,id=vmlab-e2e-firmware-uv,target=/src/guest/.cache/uv,sharing=locked \
    UV_CACHE_DIR=/src/guest/.cache/uv bash guest/build-firmware.sh x86_64 aarch64 riscv64

# The image recipe supplies the host cache as a named context. Direct Docker
# builds can use this empty stage and download from the mirror.
FROM scratch AS apk-cache
FROM ${VMLAB_BUILD_IMAGE} AS build
WORKDIR /src
COPY . .
ARG VMLAB_ALPINE_MIRROR
RUN --mount=type=cache,target=/var/cache/vmlab-build/cargo \
    --mount=type=cache,target=/src/target \
    --mount=type=cache,target=/src/guest/agent/target \
    --mount=type=cache,target=/src/guest/cinit/target \
    --mount=type=bind,from=apk-cache,target=/var/cache/vmlab-apk,rw \
    set -eux; \
    # The target caches are shared by every checkout's image build, and cargo
    # judges freshness by mtime: stamp this checkout's sources as newest so a
    # build never ships another checkout's binary.
    find src guest hv server -type f -exec touch {} +; \
    cargo build --release --locked --bin vmlab --bin vmlab-fastpath; \
    cargo build --release --locked -p vmlab-port; \
    install -D target/release/vmlab-port /out/vmlab-port; \
    install -D target/release/vmlab /out/vmlab; \
    install -D target/release/vmlab-fastpath /out/vmlab-fastpath; \
    VMLAB_APK_CACHE_DIR=/var/cache/vmlab-apk VMLAB_APK_CHECK_UPSTREAM=0 VMLAB_SKIP_FIRMWARE=1 ./guest/build-asset.sh x86_64; \
    test ! -e guest/dist/firmware; \
    # linux-aarch64 for the Raspberry Pi template's boot partition (raspi).
    ./guest/build-agent.sh linux-x86_64 linux-aarch64; \
    # The Windows agent, for the Windows 11 guest of apps_windows.
    ./guest/build-agent.sh windows-x86_64; \
    VMLAB_AGENT_STAMP=agent=e2e-stale VMLAB_AGENT_DIST_DIR=/out/stale-agent \
      ./guest/build-agent.sh linux-x86_64; \
    mkdir -p /out/guest; \
    cp -r --sparse=always guest/dist/x86_64 guest/dist/agent /out/guest/
# virglrenderer, which vmlab-hv's virtio-gpu builds against (phase 2d) and
# trixie does not ship at the pinned version. The pin, its patches and its
# Meson options are build/hv-pins.toml's, built by build/hv.py as CI builds
# them. Installed under /opt/virgl, apart from the distro's: vmlab-hv finds it
# by rpath, and QEMU keeps trixie's.
RUN python3 build/hv.py virgl-deps-install && rm -rf /var/lib/apt/lists/*
RUN --mount=type=cache,target=/var/cache/vmlab-sources \
    VMLAB_SOURCE_CACHE_DIR=/var/cache/vmlab-sources \
    python3 build/hv.py virgl-build --prefix /opt/virgl
# vmlab-hv (PRD §22) shares this checkout's workspace and protocol.
RUN --mount=type=cache,target=/var/cache/vmlab-build/cargo \
    --mount=type=cache,target=/src/target \
    set -eux; \
    export PKG_CONFIG_PATH=/opt/virgl/lib/pkgconfig \
      RUSTFLAGS="-C link-arg=-Wl,-rpath,/opt/virgl/lib"; \
    cargo build --release --locked -p vmlab-hv; \
    install -D target/release/vmlab-hv /out/vmlab-hv; \
    # The native viewer, which shows a console app session's windows.
    cargo build --release --locked -p vmlab-hv-viewer; \
    install -D target/release/vmlab-hv-viewer /out/vmlab-hv-viewer

FROM registry:2 AS registry

FROM debian:trixie-slim
# No `ovmf` or `qemu-efi-aarch64`: vmlab boots the UEFI firmware it ships
# under /usr/share/vmlab/guest/firmware, and the suite proves it needs nothing
# else. sway runs headless (no GPU, pixman) as the Wayland host the apps
# scenario's app.waypipe shares into, through waypipe. The server scenario
# puts `fusermount3` of fuse3 into its guest. record_sound_hosts starts the sound
# servers, each with a null sink alone.
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      qemu-system-x86 qemu-system-arm qemu-system-modules-opengl \
      libegl1 libegl-mesa0 libgl1 libgl1-mesa-dri libgbm1 libopengl0 libepoxy0 libvulkan1 \
      qemu-utils \
      swtpm swtpm-tools virtiofsd \
      samba xorriso mtools dosfstools squashfs-tools tesseract-ocr ffmpeg xz-utils \
      python3 util-linux libcap2-bin procps iproute2 curl ca-certificates git \
      xvfb x11-utils \
      mesa-vulkan-drivers libxkbcommon0 libxkbcommon-x11-0 libwayland-client0 \
      libx11-6 libxcursor1 libxrandr2 libxi6 libxfixes3 libxtst6 \
      xdotool xclip \
      sway waypipe bubblewrap fuse3 \
      pipewire pipewire-bin wireplumber pulseaudio pulseaudio-utils \
 && rm -rf /var/lib/apt/lists/*
# Ubuntu 24.04's virtiofsd 1.10.0, which predates --migration-mode and
# --readonly, for the old-virtiofsd snapshot check. Pinned by digest.
RUN set -eux; \
    deb=/tmp/virtiofsd.deb; \
    curl -fsSL -o "$deb" http://archive.ubuntu.com/ubuntu/pool/universe/r/rust-virtiofsd/virtiofsd_1.10.0-1ubuntu0.1_amd64.deb; \
    echo "8069325e87cd4485fdb4dd2dde0e54dc68345847c92a1f5d9e9916dadd549b07  $deb" | sha256sum -c -; \
    dpkg-deb -x "$deb" /tmp/virtiofsd-old; \
    install -D /tmp/virtiofsd-old/usr/libexec/virtiofsd /usr/local/lib/vmlab-e2e/virtiofsd-1.10.0; \
    rm -rf "$deb" /tmp/virtiofsd-old
COPY --from=registry /bin/registry /usr/local/bin/registry
COPY --from=build /out/vmlab /usr/local/bin/vmlab
# The fast path's privileged helper, found beside vmlab (F21).
COPY --from=build /out/vmlab-fastpath /usr/local/bin/vmlab-fastpath
# The port service of server mode, which `vmlab server install` copies.
COPY --from=build /out/vmlab-port /usr/local/bin/vmlab-port
COPY --from=build /out/vmlab-hv /usr/local/bin/vmlab-hv
# Beside vmlab-hv, where `vmlab app run` finds it.
COPY --from=build /out/vmlab-hv-viewer /usr/local/bin/vmlab-hv-viewer
COPY --from=build /opt/virgl /opt/virgl
COPY --from=build /out/guest /usr/share/vmlab/guest
COPY --from=firmware /src/guest/dist/firmware /usr/share/vmlab/guest/firmware
# The Red Hat IVSHMEM driver that guest/vdisplay-windows pins, which `vmlab
# machine install-window-driver` puts into the Windows 11 guest of
# apps_windows: Win10/amd64's inf, cat and sys, checked against the pin.
COPY guest/vdisplay-windows/dependencies.json /tmp/vdisplay-dependencies.json
RUN python3 - <<'PY'
import hashlib, io, json, pathlib, urllib.request, zipfile
pin = json.load(open("/tmp/vdisplay-dependencies.json"))["ivshmem"]
data = urllib.request.urlopen(pin["url"], timeout=300).read()
assert hashlib.sha256(data).hexdigest() == pin["sha256"], "IVSHMEM zip does not match its pin"
out = pathlib.Path("/usr/share/vmlab/guest/vdisplay-windows/x86_64/ivshmem")
out.mkdir(parents=True)
archive = zipfile.ZipFile(io.BytesIO(data))
for name in ("ivshmem.inf", "ivshmem.cat", "ivshmem.sys"):
    member = next(m for m in archive.namelist() if m.lower().endswith(f"win10/amd64/{name}"))
    (out / name).write_bytes(archive.read(member))
PY
# A second Linux agent with a different stamp, for the agent-refresh check.
COPY --from=build /out/stale-agent /usr/share/vmlab/e2e/stale-agent
# The unit that starts the daemon of each user, for the daemon_unit scenario.
COPY build/vmlab-daemon.service /usr/share/vmlab/e2e/vmlab-daemon.service
# The installer, which the machine_install scenario runs.
COPY install.sh /e2e-install.sh
COPY e2e /e2e
COPY guest/agent-templeos/VmlabAgt.HC /guest/agent-templeos/VmlabAgt.HC
# Catch missing runtime libraries before a suite waits for guests that cannot
# start. No sound server runs here but those that record_sound_hosts starts, so
# the hypervisor uses its null backend.
RUN vmlab --version && vmlab-hv --help > /dev/null && vmlab-hv-viewer --help > /dev/null
ENV XDG_RUNTIME_DIR=/run/user/0 \
    PYTHONUNBUFFERED=1
WORKDIR /work
ENTRYPOINT ["python3", "/e2e/run.py"]
