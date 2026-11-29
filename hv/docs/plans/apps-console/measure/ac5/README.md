# The AC5 run of the capture helper

The run of AC5 on a Windows guest: the helper of `guest/agent/src/windows/appwin`
serving the windows of app sessions into the version-2 window device of AC1.
The result is in `../../DESIGN.md` (the AC5 result under P1), the raw output in
`results/`. Nothing here is built or run by the merge bar.

| File | What it is |
|---|---|
| `hv-launch.py` | The host config's `vmlab_hv`: it gives the machine `window_display` (256 MiB, 32 slots) until vmlab has the setting (AC4). |
| `region.py` | The host's view of the device: the header's guest fields and every live slot, read from `/proc/<pid>/fd` of the machine's vmlab-hv, with the front buffer of each slot as a PNG (`--no-png` for a rate sample). |
| `run.sh` | Installs the IVSHMEM driver alone (`../install-ivshmem.ps1`), gives the console a logged-on standard user (`guest/win3d`'s `Set-TestDesktop.ps1`), and runs `vmlab-agent --app-console-probe` for Character Map alone, for Character Map and winver in one session (with focus in turn while the host clicks the guest desktop every second), and for Notepad. `AC5_SKIP_PREPARE=1` skips the driver and the user. |
| `rate.sh` | The frame rate of the helper over the BAR: the spike's mover (`../capture`, 1920x1080, redrawn at 60 Hz) as the program of an app session, the mover's slot read 30 s apart, and the helper's CPU time read at the same moments. |

`--app-console-probe` is a live-test entry of the agent
(`guest/agent/src/windows/appwin/probe.rs`). Run as SYSTEM through
`vmlab exec`, it makes a job, starts the program in the console session inside
it, watches the job through the helper, and prints every line of the helper.

## Run

The agent comes from `guest/build-agent.sh windows-x86_64`, the driver from
`../fetch-ivshmem.sh`, and `capture.exe` as `../README.md` says. With a host
config whose `vmlab_hv` is `hv-launch.py`, `VMLAB_HV_SPIKE_BINARY` naming the
real vmlab-hv, and the lab of `../lab-2d` (or `../lab-win3d`) up:

```sh
./run.sh <lab dir> vmlab-agent.exe <ivshmem dir> results
./rate.sh <lab dir> capture.exe results 2d
```
