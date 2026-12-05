//! RO4 and the machine half of RO7 of phase raspi for group B1 (cards RC13
//! and RC13b): Raspberry Pi OS Lite 64-bit boots unmodified on each of the
//! six boards of B1 (the Pi 3B, the 3B+, the 3A+, the CM3, the CM3+ and the
//! Zero 2 W), and Raspberry Pi OS with desktop 64-bit and Ubuntu Server for
//! Pi on the Pi 3B (RC13b), through the firmware stage to a login on the
//! serial console and then to agent ready, with the agent brought in by the first-boot files of RV2 as
//! a vmlab board template writes them (`src/template/sdcard.rs`): the agent
//! and the bootstrap's `install.sh` under `vmlab/` on the FAT boot
//! partition, and one `runcmd` entry, with the image's default user, appended
//! to the image's own cloud-init `user-data`.
//!
//! The card is a qcow2 overlay on the image, 1 GiB larger than it, so the
//! image is never written and the first boot has room to grow its root.
//! The first-boot files are written with mtools into a copy of the boot
//! partition, and the blocks that changed go into the overlay.
//!
//! With the agent the test runs what RO7 asks of the machine (each step is
//! named by its item of RO7 in the output):
//!
//! 1. The kernel's log starts at its first line in the kernel's buffer, and
//!    on the serial console unless the image's command line says `quiet`
//!    (the desktop's does).
//! 2. The root is the SD card's second partition, and the first boot grew it.
//! 3. The login prompt is on the serial console, and on the framebuffer
//!    once Enter is typed there (read back through `tesseract`, where the
//!    host has it). On the desktop image, the framebuffer shows an X11
//!    session using fbdev.
//! 4. The board's network function (the LAN9514's on the Pi 3B and on the
//!    USB adapter of Q4, the LAN7800 on the 3B+) gets a lease from the DHCP
//!    of the test's peer (RC12's).
//! 5. The USB keyboard behind the DWC2's hub enumerates in the kernel's
//!    log, and a name typed on it reaches the getty of tty1, which asks for
//!    its password. On the desktop, the USB tablet moves the X11 cursor
//!    and clicks a target whose colour changes in the captured framebuffer.
//!    Ubuntu's `config.txt` loads the `dwc2` overlay, so there
//!    the upstream `dwc2` driver runs the controller in place of `dwc_otg`.
//! 6. `/proc/cpuinfo` names the board and its revision; what `vcgencmd
//!    get_throttled` answers is printed, and must be `throttled=0x0` when it
//!    answers with a `throttled=` line.
//! 8. A file copy runs while an online snapshot is saved; the copy ends,
//!    the snapshot is loaded, the copy ends again, with the right sum.
//! 9. The agent answers and runs commands.
//! 10. All four cores are online.
//! 7. A reboot through the agent comes back to the login and to the agent,
//!    and a power-off ends the machine with exit 0.
//!
//! RO3 without the QEMU side: the kernel log, read whole through the agent
//! (`dmesg`), has the line of each device of tier T1 that binds
//! ([`PROBED`]) and no probe error on one, except the lines of [`ALLOWED`],
//! each with its reason. With `VMLAB_HV_TEST_RASPI_RO4_OUT` the log is
//! written there, and `just raspi-ro3` in `hv/` compares it with QEMU's.
//!
//! The images are not committed: `just ci::hv-gate` (and `just raspi-b1-ro4`
//! in `hv/`) fetch them pinned by sha256 (`hv/scripts/raspi-images.sh`),
//! build the `linux-aarch64` agent, and set `VMLAB_HV_TEST_RASPIOS_IMAGE`,
//! `VMLAB_HV_TEST_RASPIOS_DESKTOP_IMAGE`, `VMLAB_HV_TEST_UBUNTU_RASPI_IMAGE`
//! and `VMLAB_HV_TEST_RASPI_AGENT`. Without them a test skips with a printed
//! reason. It needs no KVM, and it waits for the guest with no time limit of
//! its own: it ends when the guest has done each step, or when the machine
//! ends.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use vmlab_hv_proto::client::Client;
use vmlab_hv_proto::control::{Command as Ctrl, Outcome};
use vmlab_hv_tests::agent::{AgentClient, ExecOutput};
use vmlab_hv_tests::hv_binary;
use vmlab_hv_tests::switch::LEASE_IP;
use vmlab_hv_tests::tcp_peer::TcpPeer;

/// What a call to the agent may take: not a limit of the test, which waits
/// on the guest, only what the client's calls are given so they return at
/// all.
const NO_LIMIT: Duration = Duration::from_secs(24 * 3600);

/// One attempt at the agent's handshake; the test tries again until the
/// agent answers or the machine ends.
const ATTEMPT: Duration = Duration::from_secs(20);

/// The prompt of the serial console's getty.
const LOGIN: &str = "login:";

/// The first line of each boot of the kernel.
const BOOTING: &str = "Booting Linux on physical CPU";

/// The first-boot entry of RV2, as `src/template/sdcard.rs` writes it.
const MARKER: &str = "# vmlab: install the vmlab agent from the boot partition (phase raspi RV2)";

/// The installer of the bootstrap ISO, which the first-boot entry runs.
const INSTALL_SH: &str = include_str!("../../../../src/template/bootstrap/install.sh");

/// How many screens [`screen_shows`] reads before it gives up: the screen
/// is read once a second, and the guest has already done what it shows.
const SCREENS: usize = 30;

/// A board of group B1: its name in the description, its RAM, what its
/// kernel prints as the model (the 3A+ runs the 3B+'s tree and the CM3+ the
/// CM3's, as their firmware does), the revision its `/proc/cpuinfo` shows
/// (RC13), and its network function: the NIC model and the driver that
/// binds it.
struct Board {
    name: &'static str,
    memory_mib: u64,
    model: &'static str,
    revision: &'static str,
    nic: &'static str,
    driver: &'static str,
}

