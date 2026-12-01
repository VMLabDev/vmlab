//! The display of the riscv64 `virt` machine through the executable's
//! sockets (seam S1; card #1442, R2 of phase 3b DESIGN.md V4): a 2D
//! virtio-gpu and the xHCI of the USB tablet and keyboard, both PCI
//! functions on the INTx line of their slot.
//!
//! - Without a host asset: a machine with the two functions says that it
//!   has a display and input on its control socket, serves both display
//!   sockets, takes keys and the pointer while it runs, and saves and loads
//!   an online snapshot.
//! - vmlab's EDK2 `RISCV_VIRT` (DESIGN.md F1, `guest/build-riscv-virt.sh`)
//!   after OpenSBI: the vmlab logo on the virtio-gpu, the UEFI shell on the
//!   screen, and a command typed on the USB keyboard that the shell runs.
//! - The `debian-13` template (`VMLAB_HV_TEST_RISCV_DEBIAN`): its console
//!   on the framebuffer of the virtio-gpu, and keys and pointer moves that
//!   reach the guest as input events of the USB keyboard and tablet.
//!
//! The tests with an asset skip without it and wait for the guest with no
//! time limit: each ends when the guest shows what it waits for, or when
//! the machine ends.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use vmlab_hv_display::{FrameFlags, Message};
use vmlab_hv_proto::client::Client;
use vmlab_hv_proto::control::{Capability, Command as Control, Outcome};
use vmlab_hv_tests::agent::AgentClient;

use crate::display_acceptance::{Image, screenshot};

fn binary() -> PathBuf {
    std::env::var_os("VMLAB_HV_BINARY")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::current_exe()
                .unwrap()
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("vmlab-hv")
        })
}

fn ok(outcome: Outcome) {
    assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
}

/// The word that the counting guest counts in: 1 MiB into RAM.
const COUNTER: u64 = 0x8010_0000;

/// An M-mode program in place of OpenSBI that counts in `COUNTER` for
/// ever: `t0` = 0x80100000, then load, add one, store, and again.
fn counting_sbi(dir: &Path) -> PathBuf {
    let words: [u32; 8] = [
        0x0010_0293, // addi t0, zero, 1
        0x01f2_9293, // slli t0, t0, 31
        0x0010_0337, // lui t1, 0x100
        0x0062_82b3, // add t0, t0, t1
        0x0002_b383, // ld t2, 0(t0)
        0x0013_8393, // addi t2, t2, 1
        0x0072_b023, // sd t2, 0(t0)
        0xff5f_f06f, // j -12
    ];
    let path = dir.join("fw_dynamic.bin");
    std::fs::write(
        &path,
        words
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect::<Vec<_>>(),
    )
    .unwrap();
    path
}

/// The machine description: `vcpus` harts, OpenSBI from `sbi`, EDK2 from
/// `code` with the variables `vars`, the 16550 on the serial log, and the
/// display, the tablet and the USB keyboard after the slots of `disks`.
fn description(dir: &Path, code: &Path, vars: &Path, sbi: &Path) -> serde_json::Value {
    serde_json::json!({
        "name": "riscv", "arch": "riscv64", "accel": "tcg", "machine": "virt",
        "vcpus": 1, "memory_mib": 2048,
        "boot": {"kind": "firmware", "firmware": "riscv_virt",
                 "code": code, "vars": vars, "sbi": sbi},
        "disks": [], "nics": [], "ports": [],
        "serial_log": dir.join("serial.log"),
        "display": {
            "device": "virtio-gpu", "pci": {"bus": 0, "device": 6, "function": 0}, "rom": null,
            "socket": dir.join("display.sock"), "vnc_socket": dir.join("vnc.sock"),
        },
        "tablet": {"bus": 0, "device": 7, "function": 0},
        "usb_keyboard": true,
    })
}

