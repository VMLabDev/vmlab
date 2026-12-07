//! S1 for the boot stage of a macOS kernel collection on the Apple M1
//! machine (phase macos-m1, card MC3, F1 of
//! `hv/docs/plans/phase-macos-m1/DESIGN.md`).
//!
//! No Apple file: the test kernel is ours (`asahi/macos-test-kernel.S`), a
//! flat image that the test packs into a kernel collection
//! (`vmlab_hv_firmware::apple::testing`), packs that into an LZFSE stream
//! and an Image4 payload, and writes beside a made-up trust cache and SEP
//! firmware into a temporary directory. vmlab-hv's boot stage unwraps and
//! unpacks the kernel file, lays out the boot set and enters the kernel;
//! the kernel prints on the serial port the fields of the boot arguments,
//! its exception level, the state of SPRR and GXF, and the memory map of
//! the device tree, which the test checks against the layout of L2d.
//!
//! No test has a time limit of its own: each waits for its line, or for the
//! machine to end.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use vmlab_hv_firmware::apple::testing;
use vmlab_hv_proto::client::Client;
use vmlab_hv_proto::control::{Command as Ctrl, Outcome};
use vmlab_hv_tests::hv_binary;
use vmlab_hv_vmm::apple::kernel_collection::{BLOCK, KVA_BASE, REGION, SLIDES};
use vmlab_hv_vmm::apple::{framebuffer_base, map};

#[path = "asahi/macos_test_kernel.rs"]
mod test_kernel;

/// The process of the machine, killed when the test ends early.
struct Machine(std::process::Child);

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Where the kernel collection is linked: XNU's link address (T3).
const LINK: u64 = 0xffff_fe00_0700_4000;
const PAGE: u64 = 0x4000;
const CMDLINE: &str = "-v serial=3 debug=0x14e";
const TRUST_CACHE: &[u8] = b"a made-up static trust cache: no byte of an Apple file";
const MEMORY: u64 = 8 << 30;

/// The SEP firmware: made-up bytes.
fn sep_firmware() -> Vec<u8> {
    (0..0x2345u32).map(|at| (at * 13) as u8).collect()
}

/// The boot set in `dir`: the kernel file (an `IM4P` holding an LZFSE
/// stream of the kernel collection), the trust cache (an `IM4P`), and the
/// SEP firmware.
fn boot_set(dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let collection = testing::kernel_collection(LINK, &test_kernel::IMAGE, 2);
    let kernel = testing::im4p(
        "krnl",
        &testing::lzfse_raw(&collection),
        Some((1, collection.len() as u64)),
    );
    let paths = (
        dir.join("kernelcache"),
        dir.join("trust-cache"),
        dir.join("sep-firmware"),
    );
    std::fs::write(&paths.0, kernel).unwrap();
    std::fs::write(&paths.1, testing::im4p("trst", TRUST_CACHE, None)).unwrap();
    std::fs::write(&paths.2, sep_firmware()).unwrap();
    paths
}

struct Running {
    child: Machine,
    control: Client,
    serial_log: PathBuf,
    hv_log: PathBuf,
}

