//! S1 on the emulated aarch64 `virt` machine (phase 3d, card C14): the
//! aarch64 container guest asset boots on the emulator to cinit `idle` and
//! agent ready, an online snapshot of the running guest is taken over the
//! control socket, the guest changes, the snapshot is loaded, and the agent
//! answers after it with the state of the save. A guest reset in place
//! follows, and the agent answers after that too.
//!
//! The test needs the aarch64 guest asset (`guest/build-asset.sh aarch64`,
//! or `VMLAB_HV_TEST_GUEST_DIST_AARCH64`) and a rootfs; it skips with a
//! printed reason without them. It needs no KVM.

use std::time::{Duration, Instant};

use vmlab_cinit_proto::CtlEvent;
use vmlab_hv_proto::control::{Command as Ctrl, Event, Outcome, RunState};
use vmlab_hv_tests::agent::AgentClient;
use vmlab_hv_tests::ctl::CtlClient;
use vmlab_hv_tests::{MachineSpec, probe_assets_aarch64};

const BUSYBOX: &str = "/.vmlab/busybox";

/// A boot on the emulator, to agent ready.
const BOOT: Duration = Duration::from_secs(600);

fn ok(outcome: Outcome) {
    assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
}

fn exec(guest: &vmlab_hv_tests::Guest, agent: &mut AgentClient, script: &str) -> Vec<u8> {
    let output = agent
        .exec(&[BUSYBOX, "sh", "-c", script], Duration::from_secs(120))
        .unwrap_or_else(|e| panic!("{script}: {e}\n{}", guest.diagnostics("exec")));
    assert_eq!(
        output.exit_code,
        0,
        "{script}: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the aarch64 guest asset and a rootfs"
)]
fn an_emulated_aarch64_guest_answers_after_a_snapshot_load_and_a_reset() {
    let assets = probe_assets_aarch64();
    if let Some(reason) = assets.skip_reason() {
        eprintln!("skipping S1 aarch64: {reason}");
        return;
    }
    let mut spec = MachineSpec::idle("s1-aarch64-snapshot");
    spec.aarch64 = true;
    let started = Instant::now();
    let mut guest = vmlab_hv_tests::launch(&spec, &assets);
    let container = spec.container_spec();
    let mut ctl =
        CtlClient::connect(&guest.ctl_sock, Duration::from_secs(60)).expect("connect the ctl port");
    ctl.send_spec(&container).expect("send spec");
    ctl.wait_event(
        &container,
        BOOT,
        |e| matches!(e, CtlEvent::Idle),
        |_| {},
        || guest.diagnostics("waiting for cinit idle"),
    );
    let mut agent = AgentClient::connect(&guest.agent_sock, BOOT).expect("agent handshake");
    eprintln!(
        "aarch64 agent ready in {:.1} s: {} on {}",
        started.elapsed().as_secs_f64(),
        agent.info().agent_version,
        agent.info().os
    );
    assert_eq!(exec(&guest, &mut agent, "uname -m"), b"aarch64\n");
    exec(&guest, &mut agent, "echo saved > /marker; sync");

    ok(guest
        .control
        .call(Ctrl::SnapshotSave {
            name: "saved".into(),
        })
        .unwrap());
    exec(&guest, &mut agent, "echo changed > /marker; sync");
    assert_eq!(exec(&guest, &mut agent, "cat /marker"), b"changed\n");
    let loaded = Instant::now();
    ok(guest
        .control
        .call(Ctrl::SnapshotLoad {
            name: "saved".into(),
        })
        .unwrap());
    assert_eq!(
        guest.control.call(Ctrl::Status).unwrap(),
        Outcome::Ok {
            status: Some(RunState::Running)
        }
    );
    drop(agent);
    let mut agent = AgentClient::connect(&guest.agent_sock, BOOT).expect("agent after the load");
    assert_eq!(exec(&guest, &mut agent, "cat /marker"), b"saved\n");
    eprintln!(
        "the agent answered {:.1} s after the load",
        loaded.elapsed().as_secs_f64()
    );

    // A reset in place: the guest boots again in the same process, and the
    // agent answers on the same socket.
    guest.control.take_events();
    let _ = agent.exec(
        &[BUSYBOX, "sh", "-c", "echo b > /proc/sysrq-trigger"],
        Duration::from_secs(5),
    );
    drop(agent);
    let deadline = Instant::now() + BOOT;
    while !guest.control.take_events().contains(&Event::Reset) {
        assert!(
            Instant::now() < deadline,
            "no reset: {}",
            guest.diagnostics("reset")
        );
        guest.control.call(Ctrl::Status).unwrap();
        std::thread::sleep(Duration::from_millis(100));
    }
    drop(ctl);
    let mut ctl =
        CtlClient::connect(&guest.ctl_sock, Duration::from_secs(60)).expect("ctl after the reset");
    ctl.send_spec(&container).expect("send spec");
    ctl.wait_event(
        &container,
        BOOT,
        |e| matches!(e, CtlEvent::Idle),
        |_| {},
        || guest.diagnostics("waiting for cinit idle after the reset"),
    );
    let mut agent = AgentClient::connect(&guest.agent_sock, BOOT).expect("agent after the reset");
    assert_eq!(exec(&guest, &mut agent, "uname -m"), b"aarch64\n");
    guest.quit_and_exit_zero();
}

