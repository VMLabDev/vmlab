//! S1: the window device of the apps console (version 2 of the VMLABDSP
//! layout), with a Linux guest as the capture helper. Each window's frames
//! reach a display client on a surface of its own; every wrong field of L5 is
//! refused; a reset and a restore end every window under a new host epoch.
//!
//! The test waits on no clock of its own: each step waits for the message
//! that the step causes. The agent client's calls take a bound, which is a
//! guard against a hang only.

use std::collections::BTreeMap;
use std::fs::File;
use std::os::fd::OwnedFd;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::{Value, json};
use vmlab_hv_display::{Capabilities, Client as DisplayClient, Message, Rect};
use vmlab_hv_proto::{
    client::Client,
    control::{Command as Ctrl, Outcome},
};
use vmlab_hv_tests::{agent::AgentClient, process::ManagedChild};

const GUARD: Duration = Duration::from_secs(600);
const A: u64 = 0x1_0000_0001;
const B: u64 = 0x1_0000_0002;
const C: u64 = 0x1_0000_0003;
const D: u64 = 0x1_0000_0004;
const MIB: u64 = 1 << 20;

fn helper(agent: &mut AgentClient, request: Value) -> Value {
    let output = agent
        .exec(
            &[
                "python3",
                "-c",
                include_str!("guest_window_display.py"),
                &request.to_string(),
            ],
            GUARD,
        )
        .unwrap();
    assert_eq!(
        output.exit_code,
        0,
        "{request}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn publish(agent: &mut AgentClient, slot: u32, window: u64, size: (u32, u32), fill: u8) -> Value {
    helper(
        agent,
        json!({"op":"publish", "slot":slot, "window":window, "width":size.0, "height":size.1, "fill":fill,
               "extents":[[(64 + 4 * slot as u64) * MIB, MIB], [(65 + 4 * slot as u64) * MIB, MIB]]}),
    )
}

#[derive(Debug, PartialEq, Eq)]
enum Seen {
    Configure {
        window: u64,
        surface: u64,
        width: u32,
        height: u32,
    },
    Frame {
        window: u64,
        damage: Vec<Rect>,
        fill: u8,
        uniform: bool,
    },
    Gone(u64),
}

/// The display client's side: window surfaces with their descriptors. The
/// console's frames are released as they come.
struct Viewer {
    client: DisplayClient,
    surfaces: BTreeMap<u64, (u64, u32, u32, Vec<OwnedFd>)>,
}

impl Viewer {
    fn next(&mut self) -> Seen {
        loop {
            let packet = self.client.receive().unwrap();
            match packet.message {
                Message::WindowConfigure {
                    window,
                    surface_id,
                    width,
                    height,
                    stride,
                    ..
                } => {
                    self.surfaces
                        .insert(surface_id, (window, stride, height, packet.fds));
                    return Seen::Configure {
                        window,
                        surface: surface_id,
                        width,
                        height,
                    };
                }
                Message::FrameReady {
                    surface_id,
                    buffer,
                    seq,
                    damage,
                    ..
                } => {
                    let Some((window, stride, height, fds)) = self.surfaces.get(&surface_id) else {
                        // The console's surface.
                        self.client.release(surface_id, buffer, seq).unwrap();
                        continue;
                    };
                    let mut pixels = vec![0; (*stride * *height) as usize];
                    File::from(fds[buffer as usize].try_clone().unwrap())
                        .read_exact_at(&mut pixels, 0)
                        .unwrap();
                    let seen = Seen::Frame {
                        window: *window,
                        damage,
                        fill: pixels[0],
                        uniform: pixels.iter().all(|p| *p == pixels[0]),
                    };
                    self.client.release(surface_id, buffer, seq).unwrap();
                    return seen;
                }
                Message::WindowGone { window } => return Seen::Gone(window),
                _ => {}
            }
        }
    }

    fn subscribe(&self, window: u64) {
        self.client
            .send(&Message::WindowSubscribe { window })
            .unwrap();
    }
}

fn full(width: u32, height: u32) -> Vec<Rect> {
    vec![Rect {
        x: 0,
        y: 0,
        width,
        height,
    }]
}

fn frame(fill: u8, damage: Vec<Rect>, window: u64) -> Seen {
    Seen::Frame {
        window,
        damage,
        fill,
        uniform: true,
    }
}

/// A machine of the S1 tests: the Linux template on OVMF, a virtio-vga
/// display and the agent's port, with `devices` added to its description.
/// Runs `body` with the machine's directory and its control client, prints
/// the logs when it fails, and stops the process. Skips where the host has
/// no KVM or no template.
fn with_machine(name: &str, devices: Value, body: impl FnOnce(&Path, &mut Client)) {
    let Some(template) = std::env::var_os("VMLAB_HV_TEST_VDISPLAY_DISK") else {
        eprintln!(
            "SKIP {name}: set VMLAB_HV_TEST_VDISPLAY_DISK to a Linux template with Python 3, libatomic and vmlab-agent"
        );
        return;
    };
    if !Path::new("/dev/kvm").exists() {
        eprintln!("SKIP {name}: /dev/kvm missing");
        return;
    }
    let dir = tempfile::Builder::new()
        .prefix("wd-")
        .tempdir_in("/tmp")
        .unwrap();
    let path = dir.path();
    // OVMF_CODE_4M.fd and OVMF_VARS_4M.fd: vmlab's shipped firmware, or a
    // directory that names the host's under those names.
    let firmware = std::env::var_os("VMLAB_HV_TEST_FIRMWARE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap())
                .join(".local/share/vmlab/guest/firmware/x86_64")
        });
    let disk = path.join("disk.qcow2");
    vmlab_disk::ops::create_linked_clone(&PathBuf::from(template), &disk).unwrap();
    let vars = path.join("vars.fd");
    std::fs::copy(firmware.join("OVMF_VARS_4M.fd"), &vars).unwrap();
    let mut machine = json!({
        "name":name, "machine":"q35", "arch":"x86_64", "accel":"kvm", "vcpus":2, "memory_mib":2048,
        "boot":{"kind":"firmware", "firmware":"ovmf", "code":firmware.join("OVMF_CODE_4M.fd"), "vars":vars},
        "console_pci":{"bus":0,"device":1,"function":0},
        "display":{"device":"virtio-vga", "pci":{"bus":0,"device":3,"function":0}},
        "disks":[{"id":"root", "path":disk, "format":"qcow2", "read_only":false, "vmstate":true, "pci":{"bus":0,"device":2,"function":0}}],
        "nics":[], "serial_log":path.join("serial.log"),
        "ports":[{"name":"vmlab.agent.0", "socket":path.join("agent.sock")}]
    });
    for (key, value) in devices.as_object().unwrap() {
        machine[key] = value.clone();
    }
    std::fs::write(
        path.join("machine.json"),
        serde_json::to_vec(&machine).unwrap(),
    )
    .unwrap();
    let mut child = ManagedChild::spawn(Command::new("systemd-run")
        .args(["--user", "--scope", "-q", "-p", "MemoryMax=24G", "-p", "MemorySwapMax=0", "--"])
        .args(["sh", "-c", "export XDG_RUNTIME_DIR=\"$1\" XDG_STATE_HOME=\"$1\" VMLAB_SKIP_UPDATES=1; exec \"$2\" --machine \"$3\" --control \"$4\"", "sh"])
        .arg(path).arg(env!("CARGO_BIN_EXE_vmlab-hv"))
        .arg(path.join("machine.json"))
        .arg(path.join("control.sock"))
        .stdout(Stdio::null()).stderr(File::create(path.join("hv.log")).unwrap())).unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut control = loop {
            if let Ok(client) = Client::connect(path.join("control.sock")) {
                break client;
            }
            assert!(
                child.try_wait().unwrap().is_none(),
                "launch failed: {}",
                std::fs::read_to_string(path.join("hv.log")).unwrap()
            );
            std::thread::park_timeout(Duration::from_millis(20));
        };
        body(path, &mut control);
        assert!(matches!(
            control.call(Ctrl::Quit).unwrap(),
            Outcome::Ok { .. }
        ));
    }));
    if result.is_err() {
        eprintln!(
            "hypervisor: {}\nserial: {}",
            std::fs::read_to_string(path.join("hv.log")).unwrap_or_default(),
            std::fs::read_to_string(path.join("serial.log")).unwrap_or_default()
        );
    }
    let _ = child.kill();
    let _ = child.wait();
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}

