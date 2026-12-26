//! The layout of a kernel collection's boot (L2d to L2f) on made-up files,
//! read back from the loads: the tree with its memory map, the boot
//! arguments, the regions and the entry.

use std::path::Path;

use vmlab_hv_firmware::apple::adt::Node;
use vmlab_hv_firmware::apple::{adt, boot_set, testing, trust_cache};
use vmlab_hv_proto::machine::{Boot, MachineDescription};

use super::*;

const LINK: u64 = 0xffff_fe00_0700_4000;
const RAM: u64 = 8 << 30;

fn program() -> Vec<u8> {
    [0xd503_201fu32, 0x1400_0000]
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .collect()
}

fn description(dir: &Path, cpu_model: &str) -> MachineDescription {
    let collection = testing::kernel_collection(LINK, &program(), 2);
    let kernel = dir.join("kernelcache");
    std::fs::write(
        &kernel,
        testing::im4p("krnl", &testing::lzfse_raw(&collection), None),
    )
    .unwrap();
    std::fs::write(
        dir.join("trust-cache"),
        testing::im4p("trst", b"made up", None),
    )
    .unwrap();
    std::fs::write(dir.join("sep-firmware"), [0x5e; 100]).unwrap();
    serde_json::from_value(serde_json::json!({
        "name": "j274", "arch": "aarch64", "accel": "tcg", "machine": {"apple": "j274"},
        "cpu_model": cpu_model, "vcpus": 2, "memory_mib": RAM >> 20,
        "boot": {
            "kind": "apple_kernel_collection", "kernelcache": kernel,
            "trust_cache": dir.join("trust-cache"), "sep_firmware": dir.join("sep-firmware"),
            "cmdline": "-v",
        },
        "disks": [], "nics": [], "ports": [],
        "serial_log": dir.join("serial.log"),
    }))
    .unwrap()
}

/// `desc` with the USB sound device (card #3429).
fn with_sound(desc: &MachineDescription) -> MachineDescription {
    let mut desc = desc.clone();
    desc.audio = Some(
        serde_json::from_value(serde_json::json!({
            "device": "usb", "node_name": "vmlab.l.mac", "node_description": "vmlab l/mac",
        }))
        .unwrap(),
    );
    desc
}

/// The boot set that [`description`] writes into `dir`, with no tree.
fn files(dir: &Path) -> super::super::BootSet<'static> {
    let leak = |name: &str| -> &'static Path { Box::leak(dir.join(name).into_boxed_path()) };
    super::super::BootSet {
        kernelcache: leak("kernelcache"),
        trust_cache: leak("trust-cache"),
        sep_firmware: leak("sep-firmware"),
        device_tree: None,
        root_ramdisk: None,
        monitors: None,
    }
}

/// A random source of zeros.
fn zeros(bytes: &mut [u8]) {
    bytes.fill(0);
}

fn load(stage: &Stage, at: u64) -> &[u8] {
    &stage
        .loads
        .iter()
        .find(|(address, _)| *address == at)
        .unwrap_or_else(|| panic!("no load at {at:#x}"))
        .1
}

#[test]
fn the_parts_follow_each_other_and_the_tree_names_each() {
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path(), "apple-m1");
    let file = testing::kernel_collection(LINK, &program(), 2);
    let kc = boot_set::kernel_collection(&file).unwrap();
    let trust = testing::trust_cache_module(2, 4);
    let region = trust_cache::region(&[&trust]).unwrap();
    assert_eq!(region.len(), 8 + 24 + 4 * 24);
    let sep = vec![0x5e; 0x5000];
    for slide in [0, 3 * BLOCK, (SLIDES - 1) * BLOCK] {
        let stage = stage(
            &kc.image,
            &trust,
            &sep,
            &[],
            &super::super::tree(&desc),
            RAM,
            "-v",
            slide,
        )
        .unwrap();
        let names: Vec<&str> = stage.memory_map.iter().map(|(name, ..)| *name).collect();
        assert_eq!(
            names,
            [DEVICE_TREE, TRUST_CACHE, KERNEL, SEP_FIRMWARE, BOOT_ARGS]
        );
        let (_, tree_at, tree_size) = stage.memory_map[0];
        let (_, trust_at, trust_size) = stage.memory_map[1];
        let (_, image_at, image_size) = stage.memory_map[2];
        let (_, sep_at, sep_size) = stage.memory_map[3];
        let (_, args_at, args_size) = stage.memory_map[4];
        assert_eq!(tree_at, REGION);
        assert_eq!(tree_size % PAGE, 0);
        assert_eq!(trust_at, tree_at + tree_size);
        assert_eq!(trust_size, region.len() as u64);
        assert_eq!(image_at, trust_at + PAGE);
        assert_eq!(image_size, 0);
        assert_eq!(sep_at, image_at + 4 * PAGE);
        assert_eq!(sep_size, 0x5000);
        assert_eq!(args_at, sep_at + 0x8000);
        assert_eq!(args_size, PAGE);
        assert_eq!(stage.boot_args, args_at);
        // The entry is the first instruction of the text segment.
        assert_eq!(stage.entry, image_at + PAGE);
        assert_eq!(&load(&stage, image_at + PAGE)[..8], program().as_slice());
        // The trust cache region as the kernel reads it (card MC6d): one
        // module, inside the region, the static trust cache whole.
        let loaded = load(&stage, trust_at);
        assert_eq!(loaded, region.as_slice());
        let modules = trust_cache::modules(loaded, trust_size as usize).unwrap();
        assert_eq!(modules.len(), 1);
        assert_eq!(modules[0], 8..loaded.len());
        assert_eq!(&loaded[modules[0].clone()], trust.as_slice());
        assert_eq!(
            trust_cache::module_len(&loaded[modules[0].clone()]).unwrap(),
            trust.len()
        );
        assert_eq!(load(&stage, sep_at), sep.as_slice());
        // The zeros of __DATA are loaded too: the stack of a kernel.
        assert_eq!(
            load(&stage, image_at + 2 * PAGE),
            vec![0; 2 * PAGE as usize].as_slice()
        );

        // The boot arguments.
        let args = &stage.args;
        assert_eq!(args.virt_base, KVA_BASE + slide);
        assert_eq!(args.phys_base, map::RAM);
        assert_eq!(args.devtree, args.virt_base + (REGION - map::RAM));
        assert_eq!(u64::from(args.devtree_size), tree_size);
        assert_eq!(args.top_of_kernel_data, args_at + PAGE);
        // `mem_size` ends where the boot stage's regions start, below the
        // panic region (card #2757).
        let panic_base = crate::apple::panic_base(RAM).unwrap();
        let kept = crate::apple::IbootMemory::of(RAM).unwrap().base;
        assert_eq!(args.mem_size, kept - map::RAM);
        assert!(kept < panic_base);
        assert_eq!(
            panic_base + crate::apple::PANIC_SIZE,
            framebuffer_base(RAM).unwrap()
        );
        assert_eq!(args.mem_size_actual, RAM);
        // No RAM disk: the command line is the description's.
        assert_eq!(args.cmdline, "-v");
        // In the kernel's layout: the command line at +108 (MC6y).
        let bytes = load(&stage, args_at);
        assert_eq!(bytes, args.encode_for_kernel().unwrap().as_slice());
        assert_eq!(&bytes[108..111], b"-v\0");

        // The tree, read back: its memory map is the layout, each entry
        // two 64-bit words.
        let tree = load(&stage, tree_at);
        assert_eq!(tree.len() as u64, tree_size);
        // The tree is padded with zeros to its page; the reader takes the
        // tree alone.
        let root = (8..=tree.len())
            .rev()
            .step_by(4)
            .find_map(|end| adt::decode(&tree[..end]).ok())
            .expect("the tree reads back");
        let map_node = root.at("chosen/memory-map").expect("/chosen/memory-map");
        for (name, address, size) in &stage.memory_map {
            let mut value = address.to_le_bytes().to_vec();
            value.extend(size.to_le_bytes());
            assert_eq!(map_node.property(name), Some(value.as_slice()), "{name}");
        }
        // The m1n1 path's fixed SEP region is not there.
        assert_eq!(map_node.properties.len(), 6);
    }
}

/// A made-up disk image of `len` bytes: no byte of an Apple file.
fn disk_image(len: usize) -> Vec<u8> {
    (0..len).map(|at| (at % 241) as u8 ^ 0x3c).collect()
}

/// Card MC6u, B6a: a RAM disk root is one more region between the SEP
/// firmware and the boot arguments, below `top_of_kernel_data`, named
/// `RAMDisk` in the memory map, with `rd=md0` on the command line and the
/// trust cache that the stage was handed as module 0.
#[test]
fn a_ramdisk_root_is_a_region_with_its_entry_its_argument_and_its_trust_cache() {
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path(), "apple-m1");
    let file = testing::kernel_collection(LINK, &program(), 2);
    let kc = boot_set::kernel_collection(&file).unwrap();
    // The trust cache of the RAM disk, of another version than the one of
    // the system volume in the test above.
    let trust = testing::trust_cache_module(1, 3);
    let sep = vec![0x5e; 0x5000];
    // Whole units of the kernel, and not whole pages.
    let disk = disk_image(5 * boot_set::RAMDISK_UNIT);
    let tree = super::super::tree(&desc);
    let stage = stage(&kc.image, &trust, &sep, &disk, &tree, RAM, "-v", BLOCK).unwrap();
    let names: Vec<&str> = stage.memory_map.iter().map(|(name, ..)| *name).collect();
    assert_eq!(
        names,
        [
            DEVICE_TREE,
            TRUST_CACHE,
            KERNEL,
            SEP_FIRMWARE,
            RAMDISK,
            BOOT_ARGS
        ]
    );
    let (_, trust_at, trust_size) = stage.memory_map[1];
    let (_, image_at, _) = stage.memory_map[2];
    let (_, sep_at, sep_size) = stage.memory_map[3];
    let (_, disk_at, disk_size) = stage.memory_map[4];
    let (_, args_at, _) = stage.memory_map[5];

    // The region: on a page after the SEP firmware, the image whole, the
    // size in the map the image's and not the pages'.
    assert_eq!(disk_at, (sep_at + sep_size).next_multiple_of(PAGE));
    assert_eq!(disk_size, disk.len() as u64);
    assert_eq!(disk_at % boot_set::RAMDISK_UNIT as u64, 0);
    assert_eq!(disk_size % boot_set::RAMDISK_UNIT as u64, 0);
    assert_eq!(load(&stage, disk_at), disk.as_slice());
    // The kernel reaches it through the mapping of what lies between its
    // image and `top_of_kernel_data`.
    let image_end = image_at + (kc.image.end() - kc.image.base());
    assert!(disk_at >= image_end);
    assert_eq!(args_at, (disk_at + disk_size).next_multiple_of(PAGE));
    assert_eq!(stage.args.top_of_kernel_data, args_at + PAGE);
    assert!(disk_at + disk_size <= stage.args.top_of_kernel_data);
    // No load overlaps another.
    let mut spans: Vec<(u64, u64)> = stage
        .loads
        .iter()
        .map(|(at, bytes)| (*at, at + bytes.len() as u64))
        .collect();
    spans.sort_unstable();
    assert!(spans.windows(2).all(|pair| pair[0].1 <= pair[1].0));

    // The entry of the memory map, read back from the tree: two 64-bit
    // words, the address and the size.
    let bytes = load(&stage, REGION);
    let root = (8..=bytes.len())
        .rev()
        .step_by(4)
        .find_map(|end| adt::decode(&bytes[..end]).ok())
        .expect("the tree reads back");
    let map_node = root.at("chosen/memory-map").expect("/chosen/memory-map");
    let mut value = disk_at.to_le_bytes().to_vec();
    value.extend(disk_size.to_le_bytes());
    assert_eq!(map_node.property(RAMDISK), Some(value.as_slice()));
    assert_eq!(map_node.properties.len(), 7);

    // The boot arguments ask for the root `md0`, in RAM as in the value.
    assert_eq!(stage.args.cmdline, "-v rd=md0");
    let args = load(&stage, args_at);
    assert_eq!(args, stage.args.encode_for_kernel().unwrap().as_slice());
    // Where the kernel reads its command line: right after the length of
    // the tree, not at m1n1's 8-aligned place (MC6y).
    assert_eq!(&args[108..118], b"-v rd=md0\0");

    // The trust cache that matches: module 0 of the region is the one the
    // stage was handed with the RAM disk.
    let loaded = load(&stage, trust_at);
    let modules = trust_cache::modules(loaded, trust_size as usize).unwrap();
    assert_eq!(modules.len(), 1);
    assert_eq!(&loaded[modules[0].clone()], trust.as_slice());

    // The same boot with no RAM disk: no region, no entry, no argument.
    let plain = super::stage(&kc.image, &trust, &sep, &[], &tree, RAM, "-v", BLOCK).unwrap();
    assert!(plain.memory_map.iter().all(|(name, ..)| *name != RAMDISK));
    assert_eq!(plain.args.cmdline, "-v");
    assert_eq!(plain.loads.len() + 1, stage.loads.len());
    let (_, plain_args_at, _) = plain.memory_map[4];
    assert_eq!(plain_args_at, disk_at);

    // A RAM disk past the RAM is refused by the layout.
    let huge = vec![0; 64 << 20];
    let error = super::stage(&kc.image, &trust, &sep, &huge, &tree, 64 << 20, "", 0).unwrap_err();
    assert!(error.contains("past the boot stage's regions"), "{error}");
    // A command line that names another root is refused.
    let error =
        super::stage(&kc.image, &trust, &sep, &disk, &tree, RAM, "rd=disk0", 0).unwrap_err();
    assert!(error.contains("rd=disk0"), "{error}");
}