const PI3B: Board = Board {
    name: "pi3b",
    memory_mib: 1024,
    model: "Raspberry Pi 3 Model B",
    revision: "a02082",
    nic: "lan9514",
    driver: "smsc95xx",
};

const PI3BPLUS: Board = Board {
    name: "pi3bplus",
    memory_mib: 1024,
    model: "Raspberry Pi 3 Model B+",
    revision: "a020d3",
    nic: "lan7800",
    driver: "lan78xx",
};

const PI3APLUS: Board = Board {
    name: "pi3aplus",
    memory_mib: 512,
    model: "Raspberry Pi 3 Model B+",
    revision: "9020e0",
    nic: "lan9514",
    driver: "smsc95xx",
};

const CM3: Board = Board {
    name: "cm3",
    memory_mib: 1024,
    model: "Raspberry Pi Compute Module 3",
    revision: "a020a0",
    nic: "lan9514",
    driver: "smsc95xx",
};

const CM3PLUS: Board = Board {
    name: "cm3plus",
    memory_mib: 1024,
    model: "Raspberry Pi Compute Module 3",
    revision: "a02100",
    nic: "lan9514",
    driver: "smsc95xx",
};

const ZERO2W: Board = Board {
    name: "zero2w",
    memory_mib: 512,
    model: "Raspberry Pi Zero 2 W",
    revision: "902120",
    nic: "lan9514",
    driver: "smsc95xx",
};

/// An image of RO4: the variable that names it, its name in the output and
/// in the files of `VMLAB_HV_TEST_RASPI_RO4_OUT`, and whether the getty of
/// its tty1 takes keys at the framebuffer (the desktop's tty1 is the
/// display manager's).
struct Image {
    var: &'static str,
    name: &'static str,
    keys: bool,
}

const LITE: Image = Image {
    var: "VMLAB_HV_TEST_RASPIOS_IMAGE",
    name: "raspios",
    keys: true,
};

const DESKTOP: Image = Image {
    var: "VMLAB_HV_TEST_RASPIOS_DESKTOP_IMAGE",
    name: "raspios-desktop",
    keys: false,
};

const UBUNTU: Image = Image {
    var: "VMLAB_HV_TEST_UBUNTU_RASPI_IMAGE",
    name: "ubuntu",
    keys: true,
};

/// The line of the kernel log that says the board's USB keyboard, behind
/// the DWC2's hub, enumerated and bound (RO7 5, RC13b).
const KEYBOARD: &str = "USB HID v1.11 Keyboard [QEMU QEMU USB Keyboard] on usb-3f980000.usb-1.2";

/// Words that a kernel line of a device of tier T1 must not hold (RO3).
const PROBE_ERRORS: &[&str] = &["error", "fail", "timeout", "timed out", "not found"];

/// The drivers and devices of tier T1 of RD3, as their lines in the kernel
/// log name them.
const T1_DEVICES: &[&str] = &[
    "3f00b880.mailbox",
    "raspberrypi-firmware",
    "3f003000.timer",
    "bcm2835-wdt",
    "3f201000.serial",
    "3f215040.serial",
    "3f202000.mmc",
    "sdhost-bcm2835",
    "mmc0",
    "mmcblk0",
    "3f104000.rng",
    "bcm2835-rng",
    "3f007000.dma",
    "bcm2835-dma",
    "dwc_otg",
    "dwc2",
    "3f980000.usb",
    "smsc95xx",
    "lan78xx",
    "bcm2708_fb",
    "arch_timer",
];

/// Lines of those devices that name an error and are expected, each with
/// its reason (RO3's allow-list).
const ALLOWED: &[(&str, &str)] = &[
    (
        "3f980000.usb: supply vusb_d not found",
        "the upstream dwc2 driver (Ubuntu) asks for regulators that the board's tree does not give, and takes dummies: a real Pi 3B logs the same",
    ),
    (
        "3f980000.usb: supply vusb_a not found",
        "the same, for the analog supply",
    ),
];

/// What each device of tier T1 prints when its driver binds, on every
/// board of group B1 (RO3): a device that is missing or fails its probe
/// has no such line. Each is the end of its line, which the kernel prints
/// whole even where another CPU's line cuts into its start. The network
/// function is checked by the driver that binds `eth0`.
const PROBED: &[&str] = &[
    "soc:firmware: Attached to firmware",
    "Broadcom BCM2835 watchdog timer",
    "3f104000.rng: hwrng registered",
    "ttyAMA0 at MMIO 0x3f201000",
    "ttyS0 at MMIO 0x3f215040",
    "3f202000.mmc: loaded - DMA enabled",
    "3f980000.usb: DWC OTG Controller",
    "soc:fb: FB found 1 display(s)",
    KEYBOARD,
];

/// The lines of `dmesg` that RO3 refuses: a T1 device's line with a word
/// of [`PROBE_ERRORS`], not in [`ALLOWED`].
fn probe_errors(dmesg: &str) -> Vec<&str> {
    dmesg
        .lines()
        .filter(|line| T1_DEVICES.iter().any(|device| line.contains(device)))
        .filter(|line| {
            let lower = line.to_lowercase();
            PROBE_ERRORS.iter().any(|word| lower.contains(word))
        })
        .filter(|line| !ALLOWED.iter().any(|(allowed, _)| line.contains(allowed)))
        .collect()
}

/// The process of the machine, killed when the test ends early.
struct Machine(std::process::Child);

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The release build that `just ci::hv-gate` and `just raspi-b1-ro4` name:
/// a debug build is too slow for the watchdog that systemd arms
/// (`raspi-s1-firmware`). Else the binary of the other tests.
fn raspi_binary() -> PathBuf {
    input("VMLAB_HV_TEST_RASPI_HV_BIN").unwrap_or_else(hv_binary)
}