/// A share of the emulated `virt` machine (#1227): the in-process virtio-fs
/// device serves a host directory, and the aarch64 guest mounts it, reads a
/// host file, writes one the host then reads, and runs a program from it.
/// The program's pages reach guest RAM as the device's replies to
/// `FUSE_READ`, host writes that the emulator must see before it runs them.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the aarch64 guest asset and a rootfs"
)]
fn an_emulated_aarch64_guest_mounts_a_share_and_runs_a_program_from_it() {
    let assets = probe_assets_aarch64();
    if let Some(reason) = assets.skip_reason() {
        eprintln!("skipping S1 aarch64 share: {reason}");
        return;
    }
    let host = tempfile::tempdir().unwrap();
    std::fs::write(host.path().join("hello.txt"), b"from the host share\n").unwrap();
    let mut spec = MachineSpec::idle("s1-aarch64-share");
    spec.aarch64 = true;
    spec.shares.push(vmlab_hv_proto::machine::FsShare {
        pci: None,
        tag: "work".into(),
        socket: None,
        path: Some(host.path().to_path_buf()),
        read_only: false,
    });
    let mut guest = vmlab_hv_tests::launch(&spec, &assets);
    let container = spec.container_spec();
    let mut ctl =
        CtlClient::connect(&guest.ctl_sock, Duration::from_secs(60)).expect("connect the ctl port");
    ctl.send_spec(&container).expect("send spec");
    ctl.wait_event(
        &container,
        BOOT,
        |e| matches!(e, CtlEvent::Idle),
        |_| {},
        || guest.diagnostics("waiting for cinit idle"),
    );
    let mut agent = AgentClient::connect(&guest.agent_sock, BOOT).expect("agent handshake");
    exec(
        &guest,
        &mut agent,
        &format!(
            "{BUSYBOX} mkdir -p /mnt/work && {BUSYBOX} mount -t virtiofs work /mnt/work || \
             {{ {BUSYBOX} dmesg | {BUSYBOX} grep -i -E \"pci|virtio|bar|fs\"; {BUSYBOX} grep . \
             /sys/bus/pci/devices/*/device /sys/bus/virtio/devices/*/device; exit 1; }}"
        ),
    );
    assert_eq!(
        exec(
            &guest,
            &mut agent,
            &format!("{BUSYBOX} cat /mnt/work/hello.txt")
        ),
        b"from the host share\n"
    );
    exec(
        &guest,
        &mut agent,
        &format!("echo written-by-guest > /mnt/work/guest.txt && {BUSYBOX} sync"),
    );
    assert_eq!(
        std::fs::read_to_string(host.path().join("guest.txt")).unwrap(),
        "written-by-guest\n"
    );
    // A program copied onto the share, dropped from the guest's page cache
    // and run from it: every page of its code is read through the device.
    exec(
        &guest,
        &mut agent,
        &format!(
            "{BUSYBOX} cp {BUSYBOX} /mnt/work/busybox && {BUSYBOX} sync && \
             echo 3 > /proc/sys/vm/drop_caches"
        ),
    );
    assert!(host.path().join("busybox").is_file());
    assert_eq!(
        exec(
            &guest,
            &mut agent,
            "/mnt/work/busybox echo ran-from-the-share"
        ),
        b"ran-from-the-share\n"
    );
    exec(&guest, &mut agent, &format!("{BUSYBOX} umount /mnt/work"));
    guest.quit_and_exit_zero();
}

fn zz_debug(aarch64: bool) {
    let mut assets = probe_assets_aarch64();
    if !aarch64 {
        let d = std::path::PathBuf::from("/home/vmlab/src/stc/co/fix_group-8bcfe5dd-1/guest/dist/x86_64");
        assets.kernel = d.join("vmlinuz");
        assets.initrd = d.join("initramfs.img");
    }
    let mut spec = MachineSpec::idle(if aarch64 { "dbg-a" } else { "dbg-x" });
    spec.aarch64 = aarch64;
    let mut guest = vmlab_hv_tests::launch(&spec, &assets);
    let container = spec.container_spec();
    let mut ctl =
        CtlClient::connect(&guest.ctl_sock, Duration::from_secs(60)).expect("connect the ctl port");
    ctl.send_spec(&container).expect("send spec");
    ctl.wait_event(&container, BOOT, |e| matches!(e, CtlEvent::Idle), |_| {}, || guest.diagnostics("idle"));
    let mut agent = AgentClient::connect(&guest.agent_sock, BOOT).expect("agent handshake");
    let b = BUSYBOX;
    let prep = format!("{b} mkdir -p /zz && {b} cp {b} /zz/foreign && printf '\\064\\022' | {b} dd of=/zz/foreign bs=1 seek=18 conv=notrunc && {b} ln -sf foreign /zz/uname && echo 1 > /proc/sys/kernel/print-fatal-signals; {b} od -A d -t x1 -N 20 /zz/foreign");
    for script in [
        prep.as_str(),
        "/.vmlab/busybox ls -la /.vmlab/bin | /.vmlab/busybox head -n 8; /.vmlab/busybox ls -la /.vmlab/bin/uname",
        "PATH=/zz:/.vmlab/bin uname -m; echo rc=$?",
        "PATH=/zz:/.vmlab/bin uname -m",
        "PATH=/zz:/nonexist uname -m; echo rc=$?",
        "/.vmlab/busybox mkdir -p /zz2; /.vmlab/busybox ln -sf /.vmlab/busybox /zz2/uname; PATH=/zz:/zz2 uname -m; echo rc=$?",
        "PATH=/zz:/zz2 exec uname -m",
        "/.vmlab/busybox dmesg | /.vmlab/busybox tail -n 40",
    ] {
        let out = agent.exec(&[b, "sh", "-c", script], Duration::from_secs(120)).unwrap();
        eprintln!(
            "DBG[{aarch64}] {script:?} => {}\nstdout: {}\nstderr: {}",
            out.exit_code,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    guest.quit_and_exit_zero();
}

#[test]
fn zz_debug_1515_a() {
    zz_debug(true)
}

#[test]
fn zz_debug_1515_x() {
    zz_debug(false)
}