#[test]
fn the_command_line_of_a_ramdisk_root_names_md0_once() {
    assert_eq!(ramdisk_cmdline("").unwrap(), "rd=md0");
    assert_eq!(ramdisk_cmdline("  ").unwrap(), "rd=md0");
    assert_eq!(ramdisk_cmdline("-v").unwrap(), "-v rd=md0");
    assert_eq!(
        ramdisk_cmdline("-v debug=0x8 ").unwrap(),
        "-v debug=0x8 rd=md0"
    );
    // Named already: kept as it is.
    assert_eq!(ramdisk_cmdline("rd=md0 -v").unwrap(), "rd=md0 -v");
    // An argument that only ends in `rd=` is another argument.
    assert_eq!(ramdisk_cmdline("guard=md1").unwrap(), "guard=md1 rd=md0");
    for other in ["rd=md1", "-v rd=disk0s1", "rd="] {
        let error = ramdisk_cmdline(other).unwrap_err();
        assert!(error.contains("a RAM disk root is rd=md0"), "{error}");
    }
}

/// Card MC6u: the setting of the description. With `root_ramdisk` the
/// boot stage unwraps the image and its trust cache and loads them; the
/// trust cache of the system volume is not loaded. Without it, the
/// default, nothing of a RAM disk is loaded.
#[test]
fn the_description_chooses_the_ramdisk_root() {
    use vmlab_hv_proto::machine::AppleRootRamDisk;
    let dir = tempfile::tempdir().unwrap();
    let plain = description(dir.path(), "apple-m1");
    let disk = disk_image(2 * boot_set::RAMDISK_UNIT);
    let its_trust = testing::trust_cache_module(1, 2);
    let image = dir.path().join("ramdisk");
    let trust_path = dir.path().join("ramdisk-trust");
    // The image packed, the trust cache not: both are unwrapped (L2a).
    std::fs::write(
        &image,
        testing::im4p("rdsk", &testing::lzfse_raw(&disk), None),
    )
    .unwrap();
    std::fs::write(&trust_path, testing::im4p("rtsc", &its_trust, None)).unwrap();

    // The default: the key is absent from the description, and so is the
    // RAM disk from the boot.
    let Boot::AppleKernelCollection { root_ramdisk, .. } = &plain.boot else {
        unreachable!()
    };
    assert_eq!(*root_ramdisk, None);
    let written = serde_json::to_value(&plain).unwrap();
    assert!(written["boot"].get("root_ramdisk").is_none());
    let system_region = trust_cache::region(&[b"made up"]).unwrap();
    let root_region = trust_cache::region(&[&its_trust]).unwrap();
    let holds = |images: &crate::virt::Images, bytes: &[u8]| {
        images.loads.iter().any(|(_, load)| load == bytes)
    };
    let (images, ..) =
        super::super::kernel_collection_images(&plain, files(dir.path()), "-v", 0, zeros).unwrap();
    assert!(holds(&images, &system_region));
    assert!(!holds(&images, &disk) && !holds(&images, &root_region));

    // The setting, as the description's JSON names it.
    let mut written = written;
    written["boot"]["root_ramdisk"] = serde_json::json!({
        "image": image, "trust_cache": trust_path,
    });
    let chosen: MachineDescription = serde_json::from_value(written).unwrap();
    let Boot::AppleKernelCollection { root_ramdisk, .. } = &chosen.boot else {
        unreachable!()
    };
    assert_eq!(
        *root_ramdisk,
        Some(AppleRootRamDisk {
            image: image.clone(),
            trust_cache: trust_path.clone(),
        })
    );
    super::super::validate(&chosen).unwrap();
    let mut set = files(dir.path());
    let leak = |path: &Path| -> &'static Path { Box::leak(path.to_path_buf().into_boxed_path()) };
    set.root_ramdisk = Some((leak(&image), leak(&trust_path)));
    let (images, ..) =
        super::super::kernel_collection_images(&chosen, set, "-v", 0, zeros).unwrap();
    assert!(holds(&images, &disk));
    assert!(holds(&images, &root_region));
    assert!(!holds(&images, &system_region));
    // The whole machine takes the description.
    super::super::assemble(&chosen).unwrap();

    // What validation refuses of the setting.
    let refused = |change: &dyn Fn(&mut AppleRootRamDisk, &mut String), words: &str| {
        let mut desc = chosen.clone();
        let Boot::AppleKernelCollection {
            root_ramdisk: Some(root),
            cmdline,
            ..
        } = &mut desc.boot
        else {
            unreachable!()
        };
        change(root, cmdline);
        let error = super::super::validate(&desc).unwrap_err().to_string();
        assert!(error.contains(words), "{error}");
    };
    refused(
        &|root, _| root.image = dir.path().join("absent"),
        "root_ramdisk image",
    );
    refused(
        &|root, _| root.trust_cache = dir.path().join("absent"),
        "root_ramdisk trust_cache",
    );
    refused(&|_, cmdline| *cmdline = "rd=disk0".into(), "rd=disk0");
    // The argument counts against the command line's length.
    refused(
        &|_, cmdline| *cmdline = "x".repeat(boot_args::CMDLINE_LEN - 4),
        "at most 607 bytes",
    );

    // An image that the kernel would cut is refused at the load by the
    // setting's name.
    std::fs::write(&image, testing::im4p("rdsk", &disk[..100], None)).unwrap();
    let error = super::super::kernel_collection_images(&chosen, set, "-v", 0, zeros)
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("root_ramdisk image"), "{error}");
    assert!(error.contains("not a multiple"), "{error}");
}

#[test]
fn no_trust_cache_is_an_empty_region_over_a_page_of_zeros() {
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path(), "apple-m1");
    let file = testing::kernel_collection(LINK, &program(), 2);
    let kc = boot_set::kernel_collection(&file).unwrap();
    let stage = stage(
        &kc.image,
        &[],
        &[],
        &[],
        &super::super::tree(&desc),
        RAM,
        "",
        0,
    )
    .unwrap();
    let (_, trust_at, trust_size) = stage.memory_map[1];
    let (_, image_at, _) = stage.memory_map[2];
    assert_eq!(trust_size, 0);
    // The kernel reads a count at the region's address: nothing is loaded
    // in that page, so the count is the 0 of fresh RAM, not the image.
    assert_eq!(image_at, trust_at + PAGE);
    assert!(
        stage
            .loads
            .iter()
            .all(|(at, bytes)| at + bytes.len() as u64 <= trust_at || *at >= image_at)
    );
    assert!(trust_cache::modules(&[0; 4], 0).unwrap().is_empty());
}

#[test]
fn a_slide_off_its_steps_and_a_set_past_ram_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path(), "apple-m1");
    let file = testing::kernel_collection(LINK, &program(), 2);
    let kc = boot_set::kernel_collection(&file).unwrap();
    let tree = super::super::tree(&desc);
    for slide in [PAGE, BLOCK + 1, SLIDES * BLOCK] {
        let error = stage(&kc.image, &[], &[], &[], &tree, RAM, "", slide).unwrap_err();
        assert!(error.contains("not a multiple"), "{error}");
    }
    let huge = vec![0; 64 << 20];
    let error = stage(&kc.image, &huge, &[], &[], &tree, 64 << 20, "", 0).unwrap_err();
    assert!(error.contains("past the boot stage's regions"), "{error}");
    let long = "x".repeat(boot_args::CMDLINE_LEN);
    assert!(stage(&kc.image, &[], &[], &[], &tree, RAM, &long, 0).is_err());
}

#[test]
fn the_random_slide_is_one_of_its_steps() {
    for _ in 0..64 {
        let slide = random_slide();
        assert_eq!(slide % BLOCK, 0);
        assert!(slide < SLIDES * BLOCK);
    }
}

#[test]
fn the_entry_state_turns_sprr_and_gxf_on() {
    let mut state = State::default();
    entry_state(&mut state);
    assert!(state.gxf.sprr_on());
    assert_eq!(state.gxf.gxf_config, gxf::GXF_EN);
}

/// Card MC12g, stop S18: the guest loads the SEP firmware file of the
/// `iSCPreboot` volume, a whole Image4, into the `SEPFW` region and
/// panics when the file is larger than the region. So the boot stage puts
/// the same whole Image4 there, made around the payload file of the boot
/// set: the region is as large as the file on the disk.
#[test]
fn the_sep_firmware_region_holds_the_whole_image4_of_the_payload_file() {
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path(), "apple-m1");
    let member = testing::im4p("sepi", &[0x5e; 0x3000], None);
    std::fs::write(dir.path().join("sep-firmware"), &member).unwrap();
    let held = boot_set::sep_firmware(&member).unwrap();
    assert!(held.len() > member.len() && held.ends_with(&member));
    let (images, ..) =
        super::super::kernel_collection_images(&desc, files(dir.path()), "-v", 0, zeros).unwrap();
    assert_eq!(
        images
            .loads
            .iter()
            .filter(|(_, bytes)| *bytes == held)
            .count(),
        1
    );
    assert!(images.loads.iter().all(|(_, bytes)| *bytes != member));
}

/// Card #3261: the GPU's interface follows the release that the boot names.
/// No name is 13.5, but not with the monitors, which 13.5 does not have.
#[test]
fn the_boot_names_the_release_of_the_gpu_interface() {
    let dir = tempfile::tempdir().unwrap();
    let boot = |more: serde_json::Value| -> Boot {
        let mut boot = serde_json::json!({
            "kind": "apple_kernel_collection", "kernelcache": dir.path(),
            "trust_cache": dir.path(), "sep_firmware": dir.path(),
        });
        let fields = boot.as_object_mut().unwrap();
        fields.extend(more.as_object().unwrap().clone());
        serde_json::from_value(boot).unwrap()
    };
    let monitors = serde_json::json!({ "sptm": dir.path(), "txm": dir.path() });
    let release = super::super::gpu_release;
    assert_eq!(release(&boot(serde_json::json!({}))), None);
    let named = boot(serde_json::json!({ "release": "27.3.1", "monitors": monitors }));
    assert_eq!(release(&named), Some("27.3.1"));
    let unnamed = boot(serde_json::json!({ "monitors": monitors }));
    assert!(release(&unnamed).unwrap().contains("no `release`"));
}

