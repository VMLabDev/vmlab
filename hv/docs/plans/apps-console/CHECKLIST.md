---
slug: apps-console
kind: checklist
created: 2026-11-30
card: 1316
---

# The manual checklist of P1 (apps console)

The checklist that P1 of `DESIGN.md` asks for, filled in by AC8 on
2026-11-30 on helios. C15 to C18 are the lines of AC9 (P2: host resize and
popups). C15 to C17 ran the same day in the same lab with the program's context menu, and C18 on the Wayland host of C8 (card 1575). Every item ran in the e2e image of the card
(`e2e/Dockerfile`, commit `10481a6f`) with the lab of the scenario
`apps_windows` (`e2e/labs/apps-windows`): Windows 11 Enterprise Evaluation
26100.1742 (`x86_64/windows-11@26100.1742.11#standard`), Secure Boot off, the
window device, the account `dev` logged on at the console through
`autologon`, the IVSHMEM driver installed with `vmlab machine
install-window-driver`, and the program `e2eapp.ps1` (one magenta window, a
text box, a button that opens a cyan second window). The host is Xvfb with no
window manager, the viewer renders with lavapipe. Each item gives what was
done, what was seen, and the verdict: **pass**, **as designed**, **finding**
or **not run** with the reason.

| Item | What was done | What was seen | Verdict |
|---|---|---|---|
| C1. Two programs at once | `app run --via console` of `e2eapp.ps1`, and once its window showed, a second `app run` of `charmap.exe`. Then the first program was told to exit. | Two host windows, `vmlab-e2e-console - win` and `Character Map - win`. The first `app run` exited 7 and its window closed; the charmap session and its window stayed until Ctrl-C (exit 130). | pass |
| C1a. Two programs started in the same second | The same two `app run` started together, 2 s after a guest restart. | The second showed its window. The first failed with `win: agent did not open the channel in time` (exit 1). | finding F1 |
| C2. Overlapping guest windows | `charmap.exe`, then `e2eapp.ps1` over it in the guest. The charmap host window moved clear of the other on the host (no window manager places them), and nine points of it read. | No point of the charmap host window was magenta: it showed the charmap picture, not the window above it in the guest. | pass |
| C3. The lock screen | Win+L sent to the guest with `e2eapp.ps1` open. Then a key and the password typed at the lock screen. | The host window turned to `vmlab-e2e-console - win - suspended, use vmlab console` (W11). Once the guest was unlocked, a new session showed a live window. In one round the typed password was refused by Windows ("The password is incorrect"), and the window stayed suspended, as it should while the guest is locked. | as designed |
| C4. A UAC prompt | `Start-Process cmd.exe -Verb RunAs` from inside an app session put the prompt on the secure desktop. With the prompt up, `app run` of `e2eapp.ps1`, then Esc to the prompt. | While the prompt was up the new session showed no host window. After Esc the window `vmlab-e2e-console - win` showed, live, and the program exited 7 when told to. | as designed |
| C5. A machine reset under open windows | `vmlab vm restart win` with `e2eapp.ps1` open. | `app run` ended with `app session failed: app: the capture helper: the capture helper (PID 6068) ended (the user may have logged off)`, exit 1, and the host window closed. After the restart and the autologon, a new session worked. | as designed |
| C6. An online restore under open windows | `vmlab snapshot create chk --vm win` before the session, then `vmlab snapshot restore chk --vm win` with `e2eapp.ps1` open. | The restore succeeded. `app run` ended with `app session failed: the agent channel closed`, exit 1, and the host window closed. A session asked for at once after the restore failed the same way; one asked for a minute later showed its window and exited 7. | finding F2 |
| C7. X11 host | The e2e feature `app.console` and every item above. | See above. | pass |
| C8. Wayland host (card 1441) | On helios, 2026-12-01: the steps of `app.console` on sway headless (`WLR_BACKENDS=headless`, pixman, no GPU), `vmlab app run --via console --clipboard win -- powershell.exe ... e2eapp.ps1` with `WAYLAND_DISPLAY` set and no `DISPLAY`, the standard variant with no `gpu {}`. Keys and clicks from a virtual keyboard (pc+us keymap) and pointer, the clipboard through wl-copy and wl-paste, pixels and screenshots through grim and `vmlab vm screenshot` (`measure/c8-c11`, `drive.py proof /labs/std c8`). | A floating host window `vmlab-e2e-console - win` (app_id `dev.vmlab.viewer`) 2 s after the start, magenta; `hello42` in `typed.txt`; the click on the button opened `vmlab-e2e-second - win`, cyan; `host-clip-71` in the guest and `guest-clip-93` on the host; `app run` exited 7 and both windows closed. 9 of 9 steps (`results/c8-proof.log`). With a seat that has a keyboard and no pointer, the keys reach the viewer but not the program (F6); since card 1552 they reach the program on a fresh profile too. | pass |
| C9. 2D guest | Every item above: no `gpu {}`, the capture on WARP. | See above. | pass |
| C10. Venus guest (card 1441) | The lab of C8 with `gpu { mode = "vulkan" host_gpu = "AMD1" }`: Venus on renderD129 (vmlab-hv log: `using provided GPU path "/dev/dri/renderD129"`, readback renderer radeonsi), the guest's adapter `Red Hat VirtIO GPU DOD controller`. The proof of C8 on the same Wayland host, under the flock of `win3d-gpu-AMD1.lock` (held 39 s; `lockrun.sh std c10`). | The same nine steps passed (`results/c10-proof.log`). `up` warned that `/usr/local/bin/vmlab-hv` is not a bundle launcher, so the build-time Venus render server ran. | pass |
| C11. win3d guest (card 1441) | The `win3d` variant with the window device, the same `gpu {}` on AMD1, the guest's adapter `Yttrium VirtIO GPU 3D controller` (the capture's D3D11 device on the guest's GPU driver). The proof of C8 on the Wayland host, under the same lock (held 34 s; `lockrun.sh w3d c11`). | The same nine steps passed (`results/c11-proof.log`). No amdgpu or Xid line in the kernel log during either GPU phase. | pass |
| C15. A host resize (AC9, W9) | `xdotool windowsize` of the host window of `vmlab-e2e-console` from 642x512 to 742x552 (the feature `app.console.p2`, run 7). | The guest window took the size: the program's client area went from 640x480 to 740x520, and the host window kept 742x552. | pass |
| C16. A host resize past the guest desktop (AC9, U7) | The same host window resized to 3000x2000. | The guest clamped its window to its work area, 1024x720 (client 1022x688), and the host window went back to 1024x720 half a second later. The guest desktop did not grow. | as designed |
| C17. A popup on an X11 host (AC9) | A right click on the form's background at 20,204 of its host window opens a yellow `ContextMenuStrip`; a click on its item. | A host window of 72x52 at 20,204, override-redirect and untitled, showed the yellow item; the click reached the item (`picked.txt`), and the host window closed with the menu. Windows.Graphics.Capture refuses the menu (K1 of the AC9 result), so the helper copies it from the screen. | pass |
| C18. A popup on a Wayland host (AC9, U8) | On helios, 2026-12-03 (card 1575): the steps of C17 on the Wayland host of C8 (sway headless, pixman, the virtual pointer of `vkbd.py`, grim), the lab of `e2e/labs/apps-windows` on the standard variant, `vmlab app run --via console win -- powershell.exe ... e2eapp.ps1` with `WAYLAND_DISPLAY` set and no `DISPLAY`. A right click on the form's background at 20,204 of its host window, then a left click on the yellow item (`measure/c8-c11`, `drive.py popup /lab c18`). | The menu got no host window: sway listed only `vmlab-e2e-console - win` (app_id `dev.vmlab.viewer`) before, during and after it. Its yellow item, 70x50, showed inside that window at 660,489 for the click at 659,488 (1 px off, as on X11). The click on the item reached it (`picked.txt`), the yellow left the window, and 97.3 % of the item's place showed the form's magenta again (the rest is the pointer). `app run` exited 7. 5 of 5 steps (`results/c18-proof.log`). On helios, 2026-12-03 (card 1590), the same proof also ran with `--edge`. A right click 24 px inside the right and bottom edges left a 23×23 visible part of the guest's 70×50 yellow item, ending at the root's last pixel on both axes. Sway still showed one viewer window. Clicking the visible item wrote `picked.txt`, the yellow disappeared, and the root showed its background again. The app exited 7. Both the baseline and the corner case passed 5 of 5 steps. See `results/c18-edge-proof.log`. On helios, 2026-12-04 (card 1606), both cases passed 5 of 5 steps in an e2e image built from `4e8ec52e7`. The corner case used the button at (80, 80) and a 4 px tolerance on each edge. The 23×23 visible item reached the last row and column, and 91.5% of its footprint was magenta again after dismissal. Both runs kept one sway viewer window and `app run` exited 7. See `results/c18-wayland-rerun.log`. | pass |

