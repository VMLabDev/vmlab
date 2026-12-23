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
//! Card MC4 adds the user's tree: a made-up tree with the template flag
//! (`vmlab_hv_vmm::apple::macos_tree::testing`), which the boot stage
//! checks against the machine (V4) and fills (V3), and which the kernel
//! prints the properties of; and the stop mode of P2 at an Apple register
//! with no row.
//!
//! No test has a time limit of its own: each waits for its line, or for the
//! machine to end.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use vmlab_hv_firmware::apple::{adt, testing};
use vmlab_hv_proto::client::Client;
use vmlab_hv_proto::control::{Command as Ctrl, Outcome};
use vmlab_hv_tests::hv_binary;
use vmlab_hv_vmm::apple::kernel_collection::{BLOCK, KVA_BASE, REGION, SLIDES};
use vmlab_hv_vmm::apple::macos_tree::testing as made_up;
use vmlab_hv_vmm::apple::{IbootMemory, PANIC_SIZE, framebuffer_base, map, panic_base};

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
/// The trust cache region: the table of one module (a count and an offset,
/// card MC6d) and the module.
const TRUST_REGION: u64 = 8 + TRUST_CACHE.len() as u64;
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
        Self::start_with(dir, boot, cpu_model, None)
    }

    /// The machine with `display`, when it has one.
    fn start_with(
        dir: &Path,
        boot: serde_json::Value,
        cpu_model: &str,
        display: Option<serde_json::Value>,
    ) -> Self {
        Self::start_vcpus(dir, boot, cpu_model, display, 2)
    }

    /// The machine with `vcpus` vCPUs.
    fn start_vcpus(
        dir: &Path,
        boot: serde_json::Value,
        cpu_model: &str,
        display: Option<serde_json::Value>,
        vcpus: u32,
    ) -> Self {
        let serial_log = dir.join("serial.log");
        let mut desc = serde_json::json!({
            "name": "j274", "arch": "aarch64", "accel": "tcg", "machine": {"apple": "j274"},
            "cpu_model": cpu_model, "vcpus": vcpus, "memory_mib": MEMORY >> 20,
            "boot": boot,
            "disks": [], "nics": [], "ports": [],
            "serial_log": serial_log,
        });
        if let Some(display) = display {
            desc["display"] = display;
        }
        let machine = dir.join("machine.json");
        std::fs::write(&machine, serde_json::to_vec_pretty(&desc).unwrap()).unwrap();
        let control_path = dir.join("control.sock");
        let hv_log = dir.join("hv.log");
        let log_file = std::fs::File::create(&hv_log).unwrap();
        let mut child = Machine(
            Command::new(hv_binary())
                .env(
                    "VMLAB_HV_LOG",
                    "warn,vmlab_hv_vmm::apple=info,vmlab_hv_devices::apple::sep=info",
                )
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
    // The panic region is right below the framebuffer (V3o), and
    // `mem_size` ends at the regions that the boot stage keeps below it
    // for the display's DARTs (V3u, V3v: 148 pages), for the first
    // segment of the GPU coprocessor's firmware (V3x: 19 pages) and for
    // the segments and the region of the NVMe coprocessor (V3z: 1, 2 and
    // 4 pages) and for the two segments of each display coprocessor's
    // firmware (V3ac: 1 and 2 pages, twice).
    let panic = panic_base(MEMORY).unwrap();
    assert_eq!(panic + PANIC_SIZE, framebuffer_base(MEMORY).unwrap());
    let iboot = IbootMemory::of(MEMORY).unwrap();
    assert_eq!(
        iboot.base,
        panic - (148 + 19 + 1 + 2 + 4 + 2 * (1 + 2)) * PAGE
    );
    assert_eq!(value("mem_size"), iboot.base - map::RAM);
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
    assert_eq!(memory_map["TrustCache"], (trust_at, TRUST_REGION));
    let image_at = (trust_at + TRUST_REGION).next_multiple_of(PAGE);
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

/// The user's tree in `dir`, an `IM4P` of the type `dtre` holding `tree`
/// (card MC4).
fn tree_file(dir: &Path, tree: &adt::Foreign) -> PathBuf {
    let path = dir.join("device-tree");
    let bytes = adt::encode_foreign(tree).unwrap();
    std::fs::write(&path, testing::im4p("dtre", &bytes, None)).unwrap();
    path
}

/// The boot of the boot set in `dir` with the user's tree `tree`.
fn boot_with_tree(dir: &Path, tree: &adt::Foreign, stop: bool) -> serde_json::Value {
    let (kernelcache, trust_cache, sep) = boot_set(dir);
    serde_json::json!({
        "kind": "apple_kernel_collection", "kernelcache": kernelcache,
        "trust_cache": trust_cache, "sep_firmware": sep, "cmdline": CMDLINE,
        "device_tree": tree_file(dir, tree), "stop_at_unknown": stop,
    })
}

/// The properties the kernel prints of `node`: each name with its size and
/// its first 8 bytes, the bytes past the size zero.
fn printed(log: &str, node: &str) -> BTreeMap<String, (u64, u64)> {
    let hex = |text: &str| u64::from_str_radix(text, 16).unwrap();
    log.lines()
        .filter_map(
            |line| match line.split(' ').collect::<Vec<_>>().as_slice() {
                [label, name, size, value] if *label == node && size.len() == 16 => {
                    let size = hex(size);
                    let value = hex(value);
                    let kept = if size >= 8 {
                        value
                    } else {
                        value & ((1 << (8 * size)) - 1)
                    };
                    Some((name.to_string(), (size, kept)))
                }
                _ => None,
            },
        )
        .collect()
}

/// Seam of card MC4 (F1): the test kernel of MC3 reads the user's tree as
/// the boot stage filled it (V3), its memory map as the layout wrote it,
/// and the access where the tree names a node and the machine has no
/// device is named in the log by that node (HM2).
#[test]
fn the_test_kernel_reads_the_filled_properties_of_the_user_tree() {
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-macos-")
        .tempdir()
        .unwrap();
    // The nodes of V3p as a restore image's tree has them: a made-up
    // phandle each and nothing else (card #2684).
    let mut tree = made_up::made_up_tree();
    let lock_regs = adt::Node::new("lock-regs").with(
        adt::Node::new("amcc")
            .u32("AAPL,phandle", 0x72)
            .with(adt::Node::new("amcc-ctrr-a").u32("AAPL,phandle", 0x71)),
    );
    let chosen = tree.root.at_mut("/chosen").unwrap();
    *chosen = chosen.clone().with(lock_regs);
    // The SEP's nub with the child of the removal table (MQ4 = O1, card
    // #2814): a made-up property and nothing else.
    let sep = tree.root.at_mut("/arm-io/sep").unwrap();
    *sep = sep
        .clone()
        .with(adt::Node::new("iop-sep-nub").with(adt::Node::new("xART").u32("made-up", 1)));
    let boot = boot_with_tree(dir.path(), &tree, false);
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
    let placeholder = u64::from_le_bytes([made_up::PLACEHOLDER; 8]);
    let chosen = printed(&log, "chosen");
    let get = |node: &BTreeMap<String, (u64, u64)>, name: &str| {
        *node
            .get(name)
            .unwrap_or_else(|| panic!("no {name}\n{}", machine.diagnostics()))
    };
    // V3b.
    assert_eq!(get(&chosen, "dram-base"), (8, map::RAM));
    assert_eq!(get(&chosen, "dram-size"), (8, MEMORY));
    let (size, seed) = get(&chosen, "random-seed");
    assert_eq!(size, 32);
    assert_ne!(seed, placeholder);
    // V3c: the first 8 bytes of the version string.
    let (_, version) = get(&chosen, "firmware-version");
    assert_eq!(&version.to_le_bytes(), b"iBoot-84");
    // V3d: the tree's chip and board, the machine's unique number.
    assert_eq!(get(&chosen, "chip-id"), (4, 0x8103));
    assert_eq!(get(&chosen, "board-id"), (4, u64::from(made_up::BOARD_ID)));
    let (size, unique) = get(&chosen, "unique-chip-id");
    assert_eq!(size, 8);
    assert_ne!(unique, placeholder);
    // V3e, and a pending V3f that stays as the file has it.
    assert_eq!(get(&chosen, "effective-production-status-ap"), (4, 1));
    assert_eq!(get(&chosen, "boot-manifest-hash"), (48, placeholder));
    // V3j: a made-up MAC address, locally administered.
    let (size, mac) = get(&chosen, "mac-address-wifi0");
    assert_eq!((size, mac & 0xff), (6, 0x02));
    // V3i and V3n.
    assert_eq!(
        get(&printed(&log, "cpu0"), "state"),
        (8, u64::from_le_bytes(*b"running\0"))
    );
    assert_eq!(
        get(&printed(&log, "cpu1"), "state"),
        (8, u64::from_le_bytes(*b"waiting\0"))
    );
    // V3r (card #2726): the fixed clock of 24 MHz on the CPU that boots,
    // which the made-up tree lacks as the file of a restore image does,
    // and on no other CPU.
    assert_eq!(
        get(&printed(&log, "cpu0"), "fixed-frequency"),
        (8, 24_000_000)
    );
    assert!(!printed(&log, "cpu1").contains_key("fixed-frequency"));
    assert_eq!(
        get(&printed(&log, "defaults"), "serial-device"),
        (4, u64::from(made_up::UART0_PHANDLE))
    );
    // V3a: the layout's entries, and the tree's other template as zeros.
    let (values, memory_map, _) = fields(&log);
    let tree_size = values["devtree_size"];
    assert_eq!(memory_map["DeviceTree"], (REGION, tree_size));
    assert_eq!(memory_map["preoslog"], (0, 0));
    assert_eq!(memory_map.len(), 6, "{memory_map:?}");
    // V3p (card #2684): the lock-regs nodes as the reading fills them,
    // the phandle kept, and the lock block where they point: plane 1's
    // lower limit kept what was written before the lock and dropped the
    // write after it, and the register of the cache status, the enable of
    // the memory cache, keeps the ways written under its mask (card #2739).
    let amcc = printed(&log, "amcc");
    assert_eq!(get(&amcc, "aperture-count"), (4, 1));
    assert_eq!(get(&amcc, "aperture-phys-addr"), (8, 0x2_0000_0000));
    assert_eq!(get(&amcc, "plane-count"), (4, 4));
    assert_eq!(get(&amcc, "plane-stride"), (4, 0x4_0000));
    assert_eq!(get(&amcc, "cache-status-reg-value"), (4, 0));
    assert_eq!(get(&amcc, "AAPL,phandle"), (4, 0x72));
    assert_eq!(amcc.len(), 12, "{amcc:?}");
    let ctrr = printed(&log, "amcc-ctrr-a");
    assert_eq!(get(&ctrr, "lower-limit-reg-offset"), (4, 0x680));
    assert_eq!(get(&ctrr, "lock-reg-offset"), (4, 0x68c));
    assert_eq!(get(&ctrr, "lock-reg-value"), (4, 1));
    assert_eq!(get(&ctrr, "page-size-shift"), (4, 14));
    assert_eq!(ctrr.len(), 12, "{ctrr:?}");
    assert_eq!(values["amcc_lower"], 0x111);
    assert_eq!(values["amcc_lock"], 1);
    assert_eq!(values["amcc_cache"], 0x1f);
    // Cards #2723 (Q14 = O1) and #2814 (EO2): the SEP's block. The A2I
    // control keeps bit 0 beside "empty" (bit 17) and has the pointers of
    // the one message sent and taken (bits 8 and 12). The request of type
    // 0x1b to the boot ROM is answered in the write that sends it: the I2A
    // control has no "empty" bit, a count of 1 (bit 20) and the write
    // pointer 1, and the reply is from endpoint 0xff with type 0x7f. The
    // test kernel's second request has the type 2, get status, which the
    // model answers since card #2814: the label `sep_silent` is from
    // before. The I2A control has a count of 1 again, with the write
    // pointer 2 and the read pointer 1.
    assert_eq!(values["sep_a2i"], 0x2_1101);
    assert_eq!(values["sep_i2a"], 0x10_0100);
    assert_eq!(values["sep_reply"], 0x7f_00ff);
    assert_eq!(values["sep_silent"], 0x10_1200);
    // HM2.
    let hv_log = std::fs::read_to_string(&machine.hv_log).unwrap();
    assert!(
        hv_log.contains("0x290000000 is in the tree's node /arm-io/made-up0 (HM2)"),
        "{hv_log}"
    );
    assert!(hv_log.contains("written by V3"), "{hv_log}");
    // The removal of MQ4 is in the boot log, by its node.
    assert!(
        hv_log.contains(
            "the device tree's node /arm-io/sep/iop-sep-nub/xART is taken out of the tree in \
             memory, the file is not changed (MQ4): the SEP model has no xART service"
        ),
        "{hv_log}"
    );
    assert!(
        hv_log.contains(
            "apple/sep: the boot ROM: invalidate the HMAC (endpoint 0xff, tag 0x0, type 0x1b"
        ),
        "{hv_log}"
    );
    assert!(
        hv_log.contains(
            "apple/sep: the boot ROM: get status (endpoint 0xff, tag 0x0, type 0x2, parameter \
             0x0, data 0x0; the stage is Rom): answered with the type 0x66"
        ),
        "{hv_log}"
    );
    machine.quit();
}

/// The display of a machine with the M1's GPU on the software Vulkan of
/// the gate, which no test here opens: no job runs.
fn agx_display() -> serde_json::Value {
    serde_json::json!({
        "device": "apple-boot-fb", "gpu": "agx", "render_device": "software",
        "pci": {"bus": 0, "device": 0, "function": 0}, "rom": null,
    })
}

/// Seam of GPU YC2 (MC17, card #2765; F1): on the macOS path with `gpu =
/// "agx"` the test kernel of MC3 reads the GPU's two nodes of a made-up
/// tree as the boot stage filled them (V3w, V3x): the five regions where
/// the boot stage keeps them outside `mem_size`, the firmware's address
/// space, the page number of the context table and the two segments. The
/// tree passed the check of V4 with the GPU in the map, and the GPU's
/// model reads its UAT regions where the tree names them.
#[test]
fn the_test_kernel_reads_the_gpus_regions_of_the_user_tree() {
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-macos-")
        .tempdir()
        .unwrap();
    let tree = made_up::with_gpu(made_up::made_up_tree());
    let boot = boot_with_tree(dir.path(), &tree, false);
    let mut machine = Running::start_with(dir.path(), boot, "apple-m1", Some(agx_display()));
    let log = machine.wait_for_any(&[
        "macos test kernel: end\n",
        "macos test kernel: no /chosen/memory-map\n",
    ]);
    assert!(
        log.contains("macos test kernel: end\n"),
        "{}",
        machine.diagnostics()
    );
    let get = |node: &BTreeMap<String, (u64, u64)>, name: &str| {
        *node
            .get(name)
            .unwrap_or_else(|| panic!("no {name}\n{}", machine.diagnostics()))
    };
    let iboot = IbootMemory::of(MEMORY).unwrap();
    let (values, ..) = fields(&log);
    let mem_end = map::RAM + values["mem_size"];
    // V3w: each region by its base and its size, outside `mem_size`, with
    // the pages read on the J293.
    let sgx = printed(&log, "sgx");
    let names = [
        "gpu-region",
        "gfx-shared-region",
        "gfx-shared-l2-region",
        "gfx-handoff",
        "gfx-data",
    ];
    for ((name, (address, size, _)), pages) in names.iter().zip(&iboot.gpu).zip([1, 16, 1, 1, 69]) {
        assert_eq!(get(&sgx, &format!("{name}-base")), (8, *address), "{name}");
        assert_eq!(get(&sgx, &format!("{name}-size")), (8, *size), "{name}");
        assert_eq!(*size, pages * PAGE);
        assert!(*address >= mem_end, "{name}");
    }
    for name in ["gfx-data-shared-ro", "gfx-data-shared-rw"] {
        assert_eq!(get(&sgx, &format!("{name}-base")), (8, 0));
        assert_eq!(get(&sgx, &format!("{name}-size")), (8, 0));
    }
    assert_eq!(
        get(&sgx, "rtkit-private-vm-region-base"),
        (8, 0xffff_ff80_0000_0000)
    );
    assert_eq!(
        get(&sgx, "rtkit-private-vm-region-size"),
        (8, 0x20_0000_0000)
    );
    assert_eq!(get(&sgx, "ttbat-phys-addr-base"), (4, iboot.gpu[0].0 >> 14));
    // V3ad (GPU YC4): the operating points of the machine, 8 bytes each,
    // their count, the count without the off state, and one table.
    assert_eq!(get(&sgx, "perf-states").0, 56);
    assert_eq!(get(&sgx, "perf-state-count"), (4, 7));
    assert_eq!(get(&sgx, "gpu-num-perf-states"), (4, 6));
    assert_eq!(get(&sgx, "perf-state-table-count"), (4, 1));
    // What the made-up file holds stays, and the fills add 21 names to
    // its `reg`, `interrupts` and one made-up value.
    assert_eq!(get(&sgx, "gpu-made-up-gain"), (4, 7));
    assert_eq!(sgx.len(), 3 + 21, "{sgx:?}");
    // V3x: two entries of 32 bytes, the first the code segment at its
    // region of 19 pages, and the two names.
    let asc = printed(&log, "gfx-asc");
    assert_eq!(get(&asc, "segment-ranges"), (64, iboot.gpu_firmware.0));
    assert_eq!(iboot.gpu_firmware.1, 19 * PAGE);
    assert!(iboot.gpu_firmware.0 >= mem_end);
    assert_eq!(
        get(&asc, "segment-names"),
        (14, u64::from_le_bytes(*b"__TEXT;_"))
    );
    assert_eq!(asc.len(), 2 + 2, "{asc:?}");
    // The machine has the GPU, and its model reads the UAT regions that
    // the tree names: the handoff is the region `gfx-handoff`.
    let hv_log = std::fs::read_to_string(&machine.hv_log).unwrap();
    assert!(
        hv_log.contains(&format!(
            "apple: the GPU's ASC at {:#x}, its sgx at {:#x}, its UAT regions at {:#x}",
            map::GPU_ASC,
            map::SGX,
            iboot.gpu[3].0
        )),
        "{hv_log}"
    );
    machine.quit();
}

/// Seam of GPU YC2 (V4): a user's tree that has the GPU at another
/// address refuses the boot of a machine with `gpu = "agx"` by the node's
/// name. A machine without `gpu` takes the node out of its tree before the
/// check (card #2859, S32), so its boot is not refused: the next test.
#[test]
fn a_user_tree_with_the_gpu_moved_is_refused_with_a_declared_gpu() {
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-macos-")
        .tempdir()
        .unwrap();
    let mut tree = made_up::made_up_tree();
    let arm_io = tree.root.at_mut("/arm-io").unwrap();
    *arm_io = arm_io
        .clone()
        .with(made_up::device("sgx", map::SGX + 0x10_0000, &[]));
    let boot = boot_with_tree(dir.path(), &tree, false);
    let desc = serde_json::json!({
        "name": "j274", "arch": "aarch64", "accel": "tcg", "machine": {"apple": "j274"},
        "cpu_model": "apple-m1", "vcpus": 2, "memory_mib": MEMORY >> 20,
        "boot": boot,
        "disks": [], "nics": [], "ports": [],
        "serial_log": dir.path().join("serial.log"),
        "display": agx_display(),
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
    assert!(
        text.contains(&format!("/arm-io/sgx reg 0 is not at {:#x}", map::SGX)),
        "{text}"
    );
    assert!(text.contains("macos-m1 V4"), "{text}");
}

/// Seam of card #3019: a macOS machine whose render node has no Vulkan
/// device is refused before its guest runs, with what the host needs in
/// the text. The node is `/dev/null`; the tree is made up.
#[test]
fn a_macos_machine_whose_host_gpu_has_no_vulkan_is_refused_before_it_runs() {
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-macos-")
        .tempdir()
        .unwrap();
    let tree = made_up::with_gpu(made_up::made_up_tree());
    let boot = boot_with_tree(dir.path(), &tree, false);
    // A character device that is no render node.
    let mut display = agx_display();
    let fields = display.as_object_mut().unwrap();
    fields.remove("render_device");
    fields.insert("render_node".into(), serde_json::json!("/dev/null"));
    let serial = dir.path().join("serial.log");
    let desc = serde_json::json!({
        "name": "j274", "arch": "aarch64", "accel": "tcg", "machine": {"apple": "j274"},
        "cpu_model": "apple-m1", "vcpus": 2, "memory_mib": MEMORY >> 20,
        "boot": boot,
        "disks": [], "nics": [], "ports": [],
        "serial_log": serial,
        "display": display,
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
    assert!(
        text.contains("the Apple M1's GPU needs a host GPU with Vulkan 1.3: "),
        "{text}"
    );
    assert_eq!(std::fs::read(&serial).unwrap_or_default(), b"");
}

/// Seam of S32 (card #2859, MC12p; MC12o's Q1 = O1): a machine that
/// declares no `gpu` is headless, and the boot stage takes `sgx` and
/// `gfx-asc` out of its tree in memory, naming each node and the stop in
/// the log. The test kernel of MC3 finds neither node, and the tree
/// passes the check of V4. The tree is made up.
#[test]
fn a_machine_without_gpu_boots_with_the_gpus_nodes_taken_out_of_its_tree() {
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-macos-")
        .tempdir()
        .unwrap();
    let tree = made_up::with_gpu(made_up::made_up_tree());
    let boot = boot_with_tree(dir.path(), &tree, false);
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
    assert!(printed(&log, "sgx").is_empty(), "{log}");
    assert!(printed(&log, "gfx-asc").is_empty(), "{log}");
    let hv_log = std::fs::read_to_string(&machine.hv_log).unwrap();
    for node in ["/arm-io/sgx", "/arm-io/gfx-asc"] {
        let line = hv_log
            .lines()
            .find(|line| line.contains(&format!("the device tree's node {node} is taken out")))
            .unwrap_or_else(|| panic!("no line for {node}\n{hv_log}"));
        assert!(
            line.contains("declares no gpu") && line.contains("S32"),
            "{line}"
        );
    }
    assert!(
        !hv_log.contains("the device tree has no /arm-io/sgx"),
        "{hv_log}"
    );
    machine.quit();
}

/// Seam of MS5f (card #2886, S36): a machine of one vCPU boots the made-up
/// tree of two CPUs, whose second CPU the fill takes out of the tree in
/// memory, and the boot log names it with the reason.
#[test]
fn a_machine_of_fewer_vcpus_boots_with_the_cpus_it_lacks_taken_out_of_its_tree() {
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-macos-")
        .tempdir()
        .unwrap();
    let boot = boot_with_tree(dir.path(), &made_up::made_up_tree(), false);
    let mut machine = Running::start_vcpus(dir.path(), boot, "apple-m1", None, 1);
    let log = machine.wait_for_any(&[
        "macos test kernel: end\n",
        "macos test kernel: no /chosen/memory-map\n",
    ]);
    assert!(
        log.contains("macos test kernel: end\n"),
        "{}",
        machine.diagnostics()
    );
    let hv_log = std::fs::read_to_string(&machine.hv_log).unwrap();
    let line = hv_log
        .lines()
        .find(|line| line.contains("the device tree's node /cpus/cpu1 is taken out"))
        .unwrap_or_else(|| panic!("no line for cpu1\n{hv_log}"));
    assert!(line.contains("S36"), "{line}");
    assert!(
        !hv_log.contains("the device tree's node /cpus/cpu0 is taken out"),
        "{hv_log}"
    );
    machine.quit();
}

/// Seam of card MC4 (V4): a user's tree that disagrees with the machine's
/// map refuses the boot, and the refusal names the node.
#[test]
fn a_user_tree_that_disagrees_with_the_map_is_refused_by_name() {
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-macos-")
        .tempdir()
        .unwrap();
    let mut tree = made_up::made_up_tree();
    *tree.root.at_mut("/arm-io/uart0").unwrap() =
        made_up::device("uart0", map::UART0 + 0x8000, &[map::UART0_IRQ as u32]);
    let boot = boot_with_tree(dir.path(), &tree, false);
    let desc = serde_json::json!({
        "name": "j274", "arch": "aarch64", "accel": "tcg", "machine": {"apple": "j274"},
        "cpu_model": "apple-m1", "vcpus": 2, "memory_mib": MEMORY >> 20,
        "boot": boot,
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
    assert!(
        text.contains("/arm-io/uart0 reg 0 is not at 0x235200000"),
        "{text}"
    );
    assert!(text.contains("macos-m1 V4"), "{text}");
}

/// Seam of card MC4 (P2): in the stop mode the machine stops at the first
/// access to an Apple register with no row, and its line names the
/// encoding, the PC in the kernel's text, the level and the direction.
#[test]
fn the_stop_mode_ends_the_machine_at_an_apple_register_with_no_row() {
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-macos-")
        .tempdir()
        .unwrap();
    let mut tree = made_up::made_up_tree();
    tree.root
        .at_mut("/chosen")
        .unwrap()
        .set("vmlab-p2-probe", vec![1, 0, 0, 0]);
    let boot = boot_with_tree(dir.path(), &tree, true);
    // The machine may end before it serves its control socket: run it to
    // its end, and read its log and its serial output.
    let serial_log = dir.path().join("serial.log");
    let desc = serde_json::json!({
        "name": "j274", "arch": "aarch64", "accel": "tcg", "machine": {"apple": "j274"},
        "cpu_model": "apple-m1", "vcpus": 2, "memory_mib": MEMORY >> 20,
        "boot": boot,
        "disks": [], "nics": [], "ports": [],
        "serial_log": serial_log,
    });
    let machine = dir.path().join("machine.json");
    std::fs::write(&machine, serde_json::to_vec_pretty(&desc).unwrap()).unwrap();
    let output = Command::new(hv_binary())
        .env("VMLAB_HV_LOG", "warn,vmlab_hv_vmm::apple=info")
        .arg("--machine")
        .arg(&machine)
        .arg("--control")
        .arg(dir.path().join("control.sock"))
        .output()
        .expect("run vmlab-hv");
    let log = String::from_utf8_lossy(&std::fs::read(&serial_log).unwrap_or_default()).into_owned();
    let hv_log = String::from_utf8_lossy(&output.stderr).into_owned()
        + &String::from_utf8_lossy(&output.stdout);
    let diagnostics = format!("== serial ==\n{log}\n== vmlab-hv ==\n{hv_log}");
    assert!(!output.status.success(), "{diagnostics}");
    assert!(
        log.contains("macos test kernel: p2 probe\n"),
        "{diagnostics}"
    );
    assert!(!log.contains("p2 went on"), "{diagnostics}");
    let line = hv_log
        .lines()
        .find(|line| line.contains("P2 stop"))
        .unwrap_or_else(|| panic!("no stop line\n{diagnostics}"));
    for words in [
        "core 0 reads S3_7_C15_C3_0 (S3_7_C15_C3_0)",
        "EL2,",
        "no value",
        "a vendor encoding with no row",
    ] {
        assert!(line.contains(words), "{words} in {line}");
    }
    // The PC is in the text page of the collection.
    let pc = line
        .split("at pc 0x")
        .nth(1)
        .and_then(|rest| rest.split(',').next())
        .map(|hex| u64::from_str_radix(hex, 16).unwrap())
        .unwrap();
    let (_, memory_map, _) = fields(&log);
    let (image_at, _) = memory_map["Kernel-mach_header"];
    assert!(
        (image_at + PAGE..image_at + 2 * PAGE).contains(&pc),
        "{pc:#x} {image_at:#x}"
    );
}
