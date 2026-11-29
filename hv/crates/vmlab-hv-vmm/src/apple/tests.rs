//! The Apple M1 machine without host assets: the checks of a description,
//! the ADT of card Z1 read back (V2), and the layout of the boot stage on a
//! small Mach-O (B4, B5).

use std::path::Path;

use vm_memory::Bytes;

use crate::vcpu::VcpuBackend;
use vmlab_hv_firmware::apple::adt;
use vmlab_hv_proto::machine::MachineDescription;

use super::*;

const VA: u64 = 0xffff_fe00_0700_4000;

/// A Mach-O with a header page, one text segment of `code` at `VA +
/// 0x4000`, and a data segment of 0x8000 with 0x10 bytes in the file.
fn macho(code: &[u8]) -> Vec<u8> {
    let mut commands = Vec::new();
    commands.extend(5u32.to_le_bytes());
    commands.extend(0x120u32.to_le_bytes());
    commands.extend(6u32.to_le_bytes());
    commands.extend(0x44u32.to_le_bytes());
    commands.extend([0u8; 32 * 8]);
    commands.extend((VA + 0x4000).to_le_bytes());
    commands.extend([0u8; 8]);
    for (name, at, vmsize, filesize) in [
        (*b"_HDR\0\0\0\0\0\0\0\0\0\0\0\0", 0u64, 0x4000u64, 0x4000u64),
        (
            *b"TEXT\0\0\0\0\0\0\0\0\0\0\0\0",
            0x4000,
            0x4000,
            code.len() as u64,
        ),
        (*b"DATA\0\0\0\0\0\0\0\0\0\0\0\0", 0x8000, 0x8000, 0x10),
    ] {
        commands.extend(0x19u32.to_le_bytes());
        commands.extend(72u32.to_le_bytes());
        commands.extend(name);
        for value in [VA + at, vmsize, at, filesize] {
            commands.extend(value.to_le_bytes());
        }
        commands.extend([0u8; 16]);
    }
    let mut file = Vec::new();
    for word in [
        0xfeed_facfu32,
        0x0100_000c,
        2,
        0xc,
        4,
        commands.len() as u32,
        4,
        0,
    ] {
        file.extend(word.to_le_bytes());
    }
    file.extend(commands);
    file.resize(0x4000, 0);
    file.extend(code);
    file.resize(0x8000, 0);
    file.extend([0xab; 0x10]);
    file
}

fn description(dir: &Path) -> MachineDescription {
    let kernel = dir.join("m1n1.macho");
    std::fs::write(&kernel, macho(&[0x1f, 0x20, 0x03, 0xd5])).unwrap();
    serde_json::from_value(serde_json::json!({
        "name": "j274", "arch": "aarch64", "accel": "tcg", "machine": {"apple": "j274"},
        "vcpus": 1, "memory_mib": 8192,
        "boot": {"kind": "kernel", "kernel": kernel, "initrd": null, "cmdline": "debug"},
        "disks": [], "nics": [], "ports": [],
        "serial_log": dir.join("serial.log"),
    }))
    .unwrap()
}

#[test]
fn a_description_of_the_j274_passes_and_what_the_machine_lacks_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let good = description(dir.path());
    validate(&good).unwrap();
    crate::builder::validate(&good).unwrap();

    let refused = |change: &dyn Fn(&mut MachineDescription), words: &str| {
        let mut desc = good.clone();
        change(&mut desc);
        let error = validate(&desc).unwrap_err().to_string();
        assert!(error.contains(words), "{error}");
    };
    refused(&|d| d.vcpus = 8, "card Z2");
    refused(&|d| d.memory_mib = 4096, "8192 or 16384");
    refused(&|d| d.accel = vmlab_hv_proto::machine::Accel::Kvm, "tcg");
    refused(
        &|d| d.cpu_model = Some("vmlab-v8.5".into()),
        "`cpu_model` is not a part",
    );
    refused(
        &|d| {
            if let Boot::Kernel { dtb, .. } = &mut d.boot {
                *dtb = Some(d.serial_log.clone());
            }
        },
        "no initrd and no dtb",
    );
    refused(
        &|d| {
            if let Boot::Kernel { cmdline, .. } = &mut d.boot {
                *cmdline = "x".repeat(608);
            }
        },
        "607 bytes",
    );
    refused(
        &|d| {
            if let Boot::Kernel { kernel, .. } = &mut d.boot {
                *kernel = d.serial_log.with_file_name("absent.macho");
            }
        },
        "does not exist",
    );
}

/// `reg` of a node of `/arm-io` as m1n1 resolves it: the cells of the
/// parent, then the `ranges` of `/arm-io` into the root's addresses.
fn resolve(tree: &Node, path: &str) -> (u64, u64) {
    let words = |value: &[u8]| -> Vec<u64> {
        value
            .chunks(4)
            .map(|c| u64::from(u32::from_le_bytes(c.try_into().unwrap())))
            .collect()
    };
    let arm_io = tree.at("/arm-io").unwrap();
    assert_eq!(
        arm_io.property("#address-cells"),
        Some(&2u32.to_le_bytes()[..])
    );
    assert_eq!(
        arm_io.property("#size-cells"),
        Some(&2u32.to_le_bytes()[..])
    );
    let reg = words(tree.at(path).unwrap().property("reg").unwrap());
    let (address, size) = (reg[0] | reg[1] << 32, reg[2] | reg[3] << 32);
    let ranges = words(arm_io.property("ranges").unwrap());
    assert_eq!(ranges.len(), 6, "one range of 24 bytes, as m1n1 assumes");
    let (child, parent, length) = (
        ranges[0] | ranges[1] << 32,
        ranges[2] | ranges[3] << 32,
        ranges[4] | ranges[5] << 32,
    );
    assert!(address >= child && address + size <= child + length);
    (address - child + parent, size)
}