#[test]
fn a_description_of_the_boot_set_is_checked() {
    let dir = tempfile::tempdir().unwrap();
    let good = description(dir.path(), "apple-m1");
    super::super::validate(&good).unwrap();
    crate::builder::validate(&good).unwrap();
    let (images, names, irq, _, device_info, ..) =
        super::super::kernel_collection_images(&good, files(dir.path()), "-v", 2 * BLOCK, zeros)
            .unwrap();
    // No user's tree: no node names (HM2).
    assert!(names.is_empty());
    assert_eq!(irq, None);
    // Nor perf domains of `/arm-io/pmgr`: the PMP writes no device
    // information (card #2871).
    assert!(device_info.is_empty());
    assert!(images.entry_state.is_some());
    assert_eq!(images.x0 % PAGE, 0);

    let refused = |desc: MachineDescription, words: &str| {
        let error = super::super::validate(&desc).unwrap_err().to_string();
        assert!(error.contains(words), "{error}");
    };
    refused(description(dir.path(), "vmlab-v8.0"), "cpu_model apple-m1");
    let mut missing = good.clone();
    if let Boot::AppleKernelCollection { sep_firmware, .. } = &mut missing.boot {
        *sep_firmware = dir.path().join("absent");
    }
    refused(missing, "sep_firmware");
    let mut long = good.clone();
    if let Boot::AppleKernelCollection { cmdline, .. } = &mut long.boot {
        *cmdline = "x".repeat(boot_args::CMDLINE_LEN);
    }
    refused(long, "at most 607 bytes");
    // The sound card (card #3429): the USB device, which plays only.
    let sound = |change: serde_json::Value| {
        let mut audio = serde_json::json!({
            "device": "usb", "node_name": "vmlab.l.mac", "node_description": "vmlab l/mac",
        });
        audio
            .as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        let mut desc = good.clone();
        desc.audio = Some(serde_json::from_value(audio).unwrap());
        desc
    };
    let with = sound(serde_json::json!({}));
    crate::builder::validate(&with).unwrap();
    // It is in no node of the tree: the checks of the tree are the same.
    assert_eq!(
        format!("{:?}", super::super::model_map(&with)),
        format!("{:?}", super::super::model_map(&good))
    );
    refused(sound(serde_json::json!({"device": "hda"})), "is `usb`");
    refused(
        sound(serde_json::json!({"device": "virtio_snd"})),
        "is `usb`",
    );
    refused(
        sound(serde_json::json!({"pci": {"bus": 0, "device": 9, "function": 0}})),
        "with no pci",
    );
    refused(
        sound(serde_json::json!({"microphone": true})),
        "no microphone",
    );
    // Another machine refuses the boot.
    let mut virt = good.clone();
    virt.machine = vmlab_hv_proto::machine::Machine::Virt;
    virt.cpu_model = None;
    let error = crate::builder::validate(&virt).unwrap_err().to_string();
    assert!(error.contains("apple_kernel_collection"), "{error}");

    // A kernel file that is not a kernel collection is refused by name.
    std::fs::write(
        dir.path().join("kernelcache"),
        testing::im4p("krnl", b"not a Mach-O", None),
    )
    .unwrap();
    let error = super::super::kernel_collection_images(&good, files(dir.path()), "-v", 0, zeros)
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("kernelcache"), "{error}");
}

/// A whole macOS machine with the sound device and one without it (card
/// #3429) have the same devices, and the state of each in a snapshot is the
/// same but for the USB controller that has the hub.
#[test]
fn the_sound_device_changes_the_state_of_one_controller_alone() {
    let dir = tempfile::tempdir().unwrap();
    let mut desc = description(dir.path(), "apple-m1");
    let zero = serde_json::json!({"bus": 0, "device": 0, "function": 0});
    desc.display = Some(
        serde_json::from_value(serde_json::json!({
            "device": "apple-boot-fb", "pci": zero, "rom": null,
        }))
        .unwrap(),
    );
    desc.usb_keyboard = true;
    desc.tablet = Some(serde_json::from_value(zero).unwrap());
    let state = |desc: &MachineDescription| {
        let assembled = super::super::assemble(desc).unwrap();
        let registry = assembled.shared.snapshot_registry().unwrap();
        let mut sections = Vec::new();
        for node in &registry.nodes {
            sections.extend(node.save().unwrap());
        }
        sections
    };
    let (without, with) = (state(&desc), state(&with_sound(&desc)));
    let names = |sections: &[(String, Vec<u8>)]| -> Vec<String> {
        sections.iter().map(|(name, _)| name.clone()).collect()
    };
    assert_eq!(names(&without), names(&with));
    let changed: Vec<&str> = without
        .iter()
        .zip(&with)
        .filter(|(a, b)| a.1 != b.1)
        .map(|(a, _)| a.0.as_str())
        .collect();
    assert_eq!(changed, ["apple/xhci0"]);
}

/// The machine runs the test of the entry state in process: the first CPU
/// starts at EL2 at the entry of the collection, with `x0` at the boot
/// arguments, and SPRR and GXF on.
#[test]
fn the_first_cpu_starts_at_the_entry_with_the_entry_state() {
    use crate::vcpu::VcpuBackend;
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path(), "apple-m1");
    let assembled = super::super::assemble(&desc).unwrap();
    let mut vcpu = assembled.vcpus[0].lock();
    let crate::vcpu::VcpuState::Aarch64(state) = vcpu.state().unwrap() else {
        panic!("no aarch64 CPU");
    };
    assert_eq!(state.context.el, 2);
    // The interrupts masked (LE1).
    assert_eq!(state.cpsr() >> 6 & 0xf, 0xf);
    assert!(state.gxf.sprr_on());
    assert_eq!(state.gxf.gxf_config, gxf::GXF_EN);
    assert_eq!(state.x(0) % PAGE, 0);
    assert_eq!(state.pc() % PAGE, 0);
}

/// Card #2754 (MC6s): the kernel writes no reset address, so each CPU
/// holds the page of the entry, locked, and the CPU start block starts a
/// CPU there. A reset of the machine brings the addresses back.
#[test]
fn every_cpu_holds_the_reset_address_and_a_started_cpu_runs_from_it() {
    use super::super::{cpu_impl, map};
    use crate::vcpu::VcpuBackend;
    use vmlab_hv_devices::apple::pmgr;
    let dir = tempfile::tempdir().unwrap();
    let mut desc = description(dir.path(), "apple-m1");
    desc.vcpus = 6;
    let assembled = super::super::assemble(&desc).unwrap();
    let shared = &assembled.shared;
    let virt = shared.virt.get().unwrap();
    let bus = shared.mmio_bus();
    let read = |id: usize| {
        let mut word = [0; 8];
        bus.read(cpu_impl(id), &mut word);
        u64::from_le_bytes(word)
    };
    let boot = read(0);
    assert_eq!(boot & 1, 1, "locked");
    assert_ne!(boot & !1, 0);
    assert_eq!(boot & 0xfff & !1, 0, "a page");
    for id in 1..6 {
        assert_eq!(read(id), boot, "CPU {id}");
    }
    assert!(!virt.powered(5));
    bus.write(
        map::PMGR + pmgr::CPU_START + pmgr::START_CLUSTER + 4,
        &(1u32 << 1).to_le_bytes(),
    );
    virt.poll(shared).unwrap();
    assert!(virt.powered(5));
    let crate::vcpu::VcpuState::Aarch64(state) = assembled.vcpus[5].lock().state().unwrap() else {
        panic!("no aarch64 CPU");
    };
    assert_eq!(state.pc(), boot & !1);
    bus.write(cpu_impl(5), &0u64.to_le_bytes());
    assembled.reset().unwrap();
    assert!(!virt.powered(5));
    assert_eq!(read(5), boot);
}

/// MS5e (card #2883) and MS5f (card #2886): with fewer vCPUs than the
/// tree of macOS names, the boot stood still until the watchdog reset the
/// machine, again and again (stop S36), so the fill takes the CPUs that the
/// machine lacks out of the tree in memory: the made-up tree of two CPUs
/// boots on 1, 2 and 3 vCPUs. A tree whose extra CPU has no `cpu-id`
/// cannot be trimmed, and the machine refuses it at its start, naming both
/// counts.
#[test]
fn a_tree_that_names_more_cpus_than_the_machine_has_is_trimmed_or_refused() {
    use super::super::macos_tree::testing::made_up_tree;

    let dir = tempfile::tempdir().unwrap();
    let mut desc = description(dir.path(), "apple-m1");
    let path = dir.path().join("tree");
    std::fs::write(&path, adt::encode_foreign(&made_up_tree()).unwrap()).unwrap();
    let Boot::AppleKernelCollection { device_tree, .. } = &mut desc.boot else {
        unreachable!()
    };
    *device_tree = Some(path.clone());
    for vcpus in [1, 2, 3] {
        desc.vcpus = vcpus;
        assert!(super::super::assemble(&desc).is_ok(), "{vcpus} vCPUs");
    }
    let mut tree = made_up_tree();
    tree.root
        .at_mut("/cpus/cpu1")
        .unwrap()
        .properties
        .retain(|(name, _)| name != "cpu-id");
    std::fs::write(&path, adt::encode_foreign(&tree).unwrap()).unwrap();
    desc.vcpus = 1;
    let error = super::super::assemble(&desc).err().unwrap().to_string();
    assert!(error.contains("device_tree"), "{error}");
    assert!(
        error.contains("the tree names 2 CPUs under /cpus") && error.contains("1 vCPUs"),
        "{error}"
    );
}

#[test]
fn dockchannel_socket_input_raises_the_made_up_trees_aic_line() {
    use super::super::macos_tree::testing::made_up_tree;
    use std::io::Write;
    use vmlab_hv_devices::apple::{aic, dockchannel as dc};

    let dir = tempfile::tempdir().unwrap();
    let mut desc = description(dir.path(), "apple-m1");
    let mut tree = made_up_tree();
    let path = dir.path().join("tree");
    let socket = dir.path().join("dock");
    let irq = 123u32;
    tree.root
        .at_mut("/arm-io/dockchannel-uart")
        .unwrap()
        .set("interrupts", irq.to_le_bytes().to_vec());
    std::fs::write(&path, adt::encode_foreign(&tree).unwrap()).unwrap();
    let Boot::AppleKernelCollection { device_tree, .. } = &mut desc.boot else {
        unreachable!()
    };
    *device_tree = Some(path);
    desc.ports = serde_json::from_value(serde_json::json!([{
        "transport": "com1", "name": "dockchannel-uart", "socket": socket
    }]))
    .unwrap();
    let assembled = super::super::assemble(&desc).unwrap();
    let bus = assembled.shared.mmio_bus();
    let read = |addr| {
        let mut word = [0; 4];
        bus.read(addr, &mut word);
        u32::from_le_bytes(word)
    };
    let line = || read(map::AIC + aic::HW_STATE + u64::from(irq / 32) * 4) & (1 << (irq % 32));
    bus.write(map::DOCKCHANNEL + dc::RX_THRESHOLD, &[2]);
    bus.write(map::DOCKCHANNEL_IRQ + dc::IRQ_MASK, &[2]);
    assert_eq!(line(), 0);
    let mut client = std::os::unix::net::UnixStream::connect(socket).unwrap();
    client.write_all(b"ab").unwrap();
    let virt = assembled.shared.virt.get().unwrap();
    virt.apple.as_ref().unwrap().poll();
    assert_ne!(line(), 0);
    assert_eq!(read(map::DOCKCHANNEL + dc::DATA_RX16), 0x6261);
    bus.write(map::DOCKCHANNEL_IRQ + dc::IRQ_FLAGS, &[2]);
    assert_eq!(line(), 0);
}

