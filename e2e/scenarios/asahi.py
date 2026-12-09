"""The Apple M1 machine (phase asahi, card Z15): a lab VM with `board =
"j274"` boots the m1n1 Mach-O it names on vmlab-hv's emulator, reaches agent
readiness through the second serial port, and runs `vmlab exec`.

The suite cannot make the Mach-O: `hv/scripts/asahi-linux.sh <dir> <m1n1>
z15 <agent>` builds it from pinned sources (m1n1 v1.9.9, Linux, busybox and
the aarch64 vmlab-agent). `VMLAB_E2E_ASAHI_M1N1` names it; without it the
feature skips, naming what is missing.

The same machine with `gpu { mode = "agx" }` (GS1-GPU.md, card GZ12,
`vm.asahi.gpu`) boots the Mach-O of the stage `gz12` (the Asahi fork with
its GPU driver, Mesa's `asahi`, the GLES 2 program gz11-scene and the
agent), named by `VMLAB_E2E_ASAHI_GPU_M1N1`, on the host GPU of
`VMLAB_E2E_RENDER_NODE`. `vmlab exec` runs gz11-scene, and `vmlab vm
screenshot` must show its picture: the reference that
`hv/scripts/asahi-gz11-reference.sh` renders on the host's software Vulkan
(`VMLAB_E2E_ASAHI_GPU_REFERENCE`, a PPM), within GX5's tolerance. Then
(card GZ20, the proof of GS2) `vmlab exec` runs gz20-scene in the same
machine, a compute shader, transform feedback and tessellation, and the
next screenshot must show its picture against the reference of
`hv/scripts/asahi-gz11-reference.sh <dir> gz20`
(`VMLAB_E2E_ASAHI_GPU_GZ20_REFERENCE`). Without any of the four the feature
skips, naming what is missing.
"""

import os
import pathlib
import shutil

from harness import ScenarioFailed
from scenarios.record import png_read
from scenarios.unsupported import declare_host_gpu

FEATURE = "vm.asahi"
VARIABLE = "VMLAB_E2E_ASAHI_M1N1"
GPU_FEATURE = "vm.asahi.gpu"
GPU_MACHO = "VMLAB_E2E_ASAHI_GPU_M1N1"
GPU_REFERENCE = "VMLAB_E2E_ASAHI_GPU_REFERENCE"
GZ20_REFERENCE = "VMLAB_E2E_ASAHI_GPU_GZ20_REFERENCE"
# GX5 of GS1-GPU.md, as the seam of GZ11 applies it: each channel within 4
# of the reference, else the pixel must be on an edge of the reference (a
# neighbour differing from it by more than 24 in a channel), and those at
# most one in 50 of the pixels compared.
CHANNEL = 4
EDGE = 24
# What the scene programs run with in the initramfs: glibc's loader finds
# Mesa in /usr/lib, and no shader cache is written.
SCENE_ENV = ["env", "LD_LIBRARY_PATH=/lib:/usr/lib", "MESA_SHADER_CACHE_DISABLE=true", "HOME=/tmp"]
# Each scene: the program, the lines it must print, and its label in the log.
SCENES = (
    ("gz11-scene", ("gz11-scene: GL_RENDERER Apple M1", "gz11-scene: frame 5:", "gz11-scene: done"), "GZ12"),
    ("gz20-scene", ("gz20-scene: GL_RENDERER Apple M1", "gz20-scene: GL_VERSION OpenGL ES 3.2",
                    "gz20-scene: frame 5:", "gz20-scene: done"), "GZ20"),
)


