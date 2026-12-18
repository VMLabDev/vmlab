#!/usr/bin/env bash
# Fedora Asahi Remix on the Apple M1 machine (phase asahi, card Z16, U7 of
# hv/docs/plans/phase-asahi/DESIGN.md): the published package of the
# installer, unmodified, written to a GPT disk as the installer writes it,
# without Apple's steps, and the Mach-O that boots it through m1n1 and
# U-Boot. Nothing here is committed: the package, its partitions and the
# disk go to the directory given, which is a cache.
#
# The package (`fedora-44-minimal-<date>.zip` of
# https://fedora-asahi-remix.org/installer_data.json) is pinned by name and
# sha256. The installer data lists only the newest builds, so the URL works
# for a few days and the cache holds the copy after that (Z14's F4): a
# package in the directory given whose sha256 is the pinned one is used as it
# is, and FEDORA_ASAHI_PACKAGE names a copy of it to take instead of the URL.
# `just ci::hv-gate` gives `asahi-g1/fedora` of its cache directory, where the
# copy is kept, so the gate does not download it.
#
# The disk, in blocks of 4096 bytes as the M1's own: the three partitions of
# the package (the installer data's `partitions`), in that order from block
# 256 (1 MiB). The ESP is a FAT32 file system of 500 MiB with the volume id
# the installer data gives (0xeecdb2f5, which the image's fstab mounts at
# /boot/efi) and the contents of the package's `esp/`; the boot and the root
# partitions are `boot.img` and `root.img` as they are, the root partition
# 1 GiB larger than its image, as the installer expands it (`expand`). What
# the installer adds that is Apple's (the APFS stub, iBoot's boot policy, the
# vendor firmware of `copy_firmware`) is absent (D1).
#
# The Mach-O is m1n1 (P7) with a copy of the given Linux tree and U-Boot as its
# payloads, and two variables: `chosen.asahi,efi-system-partition`, the
# ESP's partition UUID, as the installer's stage 1 names it, and
# `chosen.vmlab,agent-uart`, the agent's port (card Z15). U-Boot starts the
# ESP's `EFI/BOOT/BOOTAA64.EFI` (shim, then GRUB), and GRUB the image's
# kernel from the boot partition. The package's own stage 2,
# `esp/m1n1/boot.bin`, is not on that path (Z16-REPORT.md, F5).
#
# With an agent, the disk's root gets the vmlab agent as the bootstrap's
# `install.sh --root` installs it: the binary at
# /usr/local/lib/vmlab/vmlab-agent and the unit vmlab-agent.service, enabled,
# the bootstrap's riscv64 drop-in that gives systemd's device jobs
# five minutes (90-vmlab-device-timeout.conf), and a drop-in that keeps
# the image's initial-setup on the serial console and off the agent's port
# (10-vmlab-agent-port.conf, card #1519), all labelled as the image's
# SELinux policy labels them. It is written with
# guestfish (libguestfs) into a copy of root.img. A copy of boot.img
# tells dracut to load apple_dart before udev probes the USB controllers.
#
# With the fork's tree of the stage gz2 of asahi-linux.sh given as well
# (gz22's is the same), it also writes fedora-gpu.macho: the same Mach-O
# with that tree, the DCP, its mailbox and its DART enabled again and the
# alias `dcp` put back, as the stages z24 to z30 have them. That is the
# Mach-O of GZ11c (GS1-GPU.md, GZ11-REPORT.md, its L8): the upstream tree
# names the GPU `apple,agx-g13g` only and has no alias `gpu`, so Fedora's
# `asahi` does not bind and m1n1 fills in nothing (F5).
#
# Usage: hv/scripts/asahi-fedora.sh <directory> <m1n1.macho> <t8103-j274.dtb> <u-boot-nodtb.bin.gz> [agent [fork t8103-j274.dtb]]
# Prints the directory, with disk.img (raw), fedora.macho and, with the
# fork's tree, fedora-gpu.macho in it.
set -euo pipefail