/// The user's tree (card MC4): filled, checked against the machine, and
/// laid out with the layout's memory map, its node names kept for HM2.
#[test]
fn a_user_tree_is_checked_filled_and_laid_out() {
    use super::super::macos_tree::{node_of, testing as tree};
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path(), "apple-m1");
    let path = dir.path().join("device-tree");
    let write = |foreign: &adt::Foreign| {
        let bytes = adt::encode_foreign(foreign).unwrap();
        std::fs::write(&path, testing::im4p("dtre", &bytes, None)).unwrap();
    };
    write(&tree::made_up_tree());
    let mut set = files(dir.path());
    set.device_tree = Some(Box::leak(path.clone().into_boxed_path()));
    let (images, names, ..) =
        super::super::kernel_collection_images(&desc, set, "-v", 0, zeros).unwrap();
    assert_eq!(node_of(&names, tree::ABSENT), Some("/arm-io/made-up0"));

    // The sound device (card #3429) is behind a USB hub, which the guest
    // finds by itself: what the boot stage puts into RAM, the tree among it,
    // is the same with it.
    let mut set = files(dir.path());
    set.device_tree = Some(Box::leak(path.clone().into_boxed_path()));
    let sound = with_sound(&desc);
    let (with, ..) = super::super::kernel_collection_images(&sound, set, "-v", 0, zeros).unwrap();
    assert!(with.loads == images.loads, "the boot with the sound device");
    assert_eq!((with.entry, with.x0), (images.entry, images.x0));

    let (_, bytes) = images
        .loads
        .iter()
        .find(|(at, _)| *at == REGION)
        .expect("the tree at the start of the layout");
    let out = adt::decode_foreign(bytes).unwrap().root;
    // The layout's entries, the one the tree had in its place.
    let memory_map = out.at("/chosen/memory-map").unwrap();
    assert_eq!(memory_map.properties[1].0, DEVICE_TREE);
    let entry = memory_map.property(DEVICE_TREE).unwrap();
    assert_eq!(&entry[..8], REGION.to_le_bytes());
    assert_eq!(
        u64::from_le_bytes(entry[8..].try_into().unwrap()),
        bytes.len() as u64
    );
    for name in [TRUST_CACHE, KERNEL, SEP_FIRMWARE, BOOT_ARGS] {
        assert!(memory_map.property(name).is_some(), "{name}");
    }
    // A template of the memory map that the layout does not name: zeros.
    assert_eq!(memory_map.property("preoslog"), Some(&[0u8; 16][..]));
    // The fills.
    let chosen = out.at("/chosen").unwrap();
    assert_eq!(chosen.property("random-seed"), Some(&[0u8; 32][..]));
    assert_eq!(chosen.property("dram-size"), Some(&RAM.to_le_bytes()[..]));
    assert_eq!(
        out.at("/cpus/cpu0").unwrap().property("state"),
        Some(&b"running\0"[..])
    );

    // A tree that disagrees with the machine refuses the boot, by name.
    let mut moved = tree::made_up_tree();
    let wdt = moved.root.at_mut("/arm-io/wdt").unwrap();
    *wdt = tree::device("wdt", map::WDT, &[1]);
    write(&moved);
    let error = super::super::kernel_collection_images(&desc, set, "-v", 0, zeros)
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("device_tree"), "{error}");
    assert!(
        error.contains("/arm-io/wdt interrupt 0 is not 338"),
        "{error}"
    );

    // A chip of zeros, as a restore image's file has it (MC2, D1): the
    // fills write the machine's chip, and the filled tree boots.
    let mut blank = tree::made_up_tree();
    blank
        .root
        .at_mut("/chosen")
        .unwrap()
        .set("chip-id", vec![0; 4]);
    write(&blank);
    let (images, ..) = super::super::kernel_collection_images(&desc, set, "-v", 0, zeros).unwrap();
    let (_, bytes) = images
        .loads
        .iter()
        .find(|(at, _)| *at == REGION)
        .expect("the tree at the start of the layout");
    let out = adt::decode_foreign(bytes).unwrap().root;
    assert_eq!(
        out.at("/chosen").unwrap().property("chip-id"),
        Some(&super::super::CHIP_ID.to_le_bytes()[..])
    );
    // Another chip is kept and refused after the fills.
    let mut other = tree::made_up_tree();
    other
        .root
        .at_mut("/chosen")
        .unwrap()
        .set("chip-id", 0x8112u32.to_le_bytes().to_vec());
    write(&other);
    let error = super::super::kernel_collection_images(&desc, set, "-v", 0, zeros)
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("/chosen chip-id is not 0x8103"), "{error}");

    // A file that is no tree is refused as the device tree.
    std::fs::write(&path, b"not a tree").unwrap();
    let error = super::super::kernel_collection_images(&desc, set, "-v", 0, zeros)
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("the device tree"), "{error}");
}

/// The regions of the guest trace (card MC6b) are the segments at the
/// virtual addresses that the slide gives them: the entry, a physical
/// address, is the first byte of `__TEXT_EXEC` in the kernel's view.
#[test]
fn the_trace_regions_are_the_segments_at_their_slid_addresses() {
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path(), "apple-m1");
    let file = testing::kernel_collection(LINK, &program(), 2);
    let kc = boot_set::kernel_collection(&file).unwrap();
    for slide in [0, 5 * BLOCK] {
        let stage = stage(
            &kc.image,
            &[],
            &[],
            &[],
            &super::super::tree(&desc),
            RAM,
            "",
            slide,
        )
        .unwrap();
        let regions = super::trace_regions(&kc.image, &stage);
        let names: Vec<&str> = regions.iter().map(|region| region.name.as_str()).collect();
        assert_eq!(names, ["__TEXT", "__TEXT_EXEC", "__DATA"]);
        let virtual_of = |phys: u64| stage.args.virt_base + (phys - stage.args.phys_base);
        assert_eq!(regions[1].start, virtual_of(stage.entry));
        assert_eq!(regions[1].end - regions[1].start, PAGE);
        assert_eq!(regions[0].end, regions[1].start);
        assert_eq!(regions[2].start, regions[1].end);
        assert_eq!(regions[2].end - regions[2].start, 2 * PAGE);
    }
}

/// Card #2757 (MC6v): what iBoot leaves for the display's four DARTs. The
/// boot stage keeps its regions outside `mem_size` and writes the tables,
/// the tree names each region on its DART's node and all 28 entries in
/// `pmap-io-ranges`, none of them inside the memory that the kernel
/// manages (T3, `pmap_data.c`), and each DART holds the first table of a
/// stream's region in TTBR 0, translating and not locked.
#[test]
fn the_display_darts_hold_the_tables_that_the_tree_names() {
    use super::super::macos_tree::{self, IO_RANGE_SIZE, testing as tree};
    use super::super::{IbootMemory, TABLE_REGIONS, cpu_impl, panic_base};
    use vm_memory::{Bytes, GuestAddress};
    use vmlab_hv_devices::apple::dart;
    let dir = tempfile::tempdir().unwrap();
    let mut desc = description(dir.path(), "apple-m1");
    let iboot = IbootMemory::of(RAM).unwrap();
    let panic = panic_base(RAM).unwrap();

    // The layout: page-aligned regions that follow each other from the
    // base to the panic region, with the sizes read on the J293.
    assert_eq!(iboot.smkd, (iboot.base, 16 * PAGE));
    let mut at = iboot.base + 16 * PAGE;
    for ((_, _, _, pages), (start, end)) in TABLE_REGIONS.iter().zip(&iboot.regions) {
        assert_eq!((*start, *end), (at, at + pages * PAGE));
        at = *end;
    }
    assert_eq!(
        TABLE_REGIONS.map(|(.., pages)| pages),
        [10, 10, 2, 10, 10, 2]
    );
    for ((address, size, _), pages) in iboot.gpu.iter().zip([1, 16, 1, 1, 69]) {
        assert_eq!((*address, *size), (at, pages * PAGE));
        at += size;
    }
    // The first segment of the GPU coprocessor's firmware (V3x), 19 pages
    // read on the J293, and in no entry of `pmap-io-ranges`.
    assert_eq!(iboot.gpu_firmware, (at, 19 * PAGE));
    at += iboot.gpu_firmware.1;
    // The two segments and the nub's region of the NVMe coprocessor (V3z,
    // MC12c): 1, 2 and 4 pages of ours.
    let ans = iboot.ans_firmware;
    for ((address, size), pages) in [ans.code, ans.data, ans.region].into_iter().zip([1, 2, 4]) {
        assert_eq!((address, size), (at, pages * PAGE));
        at += size;
    }
    // The two segments of the DCP's firmware and then of the second
    // DCP's (V3ac, card #2804): 1 and 2 pages of ours each, and no region.
    for dcp in iboot.dcp_firmware {
        for ((address, size), pages) in [dcp.code, dcp.data].into_iter().zip([1, 2]) {
            assert_eq!((address, size), (at, pages * PAGE));
            at += size;
        }
        assert_eq!(dcp.region, (0, 0));
    }
    assert!(
        iboot
            .io_ranges()
            .iter()
            .all(|range| range.address + range.length <= iboot.gpu_firmware.0)
    );
    assert_eq!(at, panic);
    // The three regions that the GPU's model reads are the tree's
    // `gfx-handoff`, `gfx-shared-region` and `gpu-region` (V3w).
    let regions = iboot.agx_regions();
    assert_eq!(
        (regions.ttbs, regions.pagetables, regions.handoff),
        (iboot.gpu[0].0, iboot.gpu[1].0, iboot.gpu[3].0)
    );
    assert_eq!(
        iboot.gpu_regions(),
        iboot
            .gpu
            .iter()
            .map(|(address, size, _)| (*address, *size))
            .collect::<Vec<_>>()
    );

    // The tree: a made-up one with the four DARTs and two entries of its
    // own in `pmap-io-ranges`.
    let mut foreign = tree::made_up_tree();
    let arm_io = foreign.root.at_mut("/arm-io").unwrap();
    for (name, base) in [
        ("dart-dispext0", map::DISPEXT0_DART),
        ("dart-dcpext", map::DCPEXT_DART),
    ] {
        arm_io.children.push(tree::device(name, base, &[]));
    }
    let own = [0x5au8; 2 * IO_RANGE_SIZE];
    foreign
        .root
        .at_mut("/defaults")
        .unwrap()
        .set(macos_tree::IO_RANGES_NAME, own.to_vec());
    let path = dir.path().join("device-tree");
    let bytes = adt::encode_foreign(&foreign).unwrap();
    std::fs::write(&path, testing::im4p("dtre", &bytes, None)).unwrap();
    let mut set = files(dir.path());
    set.device_tree = Some(Box::leak(path.clone().into_boxed_path()));
    let (images, ..) = super::super::kernel_collection_images(&desc, set, "-v", 0, zeros).unwrap();
    let (_, bytes) = images
        .loads
        .iter()
        .find(|(at, _)| *at == REGION)
        .expect("the tree at the start of the layout");
    let out = adt::decode_foreign(bytes).unwrap().root;
    let pair = |node: &str, name: &str| {
        let value = out
            .at(node)
            .unwrap_or_else(|| panic!("no {node}"))
            .property(name)
            .unwrap_or_else(|| panic!("no {node} {name}"));
        (
            u64::from_le_bytes(value[..8].try_into().unwrap()),
            u64::from_le_bytes(value[8..].try_into().unwrap()),
        )
    };
    for ((_, node, stream, _), (start, end)) in TABLE_REGIONS.iter().zip(&iboot.regions) {
        assert_eq!(pair(node, &format!("pt-region-{stream}")), (*start, *end));
        assert_eq!(pair(node, &format!("l2-tt-{stream}")), (*start, 2));
    }
    let ranges = out
        .at("/defaults")
        .unwrap()
        .property(macos_tree::IO_RANGES_NAME)
        .unwrap();
    assert_eq!(ranges.len(), (2 + 28) * IO_RANGE_SIZE);
    assert_eq!(ranges[..own.len()], own);
    let entries: Vec<(u64, u64, u32, [u8; 4])> = ranges[own.len()..]
        .chunks(IO_RANGE_SIZE)
        .map(|entry| {
            let mut signature: [u8; 4] = entry[20..].try_into().unwrap();
            signature.reverse();
            (
                u64::from_le_bytes(entry[..8].try_into().unwrap()),
                u64::from_le_bytes(entry[8..16].try_into().unwrap()),
                u32::from_le_bytes(entry[16..20].try_into().unwrap()),
                signature,
            )
        })
        .collect();
    for (id, entry) in entries[..8].iter().enumerate() {
        assert_eq!(*entry, (cpu_impl(id), PAGE, 0x4007, *b"RVBR"));
    }
    for (id, entry) in entries[8..16].iter().enumerate() {
        assert_eq!(*entry, (cpu_impl(id) - 0x2_0000, PAGE, 0x4007, *b"CPMU"));
    }
    assert_eq!(
        entries[16],
        (iboot.smkd.0, iboot.smkd.1, 0x0c00_0000, *b"SMKD")
    );
    let attributes = [0x6000_4002u32, 0x6000_4016, 0x6000_4016];
    for (n, entry) in entries[17..23].iter().enumerate() {
        let (start, end) = iboot.regions[n];
        assert_eq!(*entry, (start, end - start, attributes[n % 3], *b"CARV"));
    }
    for (entry, (address, size, wimg)) in entries[23..].iter().zip(&iboot.gpu) {
        assert_eq!(*entry, (*address, *size, *wimg, *b"GUAT"));
    }

    // The kernel's rule for an entry (T3, `pmap_compute_io_rgns`): page
    // aligned, and not inside the memory from `phys_base` to its end.
    let file = testing::kernel_collection(LINK, &program(), 2);
    let kc = boot_set::kernel_collection(&file).unwrap();
    let stage = stage(&kc.image, &[], &[], &[], &out, RAM, "", 0).unwrap();
    let managed = stage.args.phys_base..stage.args.phys_base + stage.args.mem_size;
    assert_eq!(managed.end, iboot.base);
    assert!(stage.args.top_of_kernel_data <= iboot.base);
    for (address, length, ..) in &entries {
        assert_eq!((address % PAGE, length % PAGE), (0, 0));
        assert!(
            *address >= managed.end || address + length <= managed.start,
            "{address:#x}"
        );
    }

    // The machine after the boot stage.
    if let Boot::AppleKernelCollection { device_tree, .. } = &mut desc.boot {
        *device_tree = Some(path);
    }
    let assembled = super::super::assemble(&desc).unwrap();
    let bus = assembled.shared.mmio_bus();
    let read32 = |address: u64| {
        let mut word = [0u8; 4];
        bus.read(address, &mut word);
        u32::from_le_bytes(word)
    };
    let ram64 = |address: u64| -> u64 {
        assembled
            .ram
            .device_mem
            .read_obj(GuestAddress(address))
            .unwrap()
    };
    for ((base, _, stream, pages), (start, end)) in TABLE_REGIONS.iter().zip(&iboot.regions) {
        let sid = *stream as u64;
        assert_ne!(read32(base + dart::reg::STREAMS_ENABLE) & (1 << sid), 0);
        assert_eq!(read32(base + dart::reg::TCR + 4 * sid), dart::TCR_TRANSLATE);
        assert_eq!(
            read32(base + dart::reg::TTBR + 16 * sid),
            dart::ttbr(*start),
            "TTBR 0 is the address of l2-tt"
        );
        assert_eq!(read32(base + dart::reg::CONFIG) & dart::CONFIG_LOCK, 0);
        // The first table points at the second for bus address 0. On the
        // stream of a DCP the second maps the three pages of its firmware
        // from bus address 0 (V3ac, card #2804). Every other entry of the
        // region is 0.
        assert_eq!(ram64(*start), dart::pte(start + PAGE));
        let firmware = match (*base, *stream) {
            (map::DCP_DART, 0) => Some(iboot.dcp_firmware[0]),
            (map::DCPEXT_DART, 0) => Some(iboot.dcp_firmware[1]),
            _ => None,
        };
        let mut region = vec![0u8; (pages * PAGE) as usize];
        assembled
            .ram
            .device_mem
            .read_slice(&mut region, GuestAddress(*start))
            .unwrap();
        let mapped = if let Some(firmware) = firmware {
            let pages = [firmware.code.0, firmware.data.0, firmware.data.0 + PAGE];
            for (index, page) in pages.into_iter().enumerate() {
                assert_eq!(ram64(start + PAGE + 8 * index as u64), dart::pte(page));
            }
            3
        } else {
            0
        };
        let second = PAGE as usize;
        assert!(region[8..second].iter().all(|byte| *byte == 0));
        assert!(region[second + 8 * mapped..].iter().all(|byte| *byte == 0));
        assert_eq!(*end, start + pages * PAGE);
        // A device behind the stream reaches the firmware of its DCP and
        // nothing else yet.
        let mut probe = dart::Dart::new("probe", assembled.ram.device_mem.clone(), true);
        probe.set_boot_streams(&[(*stream, dart::ttbr(*start))]);
        match firmware {
            Some(firmware) => {
                assert_eq!(probe.translate(*stream, 0, false), Ok(firmware.code.0));
                assert_eq!(
                    probe.translate(*stream, 2 * PAGE + 8, false),
                    Ok(firmware.data.0 + PAGE + 8)
                );
                assert_eq!(
                    probe.translate(*stream, 3 * PAGE, false),
                    Err(dart::Fault::NoPte)
                );
            }
            None => assert_eq!(probe.translate(*stream, 0, false), Err(dart::Fault::NoPte)),
        }
        assert_eq!(
            probe.translate(*stream, 64 << 20, false),
            Err(dart::Fault::NoPmd)
        );
    }
    // A stream with no region translates nothing.
    assert_eq!(read32(map::DCP_DART + dart::reg::TCR + 4 * 4), 0);
    assert_eq!(read32(map::DCPEXT_DART + dart::reg::TTBR + 16 * 4), 0);

    // A reset writes the tables again.
    assembled
        .ram
        .device_mem
        .write_obj(0xdead_beefu64, GuestAddress(iboot.regions[1].0))
        .unwrap();
    bus.write(map::DISP0_DART + dart::reg::TTBR, &0u32.to_le_bytes());
    assembled.reset().unwrap();
    assert_eq!(
        ram64(iboot.regions[1].0),
        dart::pte(iboot.regions[1].0 + PAGE)
    );
    assert_eq!(
        read32(map::DISP0_DART + dart::reg::TTBR),
        dart::ttbr(iboot.regions[1].0)
    );
}

