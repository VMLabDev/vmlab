# The AC7 run of the mode `console`

The live run of AC7 on helios: a Windows 11 guest on vmlab-hv with the window
device, its account logged on at the console through `autologon`, and a shared
app of the mode `console` opened through the lab daemon, the way `vmlab app
run --via console` opens one. The result is in `../../DESIGN.md` (the AC7
result under P1), the raw output in `results/`. Nothing here is built or run
by the merge bar.

| File | What it is |
|---|---|
| `run.sh` | Everything under one work directory: a private supervisor (the `XDG_*` directories there, the template store linked), the Windows agent of the checkout and the IVSHMEM driver as guest assets. It brings the guest up, creates the account `ac7`, restarts the guest with a `login {}` that sets `autologon = true`, installs the driver with `vmlab machine install-window-driver`, runs `focus.py` while the host clicks the guest desktop once a second, and destroys the lab and stops its supervisor. |
| `focus.py` | The focus round trip through the broker (B6, Q4): `machine.app_open` of mode `console` on the lab daemon's socket, then the control socket as the viewer uses it, `focus` to each of two windows in turn, and the median of the time to each `focused`. |

## Run

From the repository root of a checkout with the Windows agent built
(`guest/build-agent.sh windows-x86_64`), with a `vmlab` and a `vmlab-hv` of the
same commit:

```sh
hv/docs/plans/apps-console/measure/ac7/run.sh <work dir> <vmlab> <vmlab-hv> <results dir>
```