dir=${1:?give a directory}
m1n1=${2:?give the m1n1 Mach-O}
dtb=${3:?give the Linux tree of the J274}
uboot=${4:?give U-Boot gzipped}
agent=${5:-}
gpu_dtb=${6:-}
[ "$dir" != "/" ] || { echo "asahi-fedora: refusing /" >&2; exit 1; }
mkdir -p "$dir"
dir=$(realpath "$dir")
[ -n "$dir" ] && [ -d "$dir" ] && [ "$dir" != "/" ] || exit 1

package=fedora-44-minimal-202612011600.zip
sum=fc2fce7ed688ac5f5cf77072dd4aa7f4f772c3ef98fb1b2e9fc680a173472e81
url=https://fedora-asahi-remix.org/os/$package
esp_uuid=6a1a3a2b-6f0e-4c55-9d53-1e7b0a5d1511
esp_volume_id=EECDB2F5
esp_bytes=524288000
block=4096

for tool in unzip mkfs.fat mcopy sfdisk fdtput; do
	command -v "$tool" >/dev/null || { echo "asahi-fedora: $tool is missing" >&2; exit 1; }
done

zip=$dir/$package
[ -n "$zip" ] && [ "$zip" != / ] || exit 1
if ! echo "$sum  $zip" | sha256sum -c --status 2>/dev/null; then
	if [ -n "${FEDORA_ASAHI_PACKAGE:-}" ]; then
		[ -f "$FEDORA_ASAHI_PACKAGE" ] || { echo "asahi-fedora: no package at $FEDORA_ASAHI_PACKAGE" >&2; exit 1; }
		cp -- "$FEDORA_ASAHI_PACKAGE" "$zip.part"
	else
		curl -sSfL -o "$zip.part" "$url"
	fi
	if ! echo "$sum  $zip.part" | sha256sum -c --status; then
		echo "asahi-fedora: the sha256 of $package is not the pinned one" >&2
		rm -f -- "$zip.part"
		exit 1
	fi
	mv -- "$zip.part" "$zip"
fi

pkg=$dir/package
if [ ! -f "$pkg/.done" ]; then
	case "$pkg" in "$dir"/package) rm -rf -- "$pkg" ;; *) exit 1 ;; esac
	mkdir -p "$pkg"
	unzip -q -o "$zip" boot.img root.img 'esp/*' -d "$pkg"
	touch "$pkg/.done"
fi