/// Card #2757 (MC6v): the 13.5 kernel starts a driver for every DART of
/// the tree and panics when one does not answer with the tree's page
/// size. Each DART with no master behind it is a DART at reset: the 16K
/// page, bypass supported, no stream enabled, and registers that keep a
/// write.
#[test]
fn every_dart_without_a_master_answers_as_a_dart_at_reset() {
    use vmlab_hv_devices::apple::dart;
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path(), "apple-m1");
    let assembled = super::super::assemble(&desc).unwrap();
    let bus = assembled.shared.mmio_bus();
    let read32 = |address: u64| {
        let mut word = [0u8; 4];
        bus.read(address, &mut word);
        u32::from_le_bytes(word)
    };
    let mut blocks = Vec::new();
    for (name, bases, irq) in map::IDLE_DARTS {
        assert!(name.starts_with("dart-"), "{name}");
        assert!(irq < vmlab_hv_devices::apple::aic::IRQS, "{name}");
        for base in bases {
            // Access region protection on the DARTs of the two type C
            // PCIe hosts (card #2768).
            let protection = if map::IDLE_DART_PROTECTED.contains(&name) {
                dart::PARAMS1_ACCESS_REGION_PROTECTION
            } else {
                0
            };
            assert_eq!(
                read32(base + dart::reg::PARAMS1),
                dart::PAGE_SHIFT << dart::PARAMS1_PAGE_SHIFT | protection,
                "{name}"
            );
            // The slices of the address filter, on the first block of the
            // three nodes whose tree has filter data (card #2768).
            let slices = map::IDLE_DART_FILTER_SLICES
                .iter()
                .find(|(node, _)| *node == name && *base == bases[0])
                .map_or(0, |(_, slices)| u32::from(*slices));
            // The lock of CONFIG, on every block of those nodes (card
            // #2775).
            let lock = if map::IDLE_DART_FILTER_SLICES
                .iter()
                .any(|(node, _)| *node == name)
            {
                dart::PARAMS2_LOCK
            } else {
                0
            };
            assert_eq!(
                read32(base + dart::reg::PARAMS2),
                dart::PARAMS2_BYPASS | lock | slices << dart::PARAMS2_FILTER_SLICES_SHIFT,
                "{name}"
            );
            // No stream enabled, but the one of the AES accelerator behind
            // `dart-sio` (card MC6y), the PMP's behind `dart-pmp` (card
            // #2876) and the SEP's behind `dart-sep` (card #3044); their TCR
            // is 0 like the others.
            let enabled = if name == map::AES_DART {
                1 << map::AES_STREAM
            } else if name == map::PMP_DART {
                1 << map::PMP_STREAM
            } else if name == map::SEP_DART {
                1 << map::SEP_STREAM
            } else {
                0
            };
            assert_eq!(read32(base + dart::reg::STREAMS_ENABLE), enabled, "{name}");
            assert_eq!(read32(base + dart::reg::CONFIG), 0, "{name}");
            assert_eq!(read32(base + dart::reg::TTBR), 0, "{name}");
            bus.write(base + dart::reg::TCR, &dart::TCR_TRANSLATE.to_le_bytes());
            assert_eq!(read32(base + dart::reg::TCR), dart::TCR_TRANSLATE);
            blocks.push(*base);
        }
    }
    for name in map::IDLE_DART_PROTECTED {
        assert!(
            map::IDLE_DARTS.iter().any(|(node, _, _)| *node == name),
            "{name}"
        );
    }
    for (name, slices) in map::IDLE_DART_FILTER_SLICES {
        assert!(slices > 0, "{name}");
        assert!(
            map::IDLE_DARTS.iter().any(|(node, _, _)| *node == name),
            "{name}"
        );
    }
    // The SMMU block of a node says its state word (card #2775), and is
    // none of the node's DART blocks.
    for (name, base) in map::IDLE_SMMU {
        assert_eq!(read32(base), dart::SMMU_STATE, "{name}");
        assert_eq!(read32(base + 0x20), 0, "{name}");
        assert!(!blocks.contains(&base), "{name}");
        assert!(
            map::IDLE_DARTS.iter().any(|(node, _, _)| *node == name),
            "{name}"
        );
    }
    // 14 nodes with 17 register blocks of the kind `DART`, each its own.
    assert_eq!(blocks.len(), 17);
    blocks.sort_unstable();
    blocks.dedup();
    assert_eq!(blocks.len(), 17);
    // A reset is a power-on of each.
    assembled.reset().unwrap();
    assert_eq!(read32(map::IDLE_DARTS[7].1[0] + dart::reg::TCR), 0);
}

/// Card #2768 (MC6w): the PCIe host of each type C port has its root port
/// at the ECAM of the tree's node, with a PCI Express capability, and its
/// port block keeps a word. The 13.5 kernel panics without the capability.
#[test]
fn each_type_c_pcie_host_has_an_idle_root_port_with_a_pci_express_capability() {
    use super::super::pciec;
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path(), "apple-m1");
    let assembled = super::super::assemble(&desc).unwrap();
    let bus = assembled.shared.mmio_bus();
    let read32 = |address: u64| {
        let mut word = [0u8; 4];
        bus.read(address, &mut word);
        u32::from_le_bytes(word)
    };
    for (name, ecam, port) in map::IDLE_PCIEC {
        assert_eq!(read32(ecam), pciec::ROOT_PORT_ID, "{name}");
        assert_ne!(read32(ecam + 4) & 1 << 20, 0, "{name}: a capability list");
        assert_eq!(read32(ecam + pciec::PCIE_CAP as u64) & 0xff, 0x10, "{name}");
        // No function behind the port.
        assert_eq!(read32(ecam + 0x10_0000), u32::MAX, "{name}");
        bus.write(port + 0x804, &0x3cu32.to_le_bytes());
        assert_eq!(read32(port + 0x804), 0x3c, "{name}");
    }
    // A reset clears what the guest wrote.
    assembled.reset().unwrap();
    assert_eq!(read32(map::IDLE_PCIEC[0].2 + 0x804), 0);
}

/// Card #2775 (MC6x): PARAMS1 of the two DARTs of each type C port's USB
/// controller says access region protection, which the tree's
/// `dart-options` of `dart-usb<n>` asks for and the 13.5 kernel compares.
#[test]
fn the_darts_of_each_usb_controller_say_access_region_protection() {
    use vmlab_hv_devices::apple::dart;
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path(), "apple-m1");
    let assembled = super::super::assemble(&desc).unwrap();
    let bus = assembled.shared.mmio_bus();
    let read32 = |address: u64| {
        let mut word = [0u8; 4];
        bus.read(address, &mut word);
        u32::from_le_bytes(word)
    };
    for base in map::DWC3_DART.into_iter().chain(map::DWC3_DART_1) {
        assert_eq!(
            read32(base + dart::reg::PARAMS1),
            dart::PAGE_SHIFT << dart::PARAMS1_PAGE_SHIFT | dart::PARAMS1_ACCESS_REGION_PROTECTION,
            "{base:#x}"
        );
    }
}

/// Card #2778 (MC6z): under a kernel collection the Broadcom function is
/// behind port 2 of the PCIe host with no cable when the description has
/// no bcm57762 NIC, so the link of the port comes up when the kernel
/// starts it: the ADT names the function, and the kernel of macOS panics
/// when that link stays down. A machine that boots m1n1 keeps the port
/// empty, as before (`apple::tests`, the test of the xHCI behind port 1).
#[test]
fn the_broadcom_function_is_behind_port_2_with_no_cable_when_no_nic_is_described() {
    use super::super::pcie;
    use vmlab_hv_devices::nic::tg3;
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path(), "apple-m1");
    assert!(desc.nics.is_empty());
    let link_and_id = |desc: &MachineDescription| {
        let assembled = super::super::assemble(desc).unwrap();
        let bus = assembled.shared.mmio_bus();
        let read32 = |address: u64| {
            let mut word = [0u8; 4];
            bus.read(address, &mut word);
            u32::from_le_bytes(word)
        };
        let write32 = |address: u64, value: u32| bus.write(address, &value.to_le_bytes());
        let port = map::APCIE_ETHERNET_PORT;
        let at = map::APCIE_PORT[port];
        // A made-up bus number for what is behind the root port.
        write32(
            map::APCIE_CONFIG + ((port as u64) << 15) + 0x18,
            6 << 16 | 6 << 8,
        );
        write32(
            at + pcie::reg::PORT_APPCLK as u64,
            pcie::reg::PORT_APPCLK_EN,
        );
        write32(at + pcie::reg::PORT_PERST as u64, pcie::reg::PORT_PERST_OFF);
        write32(
            at + pcie::reg::PORT_LTSSMCTL as u64,
            pcie::reg::PORT_LTSSMCTL_START,
        );
        (
            read32(at + pcie::reg::PORT_LINKSTS as u64) & pcie::reg::PORT_LINKSTS_UP != 0,
            read32(map::APCIE_CONFIG + (6 << 20)),
        )
    };
    assert_eq!(link_and_id(&desc), (true, tg3::VENDOR_DEVICE));
}

