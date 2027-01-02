//! KVM tests for the in-process virtio-fs device.
//!
//! These boot vmlab's container kernel and initramfs on a machine with one
//! share whose `path` the hypervisor serves itself (no virtiofsd): the
//! guest mounts it, reads and writes files, and a snapshot taken while a
//! file descriptor is open restores with that descriptor still readable.
//! The unit tests in `vmlab-hv-devices::virtio::fs` prove the FUSE ops and
//! the snapshot encoding; these prove the whole device behind the control
//! socket (S1).
//!
//! Every test skips with a printed reason when `/dev/kvm` or the kernel and
//! initramfs assets are missing.

use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use vmlab_hv_devices::virtio::fs::{InProcessFs, InProcessFsConfig};
use vmlab_hv_devices::virtio::pci::VirtioPciDevice;
use vmlab_hv_proto::client::Client;
use vmlab_hv_proto::control::Command as Ctrl;
use vmlab_hv_proto::machine::{Accel, Arch, Boot, FsShare, MachineDescription};
use vmlab_hv_vmm::error::DeviceUnavailable;
use vmlab_hv_vmm::factory::{BuiltPci, PciWiring};
use vmlab_hv_vmm::{DeviceFactory, Vm, builder};

const KERNEL: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../guest/dist/x86_64/vmlinuz"
);
const INITRD: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../guest/dist/x86_64/initramfs.img"
);
const TAG: &str = "scratch";
/// The start of every `/init`: the share at `/mnt`.
const MOUNT_SHARE: &str = "#!/bin/sh\necho VMLAB-FS-BOOT\n/bin/busybox modprobe virtiofs\n\
     /bin/busybox mkdir -p /mnt\n/bin/busybox mount -t virtiofs scratch /mnt\n";
/// How long a boot has to reach the virtio-fs probe.
const BOOT_TIMEOUT: Duration = Duration::from_secs(60);

fn or_skip() -> Option<()> {
    let kvm = Path::new("/dev/kvm").exists();
    let assets = Path::new(KERNEL).is_file() && Path::new(INITRD).is_file();
    if kvm && assets {
        return Some(());
    }
    let why = if kvm {
        "the container kernel or initramfs is missing"
    } else {
        "/dev/kvm is missing"
    };
    eprintln!("skipping: {why}");
    None
}

/// A scratch directory removed on drop.
struct Dir {
    path: PathBuf,
}