## Findings

- **F1.** Two `app run` started in the same second, right after a guest
  restart, lost one session to `agent did not open the channel in time`. The
  same error met `vmlab exec` (`tsdiscon`) once in an e2e run, after which
  the agent did not answer again in that run (commit `da93d9cf`); a later run
  and a debug run did not meet it. The cause is not known. It looks like the
  agent's channel opens stall while the new desktop starts; it is not in the
  window path.
  Cause (#1420): the agent started a console session, which waits for the
  capture helper after a restart, on the thread that reads the port. The
  second `app run` found the agent silent to its ping, replaced the
  connection, and so dropped the first open. The start now runs on a thread
  of its own, helper starts are serialized, and the host waits 90 s for a
  console open.
- **F2.** Right after an online restore, the first console `app run` fails
  with `the agent channel closed`, while the restored agent comes back. A
  user who runs it again a moment later gets the session. The words do not
  say to wait.
  Cause (#1573): vmlab-hv's snapshot load can return the guest to its saved
  running state before the daemon receives the load reply. The daemon
  closed its pre-restore agent connection after that reply, so the restored
  guest could run against the old socket. The daemon now closes the socket
  before loading the snapshot and holds the agent slot until the VM resumes.
  A console open waits for an agent handshake and advises trying again if
  the handshake wait expires.
- **F3** (from the e2e runs, not a checklist item). The first sign-in
  animation of a new account (`FirstLogonAnim.exe`) covers the autologon
  desktop until it ends, and on this image it did not end by itself; the
  program's window is captured and shown, but keys go to the animation. The
  lab turns it off with the policy `EnableFirstLogonAnimation = 0` in its
  provision. A lab with `autologon = true` and a fresh account met it too,
  until #1422: the agent's autologon now sets the policy itself.
- **F4** (from the e2e runs). RDP RemoteApp (`app.rdp`) needs three things
  the console path does not: an X server with a window manager and no ARGB
  visual (xfreerdp3 fails with BadAtom and BadMatch on bare Xvfb), no session
  of the same account active at the console (Windows ends the logon in
  session arbitration), and, once in one run, a second try after the first
  transport after enabling Remote Desktop was lost (FreeRDP exit 147).
- **F5** (from the vmlab-hv log of the debug run). One
  `window display: slot 1 frame 11 refused: frame larger than its buffer`
  warning while a window opened; the window showed normally after it.
  Cause (#1423): the frame sequence did not guard the fields. A claim of a
  used slot left the last window's frame sequence and size over the new,
  smaller extents, and a publication wrote its new size before it moved the
  sequence, so a host read in either window checked a size that was not
  that frame's. The slot's publishing sequence at `0x74` (CONTRACT.md) now
  tells the host to wait.

- **F6** (card 1441, C8). On a Wayland seat that has a keyboard and no pointer
  (a headless sway with only a virtual keyboard), the viewer's window got
  `wl_keyboard.enter` and the key events (`WAYLAND_DEBUG`), the guest window
  had the focus, and no key reached the program. With a pointer in the seat,
  keys typed with no click first reached it, as on X11. A desktop seat has a
  pointer, so this is unlikely to meet a user; the cause is not known.
  Card 1449 changed the viewer for it, without a new run on the guest (the
  run needs the container of card 1441): a seat with no pointer gave the
  guest no `raise`, which only a pointer entering the window sent, so the
  focus now raises the window too; a key on a window the viewer's core did
  not hold as focused was dropped, which a missed focus event or a display
  reconnect (it reset the focus) caused, so such a key now takes the focus
  and waits in its hold. The core test
  `keys_reach_the_guest_on_a_seat_with_a_keyboard_and_no_pointer` covers
  both.
  The run of card 1449 (`measure/f6`, on helios: the lab of C8 without a
  GPU in a container with `/dev/kvm` only, sway headless, a seat whose only
  device is `vkbd.py` with `VKBD_NO_POINTER=1`) found the cause in the
  guest. Windows 11 opens the Start menu by itself at the first logon of a
  new profile, with no input and no `app run` (`f6-idle.png`). The Start
  menu holds the foreground, so the helper's focus is refused by all three
  ways (`SetForegroundWindow` error 5, `AttachThreadInput` error 5, as K3 of
  AC5 met it), and the keys go into its search box. C8 clicked the window
  before it typed, and a click takes the focus in Windows itself. Escape closes the box, but after the first logon the invisible
  `Search` window of SearchHost keeps the foreground and every way is still
  refused (the probe `--app-console-probe --focus-cycle` there: `the
  foreground was ... "Search"`); after a guest restart the same Escape
  frees the foreground, and the next focus request gets it (`attach`).
  Nothing asked for it again, though: the viewer asked only when the host
  focus moved. A key press after a refused focus now asks again and waits
  in its hold (`AppCore::key`, test
  `a_key_after_a_refused_focus_asks_for_the_focus_again`): on the restarted
  guest, Escape then `hello42` on the keyboard-only seat reached the
  program (the request of `h` was granted, the rest followed). On the
  fresh profile the keys still go to Windows' shell until a click, so a
  keyboard-only seat can not take the focus there; that part is Windows'
  foreground rule, outside vmlab.
  Card 1552 closed that part in the helper (on helios, 2026-12-03, the
  scripts of `measure/f6` on the image of the branch, a new lab and so a
  new profile each round, the Start menu open at idle each time). A process
  of the console session that the probe started tried `SetForegroundWindow`
  after an injected empty mouse input, a Shift, an Alt and an Escape: all
  refused while `Search` held the foreground. After an injected left click
  on the window the window had the foreground. So the helper's last way is
  now `click`: a left click on the window's own caption and the pointer put
  back, in one `SendInput`, on the first point along the caption that no
  other window covers and that answers `HTCAPTION`, and never twice within
  twice the double-click time. The foreground lock stays on for the rest of
  the system. Round 2 met two more things. The Start menu covered the middle
  of the caption, so the helper now tries points along it. And a refused
  request answers only after every way, 240 to 320 ms for the three before
  the click, while the viewer held keys for 100 ms: `h` went out before the
  answer and was lost (`ello42`). The hold is now 1 s, ended by the answer.
  Round 3 (commit `e22ffbcf`): the keyboard-only seat (`seats: [('seat0', 2,
  ['keyboard'])]`) typed `hello42` with no click and no Escape, and
  `typed.txt` held `hello42`; the run with Escape first passed too, and `app
  run` exited 7 both times (`KEYS PASSED`, `keys-plain-exit=0`,
  `keys-esc-exit=0`).

## P2 lines of AC10 (DPI, file drop and several monitors)

Added by AC10 on 2026-11-30. The behaviour is proven by core tests (the AC10
result in `DESIGN.md`); these lines are the run on a guest that P2 asks for
beside them.

| Item | What to do | What to see | Verdict |
|---|---|---|---|
| C12. DPI | Set the guest's display scale to 150 % and run `app run --via console` of `charmap.exe` on a host at scale 1, then on a host at scale 2; move the window to a monitor of another scale where the guest has one. | The host window has two thirds of the guest window's pixels at scale 1 and four thirds at scale 2, and follows the move. | Pass at both scales; the move is not run, as the guest has one monitor. Card 1574 on helios, 2026-12-03, Windows 11 standard (the lab of `apps_windows`, the image of the branch), the guest at 144 DPI (`LogPixels` 144): DWM measured Character Map at 717 × 606 (window and monitor DPI 144). `xwininfo` measured the host window at 478 × 404 on an Xvfb at 96 DPI and at 956 × 808 on an Xvfb at 192 DPI with `WINIT_X11_SCALE_FACTOR=2`: exactly two thirds and four thirds. |
| C13. File drop | Drop a text file from an X11 file manager on the host window of Notepad (an OLE drop target) and on the window of a program that only calls `DragAcceptFiles`; drop a folder; drop two files of the same name one after the other. | The file opens in Notepad and in the other program; the folder is refused by name; the second file is `name (2).ext` in `Downloads\vmlab-drops\<session>-<time>`; an empty drop folder is gone after the session. | Pass after three fixes. Card 1574 on helios, 2026-12-03, the guest of C12, Thunar on the Xvfb of `app run`, the drag driven with `xdotool`. Before: no drop ever ended, so the second drop was refused (`a drop on window ... still runs`). Fix 1: `DoDragDrop` waited for ever and never called `QueryContinueDrag`: with no button down, the hidden capture window of the helper, which is not in the foreground, got no mouse input over the target, and moving the cursor did not help; the nudge now posts `WM_MOUSEMOVE` to the capture window (`drop_files.rs`, `post_move`). Fix 2: the data object was made of absolute item ids with no folder, which gives an object with no format (in the guest: `EnumFormatEtc` empty, `QueryGetData(CF_HDROP)` `S_FALSE`); it is now the drop folder's id and one single-level id per file, which offers `CF_HDROP` and the shell's formats (`appwin/drops.rs`, `drop_folder`). Fix 3: the viewer drops at the middle of the window, and Notepad's first-run tip (`PopupHost`, a window of its own) covered it; the helper now drops on the nearest point of the client area that is the window's own (`drop_points`, `own_point`: `another window covers (461, 320); dropping at (461, 416)`). A drop that comes while one runs now waits for it instead of being refused (`DropQueue`). Tests: the six tests of `appwin/drops.rs`. After: on Notepad, `notepad.txt` and then `fresh.txt` opened in tabs of their names with their text (OCR of the host window); on a WinForms program whose window only has `WS_EX_ACCEPTFILES` (the fixture first lacked the style, as WinForms drops what `DragAcceptFiles` sets, and got it from `CreateParams`), `WM_DROPFILES` gave `...\1-1796319673\sample.txt | DRAG PROOF ONE 1574` and then `...\1-1796319673\sample (2).txt | DRAG PROOF TWO 1574` from a second file of the same name; the folder gave `drop not taken: /tmp/drop-fixtures/folder/refuse-this-folder: only files are dropped, not folders`; sessions with no drop left no folder under `vmlab-drops`. Card 1587 adds `helper_exit_replies_to_three_unanswered_drops_and_cleans_their_files`, which checks the running drop and two waiting drops each receive a failure reply and their staged paths are cleaned up. The viewer file-drop test checks that it displays the helper-exit reason. |
| C14. Several monitors | A guest with two monitors, a window of the session on the second one; move the host pointer over it and click a control. | The click lands on the control, not at the edge of the first monitor. | not run: the card found no machine setting that gives a Windows guest on vmlab-hv a second monitor, and had no Windows guest of its own (as C12). |
