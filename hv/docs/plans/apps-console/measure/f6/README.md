# The run of F6 (card 1449)

Finding F6 of `../../CHECKLIST.md`: keys on a Wayland seat with a keyboard
and no pointer. Run on helios on 2026-12-01 as the account vmlab, with the
scripts of `../c8-c11` (mounted at `/c1441`) and these (at `/f6`). Nothing
here is built or run by the merge bar.

- `Dockerfile`: the e2e image of the branch (`vmlab-e2e-card-1449`) plus
  sway, grim, wl-clipboard and jq.
- `start.sh`: the container `c1449`, given `/dev/kvm` and `/dev/net/tun`
  only (no GPU), and the template `x86_64/windows-11@26100.1742.11` copied
  into the volume `c1449-share`.
- `run.sh`: the lab of C8 without a GPU, prepared, two minutes for the first
  logon to finish, then sway and `vkbd.py` with `VKBD_NO_POINTER=1`, so the
  seat holds a keyboard only, and two proofs: `drive.py keys` (`hello42`
  with no click) and `drive.py keys ... esc` (Escape first).
- `cleanup.sh`: the lab, the container, the volume and the images.

What it found is in F6 of the checklist.