impl Dir {
    fn new(prefix: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "hv-virtio-fs-{prefix}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&path).unwrap();
        Dir { path }
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// A factory whose serial is the real 16550A into the machine's log file
/// and whose PCI devices are the real virtio block and in-process fs.
struct TestFactory;

impl DeviceFactory for TestFactory {
    fn serial(
        &self,
        log: vmlab_hv_vmm::serial_log::SerialLog,
        irq: Arc<dyn vmlab_hv_devices::IrqLine>,
    ) -> Result<vmlab_hv_vmm::factory::BuiltSerial, DeviceUnavailable> {
        let dev = Arc::new(Mutex::new(vmlab_hv_devices::serial::Serial::new(
            "serial0",
            vmlab_hv_devices::serial::SerialOut::new(Box::new(log)),
            irq,
        )));
        Ok(vmlab_hv_vmm::factory::BuiltSerial {
            clock: Some(dev.clone()),
            device: dev.clone(),
            snapshot: Some(dev),
        })
    }

    fn virtio_blk(
        &self,
        disk: &vmlab_hv_proto::machine::Disk,
        mem: &vmlab_hv_devices::GuestMemory,
        msi: PciWiring,
    ) -> Result<vmlab_hv_vmm::factory::BuiltBlk, DeviceUnavailable> {
        // A real block device: online snapshots need a writable vmstate
        // disk to land on.
        let image = vmlab_hv_vmm::factory::open_image(disk)?;
        let block = vmlab_hv_devices::virtio::block::Block::new(
            disk.id.clone(),
            Box::new(vmlab_hv_vmm::factory::SharedDisk(image.clone())),
        );
        let pci = Arc::new(Mutex::new(VirtioPciDevice::new(
            disk.id.clone(),
            Box::new(block),
            mem.clone(),
            Some(msi.msi),
            None,
        )));
        Ok(vmlab_hv_vmm::factory::BuiltBlk {
            pci: vmlab_hv_vmm::factory::BuiltPci {
                function: pci,
                snapshot: None,
            },
            disk: image,
        })
    }

    fn virtio_console(
        &self,
        _ports: &[vmlab_hv_proto::machine::SerialPort],
        _mem: &vmlab_hv_devices::GuestMemory,
        _msi: PciWiring,
    ) -> Result<BuiltPci, DeviceUnavailable> {
        Err(DeviceUnavailable::new(
            "virtio-console",
            "no console in this test",
        ))
    }

    fn virtio_net(
        &self,
        nic: &vmlab_hv_proto::machine::Nic,
        _mem: &vmlab_hv_devices::GuestMemory,
        _msi: PciWiring,
    ) -> Result<BuiltPci, DeviceUnavailable> {
        Err(DeviceUnavailable::new(
            "virtio-net",
            format!("no net device in this test (nic {})", nic.mac),
        ))
    }

    fn fs_share(
        &self,
        share: &FsShare,
        mem: &vmlab_hv_devices::GuestMemory,
        msi: PciWiring,
    ) -> Result<BuiltPci, DeviceUnavailable> {
        let id = format!("fs-{}", share.tag);
        let Some(path) = share.path.clone() else {
            return Err(DeviceUnavailable::new(
                "virtio-fs",
                format!("share `{}` is not an in-process path", share.tag),
            ));
        };
        let fs = InProcessFs::with_worker(
            id.clone(),
            InProcessFsConfig {
                tag: share.tag.clone(),
                path,
                read_only: share.read_only,
            },
        )
        .map_err(|e| DeviceUnavailable::new("virtio-fs", format!("share `{}`: {e}", share.tag)))?;
        let pci = Arc::new(Mutex::new(VirtioPciDevice::new(
            id,
            Box::new(fs),
            mem.clone(),
            Some(msi.msi),
            None,
        )));
        Ok(BuiltPci {
            function: pci,
            snapshot: None,
        })
    }
}

/// An `/init` that mounts the share, reads and writes through it, and then
/// holds a file descriptor open across snapshots while a loop keeps reading
/// it to the serial log.
fn read_write_script() -> String {
    // The initramfs ships busybox without applet symlinks, so every tool is
    // called through the busybox binary itself.
    format!(
        "{MOUNT_SHARE}\
         echo MOUNT-OK\n/bin/busybox cat /mnt/hello.txt\n\
         echo written-by-guest > /mnt/guest.txt\necho WRITE-OK\n\
         exec 3</mnt/hello.txt\n\
         while :; do\n\
           if IFS= read -r line <&3; then echo \"FD:$line\"; \
           else exec 3</mnt/hello.txt; echo REOPEN; /bin/busybox sleep 1; fi\n\
         done\n"
    )
}

/// The initramfs with `script` as its `/init`.
fn initrd_with_init_script(dir: &Dir, script: &str) -> PathBuf {
    let overlay = dir.path.join("overlay");
    fs::create_dir_all(&overlay).unwrap();
    let init = overlay.join("init");
    fs::write(&init, script).unwrap();
    let mut perms = fs::metadata(&init).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&init, perms).unwrap();
    let archive = dir.path.join("overlay.cpio");
    let mut child = Command::new("cpio")
        .current_dir(&overlay)
        .args(["-o", "-H", "newc", "--owner", "0:0", "-F"])
        .arg(&archive)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("spawn cpio");
    {
        let mut stdin = child.stdin.take().expect("cpio stdin");
        stdin
            .write_all(b".\n./init\n")
            .expect("feed cpio the file list");
    }
    let status = child.wait().expect("wait for cpio to finish the archive");
    assert!(
        status.success(),
        "cpio failed to build {archive:?}: {status}"
    );
    let combined = dir.path.join("initrd.img");
    append_cpio_archive(Path::new(INITRD), &archive, &combined);
    combined
}

fn append_cpio_archive(base: &Path, archive: &Path, combined: &Path) {
    let mut out = File::create(combined).unwrap();
    let mut base = File::open(base).unwrap();
    let base_length = std::io::copy(&mut base, &mut out).unwrap();
    // Raw newc headers stay four-byte aligned across compressed members.
    let padding = (4 - base_length % 4) % 4;
    out.write_all(&[0; 3][..padding as usize]).unwrap();
    let mut extra = File::open(archive).unwrap();
    std::io::copy(&mut extra, &mut out).unwrap();
    out.flush().unwrap();
}

#[test]
fn appended_cpio_is_aligned_after_every_compressed_image_length() {
    let dir = Dir::new("alignment");
    let archive = Command::new("cpio")
        .args(["-o", "-H", "newc", "--quiet"])
        .stdin(Stdio::null())
        .output()
        .expect("build an empty cpio archive");
    assert!(archive.status.success());
    assert!(archive.stdout.starts_with(b"070701"));
    let archive_path = dir.path.join("extra.cpio");
    fs::write(&archive_path, &archive.stdout).unwrap();
    let base = dir.path.join("base");
    let combined = dir.path.join("combined");
    for length in 1usize..=8 {
        fs::write(&base, vec![0x55; length]).unwrap();
        append_cpio_archive(&base, &archive_path, &combined);
        let bytes = fs::read(&combined).unwrap();
        let offset = length.next_multiple_of(4);
        assert_eq!(&bytes[..length], vec![0x55; length]);
        assert!(bytes[length..offset].iter().all(|byte| *byte == 0));
        assert_eq!(&bytes[offset..], archive.stdout);
    }
}

/// One machine description with a single in-process share on `path`.
fn machine(dir: &Dir, share: &Path, initrd: &Path) -> MachineDescription {
    MachineDescription {
        virtual_display: None,
        window_display: None,
        fw_cfg: vec![],
        exit_on_reset: false,
        ksm: false,
        vfio: vec![],
        machine: Default::default(),
        cpu: Default::default(),
        gic: None,
        dcp_callbacks: Vec::new(),
        cpu_model: None,
        invtsc: false,
        tsc_khz: None,
        vmware_cpuid_freq: false,
        msr_policy: Default::default(),
        applesmc: None,
        usb_keyboard: false,
        smbios_type2: false,
        pit_ticks: Default::default(),
        floppy: None,
        balloon: None,
        apple_dcp_endpoints: Vec::new(),
        apple_typec_host: None,
        apple_usb2_phy_gate: false,
        apple_usb2_repeater_gate: false,
        apple_pmp_clpc_name: None,
        apple_dcp_interface: None,
        apple_sep_state: None,
        apple_sep_session: None,
        template_stores: Vec::new(),
        guest_files: None,
        serial_log_port: Default::default(),
        hyperv: vec![],
        display: None,
        tablet: None,
        usb: None,
        tpm: None,
        console_pci: None,
        ahci_pci: None,
        name: "virtio-fs-test".into(),
        arch: Arch::X86_64,
        accel: Accel::Kvm,
        vcpus: 1,
        memory_mib: 256,
        boot: Boot::Kernel {
            kernel: KERNEL.into(),
            initrd: Some(initrd.to_path_buf()),
            // Loud enough for the virtio-fs probe to reach the log.
            cmdline: "console=ttyS0 loglevel=7 panic=-1 reboot=t".into(),
            dtb: None,
        },
        disks: vec![vmlab_hv_proto::machine::Disk {
            channel: None,
            unit: None,
            id: "vmstate".into(),
            path: Some(dir.path.join("vmstate.qcow2")),
            format: vmlab_hv_proto::machine::DiskFormat::Qcow2,
            read_only: false,
            vmstate: true,
            synced_by_maker: false,
            bus: vmlab_hv_proto::machine::DiskBus::Virtio,
            cdrom: false,
            port: None,
            pci: None,
        }],
        nics: vec![],
        serial_log: dir.path.join("serial.log"),
        ports: vec![],
        shares: vec![FsShare {
            pci: None,
            tag: TAG.into(),
            socket: None,
            path: Some(share.to_path_buf()),
            read_only: false,
        }],
        audio: None,
        rtc_base: None,
    }
}

/// Poll the serial log until it contains `needle` beyond `min_len` bytes,
/// then return it.
fn wait_for_serial_after(log: &Path, needle: &str, min_len: usize) -> String {
    let deadline = Instant::now() + BOOT_TIMEOUT;
    loop {
        let text = fs::read_to_string(log).unwrap_or_default();
        if text.len() > min_len && text[min_len..].contains(needle) {
            return text;
        }
        assert!(
            Instant::now() < deadline,
            "serial log never contained {needle:?} past byte {min_len}; log so far:\n{text}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn wait_for_serial(log: &Path, needle: &str) -> String {
    wait_for_serial_after(log, needle, 0)
}

/// Stop a machine at the end of a test and hand back nothing.
fn teardown(vm: Vm) {
    vm.handle().quit();
    vm.wait();
}

/// Boot the container guest with one in-process share prepared at `share`.
fn boot(dir: &Dir, share: &Path, script: &str, memory_mib: u64) -> (Vm, PathBuf) {
    vmlab_disk::ops::create_qcow2(&dir.path.join("vmstate.qcow2"), 64 << 20, None, None).unwrap();
    let initrd = initrd_with_init_script(dir, script);
    let factory = TestFactory;
    let mut description = machine(dir, share, &initrd);
    description.memory_mib = memory_mib;
    let vm = match builder::build(&description, &factory, false) {
        Ok(vm) => vm,
        Err(e) => panic!("build the machine: {e}"),
    };
    (vm, description.serial_log)
}

#[test]
#[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
fn guest_mounts_reads_and_writes_the_share() {
    let Some(()) = or_skip() else {
        return;
    };
    let _permit = vmlab_hv_tests::process::VmPermit::acquire().unwrap();
    let dir = Dir::new("rw");
    let share = dir.path.join("share");
    fs::create_dir(&share).unwrap();
    fs::write(share.join("hello.txt"), b"from the host share\n").unwrap();

    let (vm, log) = boot(&dir, &share, &read_write_script(), 256);

    // Mount, read and write: the guest's virtio-fs driver drives the
    // in-process device end to end.
    let text = wait_for_serial(&log, "WRITE-OK");
    assert!(
        text.contains("MOUNT-OK"),
        "the share must mount; log:\n{text}"
    );
    assert!(
        text.contains("from the host share"),
        "the guest must read the shared file; log:\n{text}"
    );
    // The guest's write reached the host directory through the device.
    let written = fs::read_to_string(share.join("guest.txt")).unwrap_or_default();
    assert_eq!(written.trim(), "written-by-guest");
    teardown(vm);
}

#[test]
#[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
fn snapshot_with_an_open_file_restores_readable() {
    let Some(()) = or_skip() else {
        return;
    };
    let _permit = vmlab_hv_tests::process::VmPermit::acquire().unwrap();
    let dir = Dir::new("snap");
    let share = dir.path.join("share");
    fs::create_dir(&share).unwrap();
    fs::write(share.join("hello.txt"), b"open across snapshots\n").unwrap();

    let (vm, log) = boot(&dir, &share, &read_write_script(), 256);
    // The guest holds the file open on fd 3 and keeps reading it; the first
    // FD line proves the loop is live before anything is saved.
    let before = wait_for_serial(&log, "FD:open across snapshots");
    assert!(
        before.contains("REOPEN"),
        "the read loop must cycle before the snapshot; log:\n{before}"
    );

    // The whole flow rides the control socket: save with the descriptor
    // open, then restore the same machine and resume.
    let control = dir.path.join("control.sock");
    vmlab_hv_vmm::control::serve(&control, &vm.handle()).expect("serve control");
    let mut client = Client::connect(&control).expect("connect control");
    for command in [
        Ctrl::SnapshotSave {
            name: "open-file".into(),
        },
        Ctrl::Pause,
        Ctrl::SnapshotLoad {
            name: "open-file".into(),
        },
        Ctrl::Resume,
    ] {
        let outcome = client.call(command).expect("control call");
        assert!(
            matches!(outcome, vmlab_hv_proto::control::Outcome::Ok { .. }),
            "control command failed: {outcome:?}"
        );
    }

    // After the restore the device's session was rebuilt by re-walking the
    // share, and the guest's open descriptor still reads.
    let after = wait_for_serial_after(&log, "FD:open across snapshots", before.len());
    assert!(
        after[before.len()..].contains("FD:open across snapshots"),
        "the open descriptor must keep reading after restore; new log:\n{}",
        &after[before.len()..]
    );
    // The host file is still itself, through the restored session.
    assert_eq!(
        fs::read_to_string(share.join("hello.txt")).unwrap(),
        "open across snapshots\n"
    );
    drop(client);
    teardown(vm);
}

/// What the guest sees of the file and of its second link: both lengths, both
/// inode numbers and both contents, about five times a second. The descriptor
/// 4 was read to the end before the first change and is read on from there.
const WATCH_HOST_CHANGES: &str = "exec 4</mnt/file\n/bin/busybox cat <&4 >/dev/null\n\
     while :; do\n\
       set -- $(/bin/busybox stat -c '%s %i' /mnt/file) $(/bin/busybox stat -c '%s %i' /mnt/twin)\n\
       [ \"$2\" = \"$4\" ] && node=one-node || node=two-nodes\n\
       echo \"SEEN $1 $3 $node $(/bin/busybox cat /mnt/file) $(/bin/busybox cat /mnt/twin).\"\n\
       more=$(/bin/busybox cat <&4); [ -z \"$more\" ] || echo \"MORE $more.\"\n\
       /bin/busybox usleep 200000\n\
     done\n";

#[test]
#[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
fn guest_sees_the_host_change_a_file_it_knows() {
    let Some(()) = or_skip() else {
        return;
    };
    let _permit = vmlab_hv_tests::process::VmPermit::acquire().unwrap();
    let dir = Dir::new("change");
    let share = dir.path.join("share");
    fs::create_dir(&share).unwrap();
    let file = share.join("file");
    fs::write(&file, "first").unwrap();
    fs::hard_link(&file, share.join("twin")).unwrap();

    let script = format!("{MOUNT_SHARE}{WATCH_HOST_CHANGES}");
    let (vm, log) = boot(&dir, &share, &script, 256);
    let seen = |text: &str| {
        let len = text.len();
        format!("SEEN {len} {len} one-node {text} {text}.")
    };
    let mut before = wait_for_serial(&log, &seen("first")).len();

    // Longer, longer again through the other link, shorter, and other bytes
    // at the same length.
    for (name, content) in [
        ("file", "first-and-more"),
        ("twin", "first-and-more-through-the-link"),
        ("file", "less"),
        ("file", "LESS"),
    ] {
        fs::write(share.join(name), content).unwrap();
        let changed = Instant::now();
        let text = wait_for_serial_after(&log, &seen(content), before);
        let took = changed.elapsed();
        eprintln!("the guest saw {content:?} after {took:?}");
        // One second of cached attributes, and room for a busy host.
        assert!(took < Duration::from_secs(10), "{content:?} took {took:?}");
        before = text.len();
    }
    // The descriptor that stood at the old end read what was added.
    let text = fs::read_to_string(&log).unwrap();
    for more in ["MORE -and-more.", "MORE -through-the-link."] {
        assert!(text.contains(more), "no {more:?}; log:\n{text}");
    }
    teardown(vm);
}

/// Times in hundredths of a second, three rounds: 512 MiB written (with the
/// fsync) and read in blocks of 1 MiB and 4 KiB, a repeat read of what the
/// guest has cached, and 500 files of 4 KiB written, read and listed.
const MEASURE: &str = "/bin/busybox mkdir -p /proc\n/bin/busybox mount -t proc proc /proc\n\
     /bin/busybox mkdir -p /dev\n/bin/busybox mount -t devtmpfs dev /dev\n\
     now() { read -r t _ </proc/uptime; t=$((${t%.*} * 100 + 1${t#*.} - 100)); }\n\
     timed() { what=$1; shift; now; start=$t; \"$@\" >/dev/null 2>&1; now; \
       echo \"TIME $what $((t - start))\"; }\n\
     cold() { /bin/busybox sync; echo 3 >/proc/sys/vm/drop_caches; }\n\
     small_write() { i=0; while [ $i -lt 500 ]; do \
       echo \"$block\" >/mnt/small/$i; i=$((i + 1)); done; /bin/busybox sync; }\n\
     small_read() { /bin/busybox cat /mnt/small/*; }\n\
     block=$(/bin/busybox head -c 4095 /dev/zero | /bin/busybox tr '\\000' x)\n\
     for round in 1 2 3; do\n\
       for bs in 1M:512 4k:131072; do\n\
         timed write-${bs%:*} /bin/busybox dd if=/dev/zero of=/mnt/big bs=${bs%:*} \
           count=${bs#*:} conv=fsync\n\
         cold\n\
         timed read-${bs%:*} /bin/busybox dd if=/mnt/big of=/dev/null bs=${bs%:*}\n\
         timed reread-${bs%:*} /bin/busybox dd if=/mnt/big of=/dev/null bs=${bs%:*}\n\
         /bin/busybox rm /mnt/big\n\
       done\n\
       /bin/busybox mkdir /mnt/small\n\
       timed small-write small_write\n\
       cold\n\
       timed small-read small_read\n\
       cold\n\
       timed small-list /bin/busybox ls -l /mnt/small\n\
       /bin/busybox rm -r /mnt/small\n\
     done\n\
     echo MEASURED\nwhile :; do /bin/busybox sleep 60; done\n";

/// Prints the times of [`MEASURE`]. Run it in a release build, with `TMPDIR`
/// on the file system to measure.
#[test]
#[ignore = "a measurement, not a check"]
fn measure_large_and_small_files() {
    let Some(()) = or_skip() else {
        return;
    };
    let _permit = vmlab_hv_tests::process::VmPermit::acquire().unwrap();
    let dir = Dir::new("measure");
    let share = dir.path.join("share");
    fs::create_dir(&share).unwrap();
    let (vm, log) = boot(&dir, &share, &format!("{MOUNT_SHARE}{MEASURE}"), 2048);
    let deadline = Instant::now() + Duration::from_secs(200);
    while !fs::read_to_string(&log).unwrap().contains("MEASURED") {
        assert!(Instant::now() < deadline, "the measurement did not end");
        std::thread::sleep(Duration::from_secs(1));
    }
    for line in fs::read_to_string(&log).unwrap().lines() {
        if let Some(line) = line.strip_prefix("TIME ") {
            println!("{line}");
        }
    }
    teardown(vm);
}