/// Card #2812 (YC7b of MC16, stop D10): PARAMS2 of the DART of each
/// display subsystem says the lock of CONFIG, and PARAMS2 of the DART of
/// each DCP does not, as the 13.5 kernel's DART driver wants both when it
/// powers `dart-disp0` up. None of the four is locked at power-on.
#[test]
fn the_dart_of_each_display_subsystem_says_the_lock_of_config() {
    use vmlab_hv_devices::apple::dart;
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path(), "apple-m1");
    let assembled = super::super::assemble(&desc).unwrap();
    let bus = assembled.shared.mmio_bus();
    let read32 = |address: u64| {
        let mut word = [0u8; 4];
        bus.read(address, &mut word);
        u32::from_le_bytes(word)
    };
    for (base, lock) in [
        (map::DISP0_DART, dart::PARAMS2_LOCK),
        (map::DISPEXT0_DART, dart::PARAMS2_LOCK),
        (map::DCP_DART, 0),
        (map::DCPEXT_DART, 0),
    ] {
        assert_eq!(
            read32(base + dart::reg::PARAMS2),
            dart::PARAMS2_BYPASS | lock,
            "{base:#x}"
        );
        assert_eq!(read32(base + dart::reg::CONFIG) & dart::CONFIG_LOCK, 0);
    }
}

/// Card #2804 (YC7 of MC16): the stream that `remap` of a display DART's
/// node names is mapped to stream 0 in the REMAP registers of that DART
/// from the power-on, as the 13.5 kernel checks it. The number comes from
/// the user's tree (here a made-up one); a DART whose node has none, or a
/// number past the streams, keeps the reset values.
#[test]
fn the_remap_of_a_display_dart_node_is_in_its_remap_registers() {
    use super::super::macos_tree::testing as tree;
    use super::super::{TABLE_REGIONS, dart_remaps};
    use vmlab_hv_devices::apple::dart;
    let mut foreign = tree::made_up_tree();
    let arm_io = foreign.root.at_mut("/arm-io").unwrap();
    if !arm_io
        .children
        .iter()
        .any(|node| node.name() == Some("dart-dcpext"))
    {
        arm_io
            .children
            .push(tree::device("dart-dcpext", map::DCPEXT_DART, &[]));
    }
    for node in arm_io.children.iter_mut() {
        let remap: u32 = match node.name() {
            Some("dart-dcp") => 6,
            Some("dart-dcpext") => 9,
            Some("dart-disp0") => 99,
            _ => continue,
        };
        node.set("remap", remap.to_le_bytes().to_vec());
    }
    assert_eq!(
        dart_remaps(&foreign.root),
        vec![(map::DCP_DART, 6), (map::DCPEXT_DART, 9)]
    );
    assert!(
        TABLE_REGIONS
            .iter()
            .any(|(base, ..)| *base == map::DCPEXT_DART)
    );

    let dir = tempfile::tempdir().unwrap();
    let mut desc = description(dir.path(), "apple-m1");
    let path = dir.path().join("device-tree");
    let bytes = adt::encode_foreign(&foreign).unwrap();
    std::fs::write(&path, testing::im4p("dtre", &bytes, None)).unwrap();
    if let Boot::AppleKernelCollection { device_tree, .. } = &mut desc.boot {
        *device_tree = Some(path);
    }
    let assembled = super::super::assemble(&desc).unwrap();
    let bus = assembled.shared.mmio_bus();
    let read32 = |address: u64| {
        let mut word = [0u8; 4];
        bus.read(address, &mut word);
        u32::from_le_bytes(word)
    };
    let remap = |base: u64, n: u64| read32(base + dart::reg::REMAP + 4 * n);
    assert_eq!(remap(map::DCP_DART, 1), 0x0700_0504, "stream 6 to 0");
    assert_eq!(remap(map::DCPEXT_DART, 2), 0x0b0a_0008, "stream 9 to 0");
    for n in 0..4 {
        assert_eq!(remap(map::DISP0_DART, n), dart::remap_reset(n as usize));
        assert_eq!(remap(map::DISPEXT0_DART, n), dart::remap_reset(n as usize));
    }
    assembled.reset().unwrap();
    assert_eq!(remap(map::DCP_DART, 1), 0x0700_0504, "after a reset");
}

/// Card #3258, G1460: a DART with an address filter has as many slices as
/// the tree of the boot set has entries for it, and never fewer than the
/// table says.
#[test]
fn the_slices_of_a_filter_are_the_entries_of_the_tree() {
    use super::super::filter_slices;
    let tree =
        |entries: usize| {
            Node::new("device-tree").with(Node::new("arm-io").with(
                Node::new("dart-ane").bytes("filter-data-instance-0", &vec![0; 24 * entries]),
            ))
        };
    let of = |tree: &Node| {
        let slices = filter_slices(tree);
        assert_eq!(slices.len(), map::IDLE_DART_FILTER_SLICES.len());
        slices
            .iter()
            .find(|(name, _)| *name == "dart-ane")
            .unwrap()
            .1
    };
    assert_eq!(of(&Node::new("device-tree")), 3);
    assert_eq!(of(&tree(2)), 3);
    assert_eq!(of(&tree(3)), 3);
    assert_eq!(of(&tree(4)), 4);
}

/// Card #3258, G1458: a boot under the monitors keeps the power manager's
/// firmware below the regions of the boot stage, and moves none of them.
#[test]
fn a_boot_under_the_monitors_keeps_the_power_managers_firmware_below() {
    use super::super::IbootMemory;
    let plain = IbootMemory::of(RAM).unwrap();
    let monitored = IbootMemory::under_monitors(RAM).unwrap();
    let pmp = monitored.pmp_firmware.unwrap();
    assert_eq!(pmp.code, (plain.base - 3 * PAGE, PAGE));
    assert_eq!(pmp.data, (plain.base - 2 * PAGE, 2 * PAGE));
    assert_eq!(monitored.base, pmp.code.0);
    assert_eq!(
        IbootMemory {
            base: plain.base,
            pmp_firmware: None,
            ..monitored.clone()
        },
        plain
    );
    // The bytes that the stage loads are those of the plain layout.
    let bytes = |memory: &IbootMemory| memory.loads(RAM).remove(0);
    let (at, all) = bytes(&monitored);
    let (plain_at, rest) = bytes(&plain);
    assert_eq!((at, plain_at), (monitored.base, plain.base));
    let (low, high) = all.split_at(3 * PAGE as usize);
    assert!(low.iter().all(|byte| *byte == 0));
    assert!(high == rest);
}

/// Card #2804 (YC7 of MC16): under a macOS kernel collection the DCP runs
/// when the boot hands over, and it reaches memory through the tables of
/// its DART as they are at each access. The 13.5 kernel maps RTKit's
/// buffers and invalidates nothing: here a page is mapped in the boot
/// table of the DCP's stream after the machine is built, with no
/// invalidation, and the DCP's system log entry lands in it.
#[test]
fn the_dcp_runs_at_the_handover_and_writes_through_the_tables_as_they_are() {
    use super::super::{IbootMemory, TABLE_REGIONS};
    use vm_memory::{Bytes, GuestAddress};
    use vmlab_hv_devices::apple::asc::{self, CPU_CTRL, CPU_CTRL_START};
    use vmlab_hv_devices::apple::rtkit::*;
    use vmlab_hv_devices::apple::{dart, mailbox};
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path(), "apple-m1");
    let assembled = super::super::assemble(&desc).unwrap();
    let bus = assembled.shared.mmio_bus();
    let read32 = |address: u64| {
        let mut word = [0u8; 4];
        bus.read(address, &mut word);
        u32::from_le_bytes(word)
    };
    let read64 = |address: u64| {
        let mut word = [0u8; 8];
        bus.read(address, &mut word);
        u64::from_le_bytes(word)
    };
    let base = map::DCP + asc::MAILBOX;
    let send = |ep: u8, msg: u64| {
        bus.write(base + mailbox::A2I_SEND0, &msg.to_le_bytes());
        bus.write(base + mailbox::A2I_SEND1, &u64::from(ep).to_le_bytes());
    };
    let poll = || {
        let mut got = Vec::new();
        while read32(base + mailbox::I2A_CONTROL) & mailbox::CONTROL_EMPTY == 0 {
            let msg0 = read64(base + mailbox::I2A_RECV0);
            let msg1 = read64(base + mailbox::I2A_RECV1);
            got.push((msg1 as u8, msg0));
        }
        got
    };
    assert_eq!(read32(map::DCP + CPU_CTRL), CPU_CTRL_START);
    assert_eq!(read32(map::DCPEXT + CPU_CTRL), CPU_CTRL_START);
    assert!(poll().is_empty(), "parked until the wake");

    // A page of RAM mapped at bus address 3 pages, after the firmware's
    // three, in the second table of `dart-dcp`'s stream 0.
    let iboot = IbootMemory::of(RAM).unwrap();
    let n = TABLE_REGIONS
        .iter()
        .position(|(dart, _, stream, _)| *dart == map::DCP_DART && *stream == 0)
        .unwrap();
    let second = iboot.regions[n].0 + PAGE;
    let page = map::RAM + 0x100_0000;
    assembled
        .ram
        .device_mem
        .write_obj(dart::pte(page), GuestAddress(second + 3 * 8))
        .unwrap();

    // RTBuddy's resume, as a trace of the 13.5 kernel shows it.
    send(
        EP_MGMT,
        with_kind(MGMT_SET_IOP_PWR_STATE, u64::from(PWR_INIT)),
    );
    assert_eq!(
        poll(),
        vec![(EP_MGMT, with_kind(MGMT_HELLO, 11 | (12 << 16)))]
    );
    send(EP_MGMT, with_kind(MGMT_HELLO_REPLY, 12 | (12 << 16)));
    assert_eq!(poll().len(), 1);
    send(EP_MGMT, with_kind(MGMT_EPMAP, EPMAP_MORE));
    assert_eq!(poll().len(), 1);
    send(EP_MGMT, with_kind(MGMT_EPMAP, (1 << 32) | EPMAP_LAST));
    for ep in SERVICES {
        send(
            EP_MGMT,
            with_kind(MGMT_STARTEP, (u64::from(ep) << 32) | STARTEP_FLAG),
        );
    }
    poll();
    for ep in SERVICES {
        // The crash log and the I/O report in pages of the firmware.
        let iova = match ep {
            EP_SYSLOG => 3 * PAGE,
            EP_CRASHLOG => PAGE,
            _ => 2 * PAGE,
        };
        send(ep, with_kind(BUFFER_REQUEST, (1 << 44) | iova));
    }
    poll();
    send(EP_MGMT, with_kind(MGMT_SET_AP_PWR_STATE, u64::from(PWR_ON)));
    poll();
    let mut entry = [0u8; 0x40];
    assembled
        .ram
        .device_mem
        .read_slice(&mut entry, GuestAddress(page))
        .unwrap();
    assert!(
        entry[0x20..].starts_with(b"the DCP is on (1)"),
        "{entry:x?}"
    );
    assert_eq!(read32(map::DCP_DART + dart::reg::ERROR), 0, "no fault");
}

/// Card #2802 (GPU YC3, stop G1): under a kernel collection the power
/// manager's coprocessor is at the first `reg` of `/arm-io/pmp`, V4 checks
/// the node with the four lines of its mailbox, its CPU waits for the
/// kernel's start and its HELLO raises the line of a received message,
/// the fourth of the four from the lowest (`mailbox::IRQ_RECV_NOT_EMPTY`).
/// The m1n1 path has no PMP.
#[test]
fn the_pmp_is_in_the_map_of_a_kernel_collection_and_starts_on_the_kernels_word() {
    use vmlab_hv_devices::apple::{aic, asc, mailbox};
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path(), "apple-m1");
    let expect = super::super::model_map(&desc)
        .into_iter()
        .find(|expect| expect.path == "/arm-io/pmp")
        .expect("V4 checks the node");
    assert_eq!(expect.regs, [(0, map::PMP)]);
    assert_eq!(expect.among, [511, 512, 513, 514]);
    let assembled = super::super::assemble(&desc).unwrap();
    let bus = assembled.shared.mmio_bus();
    let read32 = |address: u64| {
        let mut word = [0u8; 4];
        bus.read(address, &mut word);
        u32::from_le_bytes(word)
    };
    let hw =
        |irq: usize| read32(map::AIC + aic::HW_STATE + (irq / 32 * 4) as u64) >> (irq % 32) & 1;
    assert_eq!(
        read32(map::PMP + asc::CPU_CTRL),
        0,
        "stopped until the kernel starts it"
    );
    let recv = map::PMP_MBOX_IRQ + mailbox::IRQ_RECV_NOT_EMPTY;
    assert_eq!(hw(recv), 0);
    bus.write(map::PMP + asc::CPU_CTRL, &asc::CPU_CTRL_START.to_le_bytes());
    assert_eq!(hw(recv), 1, "the HELLO waits in I2A");

    // The m1n1 path: no PMP in the map.
    let mut linux = desc.clone();
    linux.boot = serde_json::from_value(serde_json::json!({
        "kind": "kernel", "kernel": dir.path().join("kernelcache"), "initrd": null, "cmdline": ""
    }))
    .unwrap();
    assert!(
        super::super::model_map(&linux)
            .iter()
            .all(|expect| expect.path != "/arm-io/pmp")
    );
}