/// The process of a machine, killed when a test ends early. It has no time
/// limit: the tests wait for the guest as long as it takes.
struct Process(std::process::Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Process {
    fn try_wait(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        self.0.try_wait()
    }

    fn wait(&mut self) -> std::io::Result<std::process::ExitStatus> {
        self.0.wait()
    }
}

struct Machine {
    process: Process,
    client: Client,
    serial: PathBuf,
    stderr: PathBuf,
    native: PathBuf,
}

impl Machine {
    /// Start `vmlab-hv --paused` on `description` in `dir` and connect to
    /// its control socket.
    fn start(dir: &Path, description: &serde_json::Value) -> Self {
        let machine = dir.join("machine.json");
        let control = dir.join("control.sock");
        let stderr = dir.join("stderr.log");
        std::fs::write(&machine, serde_json::to_vec(description).unwrap()).unwrap();
        let mut process = Process(
            Command::new(binary())
                .arg("--machine")
                .arg(&machine)
                .arg("--control")
                .arg(&control)
                .arg("--paused")
                .stdout(Stdio::null())
                .stderr(std::fs::File::create(&stderr).unwrap())
                .spawn()
                .unwrap(),
        );
        let client = loop {
            if let Ok(client) = Client::connect(&control) {
                break client;
            }
            assert!(
                process.try_wait().unwrap().is_none(),
                "vmlab-hv did not serve its control socket: {}",
                std::fs::read_to_string(&stderr).unwrap_or_default()
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        Self {
            process,
            client,
            serial: dir.join("serial.log"),
            stderr,
            native: dir.join("display.sock"),
        }
    }

    fn serial(&self) -> String {
        String::from_utf8_lossy(&std::fs::read(&self.serial).unwrap_or_default()).into_owned()
    }

    fn diagnostics(&self) -> String {
        let serial = self.serial();
        let tail = serial.len().saturating_sub(4000);
        format!(
            "stderr: {}\nserial (its end): {}",
            std::fs::read_to_string(&self.stderr).unwrap_or_default(),
            &serial[serial.ceil_char_boundary(tail)..]
        )
    }

    fn alive(&mut self) {
        assert!(
            self.process.try_wait().unwrap().is_none(),
            "vmlab-hv ended: {}",
            self.diagnostics()
        );
    }

    /// Wait until the serial log, past `from`, has `text`: where it ends.
    fn wait(&mut self, from: usize, text: &str) -> usize {
        loop {
            if let Some(at) = self.serial().get(from..).and_then(|rest| rest.find(text)) {
                return from + at + text.len();
            }
            self.alive();
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    fn quit(mut self) {
        ok(self.client.call(Control::Quit).unwrap());
        let status = self.process.wait().unwrap();
        assert!(status.success(), "{status}: {}", self.diagnostics());
    }
}

/// The input of a display client: keys, and the tablet.
fn input_client(path: &Path) -> vmlab_hv_display::Client {
    use vmlab_hv_display::{Capabilities, Client};
    Client::connect(path, Capabilities(Capabilities::INPUT)).unwrap()
}

/// Press and release `qcode` over the display socket.
fn tap(client: &vmlab_hv_display::Client, qcode: &str) {
    for down in [true, false] {
        client
            .send(&Message::Key {
                qcode: qcode.into(),
                down,
            })
            .unwrap();
    }
}

/// Type `text` (lower case letters, digits, a space, `-` and `\r`) as
/// qcodes.
fn type_text(client: &vmlab_hv_display::Client, text: &str) {
    for c in text.chars() {
        let qcode = match c {
            ' ' => "spc".to_string(),
            '-' => "minus".to_string(),
            '\r' => "ret".to_string(),
            c => c.to_string(),
        };
        tap(client, &qcode);
    }
}

/// The pixels of a screen that are not black.
fn lit(image: &Image) -> usize {
    image
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| pixel[..3] != [0; 3])
        .count()
}

/// Card #1442 at S1 without a host asset: a riscv64 `virt` machine with
/// a virtio GPU, the tablet and the USB keyboard says that it has a display
/// and input on its control socket and serves both display sockets beside
/// it. Before a guest driver sets a scanout the screen is the placeholder.
/// Keys and the pointer go in while the guest runs, and an online snapshot
/// of the machine with the two functions saves and loads.
#[test]
fn a_riscv64_virt_machine_with_a_display_serves_its_screen_and_its_input() {
    let dir = tempfile::Builder::new()
        .prefix("hv-riscv-gpu-")
        .tempdir()
        .unwrap();
    let code = dir.path().join("code.fd");
    std::fs::write(&code, [0x73, 0, 0x10, 0x10]).unwrap();
    let vars = dir.path().join("vars.fd");
    std::fs::write(&vars, vec![0xffu8; 256 << 10]).unwrap();
    let sbi = counting_sbi(dir.path());
    let mut desc = description(dir.path(), &code, &vars, &sbi);
    desc["memory_mib"] = serde_json::json!(64);
    let disk = dir.path().join("disk0.qcow2");
    vmlab_disk::ops::create_qcow2(&disk, 16 << 20, None, None).unwrap();
    desc["disks"] = serde_json::json!([{
        "id": "disk0", "path": disk, "format": "qcow2", "read_only": false, "vmstate": true,
    }]);
    let mut machine = Machine::start(dir.path(), &desc);
    for capability in [Capability::Display, Capability::Input] {
        assert!(
            machine.client.has_capability(capability.clone()),
            "{capability:?}: {:?}",
            machine.client.capabilities()
        );
    }
    assert!(dir.path().join("vnc.sock").exists());
    let screen = screenshot(&machine.native);
    assert!(screen.flags.has(FrameFlags::PLACEHOLDER));
    assert_eq!((screen.width, screen.height), (640, 480));

    let at_start = machine.run_a_while();
    ok(machine.client.call(Control::Resume).unwrap());
    let input = input_client(&machine.native);
    tap(&input, "a");
    for (x, y) in [(0, 0), (320, 240), (639, 479)] {
        input
            .send(&Message::PointerAbs {
                x,
                y,
                width: 640,
                height: 480,
            })
            .unwrap();
    }
    input.send(&Message::Buttons { mask: 1 }).unwrap();
    input.send(&Message::Buttons { mask: 0 }).unwrap();
    drop(input);
    ok(machine.client.call(Control::Pause).unwrap());
    let counted = machine.count();
    assert!(
        counted > at_start,
        "the guest stopped: {}",
        machine.diagnostics()
    );
    ok(machine
        .client
        .call(Control::SnapshotSave {
            name: "display".into(),
        })
        .unwrap());
    let later = machine.run_a_while();
    assert!(later > counted, "{}", machine.diagnostics());
    ok(machine
        .client
        .call(Control::SnapshotLoad {
            name: "display".into(),
        })
        .unwrap());
    assert_eq!(machine.count(), counted, "the load brings the count back");
    machine.alive();
    machine.quit();
}

impl Machine {
    /// The count of the guest. The machine is paused.
    fn count(&mut self) -> u64 {
        use vmlab_hv_proto::debug::{AddressSpace, DebugRequest, DebugResponse};
        let outcome = self
            .client
            .call(Control::Debug {
                request: DebugRequest::ReadMemory {
                    space: AddressSpace::Physical,
                    address: COUNTER,
                    length: 8,
                },
            })
            .unwrap();
        let Outcome::Debug {
            response: DebugResponse::Memory { data },
        } = outcome
        else {
            panic!("{outcome:?}: {}", self.diagnostics())
        };
        u64::from_le_bytes(data.try_into().unwrap())
    }

    /// Run the guest until it counted on, and pause it: the count then.
    fn run_a_while(&mut self) -> u64 {
        let before = self.count();
        loop {
            ok(self.client.call(Control::Resume).unwrap());
            std::thread::sleep(Duration::from_millis(100));
            ok(self.client.call(Control::Pause).unwrap());
            let now = self.count();
            if now > before {
                return now;
            }
            self.alive();
        }
    }
}

/// vmlab's riscv64 firmware: EDK2 `RISCV_VIRT` with the vmlab logo and the
/// shell, and OpenSBI (`VMLAB_HV_FIRMWARE_DIR_RISCV64`, else the bundle of
/// `guest/build-riscv-virt.sh` in this checkout).
fn firmware() -> Option<(PathBuf, PathBuf, PathBuf)> {
    let root = std::env::var_os("VMLAB_HV_FIRMWARE_DIR_RISCV64")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../guest/dist/firmware/riscv64")
        });
    let files = (
        root.join("RISCV_VIRT_CODE.fd"),
        root.join("RISCV_VIRT_VARS.fd"),
        root.join("fw_dynamic.bin"),
    );
    (files.0.is_file() && files.1.is_file() && files.2.is_file()).then_some(files)
}

/// The vmlab logo that the firmware build puts in place of EDK2's
/// (`guest/logo/Logo.bmp`): a 24-bit bottom-up BMP, as rows of RGB.
fn logo() -> (usize, usize, Vec<[u8; 3]>) {
    let bmp = include_bytes!("../../../../guest/logo/Logo.bmp");
    let u32_at = |at: usize| u32::from_le_bytes(bmp[at..at + 4].try_into().unwrap());
    let offset = u32_at(10) as usize;
    let width = u32_at(18) as usize;
    let height = u32_at(22) as i32;
    assert_eq!(u16::from_le_bytes([bmp[28], bmp[29]]), 24);
    let rows = height.unsigned_abs() as usize;
    let stride = (width * 3).div_ceil(4) * 4;
    let mut pixels = Vec::with_capacity(width * rows);
    for y in 0..rows {
        let row = if height > 0 { rows - 1 - y } else { y };
        for x in 0..width {
            let at = offset + row * stride + x * 3;
            pixels.push([bmp[at + 2], bmp[at + 1], bmp[at]]);
        }
    }
    (width, rows, pixels)
}

/// Where the logo sits in `image`, pixel for pixel, if it does.
fn find_logo(image: &Image) -> Option<(usize, usize)> {
    let (width, height, logo) = logo();
    let (w, h) = (image.width as usize, image.height as usize);
    if w < width || h < height {
        return None;
    }
    // XRGB8888 in memory order B, G, R, X.
    let pixel = |x: usize, y: usize| {
        let at = (y * w + x) * 4;
        let p = &image.pixels[at..at + 4];
        [p[2], p[1], p[0]]
    };
    // The first pixel of the logo that is not black anchors the search.
    let anchor = logo.iter().position(|p| *p != [0; 3])?;
    let (ax, ay) = (anchor % width, anchor / width);
    for y in ay..h - (height - ay) + 1 {
        for x in ax..w - (width - ax) + 1 {
            if pixel(x, y) != logo[anchor] {
                continue;
            }
            let (ox, oy) = (x - ax, y - ay);
            if (0..height)
                .all(|ly| (0..width).all(|lx| pixel(ox + lx, oy + ly) == logo[ly * width + lx]))
            {
                return Some((ox, oy));
            }
        }
    }
    None
}

/// Card #1442, the firmware half of the proof at S1: OpenSBI, then vmlab's
/// EDK2 `RISCV_VIRT` draws the vmlab logo on the virtio GPU, pixel for
/// pixel, and then its UEFI shell, which runs a command typed on the USB
/// keyboard of the xHCI.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the riscv64 firmware of guest/build-riscv-virt.sh"
)]
fn edk2_shows_the_vmlab_logo_and_its_shell_on_the_virtio_gpu_and_reads_the_usb_keyboard() {
    let Some((code, pristine, sbi)) = firmware() else {
        eprintln!(
            "skipping: the riscv64 firmware is absent; run guest/build-firmware.sh riscv64 or set VMLAB_HV_FIRMWARE_DIR_RISCV64"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-riscv-edk2-gpu-")
        .tempdir()
        .unwrap();
    let vars = dir.path().join("RISCV_VIRT_VARS.fd");
    std::fs::copy(pristine, &vars).unwrap();
    let desc = description(dir.path(), &code, &vars, &sbi);
    let mut machine = Machine::start(dir.path(), &desc);
    let keys = input_client(&machine.native);
    ok(machine.client.call(Control::Resume).unwrap());
    let banner = machine.wait(0, "OpenSBI v");
    // The logo is on the screen from BDS until the shell clears it: look
    // at each frame until it is, or the shell comes.
    let mut seen = None;
    while seen.is_none() && !machine.serial().contains("Shell>") {
        let image = screenshot(&machine.native);
        if !image.flags.has(FrameFlags::PLACEHOLDER) {
            seen = find_logo(&image).map(|at| (at, image.width, image.height));
        }
        machine.alive();
    }
    let ((x, y), width, height) = seen.unwrap_or_else(|| {
        panic!(
            "no frame showed the vmlab logo before the shell: {}",
            machine.diagnostics()
        )
    });
    eprintln!("the vmlab logo at ({x}, {y}) of {width}x{height}");
    let shell = machine.wait(banner, "Shell>");
    // A command on the USB keyboard: the shell echoes it and runs it.
    type_text(&keys, "echo vmlab-usb-keyboard\r");
    let echoed = machine.wait(shell, "vmlab-usb-keyboard");
    machine.wait(echoed, "vmlab-usb-keyboard");
    let screen = screenshot(&machine.native);
    assert!(!screen.flags.has(FrameFlags::PLACEHOLDER));
    let pixels = lit(&screen);
    assert!(pixels > 0, "the shell's screen is black");
    if let Some(directory) = std::env::var_os("VMLAB_HV_DISPLAY_ARTIFACTS") {
        crate::display_acceptance::diagnostic_screenshot(
            &machine.native,
            &PathBuf::from(directory).join("riscv64-edk2-shell.ppm"),
        );
    }
    eprintln!(
        "EDK2 ran a command typed on the USB keyboard; its shell is {}x{} with {pixels} lit pixels",
        screen.width, screen.height
    );
    drop(keys);
    machine.quit();
}

/// Run `script` in the guest: its standard output.
fn guest(agent: &mut AgentClient, script: &str) -> String {
    let output = agent
        // The agent's exec takes a time limit: one the guest never meets.
        .exec(&["sh", "-c", script], Duration::from_secs(24 * 3600))
        .unwrap();
    assert_eq!(output.exit_code, 0, "{script}: {output:?}");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Card #1442, the Linux half of the proof at S1: Debian on the riscv64
/// `virt` machine binds the virtio GPU and shows its console on the
/// framebuffer, and keys and pointer moves sent over the display socket
/// arrive in the guest as input events of the USB keyboard and tablet,
/// both on the xHCI, which interrupts through INTx.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the riscv64 firmware and the debian-13 template"
)]
fn debian_shows_its_console_on_the_virtio_gpu_and_reads_the_usb_keyboard_and_tablet() {
    let Some((code, pristine, sbi)) = firmware() else {
        eprintln!("skipping: the riscv64 firmware is absent");
        return;
    };
    let Some(template) = std::env::var_os("VMLAB_HV_TEST_RISCV_DEBIAN")
        .map(PathBuf::from)
        .filter(|path| path.is_file())
    else {
        eprintln!("skipping: give VMLAB_HV_TEST_RISCV_DEBIAN");
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-riscv-debian-gpu-")
        .tempdir()
        .unwrap();
    let vars = dir.path().join("RISCV_VIRT_VARS.fd");
    std::fs::copy(pristine, &vars).unwrap();
    let overlay = dir.path().join("disk0.qcow2");
    let size = vmlab_disk::ops::info(&template).unwrap().virtual_size;
    vmlab_disk::ops::create_qcow2(&overlay, size, Some(&template), Some("qcow2")).unwrap();
    let agent_socket = dir.path().join("agent.sock");
    let mut desc = description(dir.path(), &code, &vars, &sbi);
    // QEMU's slots: the agent's port at 1, the disk at 2; the display and
    // the xHCI after them.
    desc["console_pci"] = serde_json::json!({"bus": 0, "device": 1, "function": 0});
    desc["ports"] = serde_json::json!([{"name": "vmlab.agent.0", "socket": agent_socket}]);
    desc["disks"] = serde_json::json!([{
        "id": "disk0", "path": overlay, "format": "qcow2", "read_only": false, "vmstate": true,
        "pci": {"bus": 0, "device": 2, "function": 0},
    }]);
    desc["display"]["pci"] = serde_json::json!({"bus": 0, "device": 3, "function": 0});
    desc["tablet"] = serde_json::json!({"bus": 0, "device": 4, "function": 0});
    let started = std::time::Instant::now();
    let mut machine = Machine::start(dir.path(), &desc);
    ok(machine.client.call(Control::Resume).unwrap());
    let mut agent = loop {
        if let Ok(agent) = AgentClient::connect(&agent_socket, Duration::from_secs(3)) {
            break agent;
        }
        machine.alive();
    };
    eprintln!("agent ready after {:.1} s", started.elapsed().as_secs_f64());
    // The kernel's own words: the GPU's DRM driver and its framebuffer,
    // the two HID devices on the xHCI.
    let devices = guest(
        &mut agent,
        "dmesg | grep -E 'virtio_gpu|fb0|xhci_hcd|input: QEMU' ; \
         cat /proc/interrupts | grep -E 'xhci|virtio' ; \
         ls /dev/input/by-id/",
    );
    eprintln!("{devices}");
    assert!(devices.contains("fb0"), "no framebuffer: {devices}");
    assert!(
        devices.contains("QEMU USB Keyboard") && devices.contains("QEMU USB Tablet"),
        "{devices}"
    );
    // The console on the framebuffer: tty1's login prompt in the guest's
    // text, then on the screen.
    guest(
        &mut agent,
        "until grep -aq 'login:' /dev/vcs1; do sleep 1; done; sleep 2",
    );
    let screen = screenshot(&machine.native);
    assert!(
        !screen.flags.has(FrameFlags::PLACEHOLDER),
        "Linux set no scanout: {}",
        machine.diagnostics()
    );
    let pixels = lit(&screen);
    assert!(pixels > 0, "the Debian console is black");
    let text = crate::display_acceptance::recognize(&screen);
    eprintln!(
        "the Debian console, {}x{}, {pixels} lit pixels: {text:?}",
        screen.width, screen.height
    );
    assert!(text.to_lowercase().contains("login:"), "{text:?}");
    if let Some(directory) = std::env::var_os("VMLAB_HV_DISPLAY_ARTIFACTS") {
        crate::display_acceptance::diagnostic_screenshot(
            &machine.native,
            &PathBuf::from(directory).join("riscv64-debian-console.ppm"),
        );
    }

    // Keys and pointer moves over the display socket, read in the guest as
    // the events of its two HID devices. The guest reads while the host
    // sends, until each device gave its events. The agent's port takes one
    // connection: the reader thread borrows it.
    let reader = std::thread::spawn(move || {
        let events = guest(
            &mut agent,
            "for d in /dev/input/by-id/*QEMU_USB_Keyboard*-event-kbd \
                      /dev/input/by-id/*QEMU_USB_Tablet*-event-mouse; do \
               echo \"$d $(head -c 96 \"$d\" | od -An -tx1 | tr -d ' \\n' | head -c 64)\"; \
             done",
        );
        (events, agent)
    });
    let input = input_client(&machine.native);
    let mut step = 0u32;
    while !reader.is_finished() {
        tap(&input, "shift");
        let (x, y) = (100 + step % 400, 100 + (step * 7) % 400);
        input
            .send(&Message::PointerAbs {
                x,
                y,
                width: screen.width,
                height: screen.height,
            })
            .unwrap();
        step += 1;
        machine.alive();
        std::thread::sleep(Duration::from_millis(200));
    }
    let (events, mut agent) = reader.join().unwrap();
    eprintln!("input events in the guest:\n{events}");
    assert_eq!(events.lines().count(), 2, "{events}");
    for line in events.lines() {
        let (_, bytes) = line.split_once(' ').unwrap();
        assert!(!bytes.is_empty(), "no events from {line}");
    }
    let dmesg = guest(&mut agent, "cat /proc/interrupts | grep -E 'xhci|virtio'");
    eprintln!("{dmesg}");
    drop(input);
    drop(agent);
    machine.quit();
}