fn input(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| path.is_file())
}

/// The first FAT partition of an MBR table and the root partition after
/// it: (boot offset, boot length, root length), in bytes.
fn partitions(image: &Path) -> (u64, u64, u64) {
    let mut sector0 = [0u8; 512];
    std::fs::File::open(image)
        .and_then(|mut file| file.read_exact(&mut sector0))
        .expect("the image's partition table");
    assert_eq!(&sector0[510..], &[0x55, 0xaa], "an MBR partition table");
    let entry = |i: usize| {
        let e = &sector0[446 + i * 16..446 + i * 16 + 16];
        let lba = u64::from(u32::from_le_bytes(e[8..12].try_into().unwrap()));
        let len = u64::from(u32::from_le_bytes(e[12..16].try_into().unwrap()));
        (e[4], lba * 512, len * 512)
    };
    let (kind, offset, length) = entry(0);
    assert!(
        matches!(kind, 0x0b | 0x0c | 0x0e | 0x06),
        "the first partition is FAT: {kind:#x}"
    );
    let (_, _, root) = entry(1);
    (offset, length, root)
}

fn mtool(args: &[&str]) -> std::process::Output {
    Command::new(args[0])
        .env("MTOOLS_SKIP_CHECK", "1")
        .args(&args[1..])
        .output()
        .unwrap_or_else(|e| panic!("{} (mtools): {e}", args[0]))
}

/// What `user-data` becomes, as `first_boot_user_data` of
/// `src/template/sdcard.rs` makes it for Raspberry Pi OS: the image's own
/// lines, the image's default user where it names no users, and the one
/// `runcmd` entry.
fn user_data(existing: &str) -> String {
    let has_key = |key: &str| {
        existing.lines().any(|line| {
            line.strip_prefix(key)
                .is_some_and(|rest| rest.trim_start().starts_with(':'))
        })
    };
    assert!(
        existing.starts_with("#cloud-config"),
        "a cloud-config user-data"
    );
    assert!(!has_key("runcmd"), "the image's user-data has no runcmd");
    let mut out = existing.to_string();
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(MARKER);
    out.push('\n');
    if !has_key("users") {
        out.push_str("users:\n- default\n");
    }
    out.push_str(
        "runcmd:\n- [sh, -c, 'for d in /boot/firmware /boot; do if [ -f \"$d/vmlab/install.sh\" ]; then exec sh \"$d/vmlab/install.sh\"; fi; done; echo vmlab: no install.sh on the boot partition >&2; exit 1']\n",
    );
    out
}

/// Write RV2's first-boot files into the overlay `card` on `image`.
fn write_first_boot(image: &Path, card: &Path, agent: &Path, work: &Path) {
    use std::os::unix::fs::FileExt;
    let (offset, length, _) = partitions(image);
    let mut original = vec![0u8; length as usize];
    std::fs::File::open(image)
        .unwrap()
        .read_exact_at(&mut original, offset)
        .unwrap();
    let boot = work.join("boot.vfat");
    std::fs::write(&boot, &original).unwrap();
    let boot_arg = boot.to_str().unwrap();
    let tree = work.join("firstboot").join("vmlab");
    std::fs::create_dir_all(tree.join("linux").join("aarch64")).unwrap();
    std::fs::write(tree.join("install.sh"), INSTALL_SH).unwrap();
    std::fs::copy(
        agent,
        tree.join("linux").join("aarch64").join("vmlab-agent"),
    )
    .unwrap();
    let out = mtool(&[
        "mcopy",
        "-i",
        boot_arg,
        "-s",
        "-o",
        "-D",
        "o",
        tree.to_str().unwrap(),
        "::/",
    ]);
    assert!(out.status.success(), "mcopy: {out:?}");
    let out = mtool(&["mtype", "-i", boot_arg, "::/user-data"]);
    assert!(out.status.success(), "the image has a user-data: {out:?}");
    let file = work.join("firstboot").join("user-data");
    std::fs::write(&file, user_data(&String::from_utf8_lossy(&out.stdout))).unwrap();
    let out = mtool(&[
        "mcopy",
        "-i",
        boot_arg,
        "-o",
        "-D",
        "o",
        file.to_str().unwrap(),
        "::/user-data",
    ]);
    assert!(out.status.success(), "mcopy user-data: {out:?}");
    // The blocks of the partition that mtools changed go into the overlay.
    let written = std::fs::read(&boot).unwrap();
    assert_eq!(written.len(), original.len());
    let mut disk = vmlab_disk::open(card, vmlab_disk::Format::Qcow2, false).unwrap();
    const BLOCK: usize = 64 * 1024;
    let mut changed = 0;
    for (i, (new, old)) in written
        .chunks(BLOCK)
        .zip(original.chunks(BLOCK))
        .enumerate()
    {
        if new != old {
            disk.write_at(offset + (i * BLOCK) as u64, new).unwrap();
            changed += 1;
        }
    }
    disk.flush().unwrap();
    eprintln!("first-boot files: {changed} blocks of 64 KiB of the boot partition written");
}

