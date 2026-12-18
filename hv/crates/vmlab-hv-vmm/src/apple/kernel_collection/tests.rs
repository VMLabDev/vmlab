//! The layout of a kernel collection's boot (L2d to L2f) on made-up files,
//! read back from the loads: the tree with its memory map, the boot
//! arguments, the regions and the entry.

use std::path::Path;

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
        "cpu_model": cpu_model, "vcpus": 1, "memory_mib": RAM >> 20,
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

/// The boot set that [`description`] writes into `dir`, with no tree.
fn files(dir: &Path) -> super::super::BootSet<'static> {
    let leak = |name: &str| -> &'static Path { Box::leak(dir.join(name).into_boxed_path()) };
    super::super::BootSet {
        kernelcache: leak("kernelcache"),
        trust_cache: leak("trust-cache"),
        sep_firmware: leak("sep-firmware"),
        device_tree: None,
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
        assert_eq!(args.mem_size, panic_base(RAM).unwrap() - map::RAM);
        assert_eq!(
            panic_base(RAM).unwrap() + crate::apple::PANIC_SIZE,
            framebuffer_base(RAM).unwrap()
        );
        assert_eq!(args.mem_size_actual, RAM);
        assert_eq!(load(&stage, args_at), args.encode().unwrap().as_slice());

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

#[test]
fn no_trust_cache_is_an_empty_region_over_a_page_of_zeros() {
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path(), "apple-m1");
    let file = testing::kernel_collection(LINK, &program(), 2);
    let kc = boot_set::kernel_collection(&file).unwrap();
    let stage = stage(&kc.image, &[], &[], &super::super::tree(&desc), RAM, "", 0).unwrap();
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
        let error = stage(&kc.image, &[], &[], &tree, RAM, "", slide).unwrap_err();
        assert!(error.contains("not a multiple"), "{error}");
    }
    let huge = vec![0; 64 << 20];
    let error = stage(&kc.image, &huge, &[], &tree, 64 << 20, "", 0).unwrap_err();
    assert!(error.contains("past the panic region"), "{error}");
    let long = "x".repeat(boot_args::CMDLINE_LEN);
    assert!(stage(&kc.image, &[], &[], &tree, RAM, &long, 0).is_err());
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

#[test]
fn a_description_of_the_boot_set_is_checked() {
    let dir = tempfile::tempdir().unwrap();
    let good = description(dir.path(), "apple-m1");
    super::super::validate(&good).unwrap();
    crate::builder::validate(&good).unwrap();
    let (images, names, irq) =
        super::super::kernel_collection_images(&good, files(dir.path()), "-v", 2 * BLOCK, zeros)
            .unwrap();
    // No user's tree: no node names (HM2).
    assert!(names.is_empty());
    assert_eq!(irq, None);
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
    let (images, names, _) =
        super::super::kernel_collection_images(&desc, set, "-v", 0, zeros).unwrap();
    assert_eq!(node_of(&names, tree::ABSENT), Some("/arm-io/made-up0"));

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
    let (images, _, _) =
        super::super::kernel_collection_images(&desc, set, "-v", 0, zeros).unwrap();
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