def exercise(h, lab, m1n1: pathlib.Path) -> bool:
    shutil.copyfile(m1n1, lab / "m1n1.macho")
    h.vmlab("validate", cwd=lab)
    h.vmlab("up", cwd=lab, timeout=1800)
    try:
        line = h.machine_line(lab, "mac")
        if "hypervisor=vmlab" not in line:
            raise ScenarioFailed(f"mac does not run on vmlab-hv: {line}")
        h.wait_ready(lab, "mac", timeout=1200)
        model = h.vmlab("exec", "mac", "--", "cat", "/sys/firmware/devicetree/base/model", cwd=lab).out
        if "Mac mini" not in model:
            raise ScenarioFailed(f"the guest's tree names {model!r}")
        port = h.vmlab("exec", "mac", "--", "cat", "/sys/firmware/devicetree/base/chosen/vmlab,agent-uart",
                       cwd=lab).out
        if "serial@235208000" not in port:
            raise ScenarioFailed(f"the agent's port is {port!r}")
        cores = h.vmlab("exec", "mac", "--", "nproc", cwd=lab).out.strip()
        if cores != "4":
            raise ScenarioFailed(f"nproc gave {cores!r}")
        h.log.write(f"[asahi] {model.strip(chr(0)).strip()}, {cores} cores, agent on {port.strip(chr(0))}\n")
        return True
    finally:
        h.vmlab("down", cwd=lab, check=False, timeout=300)


def read_ppm(path: pathlib.Path):
    """A binary PPM of 8 bits: (width, height, bytes of RGB)."""
    data = path.read_bytes()
    fields, at = [], 0
    while len(fields) < 4:
        while data[at:at + 1].isspace():
            at += 1
        start = at
        while not data[at:at + 1].isspace():
            at += 1
        fields.append(data[start:at].decode())
    if fields[0] != "P6" or fields[3] != "255":
        raise ScenarioFailed(f"{path} is not a binary PPM of 8 bits")
    width, height = int(fields[1]), int(fields[2])
    pixels = data[at + 1:]
    if len(pixels) != width * height * 3:
        raise ScenarioFailed(f"{path}: {len(pixels)} bytes of pixels for {width}x{height}")
    return width, height, pixels


def compare(rows, place, reference):
    """GZ11's comparison: (pixels compared, off on an edge, off elsewhere)."""
    (x0, y0), (rw, rh, rpixels) = place, reference

    def want(x, y):
        i = (y * rw + x) * 3
        return tuple(rpixels[i:i + 3])

    compared, edges, off = 0, 0, []
    for y in range(1, rh - 1):
        for x in range(1, rw - 1):
            compared += 1
            w = want(x, y)
            got = rows[y0 + y][x0 + x]
            if all(abs(g - c) <= CHANNEL for g, c in zip(got, w)):
                continue
            if any(abs(n - c) > EDGE for ny in (y - 1, y, y + 1) for nx in (x - 1, x, x + 1)
                   for n, c in zip(want(nx, ny), w)):
                edges += 1
            else:
                off.append((x, y, got, w))
    return compared, edges, off


def picture_place(out: str):
    """Where a scene program put its picture: "the picture is at (x, y)"."""
    try:
        xy = out.split("the picture is at (", 1)[1].split(")", 1)[0]
        x, y = xy.split(", ")
        return int(x), int(y)
    except (IndexError, ValueError):
        raise ScenarioFailed(f"the scene names no place for its picture:\n{out}") from None


def scene_on_screen(h, lab, program: str, lines, label: str, reference: pathlib.Path) -> str:
    """Run one scene program through `vmlab exec` and compare the screenshot
    with its reference by GX5's rule."""
    out = h.vmlab("exec", "mac", "--", *SCENE_ENV, f"/bin/{program}", cwd=lab, timeout=600).out
    for want in lines:
        if want not in out:
            raise ScenarioFailed(f"{program} lacks {want!r}:\n{out}")
    place = picture_place(out)
    shot = lab / f"{program}.png"
    h.vmlab("vm", "screenshot", "mac", str(shot), cwd=lab)
    width, height, rows = png_read(shot)
    rw, rh, rpixels = read_ppm(reference)
    if place[0] + rw > width or place[1] + rh > height:
        raise ScenarioFailed(f"the picture of {rw}x{rh} at {place} is off the screen of {width}x{height}")
    compared, edges, off = compare(rows, place, (rw, rh, rpixels))
    h.log.write(f"[asahi] {label}: {compared} pixels compared, {edges} off the reference on its edges, "
                f"{len(off)} elsewhere\n")
    if off:
        raise ScenarioFailed(f"{program}: {len(off)} pixels away from the edges differ from the reference, "
                             f"the first {off[:5]}")
    if edges * 50 > compared:
        raise ScenarioFailed(f"{program}: {edges} of {compared} pixels on edges differ from the reference")
    return f"{program} {compared} pixels within GX5 of the reference, {edges} off on its edges"