/// Card #2871: under a macOS kernel collection the PMP's SRAM is at the
/// third `reg` of `/arm-io/pmp`, and the page that `Configure_Ack` names
/// is in it with the node table of T12 (values of ours): the names from
/// 0x400 and a nonzero word for each from 0x800. The acknowledgement names
/// that page by its number.
#[test]
fn configure_ack_names_the_information_page_in_the_pmps_sram() {
    use vmlab_hv_devices::apple::asc::{self, CPU_CTRL, CPU_CTRL_START};
    use vmlab_hv_devices::apple::mailbox;
    use vmlab_hv_devices::apple::pmp;
    use vmlab_hv_devices::apple::rtkit::*;
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path(), "apple-m1");
    let assembled = super::super::assemble(&desc).unwrap();
    let bus = assembled.shared.mmio_bus();
    let read = |address: u64, len: usize| {
        let mut data = vec![0xffu8; len];
        bus.read(address, &mut data);
        data
    };
    let read32 = |address: u64| u32::from_le_bytes(read(address, 4).try_into().unwrap());
    let read64 = |address: u64| u64::from_le_bytes(read(address, 8).try_into().unwrap());
    let info = map::PMP_SRAM + pmp::INFO_PAGE;
    assert_eq!(read64(info), 0, "the page's first word");
    for n in 0..pmp::INFO_NODES {
        let name = read(info + pmp::INFO_NAMES + n * pmp::INFO_NAME_SLOT, 16);
        assert_ne!(name[0], 0, "node {n} has a name");
        assert_ne!(read32(info + pmp::INFO_WORDS + n * 4), 0, "node {n}'s word");
    }
    assert_eq!(
        read(
            info + pmp::INFO_NAMES + pmp::INFO_NODES * pmp::INFO_NAME_SLOT,
            1
        ),
        vec![0],
        "the list ends"
    );
    // The SRAM's start and end read 0: the page is the model's only content.
    assert_eq!(read64(map::PMP_SRAM), 0);
    assert_eq!(read64(map::PMP_SRAM + pmp::SRAM_SIZE - 8), 0);

    // The conversation to Configure, as the 13.5 kernel's RTBuddy has it.
    let base = map::PMP + asc::MAILBOX;
    let send = |ep: u8, msg: u64| {
        bus.write(base + mailbox::A2I_SEND0, &msg.to_le_bytes());
        bus.write(base + mailbox::A2I_SEND1, &u64::from(ep).to_le_bytes());
    };
    let poll = || {
        let mut got = Vec::new();
        while read32(base + mailbox::I2A_CONTROL) & mailbox::CONTROL_EMPTY == 0 {
            let msg0 = read64(base + mailbox::I2A_RECV0);
            let msg1 = read64(base + mailbox::I2A_RECV1);
            got.push((msg1 as u8, msg0));
        }
        got
    };
    bus.write(map::PMP + CPU_CTRL, &CPU_CTRL_START.to_le_bytes());
    poll();
    send(EP_MGMT, with_kind(MGMT_HELLO_REPLY, 12 | (12 << 16)));
    send(EP_MGMT, with_kind(MGMT_EPMAP, EPMAP_MORE));
    send(EP_MGMT, with_kind(MGMT_EPMAP, (1 << 32) | EPMAP_LAST));
    for ep in SERVICES {
        send(
            EP_MGMT,
            with_kind(MGMT_STARTEP, (u64::from(ep) << 32) | STARTEP_FLAG),
        );
    }
    // Buffers at bus addresses the DART does not translate: nothing lands,
    // and the conversation goes on.
    for (n, ep) in SERVICES.into_iter().enumerate() {
        send(
            ep,
            with_kind(BUFFER_REQUEST, (1 << 44) | ((n as u64 + 1) * 0x4000)),
        );
    }
    send(EP_MGMT, with_kind(MGMT_SET_AP_PWR_STATE, u64::from(PWR_ON)));
    poll();
    send(
        EP_MGMT,
        with_kind(
            MGMT_STARTEP,
            (u64::from(pmp::ENDPOINT) << 32) | STARTEP_FLAG,
        ),
    );
    let started = poll();
    assert!(
        started.contains(&(pmp::ENDPOINT, pmp::message(pmp::STARTUP, 0))),
        "Startup: {started:x?}"
    );
    // A made-up address of the shared memory.
    send(pmp::ENDPOINT, pmp::message(pmp::CONFIGURE, 0x1_0000));
    assert_eq!(
        poll(),
        vec![(
            pmp::ENDPOINT,
            pmp::message(pmp::CONFIGURE_ACK, info / pmp::PAGE)
        )]
    );
}

/// Card #2876 (MS5d, F6 of MS5c): the PMP's RTKit writes its buffers
/// through stream 0 of `dart-pmp`, which is enabled from power-on with a
/// TCR of 0, as the macOS kernel leaves the register. With the stream's
/// tables and its TCR, and no invalidation, the PMP's system log entry at
/// the AP's power-on lands in RAM and the AP hears of it. Bus addresses,
/// pages and tables of ours.
#[test]
fn the_pmps_system_log_lands_through_stream_0_of_dart_pmp() {
    use vm_memory::{Bytes, GuestAddress};
    use vmlab_hv_devices::apple::asc::{self, CPU_CTRL, CPU_CTRL_START};
    use vmlab_hv_devices::apple::rtkit::*;
    use vmlab_hv_devices::apple::{dart, mailbox};
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path(), "apple-m1");
    let assembled = super::super::assemble(&desc).unwrap();
    let bus = assembled.shared.mmio_bus();
    let read32 = |address: u64| {
        let mut word = [0u8; 4];
        bus.read(address, &mut word);
        u32::from_le_bytes(word)
    };
    let read64 = |address: u64| {
        let mut word = [0u8; 8];
        bus.read(address, &mut word);
        u64::from_le_bytes(word)
    };
    let write32 = |address: u64, value: u32| bus.write(address, &value.to_le_bytes());
    let base = map::PMP + asc::MAILBOX;
    let send = |ep: u8, msg: u64| {
        bus.write(base + mailbox::A2I_SEND0, &msg.to_le_bytes());
        bus.write(base + mailbox::A2I_SEND1, &u64::from(ep).to_le_bytes());
    };
    let poll = || {
        let mut got = Vec::new();
        while read32(base + mailbox::I2A_CONTROL) & mailbox::CONTROL_EMPTY == 0 {
            let msg0 = read64(base + mailbox::I2A_RECV0);
            let msg1 = read64(base + mailbox::I2A_RECV1);
            got.push((msg1 as u8, msg0));
        }
        got
    };
    let dart_base = map::IDLE_DARTS
        .iter()
        .find_map(|(name, blocks, _)| (*name == map::PMP_DART).then_some(blocks[0]))
        .expect("the DART of the PMP");
    let stream = map::PMP_STREAM as u64;

    // At power-on the stream is enabled and translates nothing.
    assert_eq!(read32(dart_base + dart::reg::STREAMS_ENABLE), 1 << stream);
    assert_eq!(read32(dart_base + dart::reg::TCR + 4 * stream), 0);

    // Bus page 3 of the stream is one page of RAM, as the AES test maps
    // its stream: two levels of tables, no invalidation.
    let ram = &assembled.ram.mem;
    let (l1, l2, page) = (
        map::RAM + 0x30_0000,
        map::RAM + 0x30_4000,
        map::RAM + 0x30_8000,
    );
    ram.write_slice(&(l2 | dart::PTE_VALID).to_le_bytes(), GuestAddress(l1))
        .unwrap();
    ram.write_slice(&dart::pte(page).to_le_bytes(), GuestAddress(l2 + 3 * 8))
        .unwrap();
    write32(dart_base + dart::reg::TTBR + 16 * stream, dart::ttbr(l1));
    write32(dart_base + dart::reg::TCR + 4 * stream, dart::TCR_TRANSLATE);

    // The kernel starts the PMP's CPU, and RTKit's start follows.
    write32(map::PMP + CPU_CTRL, CPU_CTRL_START);
    assert_eq!(
        poll(),
        vec![(EP_MGMT, with_kind(MGMT_HELLO, 11 | (12 << 16)))]
    );
    send(EP_MGMT, with_kind(MGMT_HELLO_REPLY, 12 | (12 << 16)));
    assert_eq!(poll().len(), 1);
    send(EP_MGMT, with_kind(MGMT_EPMAP, EPMAP_MORE));
    assert_eq!(poll().len(), 1);
    send(EP_MGMT, with_kind(MGMT_EPMAP, (1 << 32) | EPMAP_LAST));
    for ep in SERVICES {
        send(
            EP_MGMT,
            with_kind(MGMT_STARTEP, (u64::from(ep) << 32) | STARTEP_FLAG),
        );
    }
    poll();
    // The system log's buffer at bus page 3 (16 KiB pages), the other two
    // at pages that are not mapped: only the system log is written.
    let dart_page = 0x4000;
    for ep in SERVICES {
        let iova = match ep {
            EP_SYSLOG => 3 * dart_page,
            EP_CRASHLOG => dart_page,
            _ => 2 * dart_page,
        };
        send(ep, with_kind(BUFFER_REQUEST, (1 << 44) | iova));
    }
    let started = poll();
    assert!(
        started.contains(&(
            EP_MGMT,
            with_kind(MGMT_SET_IOP_PWR_STATE_ACK, u64::from(PWR_ON))
        )),
        "{started:x?}"
    );
    send(EP_MGMT, with_kind(MGMT_SET_AP_PWR_STATE, u64::from(PWR_ON)));
    assert_eq!(
        poll(),
        vec![
            (EP_SYSLOG, with_kind(SYSLOG_LOG, 0)),
            (EP_MGMT, with_kind(MGMT_SET_AP_PWR_STATE, u64::from(PWR_ON))),
        ]
    );
    let mut entry = [0u8; 0x40];
    ram.read_slice(&mut entry, GuestAddress(page)).unwrap();
    assert!(
        entry[0x20..].starts_with(b"the PMP is on (1)"),
        "{entry:x?}"
    );
    assert_eq!(read32(dart_base + dart::reg::ERROR), 0, "no fault");

    // A reset of the machine is a power-on of the DART: the stream
    // enabled, its TCR 0.
    assembled.reset().unwrap();
    assert_eq!(read32(dart_base + dart::reg::STREAMS_ENABLE), 1 << stream);
    assert_eq!(read32(dart_base + dart::reg::TCR + 4 * stream), 0);
}