/// Type `qcodes` on the board's USB keyboard over `display.sock`.
fn type_keys(display: &Path, qcodes: &[&str]) {
    use vmlab_hv_display::{Capabilities, Client, Message};
    let keys = Client::connect(display, Capabilities(Capabilities::INPUT)).expect("display.sock");
    for qcode in qcodes {
        for down in [true, false] {
            keys.send(&Message::Key {
                qcode: (*qcode).into(),
                down,
            })
            .unwrap();
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Read the framebuffer until `tesseract` finds `word` on it, and give the
/// text; `None` when the host has no `tesseract`. Panics when `word` does
/// not come.
fn screen_shows(display: &Path, word: &str) -> Option<String> {
    let mut last = String::new();
    for _ in 0..SCREENS {
        let (width, height, pixels) = frame(display);
        let text = recognize(width, height, &pixels)?;
        if text.to_lowercase().contains(word) {
            return Some(text);
        }
        last = text;
        std::thread::sleep(Duration::from_secs(1));
    }
    panic!("the framebuffer does not show {word:?}:\n{last}");
}

/// The text of a frame as `tesseract` reads it, the frame doubled in both
/// directions, or `None` when the host has no `tesseract`.
fn recognize(width: u32, height: u32, bgra: &[u8]) -> Option<String> {
    let (w, h) = (width * 2, height * 2);
    let mut pgm = format!("P5\n{w} {h}\n255\n").into_bytes();
    for y in 0..h {
        for x in 0..w {
            let at = (((y / 2) * width + x / 2) * 4) as usize;
            let [b, g, r] = [bgra[at], bgra[at + 1], bgra[at + 2]];
            pgm.push(255 - ((u16::from(r) + u16::from(g) + u16::from(b)) / 3) as u8);
        }
    }
    let mut child = Command::new("tesseract")
        .args(["stdin", "stdout", "--psm", "6"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    child.stdin.take().unwrap().write_all(&pgm).ok()?;
    let result = child.wait_with_output().ok()?;
    result
        .status
        .success()
        .then(|| String::from_utf8_lossy(&result.stdout).into_owned())
}

/// The next whole frame on `display.sock`: (width, height, BGRA pixels).
fn frame(path: &Path) -> (u32, u32, Vec<u8>) {
    use std::os::unix::fs::FileExt;
    use vmlab_hv_display::{Capabilities, Client, FrameFlags, Message, SurfaceKind};
    let client = Client::connect(
        path,
        Capabilities(Capabilities::FRAMES | Capabilities::FRAME_FLAGS),
    )
    .expect("connect to display.sock");
    let (mut buffers, mut size) = (Vec::new(), (0u32, 0u32, 0u32));
    loop {
        let packet = client.receive().expect("a display message");
        match packet.message {
            Message::SurfaceConfigure {
                width,
                height,
                stride,
                kind: SurfaceKind::Shm,
                ..
            } => {
                buffers = packet.fds;
                size = (width, height, stride);
            }
            Message::FrameReady {
                flags,
                surface_id,
                buffer,
                seq,
                ..
            } => {
                let (width, height, stride) = size;
                let mut raw = vec![0; stride as usize * height as usize];
                std::fs::File::from(
                    std::os::fd::OwnedFd::try_clone(&buffers[buffer as usize]).unwrap(),
                )
                .read_exact_at(&mut raw, 0)
                .unwrap();
                client.release(surface_id, buffer, seq).unwrap();
                if flags.0 & FrameFlags::PLACEHOLDER != 0 {
                    continue;
                }
                let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
                for row in raw.chunks(stride as usize) {
                    pixels.extend_from_slice(&row[..width as usize * 4]);
                }
                return (width, height, pixels);
            }
            _ => {}
        }
    }
}

/// RO7 3 and 5 on the desktop image. The guest-side target makes the screen
/// assertions independent of the wallpaper, fonts and desktop theme.
fn check_desktop(agent: &mut AgentClient, display: &Path) {
    use vmlab_hv_display::{Capabilities, Client, Message};

    let fb = ok(agent, include_str!("support/raspi_fbdev_session.sh"));
    eprintln!("RO7 3: Raspberry Pi Desktop on X\n{fb}");
    // lxpanel-pi running does not mean the desktop has painted yet: wait for
    // a frame that is not one colour.
    let blank = |pixels: &[u8]| {
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| pixel[..3] == pixels[..3])
    };
    let (mut width, mut height, mut desktop) = frame(display);
    for _ in 0..SCREENS {
        if !blank(&desktop) {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
        (width, height, desktop) = frame(display);
    }
    assert!(!blank(&desktop), "the desktop framebuffer is blank");

    let probe = include_str!("support/raspi_fbdev_target.py");
    let target = ok(
        agent,
        &format!(
            "set -eu
cat > /var/tmp/ro7-target.py <<'PY'
{probe}
PY
systemd-run --quiet --unit=ro7-target --uid=pi \
    -p StandardOutput=truncate:/var/tmp/ro7-target.log -p StandardError=journal \
    --setenv=DISPLAY=:0 --setenv=XAUTHORITY=/home/pi/.Xauthority \
    --setenv=NO_AT_BRIDGE=1 \
    /usr/bin/python3 /var/tmp/ro7-target.py
until grep '^target ' /var/tmp/ro7-target.log 2>/dev/null; do
    if ! systemctl is-active --quiet ro7-target; then
        journalctl -u ro7-target -b --no-pager >&2
        exit 1
    fi
    sleep 1
done"
        ),
    );
    let point: Vec<u32> = target
        .split_whitespace()
        .skip(1)
        .map(|part| part.parse().unwrap())
        .collect();
    let &[x, y] = point.as_slice() else {
        panic!("expected the X11 target coordinates, got {target:?}");
    };
    assert!(x >= 120 && y >= 3 && x + 40 < width && y + 40 < height);

    let input = Client::connect(display, Capabilities(Capabilities::INPUT)).unwrap();
    let move_to = |x, y| {
        input
            .send(&Message::PointerAbs {
                x,
                y,
                width,
                height,
            })
            .unwrap();
    };
    let pixel = |pixels: &[u8], x, y| {
        let offset = ((y * width + x) * 4) as usize;
        <[u8; 3]>::try_from(&pixels[offset..offset + 3]).unwrap()
    };
    let blue = [255, 0, 0];
    let green = [0, 255, 0];
    let target_colour = |pixels: &[u8]| pixel(pixels, x + 40, y + 40);
    let cursor_visible = |pixels: &[u8]| {
        (y - 3..y + 16).any(|row| (x - 3..x + 16).any(|col| pixel(pixels, col, row) != blue))
    };
    let see = |description, matches: &dyn Fn(&[u8]) -> bool| {
        let mut last = ([0; 3], [0; 3]);
        for _ in 0..SCREENS {
            let (w, h, pixels) = frame(display);
            assert_eq!((w, h), (width, height), "X11 display mode changed");
            if matches(&pixels) {
                return;
            }
            last = (target_colour(&pixels), pixel(&pixels, x, y));
            // Let the USB report and X11 repaint reach the next capture.
            std::thread::sleep(Duration::from_millis(200));
        }
        panic!("RO7: screenshot did not show {description} (target and center BGR: {last:?})");
    };

    assert_ne!(
        target_colour(&desktop),
        blue,
        "the target covers the desktop"
    );
    move_to(x - 120, y);
    see("the blue target with the pointer outside it", &|pixels| {
        target_colour(pixels) == blue && !cursor_visible(pixels)
    });
    move_to(x, y);
    see("the pointer over the blue target", &|pixels| {
        target_colour(pixels) == blue && cursor_visible(pixels)
    });
    input.send(&Message::Buttons { mask: 1 }).unwrap();
    see("the target turning green after the click", &|pixels| {
        target_colour(pixels) == green
    });
    input.send(&Message::Buttons { mask: 0 }).unwrap();
    ok(agent, "systemctl stop ro7-target ro7-desktop");
    eprintln!("RO7 5: {width}x{height} framebuffer shows USB pointer motion and a click");
}

/// The machine of one test, its paths and its logs.
struct Run {
    child: Machine,
    control: Client,
    dir: tempfile::TempDir,
    serial_log: PathBuf,
    hv_log: PathBuf,
    agent_sock: PathBuf,
    started: Instant,
}

impl Run {
    fn serial(&self) -> String {
        String::from_utf8_lossy(&std::fs::read(&self.serial_log).unwrap_or_default()).into_owned()
    }

    fn diagnostics(&self) -> String {
        let serial = self.serial();
        let tail = serial
            .get(serial.len().saturating_sub(16 * 1024)..)
            .unwrap_or(&serial);
        let hv = std::fs::read_to_string(&self.hv_log).unwrap_or_default();
        let hv_tail = hv.get(hv.len().saturating_sub(8 * 1024)..).unwrap_or(&hv);
        format!("== serial (tail) ==\n{tail}\n== vmlab-hv (tail) ==\n{hv_tail}")
    }

    /// How many times the firmware stage has run: once at power-on and
    /// once at each reset.
    fn stage_runs(&self) -> usize {
        std::fs::read_to_string(&self.hv_log)
            .unwrap_or_default()
            .matches("raspi firmware stage: device tree:")
            .count()
    }

    fn ended(&mut self) -> bool {
        self.child.0.try_wait().unwrap().is_some()
    }

    /// Wait until the serial log, past `from`, has `line`; give where it
    /// ends.
    fn wait(&mut self, from: usize, line: &str) -> usize {
        loop {
            let log = self.serial();
            if let Some(at) = log.get(from..).and_then(|rest| rest.find(line)) {
                return from + at + line.len();
            }
            if self.ended() {
                panic!("the machine ended before {line:?}\n{}", self.diagnostics());
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    /// Connect to the agent, trying again until it answers.
    fn agent(&mut self) -> AgentClient {
        loop {
            match AgentClient::connect(&self.agent_sock, ATTEMPT) {
                Ok(agent) => return agent,
                Err(e) if self.ended() => {
                    panic!(
                        "the machine ended before the agent answered: {e}\n{}",
                        self.diagnostics()
                    )
                }
                Err(_) => {}
            }
        }
    }

    fn secs(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }
}

fn exec(agent: &mut AgentClient, script: &str) -> ExecOutput {
    agent
        .exec(&["sh", "-c", script], NO_LIMIT)
        .unwrap_or_else(|e| panic!("exec {script:?}: {e}"))
}

/// Run `script` and give its standard output; it must exit 0.
fn ok(agent: &mut AgentClient, script: &str) -> String {
    let out = exec(agent, script);
    assert_eq!(
        out.exit_code,
        0,
        "{script:?} exits 0\n== stdout ==\n{}\n== stderr ==\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn call(control: &mut Client, command: Ctrl) {
    let what = format!("{command:?}");
    let outcome = control.call(command).expect("a control call");
    assert!(matches!(outcome, Outcome::Ok { .. }), "{what}: {outcome:?}");
}

/// The value of the field `name` of `/proc/cpuinfo`.
fn cpuinfo_field<'a>(cpuinfo: &'a str, name: &str) -> &'a str {
    cpuinfo
        .lines()
        .find_map(|l| {
            l.strip_prefix(name)
                .map(|r| r.trim_start_matches([' ', '\t', ':']))
        })
        .unwrap_or_else(|| panic!("RO7 6: /proc/cpuinfo names its {name}\n{cpuinfo}"))
}

/// Start the machine of `board` on an overlay of `image` with RV2's
/// first-boot files, its network function on `switch`.
fn start(image: &Path, agent_bin: &Path, board: &Board, dir: tempfile::TempDir) -> Run {
    let card = dir.path().join("sd.qcow2");
    let gib = 1u64 << 30;
    let size = std::fs::metadata(image).unwrap().len();
    let card_size = size.div_ceil(gib) * gib + gib;
    vmlab_disk::ops::create_qcow2(&card, card_size, Some(image), Some("raw"))
        .expect("an overlay on the image");
    write_first_boot(image, &card, agent_bin, dir.path());
    let switch = dir.path().join("switch.sock");
    let serial_log = dir.path().join("serial.log");
    let agent_sock = dir.path().join("agent.sock");
    let desc = serde_json::json!({
        "name": board.name, "arch": "aarch64", "accel": "tcg",
        "machine": {"raspi": board.name},
        "vcpus": 4, "memory_mib": board.memory_mib,
        "boot": {"kind": "board_firmware"},
        "disks": [{"bus": "sd", "id": "sd0", "path": card, "format": "qcow2",
                   "read_only": false, "vmstate": true}],
        "nics": [{"model": board.nic, "mac": "52:54:00:52:c9:13",
                  "attachment": {"kind": "stream", "socket": switch}}],
        "ports": [{"name": "vmlab.agent.0", "socket": agent_sock, "transport": "com2"}],
        "display": {"device": "bcm2835-fb", "pci": {"bus": 0, "device": 0, "function": 0},
                    "rom": null},
        "serial_log": serial_log,
    });
    let machine = dir.path().join("machine.json");
    std::fs::write(&machine, serde_json::to_vec_pretty(&desc).unwrap()).unwrap();
    let control_path = dir.path().join("control.sock");
    let hv_log = dir.path().join("hv.log");
    let log_file = std::fs::File::create(&hv_log).unwrap();
    let started = Instant::now();
    let mut child = Machine(
        Command::new(raspi_binary())
            .env("RUST_LOG", "info")
            .arg("--machine")
            .arg(&machine)
            .arg("--control")
            .arg(&control_path)
            .stdout(Stdio::from(log_file.try_clone().unwrap()))
            .stderr(Stdio::from(log_file))
            .spawn()
            .expect("spawn vmlab-hv"),
    );
    let control = loop {
        if let Ok(client) = Client::connect(&control_path) {
            break client;
        }
        if child.0.try_wait().unwrap().is_some() {
            panic!(
                "vmlab-hv ended before it served its control socket\n{}",
                std::fs::read_to_string(&hv_log).unwrap_or_default()
            );
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    Run {
        child,
        control,
        dir,
        serial_log,
        hv_log,
        agent_sock,
        started,
    }
}

/// RO4 and RO7 of `which` on `board`.
fn acceptance(which: &Image, board: &Board) {
    let (Some(image), Some(agent_bin)) = (input(which.var), input("VMLAB_HV_TEST_RASPI_AGENT"))
    else {
        eprintln!(
            "skipping: set {} and VMLAB_HV_TEST_RASPI_AGENT (just raspi-b1-ro4 in hv/)",
            which.var
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix(&format!(
            "hv-s1-raspi-b1-ro4-{}-{}-",
            which.name, board.name
        ))
        .tempdir()
        .unwrap();
    // The board's network function on a peer that gives the lease (RC12's).
    let _peer = TcpPeer::bind(&dir.path().join("switch.sock"), 4096).expect("the test peer");
    let (_, _, root_before) = partitions(&image);
    let mut run = start(&image, &agent_bin, board, dir);
    let tag = format!("{} on {}", which.name, board.name);

    // RO7 3: the serial login.
    let login = run.wait(0, LOGIN);
    let first = run.serial();
    eprintln!("RO4 {tag}: the serial login at {:.1} s", run.secs());

    // RO4: agent ready with the first-boot files (RO7 9).
    let mut agent = run.agent();
    eprintln!(
        "RO4 {tag}: agent ready at {:.1} s ({} {})",
        run.secs(),
        agent.info().os,
        agent.info().agent_version
    );
    // RO7 1: the kernel's log from its first line, on the serial console
    // unless the image's command line says `quiet` (the desktop's does, as
    // on a real board), and whole in the kernel's buffer.
    let cmdline = ok(&mut agent, "cat /proc/cmdline");
    let quiet = cmdline.split_whitespace().any(|word| word == "quiet");
    let dmesg_head = ok(&mut agent, "dmesg | head -n 5");
    let model_line = format!("Machine model: {}", board.model);
    assert!(
        dmesg_head
            .lines()
            .next()
            .is_some_and(|l| l.contains(BOOTING))
            && dmesg_head.contains(&model_line),
        "RO7 1: the kernel's log starts with its first line\n{dmesg_head}"
    );
    if !quiet {
        assert!(
            first.trim_start().starts_with('[')
                && first.contains(BOOTING)
                && first.contains(&model_line),
            "RO7 1: the serial console has the kernel log from its first line\n{}",
            first.get(..first.len().min(2048)).unwrap_or_default()
        );
    }
    eprintln!(
        "RO7 1 {tag}: the kernel log from its first line in dmesg; on the serial console: {}",
        if quiet {
            "no, the command line says quiet"
        } else {
            "yes"
        }
    );
    // RO7 10.
    assert_eq!(ok(&mut agent, "nproc").trim(), "4", "RO7 10: four cores");
    eprintln!("RO7 10 {tag}: four cores online");
    // RO7 6.
    let cpuinfo = ok(&mut agent, "cat /proc/cpuinfo");
    let model = cpuinfo_field(&cpuinfo, "Model").to_string();
    assert!(model.starts_with(board.model), "RO7 6: {model:?}");
    let revision = cpuinfo_field(&cpuinfo, "Revision").to_string();
    assert_eq!(revision, board.revision, "RO7 6: the revision");
    let throttled = exec(
        &mut agent,
        "command -v vcgencmd >/dev/null || { echo no vcgencmd; exit 127; }; vcgencmd get_throttled",
    );
    let answer = String::from_utf8_lossy(&throttled.stdout)
        .trim()
        .to_string();
    eprintln!(
        "RO7 6 {tag}: model {model:?}, revision {revision}, vcgencmd get_throttled: exit {} {answer} {}",
        throttled.exit_code,
        String::from_utf8_lossy(&throttled.stderr).trim()
    );
    if answer.starts_with("throttled=") {
        assert_eq!(answer, "throttled=0x0", "RO7 6: vcgencmd get_throttled");
    }
    // RO7 2.
    let root = ok(&mut agent, "findmnt -n -o SOURCE /");
    assert_eq!(
        root.trim(),
        "/dev/mmcblk0p2",
        "RO7 2: the root on the SD card"
    );
    let root_size: u64 = ok(&mut agent, "blockdev --getsize64 /dev/mmcblk0p2")
        .trim()
        .parse()
        .unwrap();
    assert!(
        root_size > root_before,
        "RO7 2: the first boot grew the root partition: {root_size} after, {root_before} before"
    );
    eprintln!("RO7 2 {tag}: the root partition grew from {root_before} to {root_size} bytes");

    // RO3 without the QEMU side.
    let dmesg = ok(&mut agent, "dmesg");
    if let Some(out) = std::env::var_os("VMLAB_HV_TEST_RASPI_RO4_OUT") {
        let out = PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        let name = format!("{}-{}", which.name, board.name);
        std::fs::write(out.join(format!("{name}.dmesg")), &dmesg).unwrap();
        std::fs::write(out.join(format!("{name}.serial")), run.serial()).unwrap();
        let _ = std::fs::copy(&run.hv_log, out.join(format!("{name}.hv.log")));
    }
    for line in PROBED {
        assert!(
            dmesg.contains(line),
            "RO3: a T1 device has not bound: no {line:?}\n{dmesg}"
        );
    }
    let errors = probe_errors(&dmesg);
    assert!(
        errors.is_empty(),
        "RO3: probe errors of T1 devices:\n{}",
        errors.join("\n")
    );
    if board.name == PI3B.name && which.name == LITE.name {
        let domains = "Broadcom BCM2835 power domains driver";
        assert!(
            dmesg.contains(domains),
            "BCM2837 power domains did not register"
        );
        let deferred: Vec<_> = dmesg
            .lines()
            .filter(|line| line.contains("deferred probe pending"))
            .filter(|line| {
                ["led-act", "virtgpio", "power domain", "3f980000.usb"]
                    .iter()
                    .any(|device| line.contains(device))
            })
            .collect();
        assert!(deferred.is_empty(), "deferred BCM2837 probes: {deferred:?}");
        let led = ok(
            &mut agent,
            "test -r /sys/class/leds/ACT/brightness && ls /sys/class/leds",
        );
        assert!(
            led.lines().any(|line| line == "ACT"),
            "activity LED missing: {led}"
        );
        eprintln!("RO3 {tag}: {domains}; leds-gpio registered ACT");
    }
    eprintln!(
        "RO3 {tag}: each T1 device bound ({} lines), no probe error",
        PROBED.len()
    );
    // RO7 5, the guest's half: which driver runs the DWC2, and the
    // keyboard's line (one of PROBED).
    let usb = ok(
        &mut agent,
        "basename \"$(readlink /sys/bus/platform/devices/3f980000.usb/driver)\"",
    );
    eprintln!(
        "RO7 5 {tag}: the DWC2 under {}; the keyboard: {}",
        usb.trim(),
        dmesg
            .lines()
            .find(|line| line.contains(KEYBOARD))
            .unwrap_or_default()
    );

    // RO7 4, its machine half: the board's network function, bound by its
    // driver, gets the peer's lease.
    let driver = ok(
        &mut agent,
        "basename \"$(readlink /sys/class/net/eth0/device/driver)\"",
    );
    assert_eq!(driver.trim(), board.driver, "RO7 4: the driver of eth0");
    let lease = LEASE_IP.to_string();
    let address = ok(
        &mut agent,
        &format!(
            "while ! ip -4 -o addr show | grep -q 'inet {lease}/'; do sleep 1; done; ip -4 -o addr show | grep 'inet {lease}/'"
        ),
    );
    eprintln!(
        "RO7 4 {tag}: eth0 on {}, the lease: {}",
        board.driver,
        address.trim()
    );

    // RO7 3 and 5 on the framebuffer, once cloud-init has stopped writing
    // to it: Enter on the USB keyboard behind the DWC2's hub makes the
    // getty of tty1 print its prompt again, and a name typed there makes it
    // ask for the password.
    ok(
        &mut agent,
        "cloud-init status --wait >/dev/null 2>&1 || true",
    );
    eprintln!("RO7 3 {tag}: cloud-init is done at {:.1} s", run.secs());
    let display = run.dir.path().join("display.sock");
    if which.keys {
        type_keys(&display, &["ret"]);
        let text = screen_shows(&display, "login");
        eprintln!(
            "RO7 3 {tag}: Enter typed; the framebuffer reads:\n{}",
            text.as_deref().unwrap_or("(no tesseract)")
        );
        type_keys(&display, &["v", "m", "l", "a", "b", "ret"]);
        let text = screen_shows(&display, "password");
        eprintln!(
            "RO7 5 {tag}: the name typed on the USB keyboard reached the getty of tty1; the framebuffer reads:\n{}",
            text.as_deref().unwrap_or("(no tesseract)")
        );
    } else {
        check_desktop(&mut agent, &display);
    }

    // RO7 8: an online snapshot while a copy runs.
    let sum = ok(
        &mut agent,
        "head -c 268435456 /dev/urandom > /var/tmp/ro7.src && sha256sum < /var/tmp/ro7.src",
    );
    ok(
        &mut agent,
        "rm -f /var/tmp/ro7.dst /var/tmp/ro7.done; \
         setsid sh -c 'cp /var/tmp/ro7.src /var/tmp/ro7.dst && sync && touch /var/tmp/ro7.done' \
         </dev/null >/dev/null 2>&1 &",
    );
    let saved = Instant::now();
    call(
        &mut run.control,
        Ctrl::SnapshotSave {
            name: "copy".into(),
        },
    );
    eprintln!(
        "RO7 8 {tag}: saved during the copy in {:.1} s",
        saved.elapsed().as_secs_f64()
    );
    let done = "while [ ! -e /var/tmp/ro7.done ]; do sleep 1; done; sha256sum < /var/tmp/ro7.dst";
    let after_save = ok(&mut agent, done);
    assert_eq!(after_save, sum, "RO7 8: the copy after the save");
    let loaded = Instant::now();
    call(
        &mut run.control,
        Ctrl::SnapshotLoad {
            name: "copy".into(),
        },
    );
    eprintln!(
        "RO7 8 {tag}: loaded in {:.1} s",
        loaded.elapsed().as_secs_f64()
    );
    if agent.resync(ATTEMPT).is_err() {
        drop(agent);
        agent = run.agent();
    }
    let after_load = ok(&mut agent, done);
    assert_eq!(after_load, sum, "RO7 8: the copy after the load");
    ok(
        &mut agent,
        "rm -f /var/tmp/ro7.src /var/tmp/ro7.dst /var/tmp/ro7.done",
    );
    eprintln!("RO7 8 {tag}: the copy ended with the right sum after the save and after the load");

    // RO7 7: reboot, then power off. The reset runs the firmware stage
    // again (RF9).
    let before = run.serial().len().max(login);
    let stages = run.stage_runs();
    agent
        .shutdown("reboot", NO_LIMIT)
        .expect("the agent reboots");
    drop(agent);
    while run.stage_runs() == stages {
        if run.ended() {
            panic!(
                "the machine ended instead of rebooting\n{}",
                run.diagnostics()
            );
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    // The kernel's first line is not on the serial console of an image
    // whose command line says `quiet`.
    let again = if quiet {
        before
    } else {
        run.wait(before, BOOTING)
    };
    run.wait(again, LOGIN);
    let mut agent = run.agent();
    let model = ok(&mut agent, "tr -d '\\0' < /proc/device-tree/model");
    assert!(model.starts_with(board.model), "{model}");
    eprintln!(
        "RO7 7 {tag}: the reboot came back to the login and the agent at {:.1} s",
        run.secs()
    );
    // Where a power-off stops, it says so on the serial log: the kernel's
    // and systemd's messages go to the console from here on.
    exec(
        &mut agent,
        "echo 8 > /proc/sys/kernel/printk; systemd-analyze set-log-target console >/dev/null 2>&1; \
         systemd-analyze set-log-level info >/dev/null 2>&1; true",
    );
    agent
        .shutdown("powerdown", NO_LIMIT)
        .expect("the agent powers off");
    drop(agent);
    let status = run.child.0.wait().unwrap();
    assert!(
        status.success(),
        "RO7 7: a power-off ends the machine with exit 0: {status}\n{}",
        run.diagnostics()
    );
    eprintln!(
        "RO7 7 {tag}: the power-off ended the machine at {:.1} s",
        run.secs()
    );
}

macro_rules! ro4 {
    ($name:ident, $board:expr) => {
        ro4!($name, LITE, $board);
    };
    ($name:ident, $image:expr, $board:expr) => {
        #[test]
        #[cfg_attr(
            vmlab_ci_no_host_assets,
            ignore = "requires the Raspberry Pi images and the linux-aarch64 agent (just raspi-b1-ro4)"
        )]
        fn $name() {
            acceptance(&$image, &$board);
        }
    };
}

ro4!(raspberry_pi_os_lite_reaches_agent_ready_on_the_pi_3b, PI3B);
ro4!(
    raspberry_pi_os_lite_reaches_agent_ready_on_the_pi_3b_plus,
    PI3BPLUS
);
ro4!(
    raspberry_pi_os_lite_reaches_agent_ready_on_the_pi_3a_plus,
    PI3APLUS
);
ro4!(raspberry_pi_os_lite_reaches_agent_ready_on_the_cm3, CM3);
ro4!(
    raspberry_pi_os_lite_reaches_agent_ready_on_the_cm3_plus,
    CM3PLUS
);
ro4!(
    raspberry_pi_os_lite_reaches_agent_ready_on_the_zero_2_w,
    ZERO2W
);
ro4!(
    raspberry_pi_os_desktop_reaches_agent_ready_on_the_pi_3b,
    DESKTOP,
    PI3B
);
ro4!(ubuntu_server_reaches_agent_ready_on_the_pi_3b, UBUNTU, PI3B);

#[test]
fn the_user_data_gains_the_default_user_and_one_runcmd() {
    let lite = "#cloud-config\n# users:\n#- name: pi\n";
    let out = user_data(lite);
    assert!(out.starts_with(lite));
    assert!(out.contains("users:\n- default\n"));
    assert_eq!(out.matches("runcmd:").count(), 1);
    let ubuntu = "#cloud-config\nusers:\n- default\n";
    assert_eq!(user_data(ubuntu).matches("users:").count(), 1);
}

#[test]
fn a_t1_probe_error_of_group_b1_is_refused() {
    let log = "[    1.0] dwc_otg 3f980000.usb: DWC OTG Controller\n\
               [    2.0] mmc0: error -110 whilst initialising SD card\n\
               [    3.0] vc4-drm gpu: failed to bind\n";
    assert_eq!(
        probe_errors(log),
        vec!["[    2.0] mmc0: error -110 whilst initialising SD card"]
    );
    let dwc2 = "[    1.0] dwc2 3f980000.usb: supply vusb_d not found, using dummy regulator\n\
                [    2.0] dwc2 3f980000.usb: dwc2_hcd_init: error -12\n";
    assert_eq!(
        probe_errors(dwc2),
        vec!["[    2.0] dwc2 3f980000.usb: dwc2_hcd_init: error -12"]
    );
}
