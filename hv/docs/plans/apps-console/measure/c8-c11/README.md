# The run of C8, C10 and C11 (card 1441)

The checklist items C8 (a Wayland host), C10 (a Venus guest) and C11 (a win3d
guest) of `../../CHECKLIST.md`, run on helios on 2026-12-01 as the account
vmlab. The verdicts are in the checklist; the raw output is in `results/`.
Nothing here is built or run by the merge bar.

## Setup

- Image: `just e2e::image-build` of the branch (`VMLAB_BUILD_IMAGE=vmlab-build-card-1441
  VMLAB_E2E_IMAGE=vmlab-e2e-card-1441`, commit `ab660f66`), and on top of it
  `Dockerfile`: sway, wtype, grim, wl-clipboard and jq.
- Container (`start.sh`): not privileged, given `/dev/kvm`, `/dev/net/tun` and
  `/dev/dri/renderD129` (AMD1, the Radeon at `0000:72:00.0`) only, so no other
  render node exists in it. Host config `host.wcl`. The template
  `x86_64/windows-11@26100.1742.11` was reflinked into the volume `c1441-share`.
- Wayland host (`sway.sh`, `sway.cfg`): sway with `WLR_BACKENDS=headless`,
  `WLR_RENDERER=pixman` (no GPU) and `WLR_LIBINPUT_NO_DEVICES=1`, one
  1920x1080 output, every window floating. `vmlab app run` ran with
  `WAYLAND_DISPLAY` set and `DISPLAY` unset; the viewer rendered with lavapipe
  (`VK_ICD_FILENAMES`).
- Input (`kbd.sh`, `vkbd.py`): a virtual keyboard with the standard
  `pc+us` evdev keymap and a virtual pointer, held in the seat for the whole
  run, fed lines through a FIFO. wtype is not used for typing: it uploads a
  keymap of its own (keycode n for the n-th character typed), and the viewer
  forwards physical evdev codes, so `hello42` reached the guest as Esc `122345`.
- Labs (`mklab.sh`, `prep.sh`): the lab of `e2e/labs/apps-windows` on the
  `standard` variant (`/labs/std`) and the `win3d` variant (`/labs/w3d`),
  prepared without a GPU (`drive.py prepare`: `up`, the console desktop of
  `dev`, `vmlab machine install-window-driver`, the program).
- GPU phase (`lockrun.sh`, `gpuphase.sh`): under the flock of
  `win3d-gpu-AMD1.lock`, the lab gets `gpu { mode = "vulkan" host_gpu = "AMD1" }`,
  goes up, runs the proof and goes down. The lock was held 39 s (C10) and 34 s
  (C11). `cleanup.sh` destroyed the labs and removed the container, the volume
  and the images.

## The proof

`drive.py proof <lab> <label>`: the steps of the e2e feature `app.console`
(`e2e/scenarios/apps_windows.py`, `console`) with the X11 tools replaced:
swaymsg for the windows and focus, `vkbd.py` for keys and clicks, grim for
pixels, wl-copy and wl-paste for the clipboard. Nine steps: the host window
with the guest title, its picture, typed text, a click on the button, a second
host window, its picture, the clipboard host to guest and guest to host, and
exit code 7 with the windows closed.

`gpuphase.sh` and `lockrun.sh` ran with `set -u`; they were changed to
`set -eu` (with `|| rc=$?`) for the merge bar's shell check after the run, and
`mklab.sh` got a path guard for the same check.

## C18 (card 1575)

`drive.py popup <lab> <label>`: the steps of C17 (the popup of the e2e
feature `app.console.p2`) on the same Wayland host. Five steps: the root's
host window, the menu shown inside it at the right click with no host window
of its own (U8), the click on its item (`picked.txt`), the menu closed with
its place showing the form's background again, and exit code 7. Run on
helios on 2026-12-03 in the container `b1575` (the e2e image of card 1573
with grim added, not given a render node), on the lab of
`e2e/labs/apps-windows` (standard variant) prepared with `drive.py prepare`.
The output is `results/c18-proof.log` and `results/c18-steps.json`.

### Bottom-right edge (card 1590)

`drive.py popup <lab> <label> --edge` moves the test form's button clear of
the bottom-right corner and right-clicks 24 pixels inside both host window
edges. It checks that the yellow item starts at the click, reaches both
edges within 4 pixels, and appears in the same sway window. It clicks the visible portion
and checks `picked.txt`, then checks that the yellow disappears and the
form's background returns. The pointer moves away after the menu closes so
the drawn cursor leaves the small area being measured.

The 90% magenta threshold allows for the window frame in the sampled
rectangle. In this run the yellow footprint was 23×23 pixels. After
closure the frame occupied the last row and column, or 45 of 529 pixels,
leaving 91.5% magenta. The proof also checks that the yellow disappears.

Run on helios on 2026-12-03 in `b1590` using the C18 image
`vmlab-e2e:b1573` with grim added and the standard Windows 11 variant.
The yellow pixels in the guest screenshot ran from (706, 569) to (775, 618)
inclusive. The viewer showed (1258, 773) to (1280, 795), through the root's
last column and row. Both the original placement and the corner case
passed all five steps. The corner proof is in
`results/c18-edge-proof.log`. The screenshots are in
`/home/vmlab/src/stc/b1590/out/c18-edge-final` on helios.