/// Card #2829 (GPU YC4b, stop G7): under a kernel collection the machine
/// has the GPU's `sgx` and the coprocessor behind `gfx-asc` without `gpu =
/// "agx"` in the description. The tree of such a machine names both, and
/// RTBuddy of the 13.5 kernel waits 20 s for the coprocessor's first
/// message and then panics (measured). V4 checks the two nodes, the CPU
/// waits for the kernel's start, and its HELLO raises the line of a
/// received message. The m1n1 path without `gpu` has neither, as before.
#[test]
fn the_gpus_coprocessor_is_in_the_map_of_a_kernel_collection_without_a_declared_gpu() {
    use vmlab_hv_devices::apple::{agx, aic, asc, mailbox};
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path(), "apple-m1");
    assert!(desc.display.is_none(), "no GPU is declared");
    assert!(!super::super::has_agx(&desc));
    assert!(super::super::has_gpu_coprocessor(&desc));
    let map_of = |desc: &MachineDescription, path: &str| {
        super::super::model_map(desc)
            .into_iter()
            .find(|expect| expect.path == path)
    };
    let sgx = map_of(&desc, "/arm-io/sgx").expect("V4 checks sgx");
    assert_eq!(sgx.regs, [(0, map::SGX)]);
    let nub = map_of(&desc, "/arm-io/gfx-asc").expect("V4 checks gfx-asc");
    assert_eq!(nub.regs, [(0, map::GPU_ASC)]);
    let lines: Vec<u32> = (map::GPU_MBOX_IRQ..map::GPU_MBOX_IRQ + 4)
        .map(|irq| irq as u32)
        .collect();
    assert_eq!(nub.among, lines);
    let assembled = super::super::assemble(&desc).unwrap();
    let bus = assembled.shared.mmio_bus();
    let read32 = |address: u64| {
        let mut word = [0u8; 4];
        bus.read(address, &mut word);
        u32::from_le_bytes(word)
    };
    let hw =
        |irq: usize| read32(map::AIC + aic::HW_STATE + (irq / 32 * 4) as u64) >> (irq % 32) & 1;
    // The ID register of the model's own value: `sgx` is the device.
    assert_eq!(read32(map::SGX + agx::regs::ID_VERSION), agx::ID_VERSION);
    assert_eq!(
        read32(map::GPU_ASC + asc::CPU_CTRL),
        0,
        "stopped until the kernel starts it"
    );
    let recv = map::GPU_MBOX_IRQ + mailbox::IRQ_RECV_NOT_EMPTY;
    assert_eq!(hw(recv), 0);
    bus.write(
        map::GPU_ASC + asc::CPU_CTRL,
        &asc::CPU_CTRL_START.to_le_bytes(),
    );
    assert_eq!(hw(recv), 1, "the HELLO waits in I2A");

    // The m1n1 path with no `gpu`: no GPU in the map.
    let mut linux = desc.clone();
    linux.boot = serde_json::from_value(serde_json::json!({
        "kind": "kernel", "kernel": dir.path().join("kernelcache"), "initrd": null, "cmdline": ""
    }))
    .unwrap();
    assert!(!super::super::has_gpu_coprocessor(&linux));
    assert!(map_of(&linux, "/arm-io/sgx").is_none());
    assert!(map_of(&linux, "/arm-io/gfx-asc").is_none());
}

/// A made-up Mach-O of the segments `names`, each a page filled with its
/// number from `first` on and one more page of zeros, entered `entry`
/// bytes past its base.
fn made_up_image(first: u8, names: &[&str], entry: u64) -> macho::Image {
    macho::Image {
        filetype: 2,
        segments: names
            .iter()
            .zip(first..)
            .enumerate()
            .map(|(index, (name, fill))| macho::Segment {
                name: name.to_string(),
                vmaddr: LINK + index as u64 * 2 * PAGE,
                vmsize: 2 * PAGE,
                bytes: vec![fill; PAGE as usize],
            })
            .collect(),
        entry: LINK + entry,
        entries: Vec::new(),
    }
}

/// The made-up kernel, page table monitor and trusted execution monitor,
/// with the segments of the real ones by name.
fn monitored() -> [macho::Image; 3] {
    [
        made_up_image(
            0x10,
            &[
                "__TEXT",
                "__DATA_CONST",
                "__DATA_SPTM",
                "__TEXT_EXEC",
                "__TEXT_BOOT_EXEC",
                "__PRELINK_INFO",
                "__DATA",
                "__LINKEDIT",
            ],
            0x20010,
        ),
        made_up_image(
            0x20,
            &["__TEXT", "__TEXT_EXEC", "__LAST", "__DATA", "__LINKEDIT"],
            0x9234,
        ),
        made_up_image(
            0x30,
            &[
                "__TEXT",
                "__TEXT_EXEC",
                "__TEXT_BOOT_EXEC",
                "__DATA",
                "__LINKEDIT",
            ],
            0x10004,
        ),
    ]
}

/// Card #3258 (stop G1450): a kernel for the monitors is laid out as T2's
/// loader does it, the tree names every range, and the first CPU enters the
/// page table monitor.
#[test]
fn a_kernel_with_monitors_is_laid_out_in_their_order_and_entered_through_the_first() {
    use super::monitors::{self, KEY, KEY_NAMES};
    let dir = tempfile::tempdir().unwrap();
    let tree = super::super::tree(&description(dir.path(), "apple-m1"));
    let [kernel, sptm, txm] = monitored();
    assert!(monitors::wants_monitors(&kernel));
    assert!(!monitors::wants_monitors(&sptm));
    let keys = [[1; KEY], [2; KEY]];
    let trust = testing::trust_cache_module(2, 4);
    let sep = vec![0x5e; 0x5000];
    let stage = monitors::stage(
        &kernel,
        &sptm,
        &txm,
        &trust,
        &sep,
        &[],
        &tree,
        RAM,
        "-v",
        &keys,
    )
    .unwrap();
    let names: Vec<&str> = stage.memory_map.iter().map(|(name, ..)| *name).collect();
    assert_eq!(
        names,
        [
            "TXM-ro",
            "TXM-rx",
            "TXM-bx",
            "TrustCache",
            "BootKC-rx",
            "BootKC-bx",
            "BootKC-ro",
            "BootKC-rs",
            "DeviceTree",
            "SPTM-ro",
            "SPTM-rx",
            "SPTM-rw",
            "SPTM-le",
            "CL4-dummypage",
            "TXM-rw",
            "TXM-le",
            "BootKC-rw",
            "BootKC-le",
            "SEPFW",
            "BootArgs",
            "slide",
            "TXM-entry",
            "TXM-virt",
            "BootKC-entry",
            "BootKC-virt",
            "SPTM-rm",
            "CL4-entry",
            "CL4-virt",
            "CL4-rx",
            "CL4-ro",
            "CL4-rw",
            "CL4-le",
        ]
    );
    // The ranges follow each other on pages from 32 MiB into RAM on.
    let mut at = monitors::REGION;
    assert_eq!(at - super::super::map::RAM, 32 << 20);
    for (name, start, size) in &stage.memory_map[..20] {
        assert_eq!(*start, at, "{name}");
        at += size.next_multiple_of(PAGE);
    }
    assert_eq!(stage.args.top_of_kernel_data, at);
    // G1451: up to the tree no range ends inside a page, the trust cache
    // too, whose module here has far less than one.
    for pair in stage.memory_map[..13].windows(2) {
        assert_eq!(pair[0].1 + pair[0].2, pair[1].1, "{}", pair[1].0);
    }
    let of = |name: &str| {
        let (_, at, size) = stage.memory_map.iter().find(|m| m.0 == name).unwrap();
        (*at, *size)
    };
    // Each range holds its segments: their bytes, then their zeros.
    for (name, fill, segments) in [
        ("BootKC-ro", 0x10, 2),
        ("BootKC-rs", 0x12, 1),
        ("BootKC-rx", 0x13, 1),
        ("BootKC-bx", 0x14, 1),
        ("BootKC-rw", 0x15, 2),
        ("BootKC-le", 0x17, 1),
        ("SPTM-ro", 0x20, 1),
        ("SPTM-rx", 0x21, 1),
        ("SPTM-rw", 0x22, 2),
        ("SPTM-le", 0x24, 1),
        ("TXM-ro", 0x30, 1),
        ("TXM-rx", 0x31, 1),
        ("TXM-bx", 0x32, 1),
        ("TXM-rw", 0x33, 1),
        ("TXM-le", 0x34, 1),
    ] {
        let (at, size) = of(name);
        assert_eq!(size, segments * 2 * PAGE, "{name}");
        let bytes = load(&stage, at);
        for segment in 0..segments {
            let from = (segment * 2 * PAGE) as usize;
            assert_eq!(bytes[from], fill + segment as u8, "{name}");
            assert_eq!(bytes[from + PAGE as usize], 0, "{name}");
        }
    }
    assert_eq!(stage.entry, of("SPTM-ro").0 + 0x9234);
    assert_eq!(of("SPTM-rm"), (of("SPTM-ro").0, 5 * 2 * PAGE));
    // G1453: the memory controller holds the ranges up to the writable ones.
    let (start, end) = monitors::read_only(&stage);
    assert_eq!((start, end), (monitors::REGION, of("SPTM-rw").0));
    // G1454: the names of the kernel that the J274 has no file for.
    assert_eq!((of("CL4-entry"), of("CL4-virt")), ((0, 0), (0, 0)));
    for name in ["CL4-rx", "CL4-ro"] {
        assert_eq!(of(name), (of("DeviceTree").0, 0));
    }
    for name in ["CL4-rw", "CL4-le"] {
        assert_eq!(of(name), (of("CL4-dummypage").0, 0));
    }
    assert_eq!(of("slide"), (super::super::map::RAM, 32 << 20));
    assert_eq!(of("TXM-entry"), (0x10004, 0));
    assert_eq!(of("BootKC-entry"), (0x20010, 0));
    // The boot arguments are of revision 3 and name the tree.
    let args = load(&stage, stage.boot_args);
    assert_eq!(args, stage.args.encode_revision_3().unwrap());
    assert_eq!(stage.args.virt_base, KVA_BASE);
    assert_eq!(
        stage.args.devtree - stage.args.virt_base,
        of("DeviceTree").0 - stage.args.phys_base
    );
    let read = adt::decode_foreign(load(&stage, of("DeviceTree").0))
        .unwrap()
        .root;
    let map = read.at("/chosen/memory-map").unwrap();
    for (name, at, size) in &stage.memory_map {
        let mut value = at.to_le_bytes().to_vec();
        value.extend(size.to_le_bytes());
        assert_eq!(map.property(name), Some(value.as_slice()), "{name}");
    }
    for (name, key) in KEY_NAMES.iter().zip(&keys) {
        let node = read.at("/chosen/hibernation").unwrap();
        assert_eq!(node.property(name), Some(key.as_slice()));
    }
    // No property of the local policy is written.
    assert_eq!(
        read.at("/chosen/asmb").map(|n| n.properties.len()),
        tree.at("/chosen/asmb").map(|n| n.properties.len())
    );
    // The trace names code by its range, at both addresses.
    let regions = monitors::trace_regions(&stage);
    let code = regions.iter().find(|r| r.name == "BootKC-rx").unwrap();
    assert_eq!(
        code.start - KVA_BASE,
        of("BootKC-rx").0 - stage.args.phys_base
    );

    // A file without a segment of the layout is refused by its name.
    let mut cut = sptm.clone();
    cut.segments.remove(1);
    let error = monitors::stage(
        &kernel,
        &cut,
        &txm,
        &trust,
        &sep,
        &[],
        &tree,
        RAM,
        "",
        &keys,
    );
    let error = error.unwrap_err();
    assert!(
        error.contains("page table monitor") && error.contains("__TEXT_EXEC"),
        "{error}"
    );
}

/// Card #3267: a RAM disk root of a kernel with monitors is a range of its own
/// before the boot arguments, and nothing else of the layout has another name.
#[test]
fn a_ram_disk_root_under_the_monitors_lies_before_the_boot_arguments() {
    use super::monitors::{self, KEY};
    let dir = tempfile::tempdir().unwrap();
    let tree = super::super::tree(&description(dir.path(), "apple-m1"));
    let [kernel, sptm, txm] = monitored();
    let keys = [[1; KEY], [2; KEY]];
    let trust = testing::trust_cache_module(2, 4);
    let sep = vec![0x5e; 0x5000];
    let names = |ramdisk: &[u8]| -> Vec<(&'static str, u64)> {
        let stage = monitors::stage(
            &kernel, &sptm, &txm, &trust, &sep, ramdisk, &tree, RAM, "-v", &keys,
        );
        let map = stage.unwrap().memory_map;
        map.iter().map(|(name, _, size)| (*name, *size)).collect()
    };
    let without = names(&[]);
    let mut with = names(&[7; 0x6000]);
    let at = with
        .iter()
        .position(|(name, _)| *name == RAMDISK)
        .expect("the RAM disk has a range");
    assert_eq!((with[at - 1].0, with[at + 1].0), ("SEPFW", "BootArgs"));
    assert!(with.remove(at).1 >= 0x6000);
    let only = |list: &[(&'static str, u64)]| list.iter().map(|(n, _)| *n).collect::<Vec<_>>();
    assert_eq!(only(&with), only(&without));
}

/// The kernel file decides (card #3258): a boot that names monitors for a
/// kernel without them is refused, so the boot set of 13.5 keeps its stage.
#[test]
fn monitors_are_refused_for_a_kernel_that_runs_under_none() {
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path(), "apple-m1");
    let mut set = files(dir.path());
    set.monitors = Some((set.kernelcache, set.kernelcache));
    let error = super::super::kernel_collection_images(&desc, set, "-v", 0, zeros)
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("runs under no monitor"), "{error}");
}