#[test]
fn the_adt_of_card_z1_has_what_m1n1_reads_on_its_way_to_the_proxy() {
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path());
    let tree = tree(&desc);
    // V2: what the builder wrote, the reader reads back as the table.
    let back = adt::decode(&adt::encode(&tree).unwrap()).unwrap();
    assert_eq!(back, tree);
    let string = |path: &str, name: &str| {
        let value = back.at(path).unwrap().property(name).unwrap();
        String::from_utf8(value.strip_suffix(&[0]).unwrap().to_vec()).unwrap()
    };
    let word = |path: &str, name: &str| {
        u32::from_le_bytes(
            back.at(path)
                .unwrap()
                .property(name)
                .unwrap()
                .try_into()
                .unwrap(),
        )
    };
    assert_eq!(back.name(), Some("device-tree"));
    assert!(string("/", "model").contains("Mac"), "m1n1 tests for Mac");
    assert_eq!(string("/", "target-type"), "J274");
    assert_eq!(word("/chosen", "chip-id"), 0x8103);
    assert_eq!(string("/chosen", "firmware-version"), FIRMWARE_VERSION);
    assert_eq!(
        string("/chosen", "system-firmware-version"),
        FIRMWARE_VERSION
    );
    assert_eq!(string("/cpus/cpu0", "state"), "running");
    assert_eq!(word("/cpus/cpu0", "cpu-id"), 0);
    assert_eq!(resolve(&back, "/arm-io/uart0"), (map::UART0, uart::SIZE));
    // The node that ends the tree is a leaf of the root: m1n1 walks the
    // children of `/cpus` and `/arm-io` one header past their last.
    let last = back.children.last().unwrap();
    assert_eq!(last.name(), Some("chosen"));
    assert!(last.children.is_empty());
}

#[test]
fn the_boot_stage_puts_the_adt_below_the_image_and_the_boot_arguments_above_it() {
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path());
    let file = macho(&[0x1f, 0x20, 0x03, 0xd5]);
    let tree = tree(&desc);
    let ram = 8u64 << 30;
    let stage = boot_stage(&file, &tree, ram, "debug").unwrap();
    // The image spans 0x10000 from its header page.
    assert_eq!(stage.entry, map::IMAGE + 0x4000);
    assert_eq!(stage.boot_args, map::IMAGE + 0x10000);
    let args = &stage.args;
    assert_eq!(args.phys_base, map::RAM);
    // The framebuffer at the top of RAM, outside what m1n1 may use.
    assert_eq!(args.video.base, map::RAM + ram - 0x30_0000);
    assert_eq!((args.video.width, args.video.height), (1024, 768));
    assert_eq!(args.video.stride, 4096);
    assert_eq!(args.mem_size, ram - 0x30_0000);
    assert_eq!(args.mem_size_actual, ram);
    assert_eq!(args.top_of_kernel_data, stage.boot_args + 0x4000);
    // m1n1 finds the ADT at devtree - virt_base + phys_base, and the
    // image's lowest address maps to where it was loaded.
    assert_eq!(
        args.devtree.wrapping_sub(args.virt_base) + args.phys_base,
        map::ADT
    );
    assert_eq!(VA.wrapping_sub(args.virt_base) + args.phys_base, map::IMAGE);
    let at = |address: u64| {
        stage
            .loads
            .iter()
            .find(|(base, _)| *base == address)
            .map(|(_, bytes)| bytes.clone())
            .unwrap()
    };
    let adt_bytes = at(map::ADT);
    assert_eq!(adt_bytes.len() as u32, args.devtree_size);
    assert_eq!(adt::decode(&adt_bytes).unwrap(), tree);
    assert_eq!(at(stage.boot_args), args.encode().unwrap());
    assert_eq!(&at(map::IMAGE + 0x4000)[..4], &[0x1f, 0x20, 0x03, 0xd5]);
    // The data segment: its 0x10 bytes, then zeros to its size.
    let data = at(map::IMAGE + 0x8000);
    assert_eq!(data.len(), 0x8000);
    assert!(data[..0x10].iter().all(|b| *b == 0xab));
    assert!(data[0x10..].iter().all(|b| *b == 0));
    // An image that leaves no room for the boot arguments is refused.
    assert!(boot_stage(&file, &tree, 0x80_0000, "").is_err());
}

#[test]
fn the_machine_starts_its_cpu_at_the_entry_with_x0_at_the_boot_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path());
    let assembled = assemble(&desc).unwrap();
    let crate::vcpu::VcpuState::Aarch64(state) = assembled.vcpus[0].lock().state().unwrap() else {
        panic!("no aarch64 CPU");
    };
    assert_eq!(state.pc(), map::IMAGE + 0x4000);
    assert_eq!(state.x(0), map::IMAGE + 0x10000);
    let mut revision = [0u8; 2];
    assembled
        .ram
        .mem
        .read_slice(&mut revision, vm_memory::GuestAddress(map::IMAGE + 0x10000))
        .unwrap();
    assert_eq!(u16::from_le_bytes(revision), 2);
    // A reset writes the boot stage again.
    assembled
        .ram
        .mem
        .write_slice(&[0, 0], vm_memory::GuestAddress(map::IMAGE + 0x10000))
        .unwrap();
    assembled.reset().unwrap();
    assembled
        .ram
        .mem
        .read_slice(&mut revision, vm_memory::GuestAddress(map::IMAGE + 0x10000))
        .unwrap();
    assert_eq!(u16::from_le_bytes(revision), 2);
}