impl Running {
    fn start(dir: &Path, boot: serde_json::Value, cpu_model: &str) -> Self {
        let serial_log = dir.join("serial.log");
        let desc = serde_json::json!({
            "name": "j274", "arch": "aarch64", "accel": "tcg", "machine": {"apple": "j274"},
            "cpu_model": cpu_model, "vcpus": 1, "memory_mib": MEMORY >> 20,
            "boot": boot,
            "disks": [], "nics": [], "ports": [],
            "serial_log": serial_log,
        });
        let machine = dir.join("machine.json");
        std::fs::write(&machine, serde_json::to_vec_pretty(&desc).unwrap()).unwrap();
        let control_path = dir.join("control.sock");
        let hv_log = dir.join("hv.log");
        let log_file = std::fs::File::create(&hv_log).unwrap();
        let mut child = Machine(
            Command::new(hv_binary())
                .env("VMLAB_HV_LOG", "warn,vmlab_hv_vmm::apple=info")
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
        Self {
            child,
            control,
            serial_log,
            hv_log,
        }
    }

    fn serial(&self) -> String {
        String::from_utf8_lossy(&std::fs::read(&self.serial_log).unwrap_or_default()).into_owned()
    }

    fn diagnostics(&self) -> String {
        format!(
            "== serial ==\n{}\n== vmlab-hv ==\n{}",
            self.serial(),
            std::fs::read_to_string(&self.hv_log).unwrap_or_default()
        )
    }

    /// The serial log once it holds one of `lines`.
    fn wait_for_any(&mut self, lines: &[&str]) -> String {
        loop {
            let log = self.serial();
            if lines.iter().any(|line| log.contains(line)) {
                return log;
            }
            if self.child.0.try_wait().unwrap().is_some() {
                panic!("the machine ended before {lines:?}\n{}", self.diagnostics());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn quit(mut self) {
        let outcome = self.control.call(Ctrl::Quit).expect("quit");
        assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
        let status = loop {
            if let Some(status) = self.child.0.try_wait().unwrap() {
                break status;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(
            status.success(),
            "quit must exit 0: {status}\n{}",
            self.diagnostics()
        );
    }
}

/// The memory map the kernel prints: each name with its address and size.
type MemoryMap = BTreeMap<String, (u64, u64)>;

/// The lines `<name> <hex>` of the kernel's output, by name, its memory
/// map and its command line.
fn fields(log: &str) -> (BTreeMap<String, u64>, MemoryMap, String) {
    let mut values = BTreeMap::new();
    let mut memory_map = BTreeMap::new();
    let mut cmdline = String::new();
    for line in log.lines() {
        let words: Vec<&str> = line.split(' ').collect();
        match words.as_slice() {
            ["memory-map", name, address, size] => {
                let hex = |text: &str| u64::from_str_radix(text, 16).unwrap();
                memory_map.insert(name.to_string(), (hex(address), hex(size)));
            }
            ["cmdline", ..] => cmdline = line["cmdline ".len()..].to_string(),
            [name, value] if value.len() == 16 => {
                if let Ok(value) = u64::from_str_radix(value, 16) {
                    values.insert(name.to_string(), value);
                }
            }
            _ => {}
        }
    }
    (values, memory_map, cmdline)
}

#[test]
fn the_test_kernel_finds_the_boot_arguments_the_level_and_the_memory_map_of_l2() {
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-macos-")
        .tempdir()
        .unwrap();
    let (kernelcache, trust_cache, sep) = boot_set(dir.path());
    let boot = serde_json::json!({
        "kind": "apple_kernel_collection", "kernelcache": kernelcache,
        "trust_cache": trust_cache, "sep_firmware": sep, "cmdline": CMDLINE,
    });
    let mut machine = Running::start(dir.path(), boot, "apple-m1");
    let log = machine.wait_for_any(&[
        "macos test kernel: end\n",
        "macos test kernel: no /chosen/memory-map\n",
    ]);
    assert!(
        log.contains("macos test kernel: end\n"),
        "{}",
        machine.diagnostics()
    );
    let (values, memory_map, cmdline) = fields(&log);
    let value = |name: &str| {
        *values
            .get(name)
            .unwrap_or_else(|| panic!("no {name}\n{}", machine.diagnostics()))
    };

    // L2e: the boot arguments.
    assert_eq!(value("revision"), 2);
    assert_eq!(value("version"), 2);
    assert_eq!(value("phys_base"), map::RAM);
    let framebuffer = framebuffer_base(MEMORY).unwrap();
    assert_eq!(value("mem_size"), framebuffer - map::RAM);
    assert_eq!(value("mem_size_actual"), MEMORY);
    let virt_base = value("virt_base");
    let slide = virt_base - KVA_BASE;
    assert_eq!(slide % BLOCK, 0, "the slide {slide:#x}");
    assert!(slide < SLIDES * BLOCK, "the slide {slide:#x}");
    assert_eq!(value("devtree"), virt_base + (REGION - map::RAM));
    assert_eq!(cmdline, CMDLINE);

    // L2f: EL2, SPRR and GXF on.
    assert_eq!(value("level"), 2);
    assert_eq!(value("sprr_config"), 1);
    assert_eq!(value("gxf_config"), 1);

    // L2d and V3a: the layout, as the tree's memory map names it.
    let tree_size = value("devtree_size");
    assert_eq!(tree_size % PAGE, 0);
    assert_eq!(memory_map["DeviceTree"], (REGION, tree_size));
    let trust_at = REGION + tree_size;
    assert_eq!(
        memory_map["TrustCache"],
        (trust_at, TRUST_CACHE.len() as u64)
    );
    let image_at = (trust_at + TRUST_CACHE.len() as u64).next_multiple_of(PAGE);
    assert_eq!(memory_map["Kernel-mach_header"], (image_at, 0));
    // The collection: a header page, a text page, two pages of zeros.
    let sep_at = image_at + 4 * PAGE;
    assert_eq!(memory_map["SEPFW"], (sep_at, sep_firmware().len() as u64));
    let boot_args_at = (sep_at + sep_firmware().len() as u64).next_multiple_of(PAGE);
    assert_eq!(memory_map["BootArgs"], (boot_args_at, PAGE));
    assert_eq!(value("top_of_kernel_data"), boot_args_at + PAGE);
    assert_eq!(memory_map.len(), 5, "{memory_map:?}");

    // The boot stage says what it read: the container and the stream.
    let hv_log = std::fs::read_to_string(&machine.hv_log).unwrap();
    assert!(
        hv_log.contains("enters the kernel collection") && hv_log.contains("unpacked from LZFSE"),
        "{hv_log}"
    );
    machine.quit();
}

#[test]
fn a_kernel_collection_is_refused_on_the_cpu_of_the_bring_up() {
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-macos-")
        .tempdir()
        .unwrap();
    let (kernelcache, trust_cache, sep) = boot_set(dir.path());
    let desc = serde_json::json!({
        "name": "j274", "arch": "aarch64", "accel": "tcg", "machine": {"apple": "j274"},
        "cpu_model": "vmlab-v8.0", "vcpus": 1, "memory_mib": MEMORY >> 20,
        "boot": {
            "kind": "apple_kernel_collection", "kernelcache": kernelcache,
            "trust_cache": trust_cache, "sep_firmware": sep,
        },
        "disks": [], "nics": [], "ports": [],
        "serial_log": dir.path().join("serial.log"),
    });
    let machine = dir.path().join("machine.json");
    std::fs::write(&machine, serde_json::to_vec_pretty(&desc).unwrap()).unwrap();
    let output = Command::new(hv_binary())
        .arg("--machine")
        .arg(&machine)
        .arg("--control")
        .arg(dir.path().join("control.sock"))
        .output()
        .expect("run vmlab-hv");
    assert!(!output.status.success());
    let text = String::from_utf8_lossy(&output.stderr).into_owned()
        + &String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("cpu_model apple-m1"), "{text}");
}
