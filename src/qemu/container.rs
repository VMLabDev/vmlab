//! A container micro-VM's launch inputs (PRD §18): the runtime paths the
//! lab daemon hands the hypervisor seam, and the guest asset's kernel
//! command line. vmlab-hv's `describe::container` composes the machine from
//! them; QEMU's argv builder is gone with QEMU as a hypervisor (phase 3d
//! C16).
//!
//! The guest side of this contract is FROZEN in `guest/` (see
//! `guest/cinit/src/cmdline.rs` and `guest/build-asset.sh`): direct kernel
//! boot with `vmlab.root=`/`vmlab.scratch=` naming the first two virtio-blk
//! devices, and two virtio-serial ports — `vmlab.ctl.0` (the ndjson ctl
//! channel, [`crate::labd::container_ctl`], which also delivers the spec)
//! and `vmlab.agent.0` (vmlab-agent: terminals/exec/files — the same
//! channel full VMs carry; guest/agent-proto). Volumes attach as
//! vhost-user-fs devices (one virtiofsd per volume); CIFS mounts remain the
//! no-virtiofsd fallback (PRD §18).

use std::path::PathBuf;

use crate::config::model::MacAddr;

/// Per-container runtime paths and attachments supplied by the lab daemon.
#[derive(Debug, Clone, Default)]
pub struct ContainerVmPaths {
    /// Guest boot asset kernel (`vmlinuz`), from [`crate::guest_asset`].
    pub kernel: PathBuf,
    /// Guest boot asset initramfs (`initramfs.img`).
    pub initrd: PathBuf,
    /// Flattened image rootfs (`rootfs.sqfs`, raw squashfs, read-only) —
    /// the first virtio-blk device (`/dev/vda` in the guest).
    pub rootfs_image: PathBuf,
    /// Writable scratch qcow2 for the overlay upper layer — the second
    /// virtio-blk device (`/dev/vdb`).
    pub scratch_disk: PathBuf,
    /// One unix socket per NIC, in declaration order: (MAC, socket, segment
    /// MTU) — byte-for-byte the full-VM netdev shape so labd's switch ports
    /// attach unchanged.
    pub nics: Vec<(MacAddr, PathBuf, Option<u16>)>,
    /// The `vmlab.ctl.0` channel socket (the hypervisor listens; the host connects).
    pub ctl_sock: PathBuf,
    /// The `vmlab.agent.0` channel socket (vmlab-agent: terminals, exec,
    /// file transfer — guest/agent-proto; the hypervisor listens, the host connects).
    pub agent_sock: PathBuf,
    /// Serial console log — the container's stdout/stderr land here.
    pub serial_log: PathBuf,
    /// One vhost-user-fs device per virtiofs volume, in declaration order:
    /// (mount tag, virtiofsd socket). virtiofsd must be listening before
    /// the hypervisor spawns. Non-empty switches the VM's RAM to shared
    /// memory (vhost-user back-ends map guest memory).
    pub volumes: Vec<(String, PathBuf)>,
}

/// The guest asset's kernel command line — the same for every hypervisor
/// that boots it, because cinit reads its root and scratch devices from it
/// (`guest/cinit/src/cmdline.rs`): the first virtio-blk device is the
/// squashfs rootfs (vda), the second the scratch qcow2 (vdb).
pub fn kernel_cmdline(arch: &str) -> String {
    let console = match arch {
        "aarch64" => "ttyAMA0", // PL011 on the virt machine
        _ => "ttyS0",           // 16550A on q35 and riscv virt
    };
    format!(
        "console={console} quiet loglevel=3 panic=-1 reboot=t \
         vmlab.root=/dev/vda vmlab.scratch=/dev/vdb"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// cinit finds its root and scratch devices on the command line, and
    /// the console is the machine's own UART.
    #[test]
    fn the_kernel_cmdline_names_the_devices_and_the_console() {
        let x86 = kernel_cmdline("x86_64");
        assert!(x86.contains("console=ttyS0"), "{x86}");
        assert!(
            x86.contains("vmlab.root=/dev/vda vmlab.scratch=/dev/vdb"),
            "{x86}"
        );
        assert!(kernel_cmdline("aarch64").contains("console=ttyAMA0"));
        assert!(kernel_cmdline("riscv64").contains("console=ttyS0"));
    }
}