#[test]
#[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and a Linux guest asset")]
fn linux_helper_window_slots_refusals_reset_and_restore() {
    with_machine(
        "window-display-s1",
        json!({"window_display":{"pci":{"bus":0,"device":5,"function":0}, "slots":2}}),
        |path, control| {
            let mut agent = AgentClient::connect(&path.join("agent.sock"), GUARD).unwrap();
            let header = helper(&mut agent, json!({"op":"header"}));
            println!("guest sees: {header}");
            assert_eq!(header["version"], 2);
            assert_eq!(header["features"], 2);
            assert_eq!(header["slots"], 2);
            assert_eq!(header["monitor_buffers"], 0);
            assert_eq!(header["max"], json!([3840, 2160]));
            assert_eq!(header["size"], 256 * MIB);
            assert_eq!(header["host_epoch"], 1);
            assert_eq!(header["states"], json!([0, 0]));
            let heap = header["heap"].as_u64().unwrap();
            let heap_size = header["heap_size"].as_u64().unwrap();
            assert_eq!(heap % 4096, 0);
            assert_eq!(heap + heap_size, 256 * MIB);

            let mut viewer = Viewer {
                client: DisplayClient::connect(
                    path.join("display.sock"),
                    Capabilities(Capabilities::FRAMES | Capabilities::WINDOWS),
                )
                .unwrap(),
                surfaces: BTreeMap::new(),
            };
            assert!(viewer.client.capabilities.has(Capabilities::WINDOWS));
            for window in [A, B, C, D] {
                viewer.subscribe(window);
            }

            // A slot claimed, its first frame, then damage.
            helper(
                &mut agent,
                json!({"op":"publish", "slot":0, "window":A, "width":64, "height":32, "fill":0x11,
                       "extents":[[0, MIB], [MIB, MIB]]}),
            );
            let Seen::Configure {
                window: A,
                surface: first,
                width: 64,
                height: 32,
            } = viewer.next()
            else {
                panic!("expected the configure of window A")
            };
            assert_eq!(viewer.next(), frame(0x11, full(64, 32), A));
            let damage = Rect {
                x: 8,
                y: 4,
                width: 16,
                height: 8,
            };
            helper(
                &mut agent,
                json!({"op":"publish", "slot":0, "window":A, "width":64, "height":32, "fill":0x12,
                       "damage":[8, 4, 16, 8]}),
            );
            assert_eq!(viewer.next(), frame(0x12, vec![damage], A));

            // A size change with new extents: a new surface of the same window.
            helper(
                &mut agent,
                json!({"op":"publish", "slot":0, "window":A, "width":1920, "height":1080, "fill":0x13,
                       "extents":[[2 * MIB, 8 * MIB], [10 * MIB, 8 * MIB]]}),
            );
            let Seen::Configure {
                window: A,
                surface: resized,
                width: 1920,
                height: 1080,
            } = viewer.next()
            else {
                panic!("expected a new configure of window A")
            };
            assert_ne!(first, resized);
            assert_eq!(viewer.next(), frame(0x13, full(1920, 1080), A));

            // The second slot is a second surface.
            helper(
                &mut agent,
                json!({"op":"publish", "slot":1, "window":B, "width":32, "height":16, "fill":0x21,
                       "extents":[[32 * MIB, MIB], [33 * MIB, MIB]]}),
            );
            assert!(matches!(
                viewer.next(),
                Seen::Configure {
                    window: B,
                    width: 32,
                    height: 16,
                    ..
                }
            ));
            assert_eq!(viewer.next(), frame(0x21, full(32, 16), B));

            // Every wrong field of L5. Each bad frame (0xee) is followed by a good
            // one: the client must get the good one next, never the bad one.
            let cases = [
                ("front buffer not 0 or 1", json!({"front": 2})),
                ("width or height out of range", json!({"width": 0})),
                ("width or height out of range", json!({"height": 2161})),
                (
                    "stride too small or not a multiple of four",
                    json!({"stride": 124}),
                ),
                (
                    "stride too small or not a multiple of four",
                    json!({"stride": 130}),
                ),
                (
                    "buffer extent unaligned or outside the heap",
                    json!({"buffer0": heap + 32 * MIB + 1}),
                ),
                (
                    "buffer extent unaligned or outside the heap",
                    json!({"buffer1": heap - 4096}),
                ),
                (
                    "buffer extent unaligned or outside the heap",
                    json!({"buffer0": heap + heap_size - 4096}),
                ),
                (
                    "frame larger than its buffer",
                    json!({"front_length": 1024}),
                ),
                ("unknown pixel format", json!({"format": 0x34324241u32})),
                (
                    "damage outside the frame",
                    json!({"damage_x": 31, "damage_w": 2}),
                ),
            ];
            for (i, (_, mutate)) in cases.iter().enumerate() {
                helper(
                    &mut agent,
                    json!({"op":"publish", "slot":1, "window":B, "width":32, "height":16, "fill":0xee,
                           "extents":[[32 * MIB, MIB], [33 * MIB, MIB]], "mutate":mutate}),
                );
                let good = 0x30 + i as u8;
                helper(
                    &mut agent,
                    json!({"op":"publish", "slot":1, "window":B, "width":32, "height":16, "fill":good,
                           "extents":[[32 * MIB, MIB], [33 * MIB, MIB]]}),
                );
                let next = viewer.next();
                assert!(
                    matches!(&next, Seen::Frame { window: B, fill, uniform: true, .. } if *fill == good),
                    "after {mutate}: {next:?}"
                );
            }
            // A window id of 0 is refused too, and the slot no longer names B.
            helper(
                &mut agent,
                json!({"op":"publish", "slot":1, "window":B, "width":32, "height":16, "fill":0xee,
                       "mutate":{"window": 0}}),
            );
            assert_eq!(viewer.next(), Seen::Gone(B));
            let log = std::fs::read_to_string(path.join("hv.log")).unwrap();
            for reason in cases
                .iter()
                .map(|(reason, _)| *reason)
                .chain(["window id 0"])
            {
                assert!(
                    log.contains(&format!("refused: {reason}")),
                    "no diagnostic for {reason}: {log}"
                );
            }
            println!("L5: every wrong field refused, each with its diagnostic");

            // A free ends the window.
            helper(&mut agent, json!({"op":"free", "slot":0}));
            assert_eq!(viewer.next(), Seen::Gone(A));
            helper(&mut agent, json!({"op":"free", "slot":1}));

            // A restore: the header comes back, the table does not, and the host
            // epoch moves.
            publish(&mut agent, 0, C, (16, 16), 0x41);
            assert!(matches!(viewer.next(), Seen::Configure { window: C, .. }));
            assert_eq!(viewer.next(), frame(0x41, full(16, 16), C));
            let outcome = control
                .call(Ctrl::SnapshotSave {
                    name: "windows".into(),
                })
                .unwrap();
            assert!(matches!(outcome, Outcome::Ok { .. }), "save: {outcome:?}");
            let outcome = control
                .call(Ctrl::SnapshotLoad {
                    name: "windows".into(),
                })
                .unwrap();
            assert!(matches!(outcome, Outcome::Ok { .. }), "load: {outcome:?}");
            assert_eq!(viewer.next(), Seen::Gone(C));
            agent.resync(GUARD).unwrap();
            let header = helper(&mut agent, json!({"op":"header"}));
            assert_eq!(header["host_epoch"], 2);
            assert_eq!(header["version"], 2);
            assert_eq!(header["states"], json!([0, 0]));
            println!("restore: window ended, table empty, host epoch 2");

            // A guest reset: the same, under host epoch 3.
            publish(&mut agent, 1, D, (16, 16), 0x51);
            assert!(matches!(viewer.next(), Seen::Configure { window: D, .. }));
            assert_eq!(viewer.next(), frame(0x51, full(16, 16), D));
            let reboot = agent
                .exec(
                    &[
                        "sh",
                        "-c",
                        "(sleep 1; echo b > /proc/sysrq-trigger) >/dev/null 2>&1 &",
                    ],
                    GUARD,
                )
                .unwrap();
            assert_eq!(reboot.exit_code, 0);
            assert_eq!(viewer.next(), Seen::Gone(D));
            drop(agent);
            let mut agent = AgentClient::connect(&path.join("agent.sock"), GUARD).unwrap();
            let header = helper(&mut agent, json!({"op":"header"}));
            assert_eq!(header["host_epoch"], 3);
            assert_eq!(header["version"], 2);
            assert_eq!(header["states"], json!([0, 0]));
            println!("reset: window ended, table empty, host epoch 3");
        },
    );
}