# The boot and root partitions with the agent.
boot=$pkg/boot.img
root=$pkg/root.img
if [ -n "$agent" ]; then
	command -v guestfish >/dev/null || { echo "asahi-fedora: guestfish (libguestfs) is missing" >&2; exit 1; }
	[ -f "$agent" ] || { echo "asahi-fedora: no agent at $agent" >&2; exit 1; }
	agent_sum=$( { sha256sum < "$agent"; sha256sum < "$0"; } | sha256sum | cut -d' ' -f1)
	root=$dir/root-agent.img
	boot=$dir/boot-agent.img
	if [ ! -s "$boot" ] || [ "$(cat "$dir/root-agent.sum" 2>/dev/null)" != "$agent_sum" ]; then
		rm -f -- "$root" "$dir/root-agent.sum"
		cp --sparse=always -- "$pkg/root.img" "$root.part"
		cp --sparse=always -- "$pkg/boot.img" "$boot.part"
		unit=$dir/vmlab-agent.service
		cat > "$unit" <<-'EOF'
		[Unit]
		Description=vmlab guest agent (terminals/exec/files over virtio-serial)

		[Service]
		ExecStart=/usr/local/lib/vmlab/vmlab-agent
		Restart=always
		RestartSec=2

		[Install]
		WantedBy=multi-user.target
		EOF
		# The labels of the image's targeted policy: the directory as the
		# rest of /usr/local/lib, the binary as a program a service runs
		# unconfined, the unit and its link as systemd's own.
		lib_t=system_u:object_r:lib_t:s0
		bin_t=system_u:object_r:bin_t:s0
		unit_t=system_u:object_r:systemd_unit_file_t:s0
		# The drop-in that the bootstrap writes on riscv64 (card #1491),
		# for the same reason: on the emulator the first boot rebuilds the
		# hwdb before udevd starts, past the 45 s in which systemd waits
		# for the disks of fstab, and the boot went to emergency mode.
		timeouts=$dir/90-vmlab-device-timeout.conf
		cat > "$timeouts" <<-'EOF'
		# vmlab: this guest runs on an emulated CPU, where udev can take longer
		# than the distro's device timeout to name a disk that is there, and a
		# mount longer than its start timeout.
		[Manager]
		DefaultDeviceTimeoutSec=5min
		DefaultTimeoutStartSec=5min
		EOF
		etc_t=system_u:object_r:etc_t:s0
		# The image's first-boot setup (initial-setup, text mode) runs on
		# every tty in /sys/class/tty, the agent's port ttySAC2 among them:
		# it reads the host's bytes there and writes its menu into the
		# agent's channel (card #1519: an exec or the reboot was never
		# answered). This drop-in runs it on the serial console alone.
		setup=$dir/10-vmlab-agent-port.conf
		cat > "$setup" <<-'EOF'
		# vmlab: the Initial Setup TUI on the serial console only, not on every
		# tty: the second serial port (ttySAC2) is the vmlab agent's channel.
		[Service]
		ExecStart=
		ExecStart=/usr/libexec/initial-setup/initial-setup-text --no-stdout-log --no-multi-tty
		StandardInput=tty
		StandardOutput=tty
		TTYPath=/dev/ttySAC0
		EOF
		# DWC3 can bind while apple_dart is registering, before switch-root
		# (#2741). Set rd.driver.pre in the pinned image's single boot entry.
		export bls_entry=$dir/fedora.conf
		LIBGUESTFS_BACKEND=direct guestfish -a "$root.part" -a "$boot.part" >&2 <<-EOF
		run
		mount /dev/sdb /
		glob download /loader/entries/*.conf "$bls_entry"
		!sed -i '/^options /s/$/ rd.driver.pre=apple_dart/' "\$bls_entry"
		!grep -q '^options .* rd.driver.pre=apple_dart$' "\$bls_entry"
		glob upload "$bls_entry" /loader/entries/*.conf
		umount-all
		mount btrfsvol:/dev/sda/root /
		mkdir-p /usr/local/lib/vmlab
		upload "$agent" /usr/local/lib/vmlab/vmlab-agent
		chmod 0755 /usr/local/lib/vmlab/vmlab-agent
		upload "$unit" /etc/systemd/system/vmlab-agent.service
		chmod 0644 /etc/systemd/system/vmlab-agent.service
		ln-sf /etc/systemd/system/vmlab-agent.service /etc/systemd/system/multi-user.target.wants/vmlab-agent.service
		setxattr security.selinux $lib_t ${#lib_t} /usr/local/lib/vmlab
		setxattr security.selinux $bin_t ${#bin_t} /usr/local/lib/vmlab/vmlab-agent
		setxattr security.selinux $unit_t ${#unit_t} /etc/systemd/system/vmlab-agent.service
		lsetxattr security.selinux $unit_t ${#unit_t} /etc/systemd/system/multi-user.target.wants/vmlab-agent.service
		mkdir-p /etc/systemd/system.conf.d
		upload "$timeouts" /etc/systemd/system.conf.d/90-vmlab-device-timeout.conf
		chmod 0644 /etc/systemd/system.conf.d/90-vmlab-device-timeout.conf
		setxattr security.selinux $etc_t ${#etc_t} /etc/systemd/system.conf.d
		setxattr security.selinux $etc_t ${#etc_t} /etc/systemd/system.conf.d/90-vmlab-device-timeout.conf
		mkdir-p /etc/systemd/system/initial-setup.service.d
		upload "$setup" /etc/systemd/system/initial-setup.service.d/10-vmlab-agent-port.conf
		chmod 0644 /etc/systemd/system/initial-setup.service.d/10-vmlab-agent-port.conf
		setxattr security.selinux $unit_t ${#unit_t} /etc/systemd/system/initial-setup.service.d
		setxattr security.selinux $unit_t ${#unit_t} /etc/systemd/system/initial-setup.service.d/10-vmlab-agent-port.conf
		umount-all
		EOF
		mv -- "$root.part" "$root"
		mv -- "$boot.part" "$boot"
		echo "$agent_sum" > "$dir/root-agent.sum"
	fi
fi

# The ESP: FAT32 in sectors of 4096 bytes with the installer's volume id.
esp=$dir/esp.fat
if [ ! -s "$esp" ]; then
	rm -f -- "$esp.part"
	truncate -s "$esp_bytes" "$esp.part"
	mkfs.fat -F 32 -S "$block" -i "$esp_volume_id" -n EFI "$esp.part" >/dev/null
	mcopy -s -i "$esp.part" "$pkg"/esp/* ::/
	mv -- "$esp.part" "$esp"
fi

# The disk.
boot_blocks=$(( $(stat -c %s "$boot") / block ))
root_blocks=$(( $(stat -c %s "$root") / block + (1 << 30) / block ))
esp_blocks=$((esp_bytes / block))
first=256
disk=$dir/disk.img
rm -f -- "$disk" "$disk.part"
truncate -s $(( (first + esp_blocks + boot_blocks + root_blocks + 256) * block )) "$disk.part"
sfdisk -q --sector-size "$block" "$disk.part" >&2 <<EOF
label: gpt
start=$first, size=$esp_blocks, type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B, uuid=$esp_uuid, name="EFI - FEDOR"
size=$boot_blocks, type=0FC63DAF-8483-4772-8E79-3D69D8477DE4, name="Boot"
size=$root_blocks, type=0FC63DAF-8483-4772-8E79-3D69D8477DE4, name="Root"
EOF
at=$first
dd if="$esp" of="$disk.part" bs="$block" seek="$at" conv=notrunc,sparse status=none
at=$((at + esp_blocks))
dd if="$boot" of="$disk.part" bs="$block" seek="$at" conv=notrunc,sparse status=none
at=$((at + boot_blocks))
dd if="$root" of="$disk.part" bs="$block" seek="$at" conv=notrunc,sparse status=none
mv -- "$disk.part" "$disk"

# Early Linux ftrace initialization can outlast U-Boot's hardware watchdog
# while the secondary vCPUs are still polling in m1n1 (#1604).
fedora_dtb=$dir/fedora.dtb
[ -n "$fedora_dtb" ] && [ "$fedora_dtb" != / ] || exit 1
cp -- "$dtb" "$fedora_dtb"
fdtput "$fedora_dtb" /soc/watchdog@23d2b0000 u-boot,noautostart

# macho <tree> <out>: m1n1, the tree, U-Boot and the two variables.
macho() {
	{
		cat "$m1n1" "$1" "$uboot"
		printf 'chosen.asahi,efi-system-partition=%s\n' "$esp_uuid"
		printf 'chosen.vmlab,agent-uart=%s\n' /soc/serial@235208000
	} > "$2.part"
	mv -- "$2.part" "$2"
}
macho "$fedora_dtb" "$dir/fedora.macho"

if [ -n "$gpu_dtb" ]; then
	[ -f "$gpu_dtb" ] || { echo "asahi-fedora: no tree at $gpu_dtb" >&2; exit 1; }
	gpu_out=$dir/fedora-gpu.dtb
	[ -n "$gpu_out" ] && [ "$gpu_out" != / ] || exit 1
	cp -- "$gpu_dtb" "$gpu_out"
	fdtput "$gpu_out" /soc/watchdog@23d2b0000 u-boot,noautostart
	for node in /soc/gpu@206400000 /soc/dcp@231c00000 /soc/mbox@231c08000 /soc/iommu@23130c000; do
		fdtget "$gpu_out" "$node" reg >/dev/null || { echo "asahi-fedora: the fork's tree has no $node" >&2; exit 1; }
	done
	for node in /soc/dcp@231c00000 /soc/mbox@231c08000 /soc/iommu@23130c000; do
		fdtput -t s "$gpu_out" "$node" status okay
	done
	fdtput -t s "$gpu_out" /aliases dcp /soc/dcp@231c00000
	macho "$gpu_out" "$dir/fedora-gpu.macho"
fi
echo "$dir"
