# riscv64-ubuntu

A minimal RISC-V (riscv64) lab: one Ubuntu guest on a NAT'd segment with a
host port-forward to SSH. Demonstrates running an emulated riscv64 VM on
vmlab-hv on an x86 host (PRD §22.7).

## Prerequisites

The host needs `vmlab-hv` and vmlab's guest assets, which bundle the riscv64
firmware: OpenSBI and vmlab's EDK2 `RISCV_VIRT`. No QEMU is needed.

Build the riscv64 Ubuntu template first (from the
[vmlab-templates](https://github.com/wiltaylor/vmlab) repo):

```sh
cd vmlab-templates/ubuntu-riscv64
vmlab template build          # downloads the cloud image
vmlab template list           # confirm riscv64/ubuntu-24.04 landed in the store
```

## Run

```sh
vmlab up                          # boots the guest (emulated: a minute or two)
ssh vmlab@localhost -p 12322      # password: vmlab
vmlab down
```

The provision script (`scripts/setup.jrh`) waits for the guest agent and
logs the guest's `uname -m` (should print `riscv64`) and os-release. Watch it
with `vmlab logs`.

> Note: the machine has no display, so the VM runs headless on its serial
> console (`vmlab logs ubu`). On x86 hosts there is no KVM for riscv64, so
> it is emulated and slower than an x86 guest. That's expected.
