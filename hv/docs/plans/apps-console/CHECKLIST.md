---
slug: apps-console
kind: checklist
created: 2026-11-30
card: 1316
---

# The manual checklist of P1 (apps console)

The checklist that P1 of `DESIGN.md` asks for, filled in by AC8 on
2026-11-30 on helios. C15 to C18 are the lines of AC9 (P2: host resize and
popups), run the same day in the same lab with the program's context menu. Every item ran in the e2e image of the card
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
| C8. Wayland host | | | not run: the e2e image and helios have no Wayland compositor that the card may use (only the operator's desktop session). |
| C9. 2D guest | Every item above: no `gpu {}`, the capture on WARP. | See above. | pass |
| C10. Venus guest | | | not run: the e2e run has no host render node (`VMLAB_E2E_RENDER_NODE` unset), and the card used no host GPU. AC5's M10 measured the window device beside Venus (win3d variant). |
| C11. win3d guest | | | not run: as C10. |
| C15. A host resize (AC9, W9) | `xdotool windowsize` of the host window of `vmlab-e2e-console` from 642x512 to 742x552 (the feature `app.console.p2`, run 7). | The guest window took the size: the program's client area went from 640x480 to 740x520, and the host window kept 742x552. | pass |
| C16. A host resize past the guest desktop (AC9, U7) | The same host window resized to 3000x2000. | The guest clamped its window to its work area, 1024x720 (client 1022x688), and the host window went back to 1024x720 half a second later. The guest desktop did not grow. | as designed |
| C17. A popup on an X11 host (AC9) | A right click on the form's background at 20,204 of its host window opens a yellow `ContextMenuStrip`; a click on its item. | A host window of 72x52 at 20,204, override-redirect and untitled, showed the yellow item; the click reached the item (`picked.txt`), and the host window closed with the menu. Windows.Graphics.Capture refuses the menu (K1 of the AC9 result), so the helper copies it from the screen. | pass |
| C18. A popup on a Wayland host (AC9, U8) | | | not run: as C8. The drawing into the root is covered by the viewer core test `popups_are_placed_against_their_root_and_drawn_into_it`. |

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

## P2 lines of AC10 (DPI, file drop and several monitors)

Added by AC10 on 2026-11-30. The behaviour is proven by core tests (the AC10
result in `DESIGN.md`); these lines are the run on a guest that P2 asks for
beside them.

| Item | What to do | What to see | Verdict |
|---|---|---|---|
| C12. DPI | Set the guest's display scale to 150 % and run `app run --via console` of `charmap.exe` on a host at scale 1, then on a host at scale 2; move the window to a monitor of another scale where the guest has one. | The host window has two thirds of the guest window's pixels at scale 1 and four thirds at scale 2, and follows the move. | not run: the card ran in one agent turn without a Windows guest of its own; the e2e lab of AC8 (`apps_windows`) runs at 100 % on an Xvfb at scale 1, where the size is the size of before. |
| C13. File drop | Drop a text file from an X11 file manager on the host window of Notepad (an OLE drop target) and on the window of a program that only calls `DragAcceptFiles`; drop a folder; drop two files of the same name one after the other. | The file opens in Notepad and in the other program; the folder is refused by name; the second file is `name (2).ext` in `Downloads\vmlab-drops\<session>-<time>`; an empty drop folder is gone after the session. | not run: as C12. The OLE drag is compiled by `guest-windows-check` and is unproven on a guest. |
| C14. Several monitors | A guest with two monitors, a window of the session on the second one; move the host pointer over it and click a control. | The click lands on the control, not at the edge of the first monitor. | not run: the card found no machine setting that gives a Windows guest on vmlab-hv a second monitor, and had no Windows guest of its own (as C12). |