/// AC4: one machine with the monitor device (version 1) and the window
/// device (version 2) serves both. Each guest writer finds its own device
/// by the header version; the monitor's frames reach the console surface
/// and a window's frames its own surface, and the window lives on through
/// the monitor's frames and the fallback that follows them.
#[test]
#[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and a Linux guest asset")]
fn monitor_and_window_devices_serve_both() {
    with_machine(
        "monitor-and-windows-s1",
        json!({
            "virtual_display":{"pci":{"bus":0,"device":4,"function":0}},
            "window_display":{"pci":{"bus":0,"device":5,"function":0}, "slots":2}
        }),
        |path, _control| {
            let mut agent = AgentClient::connect(&path.join("agent.sock"), GUARD).unwrap();
            let header = helper(&mut agent, json!({"op":"header"}));
            println!("window device: {header}");
            assert_eq!(header["version"], 2);
            assert_eq!(header["slots"], 2);
            let mut viewer = Viewer {
                client: DisplayClient::connect(
                    path.join("display.sock"),
                    Capabilities(Capabilities::FRAMES | Capabilities::WINDOWS),
                )
                .unwrap(),
                surfaces: BTreeMap::new(),
            };
            viewer.subscribe(A);
            publish(&mut agent, 0, A, (16, 16), 0x11);
            let Seen::Configure {
                window: A,
                surface: window_surface,
                ..
            } = viewer.next()
            else {
                panic!("expected the configure of window A")
            };
            assert_eq!(viewer.next(), frame(0x11, full(16, 16), A));

            // The monitor publishes for a while, then stops: its frames come
            // on the console surface, and nothing ends the window.
            let monitor = std::thread::spawn(move || {
                let output = agent
                    .exec(&["python3", "-c", include_str!("guest_vdisplay.py")], GUARD)
                    .unwrap();
                (agent, output)
            });
            let mut console: Option<(u64, (u32, u32), u32, Vec<OwnedFd>)> = None;
            let mut monitor_frames = 0;
            while monitor_frames < 3 || !monitor.is_finished() {
                let packet = viewer.client.receive().unwrap();
                match packet.message {
                    Message::SurfaceConfigure {
                        surface_id,
                        width,
                        height,
                        stride,
                        ..
                    } => console = Some((surface_id, (width, height), stride, packet.fds)),
                    Message::FrameReady {
                        surface_id,
                        buffer,
                        seq,
                        ..
                    } => {
                        if let Some((id, (80, 48), stride, fds)) = &console
                            && *id == surface_id
                        {
                            let mut pixels = vec![0; (*stride * 48) as usize];
                            File::from(fds[buffer as usize].try_clone().unwrap())
                                .read_exact_at(&mut pixels, 0)
                                .unwrap();
                            assert_eq!(&pixels[..4], &[0x21, 0x65, 0xa9, 0]);
                            monitor_frames += 1;
                        }
                        viewer.client.release(surface_id, buffer, seq).unwrap();
                    }
                    Message::WindowGone { window } => {
                        panic!("window {window:#x} ended under the monitor's frames")
                    }
                    _ => {}
                }
            }
            let (mut agent, output) = monitor.join().unwrap();
            assert_eq!(
                output.exit_code,
                0,
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_ne!(report["pci"], header["pci"], "two devices, two functions");
            println!("monitor: {monitor_frames} frames on the console surface; guest: {report}");

            // The window's next frame comes on the surface it had.
            helper(
                &mut agent,
                json!({"op":"publish", "slot":0, "window":A, "width":16, "height":16, "fill":0x12}),
            );
            loop {
                match viewer.next() {
                    Seen::Frame {
                        window: A,
                        fill: 0x12,
                        uniform: true,
                        damage,
                    } => {
                        assert_eq!(damage, full(16, 16));
                        break;
                    }
                    Seen::Configure {
                        window: A, surface, ..
                    } => {
                        panic!("window A reconfigured: {window_surface} became {surface}")
                    }
                    other => panic!("unexpected {other:?}"),
                }
            }
            println!("window: its surface outlived the monitor's frames and fallback");
        },
    );
}