def exercise_gpu(h, lab, m1n1: pathlib.Path, references, node: pathlib.Path) -> str:
    shutil.copyfile(m1n1, lab / "m1n1.macho")
    restore = declare_host_gpu(h, node)
    try:
        h.vmlab("validate", cwd=lab)
        h.vmlab("up", cwd=lab, timeout=1800)
        try:
            line = h.machine_line(lab, "mac")
            if "hypervisor=vmlab" not in line or "host_gpu=e2e" not in line:
                raise ScenarioFailed(f"mac does not run on vmlab-hv with the host GPU e2e: {line}")
            h.wait_ready(lab, "mac", timeout=1200)
            dri = h.vmlab("exec", "mac", "--", "ls", "/dev/dri", cwd=lab).out
            if "renderD128" not in dri:
                raise ScenarioFailed(f"the guest has no render node of its GPU: {dri!r}")
            return "; ".join(scene_on_screen(h, lab, program, lines, label, reference)
                             for (program, lines, label), reference in zip(SCENES, references))
        finally:
            h.vmlab("down", cwd=lab, check=False, timeout=300)
    finally:
        restore()


def run_gpu(h):
    given = {name: os.environ.get(name) for name in (GPU_MACHO, GPU_REFERENCE, GZ20_REFERENCE)}
    missing = [name for name, path in given.items() if not path or not pathlib.Path(path).is_file()]
    if missing:
        h.skip(GPU_FEATURE, f"set {' and '.join(missing)}: the Mach-O of hv/scripts/asahi-linux.sh's stage "
                            "gz12 and the reference PPMs of hv/scripts/asahi-gz11-reference.sh (gz11 and gz20)")
        return
    selected = os.environ.get("VMLAB_E2E_RENDER_NODE")
    if not selected:
        h.skip(GPU_FEATURE, "VMLAB_E2E_RENDER_NODE is unset; no host GPU is designated for testing")
        return
    node = pathlib.Path(selected)
    if node.parent != pathlib.Path("/dev/dri") or not node.name.startswith("renderD") or not node.is_char_device():
        h.ok(GPU_FEATURE, False, f"VMLAB_E2E_RENDER_NODE is not a DRM render device: {selected}")
        return
    with h.lab("asahi-gpu") as lab:
        h.check(GPU_FEATURE,
                lambda: exercise_gpu(h, lab, pathlib.Path(given[GPU_MACHO]),
                                     (pathlib.Path(given[GPU_REFERENCE]), pathlib.Path(given[GZ20_REFERENCE])),
                                     node),
                f"the Apple M1 machine with gpu {{ mode = \"agx\" }} on {node.name}: agent ready, gz11-scene "
                "and gz20-scene through vmlab exec, and each picture in vmlab vm screenshot")


def run(h):
    if h.hypervisor != "vmlab":
        h.skip(FEATURE, "a board machine runs on vmlab-hv only")
        h.skip(GPU_FEATURE, "a board machine runs on vmlab-hv only")
        return
    given = os.environ.get(VARIABLE)
    if not given or not pathlib.Path(given).is_file():
        h.skip(FEATURE, f"set {VARIABLE} to the Mach-O of hv/scripts/asahi-linux.sh's stage z15")
    else:
        with h.lab("asahi") as lab:
            h.check(FEATURE, lambda: exercise(h, lab, pathlib.Path(given)),
                    "m1n1 on the Apple M1 machine, agent readiness on the second serial port, exec")
    run_gpu(h)
