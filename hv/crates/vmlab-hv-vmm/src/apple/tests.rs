//! The Apple M1 machine without host assets: the checks of a description,
//! the ADT of card Z1 read back (V2), and the layout of the boot stage on a
//! small Mach-O (B4, B5).

use std::path::Path;

use vm_memory::Bytes;

use crate::vcpu::VcpuBackend;
use vmlab_hv_devices::apple::mailbox;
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

/// The list of the DCP's callbacks (phase macos-m1, card YC2 of MC16): the
/// apple machine takes tags of its model's callbacks in any order, refuses
/// a tag the model cannot make, one named twice and a split transfer by
/// name, another machine refuses the setting, and the list is a part of the
/// machine that a snapshot is restored against.
#[test]
fn dcp_callbacks_names_callbacks_of_the_model_on_an_apple_machine_alone() {
    let dir = tempfile::tempdir().unwrap();
    let good = description(dir.path());
    assert!(good.dcp_callbacks.is_empty());
    let with = |tags: &[&str]| {
        let mut desc = good.clone();
        desc.dcp_callbacks = tags.iter().map(|tag| (*tag).to_owned()).collect();
        desc
    };
    let full = with(&[
        "D108", "D109", "D110", "D111", "D112", "D113", "D100", "D206", "D207", "D121", "D122",
        "D574", "D120", "D000", "D001", "D577", "D126", "D127", "D128", "D576", "D552", "D561",
        "D563", "D565", "D567", "D102", "D104", "D107", "D413", "D414", "D415", "D404", "D406",
        "D300", "D002", "D589",
    ]);
    crate::builder::validate(&full).unwrap();
    crate::builder::validate(&with(&["D111", "D120"])).unwrap();
    assemble(&full).unwrap();
    assert_ne!(
        crate::builder::machine_digest(&full),
        crate::builder::machine_digest(&good),
        "a snapshot of one list does not restore under another"
    );
    // No list is absent from the wire: the description of a machine from
    // before the card is the one it was.
    let json = serde_json::to_value(&good).unwrap();
    assert!(json.get("dcp_callbacks").is_none());

    let refused = |tags: &[&str], words: &str| {
        let error = crate::builder::validate(&with(tags))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("dcp_callbacks") && error.contains(words),
            "{error}"
        );
    };
    refused(&["D120", "D003"], "`D003` is no callback");
    refused(&["D120", "D120"], "named twice");
    refused(&["D126", "D128"], "one transfer");

    let mut virt = with(&["D120"]);
    virt.machine = Machine::Virt;
    let error = crate::builder::validate(&virt).unwrap_err().to_string();
    assert!(
        error.contains("`dcp_callbacks` is a setting of the apple machine"),
        "{error}"
    );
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
    refused(&|d| d.vcpus = 9, "1 to 8 vCPUs");
    refused(&|d| d.vcpus = 0, "1 to 8 vCPUs");
    let mut eight = good.clone();
    eight.vcpus = 8;
    validate(&eight).unwrap();
    refused(&|d| d.memory_mib = 4096, "8192 or 16384");
    refused(
        &|d| {
            d.balloon = Some(vmlab_hv_proto::machine::Balloon {
                pci: None,
                target_mib: None,
            })
        },
        "`balloon` is not a part of the Apple M1",
    );
    refused(
        &|d| {
            d.audio = Some(
                serde_json::from_value(serde_json::json!({
                    "device": "usb", "node_name": "n", "node_description": "d",
                }))
                .unwrap(),
            )
        },
        "only when it boots a macOS kernel collection",
    );
    refused(&|d| d.accel = vmlab_hv_proto::machine::Accel::Kvm, "tcg");
    refused(
        &|d| d.cpu_model = Some("vmlab-v8.5".into()),
        "vmlab-v8.0, the default, or apple-m1",
    );
    for name in ["vmlab-v8.0", "apple-m1"] {
        let mut named = good.clone();
        named.cpu_model = Some(name.into());
        validate(&named).unwrap();
    }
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
    // U5: the string that m1n1 v1.9.9 names macOS 13.5 (card Z23).
    assert_eq!(FIRMWARE_VERSION, "iBoot-8422.141.2");
    assert_eq!(string("/chosen", "firmware-version"), FIRMWARE_VERSION);
    assert_eq!(
        string("/chosen", "system-firmware-version"),
        FIRMWARE_VERSION
    );
    assert_eq!(string("/cpus/cpu0", "state"), "running");
    assert_eq!(word("/cpus/cpu0", "cpu-id"), 0);
    assert_eq!(resolve(&back, "/arm-io/uart0"), (map::UART0, uart::SIZE));
    // The node that ends the tree is a leaf of the root: m1n1 walks the
    // children of `/cpus`, `/arm-io` and `/chosen` one header past their
    // last. `/chosen` names the SEP firmware's range (card Z16).
    let last = back.children.last().unwrap();
    assert_eq!(last.name(), Some("vmlab"));
    assert!(last.children.is_empty());
    let sepfw = back
        .at("/chosen/memory-map")
        .unwrap()
        .property("SEPFW")
        .unwrap();
    assert_eq!(
        sepfw,
        [map::SEPFW.to_le_bytes(), map::SEPFW_SIZE.to_le_bytes()].concat()
    );
    assert!(back.at("/arm-io/ans").is_none(), "no ANS2 without its disk");
}

#[test]
fn the_boot_stage_puts_the_adt_below_the_image_and_the_boot_arguments_above_it() {
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path());
    let file = macho(&[0x1f, 0x20, 0x03, 0xd5]);
    let tree = tree(&desc);
    let ram = 8u64 << 30;
    let stage = boot_stage(&file, &tree, ram, "debug", false).unwrap();
    // The image spans 0x10000 from its header page.
    assert_eq!(stage.entry, map::IMAGE + 0x4000);
    assert_eq!(stage.boot_args, map::IMAGE + 0x10000);
    let args = &stage.args;
    assert_eq!(args.phys_base, map::RAM);
    // The framebuffer at the top of RAM, outside what m1n1 may use.
    assert_eq!(args.video.base, map::RAM + ram - 0x30_0000);
    assert_eq!((args.video.width, args.video.height), (1024, 768));
    assert_eq!(args.video.stride, 4096);
    // And below it the display memory of card Z24, outside it too: four
    // carveouts of 16K and the tables of three streams.
    assert_eq!(args.mem_size, ram - 0x30_0000 - 0x1_0000 - 0x1_8000);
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
    assert!(boot_stage(&file, &tree, 0x80_0000, "", false).is_err());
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

#[test]
fn the_adt_of_card_z2_names_each_cpu_and_the_aic_the_power_manager_and_the_watchdog() {
    let dir = tempfile::tempdir().unwrap();
    let mut desc = description(dir.path());
    desc.vcpus = 8;
    let back = adt::decode(&adt::encode(&tree(&desc)).unwrap()).unwrap();
    let property = |path: &str, name: &str| back.at(path).unwrap().property(name).unwrap().to_vec();
    let word =
        |path: &str, name: &str| u32::from_le_bytes(property(path, name).try_into().unwrap());
    for id in 0..8usize {
        let path = format!("/cpus/cpu{id}");
        assert_eq!(word(&path, "cpu-id"), id as u32);
        // m1n1's CPU_REG fields: the core in 7:0 and the cluster in 10:8.
        let reg = word(&path, "reg");
        assert_eq!((reg & 0xff, reg >> 8 & 7), (id as u32 % 4, id as u32 / 4));
        let impl_reg = property(&path, "cpu-impl-reg");
        let address = u64::from_le_bytes(impl_reg[..8].try_into().unwrap());
        assert_eq!(address, cpu_impl(id));
        let state = property(&path, "state");
        assert_eq!(
            state,
            if id == 0 {
                &b"running\0"[..]
            } else {
                &b"waiting\0"[..]
            }
        );
    }
    assert_eq!(property("/arm-io/aic", "compatible"), b"aic,1\0");
    assert_eq!(resolve(&back, "/arm-io/aic"), (map::AIC, aic::SIZE));
    assert_eq!(resolve(&back, "/arm-io/pmgr"), (map::PMGR, pmgr::PMGR_SIZE));
    assert_eq!(resolve(&back, "/arm-io/wdt"), (map::WDT, wdt::SIZE));
    assert_eq!(back.children.last().unwrap().name(), Some("vmlab"));
}

#[test]
fn the_cpu_start_block_starts_a_cpu_at_the_reset_address_in_its_implementation_registers() {
    // m1n1's smp_start_cpu: the reset address into the first word of the
    // CPU's implementation registers, the system start word, then the
    // start word of its cluster; the machine starts it at its next poll.
    let dir = tempfile::tempdir().unwrap();
    let mut desc = description(dir.path());
    desc.vcpus = 6;
    let assembled = assemble(&desc).unwrap();
    let shared = &assembled.shared;
    let virt = shared.virt.get().unwrap();
    let bus = shared.mmio_bus();
    let boot = bus_read64(bus, cpu_impl(0));
    assert_eq!(boot, (map::IMAGE + 0x4000) | 1, "the entry page, locked");
    assert!(virt.powered(0) && !virt.powered(5));
    let entry = map::IMAGE + 0x8000;
    bus.write(cpu_impl(5), &entry.to_le_bytes());
    bus.write(
        map::PMGR + pmgr::CPU_START + pmgr::START_SYSTEM,
        &(1u32 << 5).to_le_bytes(),
    );
    virt.poll(shared).unwrap();
    assert!(!virt.powered(5), "the system word starts nothing");
    bus.write(
        map::PMGR + pmgr::CPU_START + pmgr::START_CLUSTER + 4,
        &(1u32 << 1).to_le_bytes(),
    );
    virt.poll(shared).unwrap();
    assert!(virt.powered(5));
    let crate::vcpu::VcpuState::Aarch64(state) = assembled.vcpus[5].lock().state().unwrap() else {
        panic!("no aarch64 CPU");
    };
    assert_eq!(state.pc(), entry);
    use vmlab_hv_tcg_aarch64::sysreg::{index, reg};
    assert_eq!(state.system.regs[reg::MPIDR_EL1] & 0xff_ffff, 0x10101);
    assert_eq!(
        state.system.regs[index("MIDR_EL1")] >> 4 & 0xfff,
        0x23,
        "a Firestorm"
    );
    let crate::vcpu::VcpuState::Aarch64(boot) = assembled.vcpus[0].lock().state().unwrap() else {
        panic!("no aarch64 CPU");
    };
    assert_eq!(
        boot.system.regs[index("MIDR_EL1")] >> 4 & 0xfff,
        0x22,
        "an Icestorm"
    );
    // A reset leaves only the first CPU on, and its reset address locked.
    assembled.reset().unwrap();
    assert!(virt.powered(0) && !virt.powered(5));
    assert_eq!(bus_read64(bus, cpu_impl(0)), boot_rvbar_of(&assembled));
    assert_eq!(bus_read64(bus, cpu_impl(5)), boot_rvbar_of(&assembled));
}

/// Card #2755 (MC6t): the blocks of the CPU implementation registers are
/// where `cpu-impl-reg` of a real M1 names them (read on the J293): the
/// cores of a cluster 0x10_0000 apart, 0x1_0000 each. The boot stage gives
/// every CPU the page of the entry as its reset address, locked, so a
/// guest that writes no reset address (the kernel of macOS: T3 says iBoot
/// sets it) starts a CPU there with the two start words alone.
#[test]
fn every_cpu_has_its_block_where_the_j293_names_it_with_the_entry_page_as_reset_address() {
    let dir = tempfile::tempdir().unwrap();
    let mut desc = description(dir.path());
    desc.vcpus = 8;
    let assembled = assemble(&desc).unwrap();
    let shared = &assembled.shared;
    let virt = shared.virt.get().unwrap();
    let bus = shared.mmio_bus();
    let boot = (map::IMAGE + 0x4000) | 1;
    for (id, address) in [
        0x2_1005_0000u64,
        0x2_1015_0000,
        0x2_1025_0000,
        0x2_1035_0000,
        0x2_1105_0000,
        0x2_1115_0000,
        0x2_1125_0000,
        0x2_1135_0000,
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(cpu_impl(id), address);
        assert_eq!(bus_read64(bus, address), boot, "CPU {id}");
        // The last word of the block keeps a write.
        bus.write(address + 0xfff8, &0x55u64.to_le_bytes());
        assert_eq!(bus_read64(bus, address + 0xfff8), 0x55);
    }
    // The system start word, then the start word of the cluster, and no
    // write of the reset address: CPU 6 is core 2 of cluster 1.
    bus.write(
        map::PMGR + pmgr::CPU_START + pmgr::START_SYSTEM,
        &(1u32 << 6).to_le_bytes(),
    );
    bus.write(
        map::PMGR + pmgr::CPU_START + pmgr::START_CLUSTER + 4,
        &(1u32 << 2).to_le_bytes(),
    );
    virt.poll(shared).unwrap();
    assert!(virt.powered(6));
    let crate::vcpu::VcpuState::Aarch64(state) = assembled.vcpus[6].lock().state().unwrap() else {
        panic!("no aarch64 CPU");
    };
    assert_eq!(state.pc(), map::IMAGE + 0x4000);
    // A reset gives every CPU the reset address again.
    bus.write(cpu_impl(6), &(map::IMAGE + 0x8000).to_le_bytes());
    assembled.reset().unwrap();
    assert_eq!(bus_read64(bus, cpu_impl(6)), boot);
}

#[test]
fn the_watchdog_runs_at_power_on_and_the_uart_reaches_the_aic() {
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path());
    let assembled = assemble(&desc).unwrap();
    let bus = assembled.shared.mmio_bus();
    let mut word = [0u8; 4];
    bus.read(map::WDT + 0x1c, &mut word);
    assert_eq!(u32::from_le_bytes(word), wdt::CTRL_RESET_EN);
    bus.read(map::AIC + aic::INFO, &mut word);
    assert_eq!(u32::from_le_bytes(word), 896);
    // The UART's transmit interrupt, enabled and unmasked, is pending at
    // the AIC on IRQ 605.
    let irq = map::UART0_IRQ as u64;
    bus.write(map::AIC + aic::TARGET_CPU + irq * 4, &1u32.to_le_bytes());
    bus.write(
        map::AIC + aic::MASK_CLR + irq / 32 * 4,
        &(1u32 << (irq % 32)).to_le_bytes(),
    );
    bus.write(
        map::UART0 + uart::UCON,
        &uart::UCON_TXTHRESH_ENA.to_le_bytes(),
    );
    bus.write(map::UART0 + uart::UTXH, &u32::from(b'z').to_le_bytes());
    bus.read(map::AIC + aic::EVENT, &mut word);
    assert_eq!(u32::from_le_bytes(word), aic::EVENT_IRQ | 605);
}

/// Card #1774 (DK4): our tree names `/arm-io/dockchannel-uart` with its
/// two ranges, V4's map holds both, and a byte that the guest writes to the
/// send register at the first range reaches the DockChannel log, not the
/// serial log, while the interrupt block at the second keeps its mask.
#[test]
fn the_dockchannel_uart_is_in_the_tree_and_the_map_and_its_bytes_reach_its_log() {
    use vmlab_hv_devices::apple::dockchannel;
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path());
    let tree = tree(&desc);
    let path = "/arm-io/dockchannel-uart";
    assert_eq!(
        resolve(&tree, path),
        (map::DOCKCHANNEL, dockchannel::FIFO_SIZE),
        "m1n1 takes the first reg"
    );
    assert_eq!(
        macos_tree::reg(&tree, path).unwrap(),
        [
            (map::DOCKCHANNEL, dockchannel::FIFO_SIZE),
            (map::DOCKCHANNEL_IRQ, dockchannel::IRQ_SIZE)
        ]
    );
    assert!(tree.at(path).unwrap().property("compatible").is_none());
    let expect = model_map(&desc)
        .into_iter()
        .find(|expect| expect.path == path)
        .expect("V4 checks the node");
    assert_eq!(
        expect.regs,
        [(0, map::DOCKCHANNEL), (1, map::DOCKCHANNEL_IRQ)]
    );

    let assembled = assemble(&desc).unwrap();
    let bus = assembled.shared.mmio_bus();
    let mut word = [0u8; 4];
    bus.read(map::DOCKCHANNEL + dockchannel::DATA_TX_FREE, &mut word);
    assert_eq!(u32::from_le_bytes(word), dockchannel::TX_FREE);
    for byte in b"made-up\n" {
        bus.write(
            map::DOCKCHANNEL + dockchannel::DATA_TX8,
            &u32::from(*byte).to_le_bytes(),
        );
    }
    bus.write(
        map::DOCKCHANNEL_IRQ + dockchannel::IRQ_MASK,
        &1u32.to_le_bytes(),
    );
    bus.read(map::DOCKCHANNEL_IRQ + dockchannel::IRQ_MASK, &mut word);
    assert_eq!(u32::from_le_bytes(word), 1);
    let log = dockchannel_log(&desc.serial_log);
    assert_eq!(log, dir.path().join("serial.dockchannel.log"));
    crate::background::drain_all();
    assert_eq!(std::fs::read(&log).unwrap(), b"made-up\n");
    assert!(
        !String::from_utf8_lossy(&std::fs::read(&desc.serial_log).unwrap_or_default())
            .contains("made-up"),
        "the serial log does not get the DockChannel's bytes"
    );
    // A reset of the machine clears the interrupt block.
    let virt = assembled.shared.virt.get().unwrap();
    virt.apple.as_ref().unwrap().reset().unwrap();
    bus.read(map::DOCKCHANNEL_IRQ + dockchannel::IRQ_MASK, &mut word);
    assert_eq!(u32::from_le_bytes(word), 0);
}

/// Card #3044: the key store reads its requests through stream 0 of
/// `dart-sep`, by the tables as they are, with no write of STREAMS_ENABLE.
#[test]
fn the_sep_reads_a_key_store_request_through_its_dart() {
    use vm_memory::{Bytes, GuestAddress};
    use vmlab_hv_devices::apple::sep::{self, SepMessage};
    use vmlab_hv_devices::apple::{dart, mailbox};
    let dir = tempfile::tempdir().unwrap();
    let assembled = assemble(&description(dir.path())).unwrap();
    let bus = assembled.shared.mmio_bus();
    let write32 = |address: u64, value: u32| bus.write(address, &value.to_le_bytes());
    let read32 = |address: u64| {
        let mut word = [0u8; 4];
        bus.read(address, &mut word);
        u32::from_le_bytes(word)
    };
    let at = map::SEP + sep::MAILBOX;
    // The last answer to a message.
    let send = |endpoint, tag, kind, param, data| {
        let msg0 = SepMessage {
            endpoint,
            tag,
            kind,
            param,
            data,
        }
        .encode();
        write32(at + mailbox::A2I_SEND0, msg0 as u32);
        write32(at + mailbox::A2I_SEND0 + 4, (msg0 >> 32) as u32);
        write32(at + mailbox::A2I_SEND1, 0);
        write32(at + mailbox::A2I_SEND1 + 4, 0);
        let mut last = None;
        while read32(at + mailbox::I2A_CONTROL) & mailbox::CONTROL_EMPTY == 0 {
            let low = u64::from(read32(at + mailbox::I2A_RECV0));
            let high = u64::from(read32(at + mailbox::I2A_RECV0 + 4));
            read32(at + mailbox::I2A_RECV1);
            read32(at + mailbox::I2A_RECV1 + 4);
            last = Some(SepMessage::decode(low | high << 32));
        }
        last
    };
    send(sep::ROM_ENDPOINT, 0, sep::ROM_BOOT_TZ0, 0, 0);
    send(sep::ROM_ENDPOINT, 0, sep::ROM_BOOT_IMG4, 0, 0);
    send(sep::SHMEM_ENDPOINT, 0, sep::SHMEM_SET, 0, 0);
    // Bus page 0xc of 4 KiB is the first quarter of the DART's page 3.
    for (kind, data) in sep::CONTROL_SETUP.into_iter().zip([4096, 0xc, 4096, 0xd]) {
        send(sep::CONTROL_ENDPOINT, 1, kind, sep::SKS_ENDPOINT, data);
    }
    let status = || {
        send(sep::SKS_ENDPOINT, 0x22, 1, 0, 140 << 16)
            .expect("an answer")
            .param
    };
    // The stream has no tables: the request cannot be read.
    assert_eq!(status(), sep::SKS_FAILED);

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
    let (base, stream) = (
        map::IDLE_DARTS
            .iter()
            .find(|(name, ..)| *name == map::SEP_DART)
            .expect("the DART of the SEP")
            .1[0],
        map::SEP_STREAM as u64,
    );
    assert_eq!(read32(base + dart::reg::STREAMS_ENABLE), 1 << stream);
    write32(base + dart::reg::TTBR + 16 * stream, dart::ttbr(l1));
    write32(base + dart::reg::TCR + 4 * stream, dart::TCR_TRANSLATE);
    assert_eq!(status(), 0);
    // What it reads is this page: a part that is too long fails there.
    ram.write_slice(&33u32.to_le_bytes(), GuestAddress(page + 0x68))
        .unwrap();
    assert_eq!(status(), sep::SKS_FAILED);
}

/// Card #2723 (phase macos-m1, MC6i, Q14 = O1): the SEP's block is in the
/// map at the address that V4 checks `/arm-io/sep` against, not in our own
/// tree, and its boot ROM endpoint answers the one request through the
/// machine's bus, as words of 32 bits.
#[test]
fn the_sep_block_is_in_the_map_and_answers_the_one_request_on_the_bus() {
    use vmlab_hv_devices::apple::sep::{self, SepMessage};
    use vmlab_hv_devices::apple::{mailbox, pmgr};
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path());
    assert!(
        tree(&desc).at("/arm-io/sep").is_none(),
        "not in our own tree"
    );
    let expect = model_map(&desc)
        .into_iter()
        .find(|expect| expect.path == "/arm-io/sep")
        .expect("V4 checks the node");
    assert_eq!(expect.regs, [(0, map::SEP)]);
    assert!(expect.interrupts.is_empty() && expect.among.is_empty());

    let assembled = assemble(&desc).unwrap();
    let bus = assembled.shared.mmio_bus();
    let at = map::SEP + sep::MAILBOX;
    let read = |offset: u64| {
        let mut word = [0u8; 4];
        bus.read(at + offset, &mut word);
        u32::from_le_bytes(word)
    };
    let write = |offset: u64, value: u32| bus.write(at + offset, &value.to_le_bytes());
    let send = |message: SepMessage| {
        let msg0 = message.encode();
        write(mailbox::A2I_SEND0, msg0 as u32);
        write(mailbox::A2I_SEND0 + 4, (msg0 >> 32) as u32);
        write(mailbox::A2I_SEND1, 0);
        write(mailbox::A2I_SEND1 + 4, 0);
    };
    // The flags of a control, without the fill of its queue (card #2814,
    // stop S19).
    let flags = |control: u64| {
        read(control) & (mailbox::CONTROL_ENABLE | mailbox::CONTROL_FULL | mailbox::CONTROL_EMPTY)
    };
    assert_eq!(read(mailbox::A2I_CONTROL), mailbox::CONTROL_EMPTY);
    write(
        mailbox::A2I_CONTROL,
        mailbox::CONTROL_ENABLE | mailbox::CONTROL_EMPTY,
    );
    assert_eq!(
        read(mailbox::A2I_CONTROL),
        mailbox::CONTROL_ENABLE | mailbox::CONTROL_EMPTY
    );
    // A made-up request of a type of the ROM that no text names: no reply.
    send(SepMessage {
        endpoint: sep::ROM_ENDPOINT,
        kind: 0x1c,
        ..Default::default()
    });
    assert_eq!(flags(mailbox::I2A_CONTROL), mailbox::CONTROL_EMPTY);
    // The request of the kernel's lockdown: the reply, once.
    send(SepMessage {
        endpoint: sep::ROM_ENDPOINT,
        tag: 9,
        kind: sep::ROM_INVALIDATE_HMAC,
        ..Default::default()
    });
    assert_eq!(flags(mailbox::I2A_CONTROL), 0);
    let reply = u64::from(read(mailbox::I2A_RECV0)) | u64::from(read(mailbox::I2A_RECV0 + 4)) << 32;
    assert_eq!(
        SepMessage::decode(reply),
        SepMessage {
            endpoint: sep::ROM_ENDPOINT,
            tag: 9,
            kind: sep::ROM_INVALIDATE_HMAC_DONE,
            param: 0,
            data: 0,
        }
    );
    assert_eq!(read(mailbox::I2A_RECV1), 0);
    // The high word has the fill of the queues, and its read takes the
    // reply.
    read(mailbox::I2A_RECV1 + 4);
    assert_eq!(flags(mailbox::I2A_CONTROL), mailbox::CONTROL_EMPTY);
    // Card #2814: the first request of the boot conversation is answered
    // on the bus, with the stage as its data.
    send(SepMessage {
        endpoint: sep::ROM_ENDPOINT,
        tag: 1,
        kind: sep::ROM_GET_STATUS,
        ..Default::default()
    });
    let reply = u64::from(read(mailbox::I2A_RECV0)) | u64::from(read(mailbox::I2A_RECV0 + 4)) << 32;
    assert_eq!(
        SepMessage::decode(reply),
        SepMessage {
            endpoint: sep::ROM_ENDPOINT,
            tag: 1,
            kind: sep::ROM_STATUS_OK,
            param: 0,
            data: sep::STATUS_ROM,
        }
    );
    read(mailbox::I2A_RECV1);
    read(mailbox::I2A_RECV1 + 4);
    assert_eq!(flags(mailbox::I2A_CONTROL), mailbox::CONTROL_EMPTY);
    // The end of the block is the device's, and reads 0.
    let mut word = [0xffu8; 4];
    bus.read(map::SEP + sep::SIZE - 4, &mut word);
    assert_eq!(word, [0; 4]);
    // Card #2962: the SEP boots, and at its sleep the actual state of its
    // domain in the power manager is 0 until the next message wakes it.
    let domain = || {
        let mut word = [0u8; 4];
        bus.read(map::PMGR + pmgr::PS_SEP, &mut word);
        u32::from_le_bytes(word)
    };
    let request = |endpoint, kind, param| {
        send(SepMessage {
            endpoint,
            kind,
            param,
            ..Default::default()
        })
    };
    request(sep::ROM_ENDPOINT, sep::ROM_BOOT_TZ0, 0);
    request(sep::ROM_ENDPOINT, sep::ROM_BOOT_IMG4, 0);
    request(sep::SHMEM_ENDPOINT, sep::SHMEM_SET, 0);
    assert_eq!(domain(), 0xff);
    request(sep::CONTROL_ENDPOINT, sep::CONTROL_SLEEP, 2);
    assert_eq!(domain(), 0x0f);
    request(sep::CONTROL_ENDPOINT, 0, 0);
    assert_eq!(domain(), 0xff);
    // A reset of the machine clears the control's bit and a waiting reply.
    send(SepMessage {
        endpoint: sep::ROM_ENDPOINT,
        kind: sep::ROM_INVALIDATE_HMAC,
        ..Default::default()
    });
    let virt = assembled.shared.virt.get().unwrap();
    virt.apple.as_ref().unwrap().reset().unwrap();
    assert_eq!(read(mailbox::A2I_CONTROL), mailbox::CONTROL_EMPTY);
    assert_eq!(read(mailbox::I2A_CONTROL), mailbox::CONTROL_EMPTY);
}

/// Card #1519, F10 of Z16-REPORT.md: while a snapshot operation has the
/// machine its peripherals are not polled. A load puts the clock back
/// before the watchdog's state, and the watchdog bit at each poll in
/// between; a bite that the load does not overwrite reset the loaded guest.
#[test]
fn the_watchdog_does_not_bite_while_a_snapshot_operation_has_the_machine() {
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path());
    let assembled = assemble(&desc).unwrap();
    let shared = &assembled.shared;
    let virt = shared.virt.get().unwrap();
    let bus = shared.mmio_bus();
    // The system watchdog runs with `RESET_EN` from power-on: a compare
    // value of 0 has expired.
    bus.write(map::WDT + 0x14, &0u32.to_le_bytes());
    bus.write(map::WDT + 0x10, &0u32.to_le_bytes());
    let operation = shared.begin_snapshot();
    virt.poll(shared).unwrap();
    assert!(
        !shared.reset_pending() && !shared.exited(),
        "no bite while the snapshot operation holds the machine"
    );
    drop(operation);
    virt.poll(shared).unwrap();
    assert!(
        shared.reset_pending() || shared.exited(),
        "the bite once the operation is over"
    );
}

fn bus_read64(bus: &crate::bus::MmioBus, address: u64) -> u64 {
    let mut word = [0u8; 8];
    bus.read(address, &mut word);
    u64::from_le_bytes(word)
}

fn boot_rvbar_of(assembled: &crate::virt::Assembled) -> u64 {
    let virt = assembled.shared.virt.get().unwrap();
    virt.apple.as_ref().unwrap().boot_rvbar
}

/// A description with a raw disk of 1 MiB and a NIC on a switch socket
/// (card Z7).
fn with_virtio(dir: &Path) -> MachineDescription {
    let mut desc = description(dir);
    let image = dir.join("root.img");
    std::fs::write(&image, vec![0u8; 1 << 20]).unwrap();
    desc.disks = serde_json::from_value(serde_json::json!([
        {"id": "root", "path": image, "format": "raw", "read_only": false}
    ]))
    .unwrap();
    desc.nics = serde_json::from_value(serde_json::json!([
        {"mac": "52:54:00:12:34:56",
         "attachment": {"kind": "stream", "socket": dir.join("switch.sock")}}
    ]))
    .unwrap();
    desc
}

#[test]
fn disks_and_nics_are_virtio_on_mmio_and_nothing_else_is_taken() {
    let dir = tempfile::tempdir().unwrap();
    let good = with_virtio(dir.path());
    validate(&good).unwrap();
    crate::builder::validate(&good).unwrap();
    let refused = |change: &dyn Fn(&mut MachineDescription), words: &str| {
        let mut desc = good.clone();
        change(&mut desc);
        let error = validate(&desc).unwrap_err().to_string();
        assert!(error.contains(words), "{error}");
    };
    refused(
        &|d| d.disks[0].bus = vmlab_hv_proto::machine::DiskBus::Nvme,
        "virtio-blk disk on virtio-mmio",
    );
    refused(
        &|d| d.disks[0].cdrom = true,
        "virtio-blk disk on virtio-mmio",
    );
    refused(&|d| d.disks[0].path = None, "needs an image path");
    refused(
        &|d| d.nics[0].attachment = vmlab_hv_proto::machine::NicAttachment::Tap { queue_pairs: 1 },
        "on a switch socket",
    );
    refused(&|d| d.nics[0].mac = "52:54:00:12:34".into(), "not a MAC");
    refused(
        &|d| {
            let nic = d.nics[0].clone();
            d.nics = vec![nic; 16];
        },
        "at most 16 disks and NICs",
    );
}

#[test]
fn the_adt_of_card_z7_names_a_virtio_node_for_each_disk_then_each_nic() {
    let dir = tempfile::tempdir().unwrap();
    let desc = with_virtio(dir.path());
    let back = adt::decode(&adt::encode(&tree(&desc)).unwrap()).unwrap();
    for slot in 0..2 {
        let path = format!("/arm-io/virtio{slot}");
        let (base, irq) = virtio_slot(slot);
        assert_eq!(resolve(&back, &path), (base, mmio::SIZE));
        // m1n1 reads the interrupt as one word.
        assert_eq!(
            back.at(&path).unwrap().property("interrupts"),
            Some(&(irq as u32).to_le_bytes()[..])
        );
    }
    assert_eq!(virtio_slot(1), (0x7_0000_4000, 881));
    assert!(back.at("/arm-io/virtio2").is_none());
    assert!(
        tree(&description(dir.path()))
            .at("/arm-io/virtio0")
            .is_none(),
        "no node without a device"
    );
    assert_eq!(back.children.last().unwrap().name(), Some("vmlab"));
}

#[test]
fn the_machine_places_a_virtio_blk_transport_and_a_reset_returns_it_to_power_on() {
    let dir = tempfile::tempdir().unwrap();
    let mut desc = with_virtio(dir.path());
    desc.nics.clear();
    let assembled = assemble(&desc).unwrap();
    let bus = assembled.shared.mmio_bus();
    let read = |offset: u64| {
        let mut word = [0u8; 4];
        bus.read(map::VIRTIO + offset, &mut word);
        u32::from_le_bytes(word)
    };
    assert_eq!(read(0), 0x7472_6976, "the magic value");
    assert_eq!(read(4), 2, "version 2");
    assert_eq!(read(8), 2, "virtio-blk");
    // The capacity of 1 MiB in sectors, in the device configuration.
    assert_eq!(read(0x100), 2048);
    bus.write(map::VIRTIO + 0x70, &3u32.to_le_bytes());
    assert_eq!(read(0x70), 3);
    assembled.reset().unwrap();
    assert_eq!(read(0x70), 0, "a reset of the machine resets the transport");
}

/// Card Z9: every machine has the test DART and the virtio-blk transport
/// behind it, which offers `VIRTIO_F_ACCESS_PLATFORM`, and the ADT names
/// neither. RAM is mapped from a file, which the DART's window needs.
#[test]
fn the_machine_places_the_test_dart_and_its_device_outside_the_adt() {
    use vm_memory::{GuestMemoryBackend as _, GuestMemoryRegion as _};
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path());
    let assembled = assemble(&desc).unwrap();
    assert!(
        assembled
            .ram
            .mem
            .iter()
            .all(|region| region.file_offset().is_some())
    );
    let bus = assembled.shared.mmio_bus();
    let read = |address: u64| {
        let mut word = [0u8; 4];
        bus.read(address, &mut word);
        u32::from_le_bytes(word)
    };
    assert_eq!((read(map::TEST_DART + dart::reg::PARAMS1) >> 24) & 0xf, 14);
    assert_eq!(
        read(map::TEST_DART + dart::reg::PARAMS2),
        dart::PARAMS2_BYPASS
    );
    assert_eq!(read(map::TEST_VIRTIO), 0x7472_6976, "the magic value");
    assert_eq!(read(map::TEST_VIRTIO + 8), 2, "virtio-blk");
    assert_eq!(
        read(map::TEST_VIRTIO + 0x100),
        (TEST_DISK_SIZE / 512) as u32
    );
    bus.write(map::TEST_VIRTIO + 0x14, &1u32.to_le_bytes());
    assert_eq!(
        read(map::TEST_VIRTIO + 0x10) & 3,
        3,
        "VERSION_1 and ACCESS_PLATFORM"
    );
    bus.write(
        map::TEST_DART + dart::reg::TCR,
        &dart::TCR_TRANSLATE.to_le_bytes(),
    );
    assert_eq!(read(map::TEST_DART + dart::reg::TCR), dart::TCR_TRANSLATE);
    assembled.reset().unwrap();
    assert_eq!(
        read(map::TEST_DART + dart::reg::TCR),
        0,
        "a reset resets the DART"
    );
    let back = adt::decode(&adt::encode(&tree(&desc)).unwrap()).unwrap();
    let arm_io = back.at("/arm-io").unwrap();
    // The only DARTs of the ADT are the `dart-usb` nodes of card Z13, which
    // m1n1 powers the type C ports up by, and the display's two of card
    // Z24; none of them is the test DART.
    for child in &arm_io.children {
        let name = child.name().unwrap_or_default();
        assert!(
            !name.contains("dart")
                || name.starts_with("dart-usb")
                || name == "dart-dcp"
                || name == "dart-disp0",
            "{name}"
        );
        if name.contains("dart") {
            assert_ne!(resolve(&back, &format!("/arm-io/{name}")).0, map::TEST_DART);
        }
    }
}

#[test]
fn test_disk_rewinds_through_the_control_socket_and_survives_legacy_restore() {
    use vm_memory::GuestAddress;
    use vmlab_hv_proto::client::Client;
    use vmlab_hv_proto::control::{Command, Outcome};

    let dir = tempfile::tempdir().unwrap();
    let mut desc = description(dir.path());
    desc.cpu_model = Some("apple-m1".into());
    let disk = dir.path().join("state.qcow2");
    vmlab_disk::ops::create_qcow2(&disk, 16 << 20, None, None).unwrap();
    desc.disks = serde_json::from_value(serde_json::json!([
        {"id": "state", "path": disk, "format": "qcow2", "read_only": false, "vmstate": true}
    ]))
    .unwrap();
    let machine = build(&desc, true).unwrap();
    let handle = machine.handle();
    let shared = handle.shared();
    let socket = dir.path().join("control.sock");
    let server = crate::control::serve(&socket, &handle).unwrap();
    let mut client = Client::connect(&socket).unwrap();
    let mut call = |command| {
        let outcome = client.call(command).unwrap();
        assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
    };

    let bus = shared.mmio_bus();
    bus.write(
        map::TEST_DART + dart::reg::TCR,
        &dart::TCR_BYPASS.to_le_bytes(),
    );
    bus.write(
        map::TEST_DART + dart::reg::STREAMS_ENABLE,
        &1u32.to_le_bytes(),
    );
    bus.write(
        map::TEST_DART + dart::reg::STREAM_SELECT,
        &1u32.to_le_bytes(),
    );
    bus.write(
        map::TEST_DART + dart::reg::STREAM_COMMAND,
        &dart::COMMAND_INVALIDATE.to_le_bytes(),
    );
    let write_reg = |offset, value: u32| {
        bus.write(map::TEST_VIRTIO + offset, &value.to_le_bytes());
    };
    let descriptors = map::RAM + 0x10000;
    let available = descriptors + 0x1000;
    let used = descriptors + 0x2000;
    let header = descriptors + 0x3000;
    let data = descriptors + 0x4000;
    let status = data + 512;
    write_reg(0x70, 3); // ACKNOWLEDGE | DRIVER
    write_reg(0x24, 1); // high driver features
    write_reg(0x20, 3); // VERSION_1 | ACCESS_PLATFORM
    write_reg(0x70, 11); // FEATURES_OK
    write_reg(0x38, 8); // queue size
    for (low, address) in [(0x80, descriptors), (0x90, available), (0xa0, used)] {
        write_reg(low, address as u32);
        write_reg(low + 4, (address >> 32) as u32);
    }
    write_reg(0x44, 1); // queue ready
    write_reg(0x70, 15); // DRIVER_OK

    let ram = &shared.ram().unwrap().mem;
    let write = |address, bytes: &[u8]| ram.write_slice(bytes, GuestAddress(address)).unwrap();
    let read = |address, bytes: &mut [u8]| ram.read_slice(bytes, GuestAddress(address)).unwrap();
    let request = |write_to_disk: bool, byte: u8| {
        let mut index = [0; 2];
        read(available + 2, &mut index);
        let index = u16::from_le_bytes(index);
        let mut request_header = [0; 16]; // sector 0
        request_header[0] = u8::from(write_to_disk); // IN = 0, OUT = 1
        write(header, &request_header);
        write(data, &[byte; 512]);
        write(status, &[0xff]);
        for (slot, address, len, flags) in [
            (0, header, 16u32, 1u16),
            (1, data, 512, if write_to_disk { 1 } else { 3 }),
            (2, status, 1, 2),
        ] {
            let mut descriptor = [0; 16];
            descriptor[..8].copy_from_slice(&address.to_le_bytes());
            descriptor[8..12].copy_from_slice(&len.to_le_bytes());
            descriptor[12..14].copy_from_slice(&flags.to_le_bytes());
            descriptor[14..].copy_from_slice(&(slot as u16 + 1).to_le_bytes());
            write(descriptors + slot * 16, &descriptor);
        }
        write(available + 4 + 2 * u64::from(index % 8), &[0; 2]);
        write(available + 2, &(index + 1).to_le_bytes());
        write_reg(0x50, 0); // notify queue 0
        let mut result = [0xff];
        read(status, &mut result);
        assert_eq!(result, [0], "virtio-blk request status");
        let mut contents = [0; 512];
        read(data, &mut contents);
        contents
    };

    request(true, 0x11);
    call(Command::SnapshotSave {
        name: "current".into(),
    });

    // Produce the same section set as the old Apple builder.
    let current = shared.snapshot_registry().unwrap();
    shared.set_snapshot_registry(Arc::new(SnapshotRegistry {
        digest: current.digest,
        disks: current.disks.clone(),
        nodes: current
            .nodes
            .iter()
            .filter(|node| !matches!(node, DeviceNode::PersistentStorage(_)))
            .cloned()
            .collect(),
    }));
    call(Command::SnapshotSave {
        name: "legacy".into(),
    });
    shared.set_snapshot_registry(current);

    request(true, 0x22);
    assert_eq!(request(false, 0), [0x22; 512]);
    call(Command::SnapshotLoad {
        name: "current".into(),
    });
    assert_eq!(request(false, 0), [0x11; 512]);

    request(true, 0x33);
    call(Command::SnapshotLoad {
        name: "legacy".into(),
    });
    assert_eq!(request(false, 0), [0x33; 512]);

    drop(client);
    handle.quit();
    machine.wait();
    server.join().unwrap();
}

/// Card Z5 (E1): under `apple-m1` every CPU starts at EL2 with E2H set, the
/// first at the entry and a secondary at the reset address that m1n1 gives
/// it; the CPU of the bring-up starts at EL1.
#[test]
fn apple_m1_starts_its_cpus_at_el2_and_the_bring_up_cpu_at_el1() {
    use vmlab_hv_tcg_aarch64::sysreg::{self, reg};
    let dir = tempfile::tempdir().unwrap();
    let mut desc = description(dir.path());
    desc.vcpus = 2;
    let el = |assembled: &crate::virt::Assembled, id: usize| {
        let crate::vcpu::VcpuState::Aarch64(state) = assembled.vcpus[id].lock().state().unwrap()
        else {
            panic!("no aarch64 CPU");
        };
        (
            state.context.el,
            state.system.regs[reg::HCR_EL2] & sysreg::HCR_E2H,
        )
    };
    let bringup = assemble(&desc).unwrap();
    assert_eq!(el(&bringup, 0).0, 1);
    desc.cpu_model = Some("apple-m1".into());
    let assembled = assemble(&desc).unwrap();
    assert_eq!(el(&assembled, 0), (2, sysreg::HCR_E2H));
    let shared = &assembled.shared;
    let virt = shared.virt.get().unwrap();
    let bus = shared.mmio_bus();
    bus.write(cpu_impl(1), &(map::IMAGE + 0x8000).to_le_bytes());
    bus.write(
        map::PMGR + pmgr::CPU_START + pmgr::START_CLUSTER,
        &(1u32 << 1).to_le_bytes(),
    );
    virt.poll(shared).unwrap();
    assert!(virt.powered(1));
    assert_eq!(el(&assembled, 1), (2, sysreg::HCR_E2H));
}

/// Card #2980: the JIT of an `apple-m1` CPU that shares no code (card #3201)
/// has a code region that holds the code of a macOS boot, and the CPU of the
/// bring-up keeps the default.
#[test]
fn apple_m1_gives_its_cpus_the_larger_code_region() {
    let dir = tempfile::tempdir().unwrap();
    let mut desc = description(dir.path());
    desc.vcpus = 2;
    let bytes = |desc: &MachineDescription| {
        let assembled = assemble(desc).unwrap();
        let of = |id: usize| {
            let mut vcpu = assembled.vcpus[id].lock();
            let cpu = vcpu.cpu();
            if cpu.shares_code() {
                // It gets a region of its own.
                cpu.set_jit(false).unwrap();
                cpu.set_jit(true).unwrap();
            }
            cpu.jit_code_bytes()
        };
        [of(0), of(1)]
    };
    let bringup = bytes(&desc);
    desc.cpu_model = Some("apple-m1".into());
    let m1 = bytes(&desc);
    // `None` where `VMLAB_HV_JIT` turns the JIT off.
    for (bringup, m1) in bringup.into_iter().zip(m1) {
        assert_eq!(bringup.map(|_| M1_CODE_BYTES), m1);
        assert!(bringup.is_none_or(|bytes| bytes < M1_CODE_BYTES));
    }
}

/// Card #2982: a snapshot from before card #2974 has no matrix state of a
/// CPU. A restore of the machine takes the two control registers of each CPU
/// from the rows of its core in the section `apple/cores`; a snapshot that
/// has the state keeps its own.
#[test]
fn a_snapshot_from_before_the_matrix_registers_gives_each_cpu_the_controls_of_its_core() {
    use serde_json::Value;
    use vmlab_hv_tcg_aarch64::amx;
    let dir = tempfile::tempdir().unwrap();
    let mut desc = description(dir.path());
    desc.vcpus = 2;
    desc.cpu_model = Some("apple-m1".into());
    let assembled = assemble(&desc).unwrap();
    let shared = &assembled.shared;
    let virt = shared.virt.get().unwrap();
    let matrix = |id: usize| {
        let crate::vcpu::VcpuState::Aarch64(state) = assembled.vcpus[id].lock().state().unwrap()
        else {
            panic!("no aarch64 CPU");
        };
        state.amx.clone()
    };
    let at_reset = [matrix(0), matrix(1)];

    let mut saved = crate::snapshot::SavedSections::default();
    for node in &shared.snapshot_registry().unwrap().nodes {
        for (name, bytes) in node.save().unwrap() {
            saved.insert(name, bytes);
        }
    }
    let mut sections = Vec::new();
    virt.save_sections(&mut sections).unwrap();
    for (name, bytes) in sections {
        saved.insert(name, bytes);
    }

    // The guest had written both controls of both cores: [EL1, EL2].
    let on = amx::ctl::EN | amx::ctl::SET_ONCE;
    let controls = [[5, on], [amx::ctl::EN, 7]];
    let mut cores: Value = serde_json::from_slice(saved.get("apple/cores").unwrap()).unwrap();
    for (id, [el1, el2]) in controls.into_iter().enumerate() {
        for (encoding, value) in [(amx::CTL_EL12, el1), (amx::CTL_EL1, el2)] {
            let row = cores["rows"][id]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|row| row[0] == encoding)
                .expect("a row of the control register");
            row[1] = value.into();
        }
    }
    saved.insert("apple/cores".into(), serde_json::to_vec(&cores).unwrap());

    virt.restore_sections(&saved).unwrap();
    assert_eq!([matrix(0), matrix(1)], at_reset, "the state of its own");

    for id in 0..2 {
        let key = format!("virt/cpu{id}");
        let mut cpu: Value = serde_json::from_slice(saved.get(&key).unwrap()).unwrap();
        cpu.as_object_mut().unwrap().remove("amx").expect("amx");
        saved.insert(key, serde_json::to_vec(&cpu).unwrap());
    }
    virt.restore_sections(&saved).unwrap();
    for (id, controls) in controls.into_iter().enumerate() {
        let matrix = matrix(id);
        assert_eq!(matrix.ctl, controls, "cpu {id}");
        assert!(matrix.file.is_none(), "no SET ran on cpu {id}");
    }
}

/// Card Z5: the state of the machine comes back from its snapshot
/// sections after a reset changed it: a CPU at EL2 with its registers, the
/// AIC, the power manager, the CPU implementation registers, a register
/// file, the watchdog, and the Apple registers of the cores with the mask
/// of `VM_TMR_FIQ_ENA_EL2` (A2b).
#[test]
fn the_state_of_the_machine_comes_back_from_its_snapshot_sections() {
    use vmlab_hv_tcg_aarch64::State;
    let dir = tempfile::tempdir().unwrap();
    let mut desc = description(dir.path());
    desc.vcpus = 2;
    desc.cpu_model = Some("apple-m1".into());
    let assembled = assemble(&desc).unwrap();
    let shared = &assembled.shared;
    let virt = shared.virt.get().unwrap();
    let apple = virt.apple.as_ref().unwrap();
    let bus = shared.mmio_bus();
    let read32 = |address: u64| {
        let mut word = [0u8; 4];
        bus.read(address, &mut word);
        u32::from_le_bytes(word)
    };
    // The state of the guest before the save.
    let crate::vcpu::VcpuState::Aarch64(mut state) = assembled.vcpus[0].lock().state().unwrap()
    else {
        panic!("no aarch64 CPU");
    };
    state.set_x(7, 0x77);
    assembled.vcpus[0]
        .lock()
        .set_state(&crate::vcpu::VcpuState::Aarch64(state.clone()))
        .unwrap();
    let irq = map::UART0_IRQ as u64;
    bus.write(map::AIC + aic::TARGET_CPU + irq * 4, &2u32.to_le_bytes());
    bus.write(map::PMGR + 0x10, &0xfu32.to_le_bytes());
    bus.write(cpu_impl(1), &(map::IMAGE + 0x8000).to_le_bytes());
    bus.write(map::PINCTRL[0].0 + 0x40, &0x1234u32.to_le_bytes());
    bus.write(map::WDT + 0x1c, &0u32.to_le_bytes());
    bus.write(
        map::TEST_ASC + asc::CPU_CTRL,
        &asc::CPU_CTRL_START.to_le_bytes(),
    );
    let el2 = State::reset_at_el2(0, cpu::model(0));
    apple
        .cores
        .register(0, &el2, cpu::VM_TMR_FIQ_ENA, Some(0))
        .unwrap();
    assert_eq!(apple.cores.fiq(0).mask() & cpu::FIQ_TIMER_PHYSICAL, 0);

    let registry = shared.snapshot_registry().unwrap();
    let mut sections = Vec::new();
    for node in &registry.nodes {
        sections.extend(node.save().unwrap());
    }
    virt.save_sections(&mut sections).unwrap();
    let names: Vec<&str> = sections.iter().map(|(name, _)| name.as_str()).collect();
    for name in [
        "apple/aic",
        "apple/uart0",
        "apple/pmgr",
        "apple/pmgr-mini",
        "apple/wdt",
        "apple/cores",
        "apple/cpu-impl1",
        "apple/asc@710000000",
        "virt/cpu0",
        "virt/cpu1",
        "virt/powered",
        "virt/clock",
    ] {
        assert!(names.contains(&name), "{name} in {names:?}");
    }

    assembled.reset().unwrap();
    assert_eq!(read32(map::AIC + aic::TARGET_CPU + irq * 4), 0);
    assert_eq!(read32(map::WDT + 0x1c), wdt::CTRL_RESET_EN);
    assert_eq!(read32(map::TEST_ASC + asc::CPU_CTRL), 0);

    let mut saved = crate::snapshot::SavedSections::default();
    for (name, bytes) in sections {
        saved.insert(name, bytes);
    }
    virt.restore_sections(&saved).unwrap();
    for node in &registry.nodes {
        node.restore(&saved).unwrap();
    }
    let crate::vcpu::VcpuState::Aarch64(back) = assembled.vcpus[0].lock().state().unwrap() else {
        panic!("no aarch64 CPU");
    };
    assert_eq!(*back, *state, "the CPU at EL2 with its registers");
    assert_eq!(back.context.el, 2);
    assert_eq!(read32(map::AIC + aic::TARGET_CPU + irq * 4), 2);
    assert_eq!(read32(map::PMGR + 0x10) & 0xf, 0xf);
    assert_eq!(bus_read64(bus, cpu_impl(1)), map::IMAGE + 0x8000);
    assert_eq!(read32(map::PINCTRL[0].0 + 0x40), 0x1234);
    assert_eq!(
        read32(map::WDT + 0x1c),
        0,
        "m1n1 had turned the watchdog off"
    );
    assert_eq!(
        apple.cores.register(0, &el2, cpu::VM_TMR_FIQ_ENA, None),
        Some(0)
    );
    assert_eq!(apple.cores.fiq(0).mask() & cpu::FIQ_TIMER_PHYSICAL, 0);
    assert_eq!(
        read32(map::TEST_ASC + asc::CPU_CTRL),
        asc::CPU_CTRL_START,
        "the test coprocessor runs again (card Z8)"
    );
    assert_eq!(
        read32(map::TEST_ASC + asc::MAILBOX + mailbox::I2A_CONTROL)
            & (mailbox::CONTROL_EMPTY | mailbox::CONTROL_FULL),
        0,
        "with its HELLO in I2A"
    );
}

/// Card Z8: the test coprocessor's ASC is on the machine's bus at its
/// address, its mailbox's four interrupts are AIC IRQs 876 to 879, and the
/// coprocessor writes its system log into guest RAM, at the physical
/// address the AP gave it.
#[test]
fn the_test_coprocessor_answers_on_its_mailbox_with_aic_interrupts_and_writes_guest_ram() {
    use vmlab_hv_devices::apple::rtkit::*;
    let dir = tempfile::tempdir().unwrap();
    let assembled = assemble(&description(dir.path())).unwrap();
    let shared = &assembled.shared;
    let bus = shared.mmio_bus();
    let read32 = |address: u64| {
        let mut word = [0u8; 4];
        bus.read(address, &mut word);
        u32::from_le_bytes(word)
    };
    let mbox = map::TEST_ASC + asc::MAILBOX;
    // The AIC's hardware state of the four: send-empty high alone.
    let hw =
        |irq: usize| read32(map::AIC + aic::HW_STATE + (irq / 32 * 4) as u64) >> (irq % 32) & 1;
    let levels = || {
        (0..4)
            .map(|n| hw(map::TEST_ASC_IRQ + n))
            .collect::<Vec<_>>()
    };
    assert_eq!(levels(), [1, 0, 1, 0]);
    bus.write(
        map::TEST_ASC + asc::CPU_CTRL,
        &asc::CPU_CTRL_START.to_le_bytes(),
    );
    assert_eq!(levels(), [1, 0, 0, 1], "recv-not-empty: the HELLO");
    let send = |ep: u8, msg: u64| {
        bus.write(mbox + mailbox::A2I_SEND0, &msg.to_le_bytes());
        bus.write(mbox + mailbox::A2I_SEND1, &u64::from(ep).to_le_bytes());
    };
    let poll = || {
        let mut got = Vec::new();
        while read32(mbox + mailbox::I2A_CONTROL) & mailbox::CONTROL_EMPTY == 0 {
            let (lo, hi) = (
                bus_read64(bus, mbox + mailbox::I2A_RECV0),
                bus_read64(bus, mbox + mailbox::I2A_RECV1),
            );
            got.push((hi as u8, lo));
        }
        got
    };
    assert_eq!(
        poll(),
        vec![(EP_MGMT, with_kind(MGMT_HELLO, 11 | (12 << 16)))]
    );
    send(EP_MGMT, with_kind(MGMT_HELLO_REPLY, 12 | (12 << 16)));
    send(EP_MGMT, with_kind(MGMT_EPMAP, EPMAP_MORE));
    send(EP_MGMT, with_kind(MGMT_EPMAP, (1 << 32) | EPMAP_LAST));
    for ep in SERVICES {
        send(
            EP_MGMT,
            with_kind(MGMT_STARTEP, (u64::from(ep) << 32) | STARTEP_FLAG),
        );
    }
    let buffers = [
        map::RAM + 0x10_0000,
        map::RAM + 0x10_4000,
        map::RAM + 0x10_8000,
    ];
    for (ep, iova) in SERVICES.into_iter().zip(buffers) {
        send(ep, with_kind(BUFFER_REQUEST, (1 << 44) | iova));
    }
    send(EP_MGMT, with_kind(MGMT_SET_AP_PWR_STATE, u64::from(PWR_ON)));
    let got = poll();
    assert!(
        got.contains(&(EP_SYSLOG, with_kind(SYSLOG_LOG, 0))),
        "{got:x?}"
    );
    let mut entry = [0u8; 0x40];
    assembled
        .ram
        .mem
        .read_slice(&mut entry, vm_memory::GuestAddress(buffers[1]))
        .unwrap();
    assert_eq!(&entry[8..16], b"vmlab-hv");
    assert!(entry[0x20..].starts_with(b"the test coprocessor is on (1)"));
    assert_eq!(levels(), [1, 0, 1, 0]);
}

/// Card Z13: the nodes that m1n1 drives the I2C bus, the port controllers
/// and the type C PHY by, and the power manager tables that power them.
#[test]
fn the_adt_of_card_z13_names_the_i2c_bus_the_port_controllers_and_the_phy_of_each_port() {
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path());
    let back = adt::decode(&adt::encode(&tree(&desc)).unwrap()).unwrap();
    let property = |path: &str, name: &str| back.at(path).unwrap().property(name).unwrap().to_vec();
    let word =
        |path: &str, name: &str| u32::from_le_bytes(property(path, name)[..4].try_into().unwrap());
    assert_eq!(property("/arm-io/i2c0", "compatible"), b"i2c,s5l8940x\0");
    assert_eq!(resolve(&back, "/arm-io/i2c0"), (map::I2C, i2c::SIZE));
    let manager = back.at("/arm-io/i2c0").unwrap().children.first().unwrap();
    assert_eq!(manager.property("compatible"), Some(&b"usbc,manager\0"[..]));
    for (index, address) in map::HPM.iter().enumerate() {
        let path = format!("/arm-io/i2c0/hpmBusManager/hpm{index}");
        assert_eq!(property(&path, "compatible"), b"usbc,cd3217\0");
        // m1n1 reads the first byte of `hpm-iic-addr`.
        assert_eq!(property(&path, "hpm-iic-addr")[0], *address);
    }
    for port in 0..2 {
        assert_eq!(
            resolve(&back, &format!("/arm-io/atc-phy{port}")),
            (map::USB2PHY[port], map::PHY_BLOCK)
        );
        let reg = property(&format!("/arm-io/usb-drd{port}"), "reg");
        let cell = |at: usize| {
            u64::from(u32::from_le_bytes(
                reg[at * 4..at * 4 + 4].try_into().unwrap(),
            ))
        };
        assert_eq!(reg.len(), 4 * 16, "four blocks");
        assert_eq!(
            (cell(12) | cell(13) << 32) + map::ARM_IO,
            map::PIPEHANDLER[port],
            "the fourth is the pipe handler"
        );
        assert!(
            back.at(&format!("/arm-io/dart-usb{port}/mapper-usb{port}"))
                .is_none()
        );
    }
    // Each `clock-gates` names an entry of `devices`, whose state is the
    // state of the Linux tree in `pmgr`.
    let devices = property("/arm-io/pmgr", "devices");
    assert_eq!(devices.len() % 48, 0);
    let ps_regs = property("/arm-io/pmgr", "ps-regs");
    assert_eq!(ps_regs, [0u8; 12], "the first reg, offset 0");
    let state = |id: u32| -> (u64, [u16; 2]) {
        let entry = devices
            .chunks(48)
            .find(|entry| u32::from(u16::from_le_bytes([entry[26], entry[27]])) == id)
            .unwrap();
        assert_eq!(entry[3], 0, "16-bit numbers");
        let parents = [
            u16::from_le_bytes([entry[4], entry[5]]),
            u16::from_le_bytes([entry[6], entry[7]]),
        ];
        (map::PMGR + (u64::from(entry[10]) << 3), parents)
    };
    assert_eq!(
        state(word("/arm-io/i2c0", "clock-gates")),
        (map::PMGR + 0x1f0, [2, 0])
    );
    assert_eq!(state(2).0, map::PMGR + 0x1c8);
    assert_eq!(
        state(word("/arm-io/atc-phy0", "clock-gates")),
        (map::PMGR + 0x98, [4, 5])
    );
    assert_eq!(
        state(word("/arm-io/usb-drd1", "clock-gates")),
        (map::PMGR + 0xa0, [7, 8])
    );
    assert_eq!(state(8).0, map::PMGR + 0x448);
    let last = back.children.last().unwrap();
    assert_eq!(last.name(), Some("vmlab"));
}

/// Card Z13: a read of each port controller through the first I2C
/// controller on the machine's bus, its interrupt at the AIC, the PHY's
/// blocks, and the port controller's state through a snapshot and a reset.
#[test]
fn the_port_controllers_answer_on_the_first_i2c_bus_and_come_back_from_a_snapshot() {
    use vmlab_hv_devices::apple::cd321x;
    use vmlab_hv_devices::apple::i2c::{
        IMASK, MRXFIFO, MTXFIFO, MTXFIFO_READ, MTXFIFO_START, MTXFIFO_STOP, SMSTA, SMSTA_XEN,
    };
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path());
    let assembled = assemble(&desc).unwrap();
    let shared = &assembled.shared;
    let virt = shared.virt.get().unwrap();
    let bus = shared.mmio_bus();
    let write32 = |address: u64, value: u32| bus.write(address, &value.to_le_bytes());
    let read32 = |address: u64| {
        let mut word = [0u8; 4];
        bus.read(address, &mut word);
        u32::from_le_bytes(word)
    };
    let smbus_read = |address: u8, register: u8, len: u32| -> Vec<u32> {
        let address = u32::from(address);
        write32(map::I2C + SMSTA, 0xffff_ffff);
        write32(map::I2C + MTXFIFO, MTXFIFO_START | address << 1);
        write32(map::I2C + MTXFIFO, u32::from(register));
        write32(map::I2C + MTXFIFO, MTXFIFO_START | address << 1 | 1);
        write32(map::I2C + MTXFIFO, MTXFIFO_READ | MTXFIFO_STOP | (len + 1));
        assert_ne!(read32(map::I2C + SMSTA) & SMSTA_XEN, 0);
        (0..=len).map(|_| read32(map::I2C + MRXFIFO)).collect()
    };
    for address in map::HPM {
        assert_eq!(
            smbus_read(address, cd321x::MODE, 4),
            [
                4,
                u32::from(b'A'),
                u32::from(b'P'),
                u32::from(b'P'),
                u32::from(b' ')
            ]
        );
    }
    // The end of a transfer under the mask is pending at the AIC on 627.
    let irq = map::I2C_IRQ as u64;
    write32(map::AIC + aic::TARGET_CPU + irq * 4, 1);
    write32(map::AIC + aic::MASK_CLR + irq / 32 * 4, 1 << (irq % 32));
    write32(map::I2C + IMASK, SMSTA_XEN);
    assert_eq!(read32(map::AIC + aic::EVENT), aic::EVENT_IRQ | 627);
    write32(map::I2C + IMASK, 0);
    // SSPS to state 0 on the second port controller, as m1n1 does.
    let address = u32::from(map::HPM[1]);
    let smbus_write = |register: u8, bytes: &[u8]| {
        write32(map::I2C + MTXFIFO, MTXFIFO_START | address << 1);
        write32(map::I2C + MTXFIFO, u32::from(register));
        write32(map::I2C + MTXFIFO, bytes.len() as u32);
        for (at, byte) in bytes.iter().enumerate() {
            let stop = if at + 1 == bytes.len() {
                MTXFIFO_STOP
            } else {
                0
            };
            write32(map::I2C + MTXFIFO, u32::from(*byte) | stop);
        }
    };
    smbus_write(cd321x::DATA1, &[0]);
    smbus_write(cd321x::CMD1, b"SSPS");
    assert_eq!(
        smbus_read(map::HPM[1], cd321x::SYSTEM_POWER_STATE, 1),
        [1, 0]
    );
    // The PHY's blocks keep what m1n1 writes.
    write32(map::USB2PHY[0] + 0x1c, 0x008c_0813);
    write32(map::PIPEHANDLER[1] + 0x20, 0x9332);

    let registry = shared.snapshot_registry().unwrap();
    let mut sections = Vec::new();
    for node in &registry.nodes {
        sections.extend(node.save().unwrap());
    }
    virt.save_sections(&mut sections).unwrap();
    let names: Vec<&str> = sections.iter().map(|(name, _)| name.as_str()).collect();
    for name in ["apple/i2c0", "apple/i2c4", "apple/hpm0", "apple/hpm1"] {
        assert!(names.contains(&name), "{name} in {names:?}");
    }
    assembled.reset().unwrap();
    assert_eq!(
        smbus_read(map::HPM[1], cd321x::SYSTEM_POWER_STATE, 1),
        [1, u32::from(cd321x::POWER_STATE_AT_RESET)]
    );
    assert_eq!(read32(map::USB2PHY[0] + 0x1c), 0);
    let mut saved = crate::snapshot::SavedSections::default();
    for (name, bytes) in sections {
        saved.insert(name, bytes);
    }
    virt.restore_sections(&saved).unwrap();
    for node in &registry.nodes {
        node.restore(&saved).unwrap();
    }
    assert_eq!(
        smbus_read(map::HPM[1], cd321x::SYSTEM_POWER_STATE, 1),
        [1, 0]
    );
    assert_eq!(read32(map::USB2PHY[0] + 0x1c), 0x008c_0813);
    assert_eq!(read32(map::PIPEHANDLER[1] + 0x20), 0x9332);
}

/// Card #1529 (Z14's F3): each `atc-phy` of the ADT has every tunable that
/// m1n1 requires of a T8103, one entry that changes nothing; and the blocks
/// that mainline's `phy-apple-atc` and `dwc3-apple` drive answer at the
/// addresses of the Linux tree with what those drivers wait on, through a
/// snapshot and a reset.
#[test]
fn the_type_c_phy_of_each_port_has_the_blocks_and_tunables_of_mainlines_drivers() {
    use vmlab_hv_devices::apple::atcphy;
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path());
    let back = adt::decode(&adt::encode(&tree(&desc)).unwrap()).unwrap();
    for port in 0..2 {
        let node = back.at(&format!("/arm-io/atc-phy{port}")).unwrap();
        assert_eq!(node.property("compatible"), Some(&b"atc-phy,t8103\0"[..]));
        for (name, _) in atcphy::ADT_TUNABLES {
            let value = node.property(name).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(value, atcphy::adt_tunable(0, 0, 0), "{name}");
        }
    }
    // Every Linux property that m1n1 makes from them gets an entry.
    for linux in [
        "apple,tunable-axi2af",
        "apple,tunable-common-b",
        "apple,tunable-lane0-usb",
        "apple,tunable-lane1-usb",
        "apple,tunable-lane0-cio",
        "apple,tunable-lane1-cio",
        "apple,tunable-lane0-dp",
        "apple,tunable-lane1-dp",
    ] {
        assert!(
            atcphy::ADT_TUNABLES.iter().any(|(_, l)| *l == linux),
            "{linux}"
        );
    }

    let assembled = assemble(&desc).unwrap();
    let shared = &assembled.shared;
    let virt = shared.virt.get().unwrap();
    let bus = shared.mmio_bus();
    let write32 = |address: u64, value: u32| bus.write(address, &value.to_le_bytes());
    let read32 = |address: u64| {
        let mut word = [0u8; 4];
        bus.read(address, &mut word);
        u32::from_le_bytes(word)
    };
    for port in 0..2 {
        let core = map::ATC_CORE[port];
        // `atcphy_power_on`: small, then big, each acknowledged at once.
        write32(
            core + atcphy::ATCPHY_POWER_CTRL,
            atcphy::ATCPHY_POWER_SLEEP_SMALL,
        );
        assert_eq!(read32(core + atcphy::ATCPHY_POWER_STAT) & 3, 1);
        write32(core + atcphy::ATCPHY_POWER_CTRL, 3 | 1 << 3);
        assert_eq!(read32(core + atcphy::ATCPHY_POWER_STAT) & 3, 3);
        // The BIST of host mode finds lane 0 ready.
        assert_eq!(
            read32(core + atcphy::ACIOPHY_TOP_PHY_STAT),
            atcphy::ACIOPHY_TOP_PHY_STAT_LN0_UNK0
        );
        // `atcphy_pipehandler_lock`.
        let pipe = map::PIPEHANDLER[port];
        write32(
            pipe + atcphy::PIPEHANDLER_LOCK_REQ,
            atcphy::PIPEHANDLER_LOCK_EN,
        );
        assert_eq!(read32(pipe + atcphy::PIPEHANDLER_LOCK_ACK), 1);
        // The tunables' blocks and `dwc3-apple` keep what is written.
        write32(map::ATC_AXI2AF[port] + 0x3ffc, 0x1234);
        write32(map::ATC_LPDPTX[port] + 0x4000, 0x10);
        write32(map::DWC3[port] + 0xcd38, 0x0f80_0f80);
        assert_eq!(read32(map::ATC_AXI2AF[port] + 0x3ffc), 0x1234);
        assert_eq!(read32(map::ATC_LPDPTX[port] + 0x4000), 0x10);
        assert_eq!(read32(map::DWC3[port] + 0xcd38), 0x0f80_0f80);
    }
    // The eFuse words that m1n1 reads for the PHYs' fuses.
    for word in [0x430, 0x434, 0x438, 0x43c] {
        assert_eq!(read32(atcphy::EFUSE + word), 0);
    }

    let registry = shared.snapshot_registry().unwrap();
    let mut sections = Vec::new();
    for node in &registry.nodes {
        sections.extend(node.save().unwrap());
    }
    virt.save_sections(&mut sections).unwrap();
    let names: Vec<&str> = sections.iter().map(|(name, _)| name.as_str()).collect();
    for name in [
        "apple/regs@383000000",
        "apple/regs@503000000",
        "apple/regs@382a84000",
        "apple/regs@380000000",
        "apple/regs@50228cd00",
    ] {
        assert!(names.contains(&name), "{name} in {names:?}");
    }
    assembled.reset().unwrap();
    assert_eq!(read32(map::ATC_CORE[1] + atcphy::ATCPHY_POWER_STAT) & 3, 0);
    assert_eq!(
        read32(map::PIPEHANDLER[1] + atcphy::PIPEHANDLER_LOCK_ACK),
        0
    );
    assert_eq!(read32(map::DWC3[1] + 0xcd38), 0);
    let mut saved = crate::snapshot::SavedSections::default();
    for (name, bytes) in sections {
        saved.insert(name, bytes);
    }
    virt.restore_sections(&saved).unwrap();
    for node in &registry.nodes {
        node.restore(&saved).unwrap();
    }
    assert_eq!(read32(map::ATC_CORE[1] + atcphy::ATCPHY_POWER_STAT) & 3, 3);
    assert_eq!(
        read32(map::PIPEHANDLER[1] + atcphy::PIPEHANDLER_LOCK_ACK),
        1
    );
    assert_eq!(read32(map::DWC3[1] + 0xcd38), 0x0f80_0f80);
}

/// Card Z14: the DWC3 of each type C port at the address of the Linux tree,
/// with its two DARTs; a USB NIC in the first USB 2 root port of port 0;
/// the xHCI core's DMA reaching RAM only through stream 0 of its first
/// DART; and a fault of that DART on the AIC interrupt the two share.
#[test]
fn each_type_c_port_has_a_dwc3_whose_xhci_does_dma_through_its_first_dart() {
    use vm_memory::GuestAddress;
    use vmlab_hv_devices::usb::dwc3;
    let dir = tempfile::tempdir().unwrap();
    let mut desc = description(dir.path());
    desc.nics = serde_json::from_value(serde_json::json!([
        {"model": "lan7800", "mac": "52:54:00:12:34:57",
         "attachment": {"kind": "stream", "socket": dir.path().join("switch.sock")}}
    ]))
    .unwrap();
    validate(&desc).unwrap();
    crate::builder::validate(&desc).unwrap();
    // A USB NIC takes no virtio-mmio transport and no ADT node of card Z7.
    let back = adt::decode(&adt::encode(&tree(&desc)).unwrap()).unwrap();
    assert!(back.at("/arm-io/virtio0").is_none());
    let assembled = assemble(&desc).unwrap();
    let bus = assembled.shared.mmio_bus();
    let write32 = |address: u64, value: u32| bus.write(address, &value.to_le_bytes());
    let read32 = |address: u64| {
        let mut word = [0u8; 4];
        bus.read(address, &mut word);
        u32::from_le_bytes(word)
    };
    for port in 0..map::DWC3.len() {
        assert_eq!(read32(map::DWC3[port] + 0xc120), dwc3::SNPSID);
        for base in [map::DWC3_DART[port], map::DWC3_DART_1[port]] {
            assert_eq!((read32(base + dart::reg::PARAMS1) >> 24) & 0xf, 14);
            assert_eq!(read32(base + dart::reg::PARAMS2), dart::PARAMS2_BYPASS);
        }
        // PORTSC of the first USB 3 and the first USB 2 root port: the
        // NIC is a high-speed device in port 0's USB 2 port, and nothing
        // else is plugged in (the xHCI core's tablet is gone).
        assert_eq!(read32(map::DWC3[port] + 0x440) & 1, 0, "port {port}");
        assert_eq!(
            read32(map::DWC3[port] + 0x480) & 1,
            u32::from(port == 0),
            "port {port}"
        );
    }

    let base = map::DWC3[0];
    let ram = &assembled.ram.mem;
    let (erst, events, commands) = (
        map::RAM + 0x10_0000,
        map::RAM + 0x10_1000,
        map::RAM + 0x10_2000,
    );
    ram.write_slice(&events.to_le_bytes(), GuestAddress(erst))
        .unwrap();
    ram.write_slice(&16u32.to_le_bytes(), GuestAddress(erst + 8))
        .unwrap();
    // A No Op command (type 23) with its cycle bit.
    ram.write_slice(&[0u8; 12], GuestAddress(commands)).unwrap();
    ram.write_slice(
        &((23u32 << 10) | 1).to_le_bytes(),
        GuestAddress(commands + 12),
    )
    .unwrap();
    let event = |at: u64| {
        let mut trb = [0u8; 16];
        ram.read_slice(&mut trb, GuestAddress(at)).unwrap();
        let word = |n: usize| u32::from_le_bytes(trb[n * 4..n * 4 + 4].try_into().unwrap());
        (word(2), word(3))
    };
    // The controller as Linux starts it: a reset, the event ring of the
    // first interrupter, the command ring, one slot, run; then the doorbell
    // of the command ring.
    let start_and_ring = || {
        write32(base + 0x40, 2);
        write32(base + 0x1028, 1);
        write32(base + 0x1030, erst as u32);
        write32(base + 0x1034, (erst >> 32) as u32);
        write32(base + 0x1038, events as u32);
        write32(base + 0x103c, (events >> 32) as u32);
        write32(base + 0x58, commands as u32 | 1);
        write32(base + 0x5c, (commands >> 32) as u32);
        write32(base + 0x78, 1);
        write32(base + 0x40, 1);
        write32(base + 0x2000, 0);
    };
    let dart0 = map::DWC3_DART[0];
    let invalidate = || {
        write32(dart0 + dart::reg::STREAM_SELECT, 1 << DWC3_STREAM);
        write32(dart0 + dart::reg::STREAM_COMMAND, dart::COMMAND_INVALIDATE);
    };
    // The stream is off: the controller reaches nothing of RAM.
    start_and_ring();
    assert_eq!(event(events), (0, 0), "no event while the DART is off");
    // Bypass on stream 0 of the first DART: the event of the No Op, a
    // command completion (type 33) with success (1), is in RAM.
    write32(dart0 + dart::reg::TCR, dart::TCR_BYPASS);
    write32(dart0 + dart::reg::STREAMS_ENABLE, 1 << DWC3_STREAM);
    invalidate();
    start_and_ring();
    let (status, control) = event(events);
    assert_eq!((control >> 10) & 0x3f, 33, "{control:#x}");
    assert_eq!(status >> 24, 1, "{status:#x}");
    assert_eq!(control & 1, 1);
    // Translation through tables that map bus page 1 to a second segment
    // table, whose event ring is at bus address 0x8000, which no entry
    // maps: the port status change of a port reset is dropped at the DART,
    // which reports it on 781, the interrupt of both DARTs of the port.
    let irq = map::DWC3_DART_IRQ[0];
    let hw = || read32(map::AIC + aic::HW_STATE + (irq / 32 * 4) as u64) >> (irq % 32) & 1;
    // What the controller wrote while the stream was off, if anything, is
    // a fault of its own: cleared first.
    write32(dart0 + dart::reg::ERROR, read32(dart0 + dart::reg::ERROR));
    assert_eq!(hw(), 0);
    let (l1, l2, erst2) = (
        map::RAM + 0x20_0000,
        map::RAM + 0x20_4000,
        map::RAM + 0x10_4000,
    );
    ram.write_slice(&0x8000u64.to_le_bytes(), GuestAddress(erst2))
        .unwrap();
    ram.write_slice(&16u32.to_le_bytes(), GuestAddress(erst2 + 8))
        .unwrap();
    ram.write_slice(&(l2 | dart::PTE_VALID).to_le_bytes(), GuestAddress(l1))
        .unwrap();
    let pte = erst2 | dart::PTE_VALID | (1 << 1) | (0xfff << 40);
    ram.write_slice(&pte.to_le_bytes(), GuestAddress(l2 + 8))
        .unwrap();
    write32(
        dart0 + dart::reg::TTBR,
        dart::TTBR_VALID | (l1 >> 12) as u32,
    );
    write32(dart0 + dart::reg::TCR, dart::TCR_TRANSLATE);
    invalidate();
    write32(base + 0x1030, 0x4000);
    write32(base + 0x1034, 0);
    write32(base + 0x1038, 0x8000);
    write32(base + 0x103c, 0);
    write32(base + 0x480, 0x210);
    assert_eq!(event(events + 16), (0, 0), "the event did not reach RAM");
    let error = read32(dart0 + dart::reg::ERROR);
    assert_ne!(error & dart::ERROR_FLAG, 0, "{error:#x}");
    assert_eq!(read32(dart0 + dart::reg::ERROR_ADDR_LO), 0x8000);
    assert_eq!(hw(), 1, "the fault is on the shared interrupt");
    assert_eq!(read32(map::DWC3_DART_1[0] + dart::reg::ERROR), 0);
    write32(dart0 + dart::reg::ERROR, error);
    assert_eq!(hw(), 0, "the write-back clears it");
    // A reset of the machine resets the DARTs and the controllers.
    assembled.reset().unwrap();
    assert_eq!(read32(dart0 + dart::reg::TCR), 0);
    assert_eq!(read32(base + 0x58), 0);
    assert_eq!(read32(base + 0x480) & 1, 1, "the NIC stays plugged in");
}

/// A type C port made for a macOS kernel collection (MC7d): its xHCI core
/// does its DMA through stream 1 of the port's second DART, the stream of
/// the tree's one mapper, and through the tables as they are at each
/// access. The kernel's order is the one of MC6y's Y2: it sets translate
/// in the TCR, writes a TTBR, maps, and neither writes STREAMS_ENABLE nor
/// invalidates. The first DART and its stream 0, the m1n1 path's, take no
/// part.
#[test]
fn the_xhci_of_a_type_c_port_under_macos_walks_stream_1_of_its_second_dart() {
    use vm_memory::GuestAddress;
    let dir = tempfile::tempdir().unwrap();
    let assembled = assemble(&description(dir.path())).unwrap();
    let virt = assembled.shared.virt.get().unwrap();
    let apple = virt.apple.as_ref().unwrap();
    let ram = &assembled.ram.mem;
    let parts = usb_port(
        &assembled.ram,
        &apple.aic,
        0,
        None,
        UsbInput::default(),
        true,
        None,
    )
    .unwrap();
    let write = |device: &Arc<Mutex<dyn BusDevice>>, offset: u64, value: u32| {
        device.lock().write(offset, &value.to_le_bytes());
    };
    let read = |device: &Arc<Mutex<dyn BusDevice>>, offset: u64| {
        let mut word = [0u8; 4];
        device.lock().read(offset, &mut word);
        u32::from_le_bytes(word)
    };
    let dwc3: Arc<Mutex<dyn BusDevice>> = parts.dwc3.clone();
    let second: Arc<Mutex<dyn BusDevice>> = parts.darts[1].clone();
    let first: Arc<Mutex<dyn BusDevice>> = parts.darts[0].clone();
    // Bus page 1 is a page of RAM: the segment table of the event ring at
    // its start, the event ring and the command ring behind it.
    let (l1, l2, page) = (
        map::RAM + 0x20_0000,
        map::RAM + 0x20_4000,
        map::RAM + 0x10_4000,
    );
    let (erst, events, commands) = (0x4000u64, 0x4100u64, 0x4800u64);
    ram.write_slice(&events.to_le_bytes(), GuestAddress(page))
        .unwrap();
    ram.write_slice(&16u32.to_le_bytes(), GuestAddress(page + 8))
        .unwrap();
    // A No Op command (type 23) with its cycle bit.
    ram.write_slice(
        &((23u32 << 10) | 1).to_le_bytes(),
        GuestAddress(page + 0x800 + 12),
    )
    .unwrap();
    let event = || {
        let mut trb = [0u8; 16];
        ram.read_slice(&mut trb, GuestAddress(page + 0x100))
            .unwrap();
        let word = |n: usize| u32::from_le_bytes(trb[n * 4..n * 4 + 4].try_into().unwrap());
        (word(2), word(3))
    };
    let start_and_ring = || {
        write(&dwc3, 0x40, 2);
        write(&dwc3, 0x1028, 1);
        write(&dwc3, 0x1030, erst as u32);
        write(&dwc3, 0x1038, events as u32);
        write(&dwc3, 0x58, commands as u32 | 1);
        write(&dwc3, 0x78, 1);
        write(&dwc3, 0x40, 1);
        write(&dwc3, 0x2000, 0);
    };
    let stream = DWC3_MACOS_STREAM as u64;
    assert_eq!(stream, 1, "the reg of the mapper below dart-usb<n>");
    // Nothing translates yet: the controller halts on its first access.
    start_and_ring();
    assert_eq!(event(), (0, 0));
    assert_eq!(read(&dwc3, 0x44) & 0x1001, 0x1001);
    // The kernel's order: translate, a TTBR, then the mapping, with no
    // write of STREAMS_ENABLE and no invalidation.
    write(&second, dart::reg::TCR + 4 * stream, dart::TCR_TRANSLATE);
    write(
        &second,
        dart::reg::TTBR + 16 * stream,
        dart::TTBR_VALID | (l1 >> 12) as u32,
    );
    ram.write_slice(&(l2 | dart::PTE_VALID).to_le_bytes(), GuestAddress(l1))
        .unwrap();
    let pte = page | dart::PTE_VALID | (0xfff << 40);
    ram.write_slice(&pte.to_le_bytes(), GuestAddress(l2 + 8))
        .unwrap();
    start_and_ring();
    let (status, control) = event();
    assert_eq!((control >> 10) & 0x3f, 33, "{control:#x}");
    assert_eq!(status >> 24, 1, "{status:#x}");
    assert_eq!(read(&dwc3, 0x44) & 0x1001, 0, "the controller runs");
    // The first DART was not asked.
    assert_eq!(read(&first, dart::reg::ERROR), 0);
    assert_eq!(read(&first, dart::reg::TCR), 0);
}

/// A type C port made for a macOS kernel collection (MC7d, Y19): its xHCI
/// core has the two root ports that the tree's port nodes below
/// `usb-drd<n>` number (1 for the high speed node, 2 for the SuperSpeed
/// node), and the hub of the keyboard and the tablet is in root port 1.
/// A USB network adapter of the same port is behind that hub, and has a
/// root port of its own, the same one, only on a port with no input
/// device. The m1n1 path keeps qemu-xhci's eight root ports and the root
/// ports of cards Z14 and Z17.
#[test]
fn a_type_c_port_under_macos_holds_its_devices_in_usb2_root_port_1() {
    let dir = tempfile::tempdir().unwrap();
    let mut desc = description(dir.path());
    desc.nics = serde_json::from_value(serde_json::json!([
        {"model": "lan7800", "mac": "52:54:00:12:34:57",
         "attachment": {"kind": "stream", "socket": dir.path().join("a.sock")}}
    ]))
    .unwrap();
    let assembled = assemble(&description(dir.path())).unwrap();
    let virt = assembled.shared.virt.get().unwrap();
    let apple = virt.apple.as_ref().unwrap();
    let nic = desc.nics.first();
    let both = UsbInput {
        keyboard: true,
        tablet: true,
        audio: None,
    };
    let port = |nic, input, macos| {
        usb_port(&assembled.ram, &apple.aic, 0, nic, input, macos, None).unwrap()
    };
    let read = |parts: &UsbPort, offset: u64| {
        let mut word = [0u8; 4];
        parts.dwc3.lock().read(offset, &mut word);
        u32::from_le_bytes(word)
    };
    // The port status registers start 0x400 above the operational ones,
    // 16 bytes each (xHCI 5.4.8); bit 0 is the connect status.
    let connected = |parts: &UsbPort, root: u8| read(parts, 0x440 + 16 * (u64::from(root) - 1)) & 1;

    assert_eq!(RootPorts::of(true), RootPorts { adapter: 1, hub: 1 });
    let macos = port(nic, both.clone(), true);
    assert_eq!(read(&macos, 4) >> 24, 2, "two root ports");
    assert_eq!(
        (read(&macos, 4) >> 8) & 0x7ff,
        map::DWC3_INTERRUPTERS as u32,
        "an interrupter for each interrupt of the tree's node"
    );
    assert_eq!(connected(&macos, 1), 1, "the hub");
    assert_eq!(connected(&macos, 2), 0, "no SuperSpeed device");
    assert_eq!(
        macos.adapter_root_port, None,
        "the adapter is behind the hub"
    );

    let alone = port(nic, UsbInput::default(), true);
    assert_eq!(connected(&alone, 1), 1, "the adapter");
    assert_eq!(alone.adapter_root_port, Some(1));

    let empty = port(None, UsbInput::default(), true);
    assert_eq!(connected(&empty, 1) | connected(&empty, 2), 0);

    let m1n1 = port(nic, both, false);
    assert_eq!(read(&m1n1, 4) >> 24, 8);
    assert_eq!(m1n1.adapter_root_port, Some(TABLET_PORT));
    assert_eq!(connected(&m1n1, TABLET_PORT), 1);
    assert_eq!(connected(&m1n1, INPUT_HUB_ROOT_PORT), 1);
    assert_eq!(connected(&m1n1, 1), 0);
}

/// The hub of a macOS machine without the sound device is the one of before
/// card #3429, put together here by hand, and so is the saved state of its
/// controller. The sound device takes port 4 and changes no other port. It
/// is behind the hub also when the machine has no keyboard and no tablet.
#[test]
fn the_sound_device_takes_port_4_of_the_hub_and_without_it_the_port_is_the_same() {
    use vmlab_hv_devices::audio::null::NullHost;
    let dir = tempfile::tempdir().unwrap();
    let assembled = assemble(&description(dir.path())).unwrap();
    let virt = assembled.shared.virt.get().unwrap();
    let aic = &virt.apple.as_ref().unwrap().aic;
    let port = |input| usb_port(&assembled.ram, aic, 0, None, input, true, None).unwrap();
    let input = UsbInput {
        keyboard: true,
        tablet: true,
        audio: None,
    };
    let state = |parts: &UsbPort| parts.xhci.lock().save_state().unwrap();
    let by_hand = |sound: bool| {
        let mut hub = Hub::new(crate::raspi::USB2514_HUB);
        let keyboard = Keyboard::new("68284-apple-typec0-6.1").quiet_at_rest();
        hub.attach(1, Box::new(keyboard)).unwrap();
        hub.attach(2, Box::new(Tablet::new("28754-apple-typec0-6.2")))
            .unwrap();
        if sound {
            hub.attach(4, Box::new(UsbAudio::new("s", Arc::new(NullHost))))
                .unwrap();
        }
        let parts = port(UsbInput::default());
        parts.xhci.lock().attach(1, Box::new(hub)).unwrap();
        state(&parts)
    };
    let without = state(&port(input.clone()));
    assert!(without == by_hand(false), "the machine without the device");
    let with = state(&port(UsbInput {
        audio: Some(Arc::new(NullHost)),
        ..input
    }));
    assert!(with == by_hand(true), "the machine with the device");
    assert!(with != without);

    let alone = port(UsbInput {
        audio: Some(Arc::new(NullHost)),
        ..UsbInput::default()
    });
    let mut word = [0u8; 4];
    alone.dwc3.lock().read(0x440, &mut word);
    assert_eq!(word[0] & 1, 1, "the hub");
}

/// A root port of a type C port made for a macOS kernel collection
/// drives its reset for the time of a root port (MC7e, Y22): after the
/// write of Port Reset (bit 4 of the port status register, xHCI 5.4.8)
/// the bit reads 1 and the port is not enabled (bit 1). The m1n1 path
/// keeps a reset that is complete when the write returns.
#[test]
fn a_root_port_under_macos_holds_its_reset_and_the_m1n1_path_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let assembled = assemble(&description(dir.path())).unwrap();
    let virt = assembled.shared.virt.get().unwrap();
    let apple = virt.apple.as_ref().unwrap();
    let both = UsbInput {
        keyboard: true,
        tablet: true,
        audio: None,
    };
    let port = |macos| {
        let input = both.clone();
        usb_port(&assembled.ram, &apple.aic, 0, None, input, macos, None).unwrap()
    };
    let reset = |parts: &UsbPort, root: u8| {
        let offset = 0x440 + 16 * (u64::from(root) - 1);
        // Port power (bit 9) and Port Reset.
        parts.dwc3.lock().write(offset, &0x210u32.to_le_bytes());
        let mut word = [0u8; 4];
        parts.dwc3.lock().read(offset, &mut word);
        u32::from_le_bytes(word) & 0x12
    };
    assert_eq!(reset(&port(true), RootPorts::of(true).hub), 0x10, "runs");
    assert_eq!(reset(&port(false), INPUT_HUB_ROOT_PORT), 0x02, "complete");
}

/// Card Z14: the USB NICs of an apple machine, one in each type C port.
#[test]
fn a_usb_nic_is_an_adapter_in_a_type_c_port_and_three_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut good = description(dir.path());
    good.nics = serde_json::from_value(serde_json::json!([
        {"model": "lan7800", "mac": "52:54:00:12:34:57",
         "attachment": {"kind": "stream", "socket": dir.path().join("a.sock")}},
        {"model": "lan9514", "mac": "52:54:00:12:34:58",
         "attachment": {"kind": "stream", "socket": dir.path().join("b.sock")}}
    ]))
    .unwrap();
    validate(&good).unwrap();
    let refused = |change: &dyn Fn(&mut MachineDescription), words: &str| {
        let mut desc = good.clone();
        change(&mut desc);
        let error = validate(&desc).unwrap_err().to_string();
        assert!(error.contains(words), "{error}");
    };
    refused(
        &|d| {
            let nic = d.nics[0].clone();
            d.nics.push(nic);
        },
        "2 type C ports",
    );
    refused(
        &|d| {
            d.nics[1].attachment = vmlab_hv_proto::machine::NicAttachment::StreamVnet {
                socket: dir.path().join("b.sock"),
                queue_pairs: 1,
            }
        },
        "adapter in a type C port",
    );
    refused(
        &|d| d.nics[0].model = vmlab_hv_proto::machine::NicModel::Genet,
        "virtio-net NIC on virtio-mmio",
    );
    let assembled = assemble(&good).unwrap();
    let bus = assembled.shared.mmio_bus();
    for base in map::DWC3 {
        let mut word = [0u8; 4];
        bus.read(base + 0x480, &mut word);
        assert_eq!(u32::from_le_bytes(word) & 1, 1);
    }
}

#[test]
fn one_bcm57762_nic_is_the_broadcom_function_behind_port_2_of_the_pcie_host() {
    let dir = tempfile::tempdir().unwrap();
    let mut good = description(dir.path());
    good.nics = serde_json::from_value(serde_json::json!([
        {"model": "bcm57762", "mac": "52:54:00:12:34:59",
         "attachment": {"kind": "stream", "socket": dir.path().join("e.sock")}}
    ]))
    .unwrap();
    validate(&good).unwrap();
    let refused = |change: &dyn Fn(&mut MachineDescription), words: &str| {
        let mut desc = good.clone();
        change(&mut desc);
        let error = validate(&desc).unwrap_err().to_string();
        assert!(error.contains(words), "{error}");
    };
    refused(
        &|d| {
            let mut nic = d.nics[0].clone();
            nic.mac = "52:54:00:12:34:5a".into();
            d.nics.push(nic);
        },
        "one bcm57762 NIC",
    );
    refused(
        &|d| {
            d.nics[0].attachment = vmlab_hv_proto::machine::NicAttachment::StreamVnet {
                socket: dir.path().join("e.sock"),
                queue_pairs: 1,
            }
        },
        "on a switch socket (`stream`)",
    );
    // The PCIe host is there with or without the function: three root
    // ports on bus 0 of the ECAM, and nothing at device 3.
    for desc in [description(dir.path()), good] {
        let assembled = assemble(&desc).unwrap();
        let bus = assembled.shared.mmio_bus();
        let id = |device: u64| {
            let mut word = [0u8; 4];
            bus.read(map::APCIE_CONFIG + (device << 15), &mut word);
            u32::from_le_bytes(word)
        };
        for device in 0..3 {
            assert_eq!(id(device), pcie::ROOT_PORT_ID, "root port {device}");
        }
        assert_eq!(id(3), u32::MAX);
    }
}

/// Card #2778 (phase macos-m1, MC6z): an xHCI with no device is behind
/// port 1 of the PCIe host, where the ADT of a J274 names `pcie-xhci`, so
/// the link of that port comes up when a guest starts it, and the function
/// answers on the bus that the root port names, with the model's own IDs
/// and the class of an xHCI. Port 0 has nothing behind it: its link stays
/// down, and the debug tracer of its LTSSM block says that it is done and
/// empty. The xHCI is a section of a snapshot.
#[test]
fn an_xhci_is_behind_port_1_of_the_pcie_host_and_an_idle_port_has_an_empty_tracer() {
    let dir = tempfile::tempdir().unwrap();
    let assembled = assemble(&description(dir.path())).unwrap();
    let shared = &assembled.shared;
    let bus = shared.mmio_bus();
    let read32 = |address: u64| {
        let mut word = [0u8; 4];
        bus.read(address, &mut word);
        u32::from_le_bytes(word)
    };
    let write32 = |address: u64, value: u32| bus.write(address, &value.to_le_bytes());
    let ecam = |bus: u64, reg: u64| map::APCIE_CONFIG + (bus << 20) + reg;
    let start = |port: usize| {
        let at = map::APCIE_PORT[port];
        write32(
            at + pcie::reg::PORT_APPCLK as u64,
            pcie::reg::PORT_APPCLK_EN,
        );
        write32(at + pcie::reg::PORT_PERST as u64, pcie::reg::PORT_PERST_OFF);
        write32(
            at + pcie::reg::PORT_LTSSMCTL as u64,
            pcie::reg::PORT_LTSSMCTL_START,
        );
        read32(at + pcie::reg::PORT_LINKSTS as u64) & pcie::reg::PORT_LINKSTS_UP != 0
    };
    assert_eq!(map::APCIE_XHCI_PORT, 1);
    // A made-up bus number for what is behind root port 1.
    write32(ecam(0, (1 << 15) + 0x18), 5 << 16 | 5 << 8);
    assert_eq!(read32(ecam(5, 0)), u32::MAX, "no link yet");
    assert!(start(1), "the link of port 1");
    assert_eq!(read32(ecam(5, 0)), PCIE_XHCI.id);
    assert_eq!(read32(ecam(5, 8)) >> 8, 0x0c_0330, "the class of an xHCI");
    assert!(!start(0), "nothing is behind port 0");
    assert!(
        !start(map::APCIE_ETHERNET_PORT),
        "m1n1 and no NIC: nothing is behind port 2"
    );
    for port in 0..pcie::PORTS {
        assert_eq!(
            read32(map::APCIE_LTSSM[port] + pcie::LTSSM_TRACER_STATUS),
            pcie::LTSSM_TRACER_DONE,
            "port {port}"
        );
    }
    let registry = shared.snapshot_registry().unwrap();
    let mut sections = Vec::new();
    for node in &registry.nodes {
        sections.extend(node.save().unwrap());
    }
    assert_eq!(
        sections
            .iter()
            .filter(|(name, _)| name == "apple/pcie-xhci")
            .count(),
        1
    );
    // A reset of the machine takes the link down again.
    assembled.reset().unwrap();
    assert_eq!(
        read32(map::APCIE_PORT[1] + pcie::reg::PORT_LINKSTS as u64) & pcie::reg::PORT_LINKSTS_UP,
        0
    );
}

/// What `apcie_host` places on the bus: the base, the size and the device.
type Placed = (u64, u64, Arc<Mutex<dyn BusDevice>>);

/// The PCIe host of MC7f's tests, made by `apcie_host` for a macOS kernel
/// collection or for the m1n1 path, with what it placed on the bus.
struct PcieParts {
    placed: Vec<Placed>,
    xhci: Arc<Mutex<XhciController>>,
}

impl PcieParts {
    /// A made-up bus number behind root port 1, and a made-up place for
    /// the BAR of the xHCI in the 32-bit window.
    const BUS: u64 = 5;
    const BAR_PCI: u64 = map::APCIE_MMIO32_PCI + 0x10_0000;
    const BAR_CPU: u64 = map::APCIE_MMIO32 + 0x10_0000;

    fn new(assembled: &crate::virt::Assembled, macos: bool) -> Self {
        let virt = assembled.shared.virt.get().unwrap();
        let apple = virt.apple.as_ref().unwrap();
        let mut placed = Vec::new();
        let mut files = Vec::new();
        let xhci = apcie_host(
            &assembled.ram,
            &apple.aic,
            None,
            macos,
            &mut |base, size, device| {
                placed.push((base, size, device));
                Ok(())
            },
            &mut files,
        )
        .unwrap();
        Self { placed, xhci }
    }

    fn at(&self, address: u64) -> (Arc<Mutex<dyn BusDevice>>, u64) {
        let (base, _, device) = self
            .placed
            .iter()
            .find(|(base, size, _)| (*base..*base + *size).contains(&address))
            .unwrap_or_else(|| panic!("nothing is placed at {address:#x}"));
        (device.clone(), address - base)
    }

    fn read32(&self, address: u64) -> u32 {
        let (device, offset) = self.at(address);
        let mut word = [0u8; 4];
        device.lock().read(offset, &mut word);
        u32::from_le_bytes(word)
    }

    fn write32(&self, address: u64, value: u32) {
        let (device, offset) = self.at(address);
        device.lock().write(offset, &value.to_le_bytes());
    }

    fn ecam(bus: u64, reg: u64) -> u64 {
        map::APCIE_CONFIG + (bus << 20) + reg
    }

    /// The link of `port`, and the bus number `bus` behind its root port,
    /// as a guest does it.
    fn link_up(&self, port: usize, bus: u64) {
        let block = map::APCIE_PORT[port];
        self.write32(
            block + pcie::reg::PORT_APPCLK as u64,
            pcie::reg::PORT_APPCLK_EN,
        );
        self.write32(
            block + pcie::reg::PORT_PERST as u64,
            pcie::reg::PORT_PERST_OFF,
        );
        self.write32(
            block + pcie::reg::PORT_LTSSMCTL as u64,
            pcie::reg::PORT_LTSSMCTL_START,
        );
        self.write32(
            Self::ecam(0, ((port as u64) << 15) + 0x18),
            (bus as u32) << 16 | (bus as u32) << 8,
        );
    }

    /// The link of port 1, a bus number behind its root port, then the
    /// BAR of the xHCI sized, placed and turned on with bus mastering, as
    /// a guest does it. The size that the guest finds.
    fn bring_up(&self) -> u64 {
        self.link_up(map::APCIE_XHCI_PORT, Self::BUS);
        let function = |reg: u64| Self::ecam(Self::BUS, reg);
        assert_eq!(self.read32(function(0)), PCIE_XHCI.id);
        self.write32(function(0x10), u32::MAX);
        let sized = u64::from(!(self.read32(function(0x10)) & !0xf)) + 1;
        self.write32(function(0x10), Self::BAR_PCI as u32);
        self.write32(function(0x14), (Self::BAR_PCI >> 32) as u32);
        self.write32(function(4), 6);
        assert_eq!(self.read32(Self::BAR_CPU) & 0xff, 0x40, "CAPLENGTH");
        sized
    }
}

/// MC7f, stop G4: under a macOS kernel collection the BAR of the xHCI
/// behind port 1 of the PCIe host holds every offset that the driver of
/// macOS 13.5 touches, so that no access of it leaves the BAR. The driver
/// goes by the part that the tree names (`compatible` of `pcie-xhci`) and
/// touches three words from 0x8094 to 0x80ec; `PCIE_XHCI_VENDOR_END` is
/// from our model's log of run `f1`. The check is made as a guest makes
/// it: the BAR is sized and placed through the ECAM, and the words are
/// read through the window. With the larger BAR the function decodes them
/// (0, and no write is kept). On the m1n1 path the BAR is qemu-xhci's, the
/// same address is past it, and nothing decodes it: a master abort, all
/// ones. A real kernel has another device's mapping there.
#[test]
fn the_bar_of_the_pcie_xhci_under_macos_holds_the_words_its_driver_touches() {
    const VENDOR: [u64; 3] = [0x8094, 0x80c0, 0x80ec];
    const BAR: u64 = PcieParts::BAR_CPU;
    assert!(VENDOR.iter().all(|&at| at + 4 <= PCIE_XHCI_VENDOR_END));
    // Inside the larger BAR, past qemu-xhci's, in whole pages of the kernel.
    const {
        assert!(PCIE_XHCI_VENDOR_END <= PCIE_XHCI_BAR);
        assert!(PCIE_XHCI_VENDOR_END > vmlab_hv_devices::usb::BAR_SIZE);
        assert!(PCIE_XHCI_BAR.is_multiple_of(PAGE));
    }
    let dir = tempfile::tempdir().unwrap();
    let assembled = assemble(&description(dir.path())).unwrap();
    let bar = |parts: &PcieParts| vmlab_hv_devices::PciDevice::bars(&*parts.xhci.lock())[0].size;

    let macos = PcieParts::new(&assembled, true);
    assert_eq!(bar(&macos), PCIE_XHCI_BAR);
    assert_eq!(macos.bring_up(), PCIE_XHCI_BAR, "the guest sizes it so");
    for offset in VENDOR {
        assert_eq!(macos.read32(BAR + offset), 0, "{offset:#x}");
        macos.write32(BAR + offset, u32::MAX);
        assert_eq!(macos.read32(BAR + offset), 0, "{offset:#x}");
    }
    assert_eq!(
        macos.read32(BAR + PCIE_XHCI_BAR),
        u32::MAX,
        "the BAR ends there"
    );

    let m1n1 = PcieParts::new(&assembled, false);
    assert_eq!(bar(&m1n1), vmlab_hv_devices::usb::BAR_SIZE);
    assert_eq!(m1n1.bring_up(), vmlab_hv_devices::usb::BAR_SIZE);
    for offset in VENDOR {
        assert_eq!(m1n1.read32(BAR + offset), u32::MAX, "{offset:#x}");
    }
}

/// MC7f, stop Y24: the xHCI behind port 1 of the PCIe host under a macOS
/// kernel collection does its DMA through the stream of the function
/// (`pcie::FUNCTION_SID`) of the port's DART, through the tables as they
/// are at each access. The kernel's order is the one of MC6y's Y2 (run
/// `j5`: translate in the TCR of the stream, then a TTBR, then the
/// mapping, with no write of STREAMS_ENABLE and no invalidation), so the
/// stream is enabled at power-on. Before that the model took no command:
/// the driver rang the command doorbell, waited 2 s, aborted the command
/// ring and turned the port off (run `j3`). On the m1n1 path the DART
/// has no stream enabled at power-on, as before.
#[test]
fn the_pcie_xhci_under_macos_takes_a_command_through_the_tables_of_its_ports_dart() {
    use vm_memory::GuestAddress;
    const BAR: u64 = PcieParts::BAR_CPU;
    let dir = tempfile::tempdir().unwrap();
    let assembled = assemble(&description(dir.path())).unwrap();
    let ram = &assembled.ram.mem;
    let dart = map::APCIE_DART[map::APCIE_XHCI_PORT];
    let stream = u64::from(pcie::FUNCTION_SID);

    let m1n1 = PcieParts::new(&assembled, false);
    assert_eq!(m1n1.read32(dart + dart::reg::STREAMS_ENABLE), 0);

    let macos = PcieParts::new(&assembled, true);
    assert_eq!(
        macos.read32(dart + dart::reg::STREAMS_ENABLE),
        1 << stream,
        "the kernel never writes it"
    );
    macos.bring_up();
    // Bus page 1 is a page of RAM: the segment table of the event ring at
    // its start, the event ring and the command ring behind it.
    let (l1, l2, page) = (
        map::RAM + 0x20_0000,
        map::RAM + 0x20_4000,
        map::RAM + 0x10_4000,
    );
    let (erst, events, commands) = (0x4000u64, 0x4100u64, 0x4800u64);
    ram.write_slice(&events.to_le_bytes(), GuestAddress(page))
        .unwrap();
    ram.write_slice(&16u32.to_le_bytes(), GuestAddress(page + 8))
        .unwrap();
    // A No Op command (type 23) with its cycle bit.
    ram.write_slice(
        &((23u32 << 10) | 1).to_le_bytes(),
        GuestAddress(page + 0x800 + 12),
    )
    .unwrap();
    let event = || {
        let mut trb = [0u8; 16];
        ram.read_slice(&mut trb, GuestAddress(page + 0x100))
            .unwrap();
        let word = |n: usize| u32::from_le_bytes(trb[n * 4..n * 4 + 4].try_into().unwrap());
        (word(2), word(3))
    };
    let start_and_ring = || {
        macos.write32(BAR + 0x40, 2);
        macos.write32(BAR + 0x1028, 1);
        macos.write32(BAR + 0x1030, erst as u32);
        macos.write32(BAR + 0x1038, events as u32);
        macos.write32(BAR + 0x58, commands as u32 | 1);
        macos.write32(BAR + 0x78, 1);
        macos.write32(BAR + 0x40, 1);
        macos.write32(BAR + 0x2000, 0);
    };
    // Nothing translates yet: the controller halts on its first access.
    start_and_ring();
    assert_eq!(event(), (0, 0));
    assert_eq!(macos.read32(BAR + 0x44) & 0x1001, 0x1001);
    // The kernel's order: translate, a TTBR, then the mapping.
    macos.write32(dart + dart::reg::TCR + 4 * stream, dart::TCR_TRANSLATE);
    macos.write32(
        dart + dart::reg::TTBR + 16 * stream,
        dart::TTBR_VALID | (l1 >> 12) as u32,
    );
    ram.write_slice(&(l2 | dart::PTE_VALID).to_le_bytes(), GuestAddress(l1))
        .unwrap();
    let pte = page | dart::PTE_VALID | (0xfff << 40);
    ram.write_slice(&pte.to_le_bytes(), GuestAddress(l2 + 8))
        .unwrap();
    start_and_ring();
    let (status, control) = event();
    assert_eq!((control >> 10) & 0x3f, 33, "{control:#x}");
    assert_eq!(status >> 24, 1, "{status:#x}");
    assert_eq!(macos.read32(BAR + 0x44) & 0x1001, 0, "the controller runs");
}

/// Card #3277, stop G1700: under a macOS kernel collection the Broadcom
/// function behind port 2 of the PCIe host reaches memory through the
/// tables of the port's DART as they are at each access, with its stream
/// enabled at power-on, as the xHCI behind port 1 does (MC7f, F4). The
/// kernel's order is the same: translate, a TTBR, then the mapping, with
/// no write of STREAMS_ENABLE and no invalidation. The status block of a
/// "now" is the access. The m1n1 path keeps the window that Linux's
/// invalidations fill.
#[test]
fn the_broadcom_function_under_macos_writes_through_the_tables_of_its_ports_dart() {
    use vm_memory::GuestAddress;
    use vmlab_hv_devices::nic::tg3;
    const BAR_PCI: u64 = map::APCIE_MMIO32_PCI + 0x20_0000;
    const BAR: u64 = map::APCIE_MMIO32 + 0x20_0000;
    const BUS: u64 = 6;
    let dir = tempfile::tempdir().unwrap();
    let assembled = assemble(&description(dir.path())).unwrap();
    let ram = &assembled.ram.mem;
    let dart = map::APCIE_DART[map::APCIE_ETHERNET_PORT];
    let stream = u64::from(pcie::FUNCTION_SID);
    let m1n1 = PcieParts::new(&assembled, false);
    assert_eq!(m1n1.read32(dart + dart::reg::STREAMS_ENABLE), 0);

    let macos = PcieParts::new(&assembled, true);
    assert_eq!(
        macos.read32(dart + dart::reg::STREAMS_ENABLE),
        1 << stream,
        "the kernel never writes it"
    );
    macos.link_up(map::APCIE_ETHERNET_PORT, BUS);
    let function = |reg: u64| PcieParts::ecam(BUS, reg);
    assert_eq!(macos.read32(function(0)), tg3::VENDOR_DEVICE);
    macos.write32(function(0x10), BAR_PCI as u32);
    macos.write32(function(0x14), (BAR_PCI >> 32) as u32);
    macos.write32(function(4), 6);
    // Bus page 1 is a page of RAM, with the status block at its start.
    let (l1, l2, page) = (
        map::RAM + 0x20_0000,
        map::RAM + 0x20_4000,
        map::RAM + 0x10_4000,
    );
    let register = |offset: usize| BAR + offset as u64;
    macos.write32(register(tg3::HOSTCC_STATUS_BLK_HOST_ADDR + 4), 0x4000);
    let now = || {
        macos.write32(
            register(tg3::HOSTCC_MODE),
            tg3::HOSTCC_MODE_ENABLE | tg3::HOSTCC_MODE_NOW,
        );
        let mut status = [0u8; 4];
        ram.read_slice(&mut status, GuestAddress(page)).unwrap();
        u32::from_le_bytes(status)
    };
    assert_eq!(now(), 0, "nothing translates yet");
    macos.write32(dart + dart::reg::TCR + 4 * stream, dart::TCR_TRANSLATE);
    macos.write32(
        dart + dart::reg::TTBR + 16 * stream,
        dart::TTBR_VALID | (l1 >> 12) as u32,
    );
    ram.write_slice(&(l2 | dart::PTE_VALID).to_le_bytes(), GuestAddress(l1))
        .unwrap();
    let pte = page | dart::PTE_VALID | (0xfff << 40);
    ram.write_slice(&pte.to_le_bytes(), GuestAddress(l2 + 8))
        .unwrap();
    assert_eq!(now() & tg3::SD_STATUS_UPDATED, tg3::SD_STATUS_UPDATED);
}

/// Card Z11: a description with the ANS2's disk.
fn with_ans(dir: &Path) -> MachineDescription {
    let mut desc = description(dir);
    let image = dir.join("nvme.img");
    std::fs::write(&image, vec![0u8; 1 << 20]).unwrap();
    desc.disks = serde_json::from_value(serde_json::json!([
        {"id": "vmlab-ans", "path": image, "format": "raw", "read_only": false,
         "bus": "apple_nvme"}
    ]))
    .unwrap();
    desc
}

#[test]
fn one_apple_nvme_disk_is_the_ans2_and_takes_no_virtio_slot() {
    let dir = tempfile::tempdir().unwrap();
    let good = with_ans(dir.path());
    validate(&good).unwrap();
    crate::builder::validate(&good).unwrap();
    let refused = |change: &dyn Fn(&mut MachineDescription), words: &str| {
        let mut desc = good.clone();
        change(&mut desc);
        let error = validate(&desc).unwrap_err().to_string();
        assert!(error.contains(words), "{error}");
    };
    refused(
        &|d| {
            let mut second = d.disks[0].clone();
            second.id = "second".into();
            d.disks.push(second);
        },
        "one apple_nvme disk",
    );
    refused(
        &|d| d.disks[0].cdrom = true,
        "the apple_nvme disk is an image",
    );
    refused(
        &|d| d.disks[0].path = None,
        "the apple_nvme disk is an image",
    );
    refused(&|d| d.disks[0].id = "x".repeat(21), "1 to 20 printable");
    // No virtio node for it in the ADT. The ADT has the ANS2 and its SART
    // for m1n1's own NVMe driver (card Z16): the ASC at the first `reg`,
    // the NVMe block at the fourth, a first child with `asc-dram-mask`,
    // and SART version 2.
    let tree = tree(&good);
    assert_eq!(resolve(&tree, "/arm-io/ans"), (map::ANS_ASC, asc::SIZE));
    let reg = tree.at("/arm-io/ans").unwrap().property("reg").unwrap();
    let fourth = u64::from_le_bytes(reg[48..56].try_into().unwrap());
    assert_eq!(fourth + map::ARM_IO, map::ANS_NVME);
    assert_eq!(
        tree.at("/arm-io/ans/iop-ans-nub")
            .unwrap()
            .property("asc-dram-mask"),
        Some(&0u64.to_le_bytes()[..])
    );
    assert_eq!(resolve(&tree, "/arm-io/sart-ans"), (map::SART, sart::SIZE));
    assert_eq!(
        tree.at("/arm-io/sart-ans")
            .unwrap()
            .property("sart-version"),
        Some(&2u32.to_le_bytes()[..])
    );
    let encoded = adt::encode(&tree).unwrap();
    assert!(
        !encoded.windows(7).any(|w| w == b"virtio0"),
        "the ANS2's disk is not on virtio-mmio"
    );
    // 16 NICs still fit beside it.
    let mut full = good.clone();
    let nic: vmlab_hv_proto::machine::Nic = serde_json::from_value(serde_json::json!(
        {"mac": "52:54:00:12:34:56",
         "attachment": {"kind": "stream", "socket": dir.path().join("switch.sock")}}
    ))
    .unwrap();
    full.nics = vec![nic; 16];
    validate(&full).unwrap();
}

#[test]
fn the_ans2_boots_on_its_mailbox_behind_the_aic_and_comes_back_from_its_sections() {
    use vmlab_hv_devices::apple::rtkit::*;
    let dir = tempfile::tempdir().unwrap();
    let assembled = assemble(&with_ans(dir.path())).unwrap();
    let shared = &assembled.shared;
    let bus = shared.mmio_bus();
    let read32 = |address: u64| {
        let mut word = [0u8; 4];
        bus.read(address, &mut word);
        u32::from_le_bytes(word)
    };
    let hw =
        |irq: usize| read32(map::AIC + aic::HW_STATE + (irq / 32 * 4) as u64) >> (irq % 32) & 1;
    let levels = || {
        (0..4)
            .map(|n| hw(map::ANS_MBOX_IRQ + n))
            .collect::<Vec<_>>()
    };
    assert_eq!(levels(), [1, 0, 1, 0]);
    assert_eq!(read32(map::ANS_NVME + ans::BOOT_STATUS), 0);
    assert_eq!(read32(map::ANS_NVME + ans::UNKNOWN_CTRL), 0);
    bus.write(
        map::ANS_ASC + asc::CPU_CTRL,
        &asc::CPU_CTRL_START.to_le_bytes(),
    );
    assert_eq!(levels(), [1, 0, 0, 1], "recv-not-empty: the HELLO");
    let mbox = map::ANS_ASC + asc::MAILBOX;
    let send = |ep: u8, msg: u64| {
        bus.write(mbox + mailbox::A2I_SEND0, &msg.to_le_bytes());
        bus.write(mbox + mailbox::A2I_SEND1, &u64::from(ep).to_le_bytes());
    };
    let poll = || {
        let mut got = Vec::new();
        while read32(mbox + mailbox::I2A_CONTROL) & mailbox::CONTROL_EMPTY == 0 {
            // The first half, then the second, whose read takes it off.
            let msg0 = bus_read64(bus, mbox + mailbox::I2A_RECV0);
            let msg1 = bus_read64(bus, mbox + mailbox::I2A_RECV1);
            got.push((msg1 as u8, msg0));
        }
        got
    };
    assert_eq!(
        poll(),
        vec![(EP_MGMT, with_kind(MGMT_HELLO, 11 | (12 << 16)))]
    );
    send(EP_MGMT, with_kind(MGMT_HELLO_REPLY, 12 | (12 << 16)));
    send(EP_MGMT, with_kind(MGMT_EPMAP, EPMAP_LAST));
    for ep in SERVICES {
        send(
            EP_MGMT,
            with_kind(MGMT_STARTEP, (u64::from(ep) << 32) | STARTEP_FLAG),
        );
    }
    let buffers = [
        map::RAM + 0x10_0000,
        map::RAM + 0x10_4000,
        map::RAM + 0x10_8000,
    ];
    for (n, (ep, iova)) in SERVICES.into_iter().zip(buffers).enumerate() {
        // apple_sart_add_allowed_region, on the SART of the machine.
        let n = n as u64;
        bus.write(
            map::SART + sart::PADDR + 4 * n,
            &((iova >> 12) as u32).to_le_bytes(),
        );
        bus.write(
            map::SART + sart::CONFIG + 4 * n,
            &0xff00_0001u32.to_le_bytes(),
        );
        send(ep, with_kind(BUFFER_REQUEST, (1 << 44) | iova));
    }
    send(EP_MGMT, with_kind(MGMT_SET_AP_PWR_STATE, u64::from(PWR_ON)));
    let got = poll();
    assert!(
        got.contains(&(EP_SYSLOG, with_kind(SYSLOG_LOG, 0))),
        "{got:x?}"
    );
    let mut entry = [0u8; 0x40];
    assembled
        .ram
        .mem
        .read_slice(&mut entry, vm_memory::GuestAddress(buffers[1]))
        .unwrap();
    assert!(entry[0x20..].starts_with(b"the NVMe coprocessor is on (1)"));
    assert_eq!(
        read32(map::ANS_NVME + ans::BOOT_STATUS),
        ans::BOOT_STATUS_OK
    );
    // The controller's CAP through the NVMe block.
    assert_eq!(bus_read64(bus, map::ANS_NVME) & 0xffff, 0x7ff);
    bus.write(map::ANS_NVME + ans::LINEAR_SQ_CTRL, &1u32.to_le_bytes());

    let registry = shared.snapshot_registry().unwrap();
    assert!(registry.disks.iter().any(|disk| disk.id == "vmlab-ans"));
    let mut sections = Vec::new();
    for node in &registry.nodes {
        sections.extend(node.save().unwrap());
    }
    let names: Vec<&str> = sections.iter().map(|(name, _)| name.as_str()).collect();
    for name in ["apple/sart", "apple/ans"] {
        assert!(names.contains(&name), "{name} in {names:?}");
    }
    assembled.reset().unwrap();
    assert_eq!(read32(map::ANS_NVME + ans::BOOT_STATUS), 0);
    assert_eq!(read32(map::ANS_NVME + ans::LINEAR_SQ_CTRL), 0);
    assert_eq!(read32(map::SART + sart::CONFIG), 0);
    let mut saved = crate::snapshot::SavedSections::default();
    for (name, bytes) in sections {
        saved.insert(name, bytes);
    }
    for node in &registry.nodes {
        node.restore(&saved).unwrap();
    }
    assert_eq!(
        read32(map::ANS_NVME + ans::BOOT_STATUS),
        ans::BOOT_STATUS_OK
    );
    assert_eq!(read32(map::ANS_NVME + ans::LINEAR_SQ_CTRL), 1);
    assert_eq!(read32(map::SART + sart::CONFIG + 4), 0xff00_0001);

    // Program live admin queues, and leave a reply pending in the mailbox.
    let nvme = map::ANS_NVME;
    let write32 = |address, word: u32| bus.write(address, &word.to_le_bytes());
    write32(nvme + 0x24, 0x0001_0001); // AQA: two entries per queue.
    bus.write(nvme + 0x28, &(map::RAM + 0x20_0000).to_le_bytes());
    bus.write(nvme + 0x30, &(map::RAM + 0x20_1000).to_le_bytes());
    write32(nvme + 0x14, 0x0046_0001); // CC.EN.
    assert_eq!(read32(nvme + 0x1c), 1); // CSTS.RDY.
    send(EP_MGMT, with_kind(MGMT_SET_AP_PWR_STATE, u64::from(PWR_ON)));
    assert_eq!(
        read32(mbox + mailbox::I2A_CONTROL) & mailbox::CONTROL_EMPTY,
        0
    );

    let domain = map::PMGR + pmgr::PS_ANS2;
    let disabled = (1 << 30) | pmgr::PS_ACTIVE;
    write32(domain, disabled);
    write32(
        map::PMGR_MINI + pmgr::PS_ANS2,
        pmgr::PS_RESET | pmgr::PS_ACTIVE,
    );
    assert_eq!(read32(nvme + 0x1c), 1);
    write32(domain, pmgr::PS_RESET | disabled);
    assert_eq!(read32(domain) & pmgr::PS_RESET, pmgr::PS_RESET);
    for offset in [0x14, 0x1c, 0x24, ans::BOOT_STATUS, ans::LINEAR_SQ_CTRL] {
        assert_eq!(read32(nvme + offset), 0, "ANS2 register {offset:#x}");
    }
    assert_eq!(bus_read64(bus, nvme + 0x28), 0);
    assert_eq!(bus_read64(bus, nvme + 0x30), 0);
    assert_eq!(read32(map::ANS_ASC + asc::CPU_CTRL), 0);
    assert_eq!(levels(), [1, 0, 1, 0]);
    assert!(poll().is_empty());
    for n in 0..3 {
        assert_eq!(read32(map::SART + sart::CONFIG + 4 * n), 0);
        assert_eq!(read32(map::SART + sart::PADDR + 4 * n), 0);
    }
    write32(domain, disabled);
    write32(domain, pmgr::PS_ACTIVE);
    write32(map::ANS_ASC + asc::CPU_CTRL, asc::CPU_CTRL_START);
    assert_eq!(
        poll(),
        vec![(EP_MGMT, with_kind(MGMT_HELLO, 11 | (12 << 16)))]
    );
}

/// Card #2738 (phase macos-m1, MC6p): the three SPMI controllers of the
/// M1 are in the map where V4 checks the nodes `nub-spmi`, `nub-spmi1` and
/// `aop-spmi1`, each drives the AIC line of its node's second interrupt,
/// and the two that have no slave answer a made-up command with no
/// acknowledge. All three are sections of a snapshot.
#[test]
fn the_three_spmi_controllers_are_in_the_map_and_drive_their_aic_lines() {
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path());
    let expects = model_map(&desc);
    let assembled = assemble(&desc).unwrap();
    let shared = &assembled.shared;
    let bus = shared.mmio_bus();
    let read32 = |address: u64| {
        let mut word = [0u8; 4];
        bus.read(address, &mut word);
        u32::from_le_bytes(word)
    };
    let write32 = |address: u64, value: u32| bus.write(address, &value.to_le_bytes());
    let hw =
        |irq: usize| read32(map::AIC + aic::HW_STATE + (irq / 32 * 4) as u64) >> (irq % 32) & 1;
    let controller_mask = spmi::IRQ_MASK + 4 * spmi::CONTROLLER_WORD as u64;
    let controller_flag = spmi::IRQ_FLAG + 4 * spmi::CONTROLLER_WORD as u64;
    for (index, (path, at, irq, slave)) in [
        ("/arm-io/nub-spmi", map::SPMI, map::SPMI_IRQ, true),
        (
            "/arm-io/nub-spmi1",
            map::NUB_SPMI1,
            map::NUB_SPMI1_IRQ,
            false,
        ),
        (
            "/arm-io/aop-spmi1",
            map::AOP_SPMI1,
            map::AOP_SPMI1_IRQ,
            false,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let expect = expects
            .iter()
            .find(|expect| expect.path == path)
            .expect("V4 checks the node");
        // Card #2778 (MC6z): the second `reg` is the second queue, which
        // says that it holds nothing.
        let queue2 = map::SPMI_QUEUE2[index];
        assert_eq!(expect.regs, [(0, at), (1, queue2)], "{path}");
        assert_eq!(
            read32(queue2 + spmi::STATUS),
            spmi::STATUS_RX_EMPTY | spmi::STATUS_TX_EMPTY,
            "{path}"
        );
        assert_eq!(read32(queue2 + spmi::REPLY), 0, "{path}");
        assert_eq!(expect.interrupts, [(1, irq as u32)], "{path}");
        assert_eq!(
            read32(at + spmi::STATUS),
            spmi::STATUS_RX_EMPTY | spmi::STATUS_TX_EMPTY,
            "{path}"
        );
        // A made-up wakeup of slave 0xf with the notify bit.
        assert_eq!(hw(irq), 0, "{path}");
        write32(at + controller_mask, spmi::IRQ_NOTIFY);
        write32(
            at + spmi::CMD,
            u32::from(spmi::OPC_WAKEUP) | u32::from(pmic::SID) << 8 | spmi::CMD_NOTIFY,
        );
        assert_eq!(hw(irq), 1, "{path}");
        let reply = read32(at + spmi::REPLY);
        assert_eq!(reply & spmi::REPLY_ACK != 0, slave, "{path}");
        let failed = read32(at + controller_flag) & spmi::IRQ_ACK_FAIL != 0;
        assert_eq!(failed, !slave, "{path}");
        write32(at + controller_flag, spmi::IRQ_NOTIFY);
        assert_eq!(hw(irq), 0, "{path}");
    }
    let registry = shared.snapshot_registry().unwrap();
    let mut sections = Vec::new();
    for node in &registry.nodes {
        sections.extend(node.save().unwrap());
    }
    let names: Vec<&str> = sections.iter().map(|(name, _)| name.as_str()).collect();
    for name in [
        "apple/spmi@23d0d9300",
        "apple/spmi@23d0e1300",
        "apple/spmi@24a829300",
    ] {
        assert!(names.contains(&name), "{name} in {names:?}");
    }
    // A reset of the machine masks the lines again.
    write32(map::NUB_SPMI1 + controller_mask, spmi::IRQ_NOTIFY);
    assembled.reset().unwrap();
    assert_eq!(read32(map::NUB_SPMI1 + controller_mask), 0);
}

/// Card #2784 (MC7b): the SPI controller of the NOR flash is in the map
/// where the tree's `spi1` names it, on its AIC line, and the flash on its
/// bus holds the empty NVRAM store at the offset that the fills write into
/// `reg` of the node `anvram` (V3g). Its chip select is pin 45 of
/// `pinctrl_ap` as an output, as the macOS driver drives it, and not the
/// controller's own pin register. A program through the bus changes the
/// flash, a reset of the machine keeps it, and both are sections of a
/// snapshot.
#[test]
fn the_nor_flash_behind_the_spi_controller_holds_the_nvram_store() {
    use vmlab_hv_devices::apple::spi::{self, nor};
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path());
    let expects = model_map(&desc);
    let expect = expects
        .iter()
        .find(|expect| expect.path == "/arm-io/spi1")
        .expect("V4 checks the node");
    assert_eq!(expect.regs, [(0, map::SPI1)]);
    assert_eq!(expect.interrupts, [(0, map::SPI1_IRQ as u32)]);
    let assembled = assemble(&desc).unwrap();
    let shared = &assembled.shared;
    let bus = shared.mmio_bus();
    let read32 = |offset: u64| {
        let mut word = [0u8; 4];
        bus.read(map::SPI1 + offset, &mut word);
        u32::from_le_bytes(word)
    };
    let write32 = |offset: u64, value: u32| bus.write(map::SPI1 + offset, &value.to_le_bytes());
    let hw = || {
        let mut word = [0u8; 4];
        let irq = map::SPI1_IRQ;
        bus.read(map::AIC + aic::HW_STATE + (irq / 32 * 4) as u64, &mut word);
        u32::from_le_bytes(word) >> (irq % 32) & 1
    };
    let select = |low: bool| {
        let value = pinctrl::MODE_OUT << pinctrl::MODE_SHIFT | u32::from(!low);
        bus.write(
            map::PINCTRL[0].0 + pinctrl::pin_register(map::SPI1_CS_PIN),
            &value.to_le_bytes(),
        );
    };
    // The controller's own pin register selects nothing on this board.
    write32(spi::PIN, 0);
    write32(spi::RXCNT, 1);
    write32(spi::CTRL, spi::CTRL_RUN);
    assert_eq!(read32(spi::RXDATA), 0xff);
    // One selection: the bytes out, then `count` bytes back.
    let command = |out: &[u8], count: u32| -> Vec<u8> {
        select(true);
        write32(spi::CTRL, spi::CTRL_TX_RESET | spi::CTRL_RX_RESET);
        write32(spi::TXCNT, out.len() as u32);
        for byte in out {
            write32(spi::TXDATA, u32::from(*byte));
        }
        write32(spi::CTRL, spi::CTRL_RUN);
        write32(spi::RXCNT, count);
        let mut back = Vec::new();
        while back.len() < count as usize {
            back.push(read32(spi::RXDATA) as u8);
        }
        write32(spi::CTRL, 0);
        select(false);
        back
    };
    let at = nvram::FLASH_OFFSET.to_be_bytes();
    let read = [nor::READ, at[1], at[2], at[3]];
    assert_eq!(command(&[nor::READ_ID], 3), nvram::FLASH_ID);
    // The store: more than the receive FIFO holds in one transfer.
    let bank = nvram::empty_bank();
    assert_eq!(command(&read, 40), bank[..40]);
    assert_eq!(nvram::flash_reg().len(), 8);
    // Below the store the flash is erased.
    assert_eq!(
        command(&[nor::READ, at[1] - 1, 0xff, 0xff], 2),
        [0xff, bank[0]]
    );
    // The interrupt of a finished count reaches the AIC.
    assert_eq!(hw(), 0);
    write32(spi::IF_XFER, !0);
    write32(spi::IE_XFER, spi::XFER_TXCOMPLETE);
    command(&[nor::WRITE_ENABLE], 0);
    assert_eq!(hw(), 1);
    write32(spi::IF_XFER, !0);
    assert_eq!(hw(), 0);
    write32(spi::IE_XFER, 0);
    // A program of a made-up byte over the first byte of the store.
    let changed = bank[0] & 0x0f;
    command(&[nor::PROGRAM, at[1], at[2], at[3], changed], 0);
    assert_eq!(command(&read, 1), [changed]);
    let registry = shared.snapshot_registry().unwrap();
    let mut sections = Vec::new();
    for node in &registry.nodes {
        sections.extend(node.save().unwrap());
    }
    let names: Vec<&str> = sections.iter().map(|(name, _)| name.as_str()).collect();
    for name in ["apple/spi1", "apple/spinor"] {
        assert!(names.contains(&name), "{name} in {names:?}");
    }
    // A reset of the machine releases the flash, in the middle of a
    // command here, and keeps its content.
    select(true);
    write32(spi::TXCNT, 1);
    write32(spi::TXDATA, u32::from(nor::READ));
    write32(spi::CTRL, spi::CTRL_RUN);
    assembled.reset().unwrap();
    assert_eq!(read32(spi::PIN), spi::PIN_CS);
    assert_eq!(command(&read, 1), [changed]);
}

/// Which type C ports' controllers say that a device is in the port (MC7d,
/// Y17). On the m1n1 path both do, as card Z13 made them. Under a macOS
/// kernel collection a port's controller says so only for what the
/// description puts into the port: a USB network adapter, the first into
/// port 0 and the second into port 1, or the hub of the USB keyboard and
/// the tablet in port 0. The assembled machine of the m1n1 path has a
/// device in both.
#[test]
fn a_port_controller_under_macos_reports_a_device_only_for_an_occupied_port() {
    let dir = tempfile::tempdir().unwrap();
    let linux = description(dir.path());
    assert!(typec_occupied(&linux, 0) && typec_occupied(&linux, 1));
    let assembled = assemble(&linux).unwrap();
    let registry = assembled.shared.snapshot_registry().unwrap();
    let mut sections = Vec::new();
    for node in &registry.nodes {
        sections.extend(node.save().unwrap());
    }
    for name in ["apple/hpm0", "apple/hpm1"] {
        let (_, bytes) = sections.iter().find(|(id, _)| id == name).unwrap();
        let state: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        assert_eq!(state["attached"], true, "{name}");
    }

    // The files of a kernel collection are the user's: the rule reads the
    // description alone.
    let mut macos = linux.clone();
    macos.boot = serde_json::from_value(serde_json::json!({
        "kind": "apple_kernel_collection",
        "kernelcache": dir.path().join("kernel"),
        "trust_cache": dir.path().join("trust"),
        "sep_firmware": dir.path().join("sep"),
    }))
    .unwrap();
    assert!(!typec_occupied(&macos, 0) && !typec_occupied(&macos, 1));
    let nic = |mac: &str| -> vmlab_hv_proto::machine::Nic {
        serde_json::from_value(serde_json::json!({
            "model": "lan7800", "mac": mac,
            "attachment": {"kind": "stream", "socket": dir.path().join("s.sock")},
        }))
        .unwrap()
    };
    let mut one = macos.clone();
    one.nics = vec![nic("52:54:00:12:34:57")];
    assert!(typec_occupied(&one, 0) && !typec_occupied(&one, 1));
    one.nics.push(nic("52:54:00:12:34:58"));
    assert!(typec_occupied(&one, 0) && typec_occupied(&one, 1));
    let mut input = macos.clone();
    input.usb_keyboard = true;
    assert!(typec_occupied(&input, 0) && !typec_occupied(&input, 1));
    let mut sound = macos.clone();
    sound.audio = Some(
        serde_json::from_value(serde_json::json!({
            "device": "usb", "node_name": "n", "node_description": "d",
        }))
        .unwrap(),
    );
    assert!(typec_occupied(&sound, 0) && !typec_occupied(&sound, 1));
}

/// A machine that armed its sleep (card #3105), with a keyboard that may
/// wake it in a suspended port behind the first type C port, and the wake
/// source of that port masked or left on.
fn asleep_with_keyboard(dir: &Path, masked: bool) -> crate::virt::Assembled {
    use vmlab_hv_devices::usb::{Keyboard, SetupPacket, UsbDevice};
    let assembled = assemble(&with_display(dir)).unwrap();
    let shared = &assembled.shared;
    let apple = shared.virt.get().unwrap().apple.as_ref().unwrap();
    let mut keyboard = Keyboard::new("kbd");
    let remote_wakeup = SetupPacket {
        request_type: 0,
        request: 3,
        value: 1,
        index: 0,
        length: 0,
    };
    keyboard.control(remote_wakeup, &[]);
    let port = RootPorts::of(false).hub;
    {
        let mut xhci = apple.xhci[0].lock();
        let _ = xhci.detach(port);
        xhci.attach(port, Box::new(keyboard)).unwrap();
        // The port enters U3 (a write of its link state with the strobe),
        // and the controller stands still.
        let portsc = 0x440 + (u64::from(port) - 1) * 16;
        xhci.write(portsc, &(0x200u32 | (1 << 16) | (3 << 5)).to_le_bytes());
    }
    let bit = 1u32 << (s2r::SOURCE_USB % 32);
    let mask = map::AOP_WAKE + s2r::MASK + 4 * (s2r::SOURCE_USB / 32) as u64;
    let bus = shared.mmio_bus();
    bus.write(mask, &if masked { bit } else { !bit }.to_le_bytes());
    bus.write(map::PMGR_MINI + s2r::TIMER, &1u32.to_le_bytes());
    assembled
}

/// Whether the wake status of `source` is set.
fn woken_by(assembled: &crate::virt::Assembled, source: usize) -> bool {
    let mut word = [0u8; 4];
    let status = map::AOP_WAKE + s2r::STATUS + 4 * (source / 32) as u64;
    assembled.shared.mmio_bus().read(status, &mut word);
    u32::from_le_bytes(word) & (1 << (source % 32)) != 0
}

/// Card #3105: a key of a suspended keyboard behind the first type C port
/// wakes the sleeping machine when the guest left the source of that port
/// on, and the status word then names the port.
#[test]
fn a_key_wakes_the_machine_when_the_guest_left_the_source_of_its_port_on() {
    for masked in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let assembled = asleep_with_keyboard(dir.path(), masked);
        let virt = assembled.shared.virt.get().unwrap();
        let apple = virt.apple.as_ref().unwrap();
        assert!(!apple.usb_wakes(), "no key yet");
        apple.xhci[0].lock().inject_key("a", true).unwrap();
        assert_eq!(apple.usb_wakes(), !masked);
        assert_eq!(apple.sleep.lock().armed(), masked);
        assert_eq!(woken_by(&assembled, s2r::SOURCE_USB), !masked);
    }
}

/// Card #3105: the wake that the host asks for presses a key, so that the
/// guest finds an input report and turns its display on. When the guest
/// masked the source of the keyboard's port, the SMC wakes it.
#[test]
fn the_wake_of_the_host_presses_a_key() {
    for masked in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let assembled = asleep_with_keyboard(dir.path(), masked);
        let virt = assembled.shared.virt.get().unwrap();
        let apple = virt.apple.as_ref().unwrap();
        apple.wake();
        assert!(!apple.sleep.lock().armed());
        assert_eq!(woken_by(&assembled, s2r::SOURCE_USB), !masked);
        assert_eq!(woken_by(&assembled, s2r::SOURCE_SMC), masked);
        let mut keyboard = apple.xhci[0].lock();
        let keyboard = keyboard.detach(RootPorts::of(false).hub).unwrap();
        assert!(keyboard.remote_wakeup(), "its reports wait for the guest");
    }
}

/// Card #3105: the alarm of the PMIC's clock wakes the sleeping machine when
/// the guest left its source on.
#[test]
fn the_alarm_of_the_clock_wakes_the_machine_when_the_guest_left_its_source_on() {
    let word = s2r::SOURCE_ALARM / 32;
    let bit = 1u32 << (s2r::SOURCE_ALARM % 32);
    for masked in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let assembled = assemble(&description(dir.path())).unwrap();
        let shared = &assembled.shared;
        let apple = shared.virt.get().unwrap().apple.as_ref().unwrap();
        let mask = map::AOP_WAKE + s2r::MASK + 4 * word as u64;
        let bus = shared.mmio_bus();
        bus.write(mask, &if masked { bit } else { !bit }.to_le_bytes());
        bus.write(map::PMGR_MINI + s2r::TIMER, &1u32.to_le_bytes());
        assert!(!apple.alarm_wakes(), "the alarm is off");
        // The next second of the counter, which the host's clock drives.
        let mut pmic = apple.pmic.lock();
        let next = (pmic.rtc_counter() >> pmic::RTC_SEC_SHIFT) as u32 + 1;
        pmic.bus_write(pmic::RTC_ALARM, &next.to_le_bytes());
        pmic.bus_write(pmic::RTC_ALARM_CTRL, &[pmic::RTC_ALARM_ENABLE]);
        drop(pmic);
        std::thread::sleep(std::time::Duration::from_millis(1100));
        assert_eq!(apple.alarm_wakes(), !masked);
        assert_eq!(apple.sleep.lock().armed(), masked);
    }
}

/// A reset of the machine starts its counter at 0 again (MC7d, Q46): the
/// system counter of an M1 counts from the reset of the SoC, and a kernel
/// that boots after a restart takes its time from it. The watchdog's sets
/// count from that 0, a CPU reads the count from it, and a fast IPI that
/// was deferred to a count of the time before the reset is gone.
#[test]
fn a_reset_of_the_machine_starts_the_counter_at_zero() {
    let dir = tempfile::tempdir().unwrap();
    let assembled = assemble(&description(dir.path())).unwrap();
    let shared = &assembled.shared;
    let virt = shared.virt.get().unwrap();
    let apple = virt.apple.as_ref().unwrap();
    let bus = shared.mmio_bus();
    let read32 = |address: u64| {
        let mut word = [0u8; 4];
        bus.read(address, &mut word);
        u32::from_le_bytes(word)
    };
    // The clock of an assembled machine stands still until it runs: 100
    // seconds after the power-on.
    let before = 100 * COUNTER_FREQUENCY;
    virt.clock.set_now_ns(100_000_000_000);
    assert_eq!(virt.clock.count(), before);
    assert_eq!(u64::from(read32(map::WDT + 0x10)), before);
    // Core 0 defers a fast IPI to itself: it waits for a count after
    // `before`.
    let el2 = State::reset_at_el2(0, cpu::model(0));
    apple
        .cores
        .register(0, &el2, cpu::IPI_CR, Some(0xffff))
        .unwrap();
    apple
        .cores
        .register(0, &el2, cpu::IPI_RR_LOCAL, Some(2 << 28))
        .unwrap();

    assembled.reset().unwrap();
    assert_eq!(virt.clock.count(), 0);
    assert_eq!(virt.clock.now_ns(), 0);
    assert_eq!(read32(map::WDT + 0x10), 0, "the watchdog counts from 0");
    assert_eq!(read32(map::WDT + 0x14), wdt::BOOT_TIMEOUT);
    // The CPU's own clock is host time from the machine's count at its
    // reset: seconds at most after 0, and far below the count before.
    let count = assembled.vcpus[0].lock().cpu().clock.count();
    assert!(count < 50 * COUNTER_FREQUENCY, "{count}");
    // The deferred IPI does not arrive at the count it waited for.
    virt.clock.set_now_ns(200_000_000_000);
    apple.cores.poll();
    assert_eq!(apple.cores.fiq(0).sources() & cpu::FIQ_FAST_IPI, 0);
}

/// Card Z12: the PMIC on the SPMI bus and the SMC behind its mailbox, where
/// the Linux tree has them. Linux's commands for a PMIC cell reach the
/// PMIC; the SMC wakes on AIC IRQs 400 to 403, answers `INITIALIZE` with
/// its SRAM, gives the host clock through `CLKM`, and its `MBSE` resets the
/// machine, or powers it off when the PMIC's shutdown flag is set. The
/// PMIC keeps its registers across a reset, and all four are sections of
/// a snapshot.
#[test]
fn the_smc_resets_or_powers_off_the_machine_by_the_pmic_flag_on_the_spmi_bus() {
    use vmlab_hv_devices::apple::rtkit::*;
    let dir = tempfile::tempdir().unwrap();
    let assembled = assemble(&description(dir.path())).unwrap();
    let shared = &assembled.shared;
    let virt = shared.virt.get().unwrap();
    let apple = virt.apple.as_ref().unwrap();
    let bus = shared.mmio_bus();
    let read32 = |address: u64| {
        let mut word = [0u8; 4];
        bus.read(address, &mut word);
        u32::from_le_bytes(word)
    };
    let write32 = |address: u64, value: u32| bus.write(address, &value.to_le_bytes());
    // Linux's spmi-apple-controller: an extended long write and read of
    // the PMIC at slave 0xf.
    let spmi_cmd = |opcode: u8, address: u16, len: u32| {
        u32::from(opcode)
            | u32::from(pmic::SID) << 8
            | u32::from(address) << 16
            | (len - 1)
            | spmi::CMD_ACTIVE
    };
    let pmic_write = |address: u16, byte: u8| {
        write32(
            map::SPMI + spmi::CMD,
            spmi_cmd(spmi::OPC_EXT_WRITEL, address, 1),
        );
        write32(map::SPMI + spmi::CMD, u32::from(byte));
        assert_ne!(read32(map::SPMI + spmi::REPLY) & spmi::REPLY_ACK, 0);
    };
    let pmic_read = |address: u16| {
        write32(
            map::SPMI + spmi::CMD,
            spmi_cmd(spmi::OPC_EXT_READL, address, 1),
        );
        read32(map::SPMI + spmi::REPLY);
        read32(map::SPMI + spmi::REPLY) as u8
    };
    assert_eq!(pmic_read(pmic::BOOT_STAGE), pmic::BOOT_STAGE_IBOOT_DONE);
    pmic_write(pmic::BOOT_STAGE, pmic::BOOT_STAGE_KERNEL_STARTED);

    let mbox = map::SMC + asc::MAILBOX;
    let hw =
        |irq: usize| read32(map::AIC + aic::HW_STATE + (irq / 32 * 4) as u64) >> (irq % 32) & 1;
    let send = |ep: u8, msg: u64| {
        bus.write(mbox + mailbox::A2I_SEND0, &msg.to_le_bytes());
        bus.write(mbox + mailbox::A2I_SEND1, &u64::from(ep).to_le_bytes());
    };
    let poll = || {
        let mut got = Vec::new();
        while read32(mbox + mailbox::I2A_CONTROL) & mailbox::CONTROL_EMPTY == 0 {
            let (lo, hi) = (
                bus_read64(bus, mbox + mailbox::I2A_RECV0),
                bus_read64(bus, mbox + mailbox::I2A_RECV1),
            );
            got.push((hi as u8, lo));
        }
        got
    };
    let boot = || {
        send(
            EP_MGMT,
            with_kind(MGMT_SET_IOP_PWR_STATE, u64::from(PWR_INIT)),
        );
        assert_eq!(
            hw(map::SMC_IRQ + mailbox::IRQ_RECV_NOT_EMPTY),
            1,
            "the HELLO"
        );
        assert_eq!(
            poll(),
            vec![(EP_MGMT, with_kind(MGMT_HELLO, 11 | (12 << 16)))]
        );
        send(EP_MGMT, with_kind(MGMT_HELLO_REPLY, 12 | (12 << 16)));
        send(EP_MGMT, with_kind(MGMT_EPMAP, EPMAP_MORE));
        send(EP_MGMT, with_kind(MGMT_EPMAP, (1 << 32) | EPMAP_LAST));
        for ep in SERVICES.into_iter().chain([smc::ENDPOINT]) {
            send(
                EP_MGMT,
                with_kind(MGMT_STARTEP, (u64::from(ep) << 32) | STARTEP_FLAG),
            );
        }
        send(EP_MGMT, with_kind(MGMT_SET_AP_PWR_STATE, u64::from(PWR_ON)));
        poll();
        send(smc::ENDPOINT, u64::from(smc::MSG_INITIALIZE));
        assert_eq!(poll(), vec![(smc::ENDPOINT, map::SMC_SRAM + smc::SHMEM)]);
    };
    boot();
    // The system log's entry, in the SRAM through the bus.
    let mut entry = [0u8; 0x40];
    bus.read(map::SMC_SRAM + smc::SERVICE_BUFFERS + 0x1000, &mut entry);
    assert!(entry[0x20..].starts_with(b"the SMC is on (1)"));
    let command = |cmd: u8, name: &[u8; 4], size: u64| {
        send(
            smc::ENDPOINT,
            u64::from(cmd) | size << 16 | 1 << 12 | u64::from(smc::key(name)) << 32,
        );
        let got = poll();
        assert_eq!(got.len(), 1, "{got:x?}");
        got[0].1
    };
    // CLKM, 6 bytes in the shared buffer: the host clock with the offset.
    let answer = command(smc::MSG_READ_KEY, b"CLKM", 6);
    assert_eq!(answer as u8, 0);
    let mut clkm = [0u8; 8];
    bus.read(map::SMC_SRAM + smc::SHMEM, &mut clkm[..6]);
    let mut offset = [0u8; 8];
    for (n, byte) in offset[..6].iter_mut().enumerate() {
        *byte = pmic_read(pmic::RTC_OFFSET + n as u16);
    }
    let seconds = (u64::from_le_bytes(clkm) + u64::from_le_bytes(offset)) >> 15;
    let host = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    assert!(host.abs_diff(seconds) <= 2, "{seconds} against {host}");
    // MBSE = phra, as macsmc-reboot's restart writes it.
    let mbse = |action: &[u8; 4]| {
        bus.write(map::SMC_SRAM + smc::SHMEM, &smc::key(action).to_le_bytes());
        assert_eq!(command(smc::MSG_WRITE_KEY, b"MBSE", 4) as u8, 0);
    };
    mbse(b"phra");
    let events = apple.poll();
    assert!(events.reset && !events.power_off, "{events:?}");
    assembled.reset().unwrap();
    assert_eq!(
        pmic_read(pmic::BOOT_STAGE),
        pmic::BOOT_STAGE_IBOOT_DONE,
        "the boot stage ran again"
    );
    assert!(poll().is_empty(), "the SMC is parked again");
    boot();
    // The second entry of the system log, after the first.
    let mut second = [0u8; 0x40];
    bus.read(
        map::SMC_SRAM + smc::SERVICE_BUFFERS + 0x1000 + 0xa0,
        &mut second,
    );
    assert!(second[0x20..].starts_with(b"the SMC is on (2)"));
    // A power-off with the shutdown flag.
    pmic_write(pmic::SHUTDOWN_FLAG, pmic::SHUTDOWN_FLAG_BIT);
    mbse(b"off1");
    let events = apple.poll();
    assert!(events.power_off, "{events:?}");

    let registry = shared.snapshot_registry().unwrap();
    let mut sections = Vec::new();
    for node in &registry.nodes {
        sections.extend(node.save().unwrap());
    }
    let names: Vec<&str> = sections.iter().map(|(name, _)| name.as_str()).collect();
    for name in [
        "apple/pmic",
        "apple/spmi@23d0d9300",
        "apple/smc@23e400000",
        "apple/smc-sram@23fe00000",
    ] {
        assert!(names.contains(&name), "{name} in {names:?}");
    }
    assembled.reset().unwrap();
    assert_eq!(
        pmic_read(pmic::SHUTDOWN_FLAG),
        pmic::SHUTDOWN_FLAG_BIT,
        "non-volatile"
    );
    let mut saved = crate::snapshot::SavedSections::default();
    for (name, bytes) in sections {
        saved.insert(name, bytes);
    }
    for node in &registry.nodes {
        node.restore(&saved).unwrap();
    }
    assert_eq!(
        command(smc::MSG_READ_KEY, b"#KEY", 4) as u8,
        0,
        "initialized again"
    );
    let mut back = [0u8; 0x40];
    bus.read(
        map::SMC_SRAM + smc::SERVICE_BUFFERS + 0x1000 + 0xa0,
        &mut back,
    );
    assert_eq!(back, second, "the SRAM came back");
}

/// Card Z12: Linux 7.3 reads `ICH_VTR_EL2` at EL2 on an M1 core. It reads
/// 0 there and takes no write, and an EL1 read is no Apple row.
#[test]
fn ich_vtr_el2_reads_zero_at_el2_on_apple_m1() {
    use vmlab_hv_tcg_aarch64::State;
    let dir = tempfile::tempdir().unwrap();
    let mut desc = description(dir.path());
    desc.cpu_model = Some("apple-m1".into());
    let assembled = assemble(&desc).unwrap();
    let virt = assembled.shared.virt.get().unwrap();
    let apple = virt.apple.as_ref().unwrap();
    let el2 = State::reset_at_el2(0, cpu::model(0));
    assert_eq!(apple.cores.register(0, &el2, cpu::ICH_VTR, None), Some(0));
    assert_eq!(apple.cores.register(0, &el2, cpu::ICH_VTR, Some(1)), None);
    let el1 = State::reset(0);
    assert_eq!(apple.cores.register(0, &el1, cpu::ICH_VTR, None), None);
}

/// Card Z17: a description with the boot framebuffer as its display and
/// the USB keyboard and tablet.
fn with_display(dir: &Path) -> MachineDescription {
    let mut desc = description(dir);
    desc.display = Some(
        serde_json::from_value(serde_json::json!({
            "device": "apple-boot-fb", "pci": {"bus": 0, "device": 0, "function": 0},
            "rom": null,
        }))
        .unwrap(),
    );
    desc.usb_keyboard = true;
    desc.tablet = Some(PciAddress {
        bus: 0,
        device: 0,
        function: 0,
    });
    desc
}

/// Card Z17: the display is the boot framebuffer, and the keyboard and the
/// tablet need it.
#[test]
fn the_display_is_the_boot_framebuffer_and_the_input_needs_it() {
    let dir = tempfile::tempdir().unwrap();
    let good = with_display(dir.path());
    validate(&good).unwrap();
    crate::builder::validate(&good).unwrap();
    let mut only_display = good.clone();
    only_display.usb_keyboard = false;
    only_display.tablet = None;
    validate(&only_display).unwrap();
    let refused = |change: &dyn Fn(&mut MachineDescription), words: &str| {
        let mut desc = good.clone();
        change(&mut desc);
        let error = validate(&desc).unwrap_err().to_string();
        assert!(error.contains(words), "{error}");
    };
    refused(
        &|d| d.display.as_mut().unwrap().device = DisplayDevice::VirtioGpu,
        "`apple-boot-fb` at pci 00:00.0",
    );
    refused(
        &|d| d.display.as_mut().unwrap().pci.device = 2,
        "`apple-boot-fb` at pci 00:00.0",
    );
    refused(&|d| d.display = None, "need its display");
    refused(
        &|d| {
            d.display = None;
            d.tablet = None;
        },
        "need its display",
    );
    refused(
        &|d| d.tablet.as_mut().unwrap().device = 3,
        "its pci is 00:00.0",
    );
    refused(&|d| d.usb = d.tablet, "`usb` is not a part");
}

/// Card Z17: the scan-out shows the framebuffer of the video record, and
/// the keyboard and the tablet are in type C port 0 beside its adapter.
#[test]
fn the_scan_out_reads_the_video_record_and_the_input_is_in_type_c_port_0() {
    use vm_memory::GuestAddress;
    let dir = tempfile::tempdir().unwrap();
    let mut desc = with_display(dir.path());
    desc.nics = serde_json::from_value(serde_json::json!([
        {"model": "lan7800", "mac": "52:54:00:12:34:57",
         "attachment": {"kind": "stream", "socket": dir.path().join("switch.sock")}}
    ]))
    .unwrap();
    validate(&desc).unwrap();
    let assembled = assemble(&desc).unwrap();
    let shared = &assembled.shared;
    let video = shared.vga.lock().clone().expect("the display is the video");
    assert!(matches!(video, crate::display::Video::Apple(_)));
    assert!(video.scanout_active());
    // The framebuffer is where the video record of the boot arguments says.
    let ram = desc.memory_mib << 20;
    let file = macho(&[0x1f, 0x20, 0x03, 0xd5]);
    let stage = boot_stage(&file, &tree(&desc), ram, "", false).unwrap();
    let base = framebuffer_base(ram).unwrap();
    assert_eq!(stage.args.video.base, base);
    assert_eq!(base + FB_SIZE, map::RAM + ram);
    let (_, first) = video.frame();
    assert_eq!(
        (first.mode.width, first.mode.height),
        (FB_WIDTH as u32, FB_HEIGHT as u32)
    );
    assert!(first.pixels.iter().all(|&b| b == 0));
    // A pixel at (100, 50), as m1n1 writes `x8r8g8b8`.
    let at = base + 50 * FB_STRIDE + 100 * 4;
    assembled
        .ram
        .mem
        .write_slice(&[0x10, 0x20, 0x30, 0], GuestAddress(at))
        .unwrap();
    let (_, frame) = video.frame();
    assert_eq!(frame.damage.len(), 1);
    let i = (50 * FB_WIDTH as usize + 100) * 4;
    assert_eq!(&frame.pixels[i..i + 4], &[0x10, 0x20, 0x30, 0]);

    // PORTSC of the USB 2 root ports of port 0: the adapter and the hub of
    // the keyboard and the tablet are connected, and the root port after
    // them is free (Z17's F2); nothing is in port 1 but its own.
    let bus = shared.mmio_bus();
    let connected = |port: usize, root: u8| {
        let mut word = [0u8; 4];
        bus.read(
            map::DWC3[port] + 0x440 + u64::from(root - 1) * 0x10,
            &mut word,
        );
        u32::from_le_bytes(word) & 1 == 1
    };
    for root in [TABLET_PORT, INPUT_HUB_ROOT_PORT] {
        assert!(connected(0, root), "root port {root}");
    }
    assert!(
        !connected(0, INPUT_HUB_ROOT_PORT + 1),
        "one root port for both"
    );
    for root in [INPUT_HUB_ROOT_PORT, INPUT_HUB_ROOT_PORT + 1] {
        assert!(!connected(1, root), "root port {root} of port 1");
    }
    // The display's input reaches that xHCI.
    let xhci = shared.xhci.lock().clone().expect("the input controller");
    assert!(Arc::ptr_eq(&xhci, &assembled_xhci(&assembled, 0)));
    assert!(xhci.lock().has_keyboard());
}

/// The xHCI core of type C port `port` of an assembled machine.
fn assembled_xhci(assembled: &crate::virt::Assembled, port: usize) -> Arc<Mutex<XhciController>> {
    let virt = assembled.shared.virt.get().unwrap();
    virt.apple.as_ref().unwrap().xhci[port].clone()
}

/// Card #1555 (Z13's F3): the control socket unplugs the USB network
/// adapter of type C port 0 and plugs it back. The xHCI core's root port
/// follows, the port controller's status follows, and its interrupt
/// reaches the AIC through pin 106 of `pinctrl_ap` on IRQ 190, as Linux
/// sets the pin up (level low, group 0) and the mask of the cd321x. A port
/// with no adapter, or an adapter that is where it is asked to go, is
/// refused.
#[test]
fn the_control_socket_unplugs_and_plugs_the_adapter_and_the_port_controller_interrupts() {
    use vmlab_hv_devices::apple::cd321x;
    use vmlab_hv_devices::apple::i2c::{
        MRXFIFO, MTXFIFO, MTXFIFO_READ, MTXFIFO_START, MTXFIFO_STOP, SMSTA,
    };
    use vmlab_hv_proto::control::{Command, Event, Outcome};
    let dir = tempfile::tempdir().unwrap();
    // With the hub of the keyboard and the tablet (card #1554): the adapter
    // comes and goes beside it, in a root port of its own.
    let mut desc = with_display(dir.path());
    desc.nics = serde_json::from_value(serde_json::json!([
        {"model": "lan7800", "mac": "52:54:00:12:34:57",
         "attachment": {"kind": "stream", "socket": dir.path().join("switch.sock")}}
    ]))
    .unwrap();
    let assembled = assemble(&desc).unwrap();
    let shared = assembled.shared.clone();
    let events = Arc::new(Mutex::new(Vec::new()));
    {
        let events = events.clone();
        shared.set_event_sink(Arc::new(move |event: Event| events.lock().push(event)));
    }
    let bus = shared.mmio_bus();
    let write32 = |address: u64, value: u32| bus.write(address, &value.to_le_bytes());
    let read32 = |address: u64| {
        let mut word = [0u8; 4];
        bus.read(address, &mut word);
        u32::from_le_bytes(word)
    };
    let address = u32::from(map::HPM[0]);
    let smbus_read = |register: u8, len: u32| -> Vec<u8> {
        write32(map::I2C + SMSTA, 0xffff_ffff);
        write32(map::I2C + MTXFIFO, MTXFIFO_START | address << 1);
        write32(map::I2C + MTXFIFO, u32::from(register));
        write32(map::I2C + MTXFIFO, MTXFIFO_START | address << 1 | 1);
        write32(map::I2C + MTXFIFO, MTXFIFO_READ | MTXFIFO_STOP | (len + 1));
        (0..=len)
            .map(|_| read32(map::I2C + MRXFIFO) as u8)
            .collect()
    };
    let smbus_write = |register: u8, bytes: &[u8]| {
        write32(map::I2C + SMSTA, 0xffff_ffff);
        write32(map::I2C + MTXFIFO, MTXFIFO_START | address << 1);
        write32(map::I2C + MTXFIFO, u32::from(register));
        write32(map::I2C + MTXFIFO, bytes.len() as u32);
        for (at, byte) in bytes.iter().enumerate() {
            let stop = if at + 1 == bytes.len() {
                MTXFIFO_STOP
            } else {
                0
            };
            write32(map::I2C + MTXFIFO, u32::from(*byte) | stop);
        }
    };
    let status = || smbus_read(cd321x::STATUS, 4)[1] & 1;
    let pin = map::PINCTRL[0].0 + pinctrl::pin_register(map::HPM_PIN);
    let pending = map::PINCTRL[0].0 + pinctrl::pending_register(0, map::HPM_PIN);
    let bit = 1u32 << (map::HPM_PIN % 32);
    // Linux: the pin an input of group 0, level low; IRQ 190 to CPU 0.
    write32(
        pin,
        pinctrl::MODE_IRQ_LOW << pinctrl::MODE_SHIFT | pinctrl::INPUT_ENABLE,
    );
    let irq = map::PINCTRL_AP_IRQ as u64;
    write32(map::AIC + aic::TARGET_CPU + irq * 4, 1);
    write32(map::AIC + aic::MASK_CLR + irq / 32 * 4, 1 << (irq % 32));
    // The probe: the mask, and the events of power-on cleared.
    let mut mask = [0u8; cd321x::IRQ_WIDTH];
    mask[..8].copy_from_slice(&cd321x::EVENTS_OF_PLUG.to_le_bytes());
    smbus_write(cd321x::INT_MASK1, &mask);
    assert_eq!(read32(pending) & bit, bit, "the events of power-on");
    smbus_write(cd321x::INT_CLEAR1, &[0xff; cd321x::IRQ_WIDTH]);
    write32(pending, bit);
    assert_eq!(read32(pending) & bit, 0);
    assert_eq!(
        read32(pin) & pinctrl::DATA,
        pinctrl::DATA,
        "the pin is high"
    );
    // Swallow what the AIC took meanwhile.
    while read32(map::AIC + aic::EVENT) != 0 {}
    assert_eq!(status(), 1);

    let handler = crate::control::ControlHandler::new(crate::VmHandle::from_shared(shared.clone()));
    let xhci = assembled_xhci(&assembled, 0);
    assert!(!xhci.lock().port_free(TABLET_PORT));
    assert_eq!(
        handler.handle(Command::DeviceDel {
            id: "typec0".into()
        }),
        Outcome::Ok { status: None }
    );
    assert!(xhci.lock().port_free(TABLET_PORT), "the adapter left");
    assert!(
        !xhci.lock().port_free(INPUT_HUB_ROOT_PORT),
        "the hub stays in its root port"
    );
    assert!(
        xhci.lock().has_keyboard(),
        "the keyboard stays behind the hub"
    );
    assert!(events.lock().contains(&Event::DeviceDeleted {
        id: "typec0".into()
    }));
    assert_eq!(read32(pin) & pinctrl::DATA, 0, "the cd321x pulls the pin");
    assert_eq!(read32(pending) & bit, bit);
    assert_eq!(read32(map::AIC + aic::EVENT), aic::EVENT_IRQ | 190);
    assert_eq!(status(), 0, "no plug");
    smbus_write(cd321x::INT_CLEAR1, &[0xff; cd321x::IRQ_WIDTH]);
    write32(pending, bit);
    assert_eq!(read32(pending) & bit, 0, "the pin let go");

    let refused = |command: Command, code: vmlab_hv_proto::control::ErrorCode| match handler
        .handle(command)
    {
        Outcome::Error { code: got, .. } => assert_eq!(got, code),
        other => panic!("{other:?}"),
    };
    use vmlab_hv_proto::control::ErrorCode;
    refused(
        Command::DeviceDel {
            id: "typec0".into(),
        },
        ErrorCode::InvalidState,
    );
    refused(
        Command::DeviceDel {
            id: "typec1".into(),
        },
        ErrorCode::DeviceNotFound,
    );
    let add = |id: &str| Command::DeviceAdd {
        id: id.into(),
        driver: TYPEC_DRIVER.into(),
        bus: None,
        hostbus: 0,
        hostaddr: 0,
        hostport: String::new(),
    };
    refused(add("typec1"), ErrorCode::DeviceNotFound);
    // Without the host fields, as a client sends it.
    let command: Command = serde_json::from_value(serde_json::json!({
        "command": "device_add", "id": "typec0", "driver": "typec-adapter"
    }))
    .unwrap();
    assert_eq!(handler.handle(command), Outcome::Ok { status: None });
    assert!(!xhci.lock().port_free(TABLET_PORT), "the adapter is back");
    assert!(!xhci.lock().port_free(INPUT_HUB_ROOT_PORT), "the hub too");
    assert_eq!(read32(pending) & bit, bit, "the plug");
    assert_eq!(status(), 1);
    refused(add("typec0"), ErrorCode::InvalidState);
    // A reset keeps the adapter in its port.
    assembled.reset().unwrap();
    assert!(!xhci.lock().port_free(TABLET_PORT));
    assert_eq!(status(), 1);
}

/// Card Z15: the agent's port. `com2` of a description is the second
/// serial port at `serial@235208000` on AIC IRQ 607, a socket with no log,
/// in its own snapshot section; the ports are com1 and com2, each at most
/// once and in that order.
#[test]
fn com2_is_the_second_serial_port_on_irq_607_and_its_socket() {
    use std::io::{Read, Write};
    let dir = tempfile::tempdir().unwrap();
    let mut good = description(dir.path());
    let port = |com: &str, name: &str| serde_json::json!({"transport": com, "name": name, "socket": dir.path().join(name)});
    good.ports = serde_json::from_value(serde_json::json!([
        port("com1", "console"),
        port("com2", "agent")
    ]))
    .unwrap();
    validate(&good).unwrap();
    let mut alone = good.clone();
    alone.ports.remove(0);
    validate(&alone).unwrap();
    for ports in [
        serde_json::json!([port("com2", "a"), port("com1", "b")]),
        serde_json::json!([port("com2", "a"), port("com2", "b")]),
        serde_json::json!([port("virtio", "a")]),
    ] {
        let mut desc = good.clone();
        desc.ports = serde_json::from_value(ports).unwrap();
        let error = validate(&desc).unwrap_err().to_string();
        assert!(
            error.contains("com1, its first serial port, and com2"),
            "{error}"
        );
    }

    let assembled = assemble(&alone).unwrap();
    let virt = assembled.shared.virt.get().unwrap();
    let apple = virt.apple.as_ref().unwrap();
    let (second, _) = apple.agent.as_ref().expect("com2 is the second port");
    assert_eq!(
        vmlab_hv_devices::Snapshot::state_id(&*second.lock()),
        "apple/uart2"
    );
    let bus = assembled.shared.mmio_bus();
    let mut client = std::os::unix::net::UnixStream::connect(dir.path().join("agent")).unwrap();
    // The transmit interrupt of the second port reaches the AIC on 607.
    let irq = map::UART2_IRQ as u64;
    bus.write(map::AIC + aic::TARGET_CPU + irq * 4, &1u32.to_le_bytes());
    bus.write(
        map::AIC + aic::MASK_CLR + irq / 32 * 4,
        &(1u32 << (irq % 32)).to_le_bytes(),
    );
    bus.write(
        map::UART2 + uart::UCON,
        &uart::UCON_TXTHRESH_ENA.to_le_bytes(),
    );
    bus.write(map::UART2 + uart::UTXH, &u32::from(b'z').to_le_bytes());
    let mut word = [0u8; 4];
    bus.read(map::AIC + aic::EVENT, &mut word);
    assert_eq!(u32::from_le_bytes(word), aic::EVENT_IRQ | 607);
    let mut byte = [0u8; 1];
    client.read_exact(&mut byte).unwrap();
    assert_eq!(&byte, b"z", "what the guest sends reaches the socket");
    // What the host sends reaches the receive FIFO at the next poll.
    client.write_all(b"q").unwrap();
    let mut received = false;
    for _ in 0..10_000 {
        apple.poll();
        bus.read(map::UART2 + uart::UTRSTAT, &mut word);
        if u32::from_le_bytes(word) & uart::UTRSTAT_RXD != 0 {
            received = true;
            break;
        }
        std::thread::yield_now();
    }
    assert!(received, "the byte of the socket reaches the port");
    bus.read(map::UART2 + uart::URXH, &mut word);
    assert_eq!(u32::from_le_bytes(word), u32::from(b'q'));
    // The first port's log saw none of it.
    crate::background::drain_all();
    let log = std::fs::read(&alone.serial_log).unwrap_or_default();
    assert!(
        !log.contains(&b'z'),
        "the agent's bytes are not in the console log"
    );
}

/// P2 of card Z22: flat images of our own run on the machine's first core
/// under `apple-m1`, from the entry of a Mach-O at EL2 with the MMU off.
mod p2_z22 {
    use super::*;
    use crate::vcpu::Exit;
    use vmlab_hv_tcg_aarch64::sysreg::{encoding, reg};

    const CODE: u64 = map::IMAGE + 0x4000;
    /// The vectors of the image, 0x800 after its first word.
    const VECTORS: u64 = 0x800;
    /// `b .`
    const LOOP: u32 = 0x1400_0000;
    const WFI: u32 = 0xd503_207f;
    const ISB: u32 = 0xd503_3fdf;
    /// `msr daifclr, #4`: PSTATE.A clear.
    const UNMASK_SERROR: u32 = 0xd503_44ff;

    fn mrs(rt: u32, encoding: u16) -> u32 {
        0xd520_0000 | u32::from(encoding) << 5 | rt
    }

    fn msr(encoding: u16, rt: u32) -> u32 {
        0xd500_0000 | u32::from(encoding) << 5 | rt
    }

    /// `movz xd, #imm, lsl #shift`
    fn movz(rd: u32, imm: u16, shift: u32) -> u32 {
        0xd280_0000 | (shift / 16) << 21 | u32::from(imm) << 5 | rd
    }

    /// The machine of 1 vCPU under `apple-m1` with `program` at its entry,
    /// and `handler` at the vector of an SError from EL2 with SP_EL2.
    fn machine(dir: &Path, program: &[u32], handler: &[u32]) -> crate::virt::Assembled {
        let mut words = vec![0u32; 0xc00 / 4];
        words[..program.len()].copy_from_slice(program);
        let at = (VECTORS as usize + 0x380) / 4;
        words[at..at + handler.len()].copy_from_slice(handler);
        let code: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        let mut desc = description(dir);
        std::fs::write(dir.join("m1n1.macho"), macho(&code)).unwrap();
        desc.cpu_model = Some("apple-m1".into());
        assemble(&desc).unwrap()
    }

    /// Run the first vCPU until a `WFI` stops it, for at most `slices`
    /// slices: a count, not a time.
    fn run_to_wfi(
        assembled: &crate::virt::Assembled,
        slices: usize,
    ) -> vmlab_hv_tcg_aarch64::State {
        let mut vcpu = assembled.vcpus[0].lock();
        for _ in 0..slices {
            match vcpu.run(true) {
                Exit::Halt => {
                    let crate::vcpu::VcpuState::Aarch64(state) = vcpu.state().unwrap() else {
                        panic!("no aarch64 CPU");
                    };
                    return *state;
                }
                Exit::Again => {}
                other => panic!("the vCPU stopped: {other:?}"),
            }
        }
        panic!("the image did not reach its WFI");
    }

    /// N29: a load from an address inside `/arm-io` that no device decodes
    /// reads 0 and raises nothing (tier T3); a load from an address where
    /// the M1 maps nothing (64 GiB, above RAM) reads 0 and raises an SError
    /// on the core, taken at EL2 with HCR_EL2.AMO and PSTATE.A clear. The
    /// handler reads ESR_EL2, the three L2 error registers and ELR_EL2,
    /// then clears the fault bits by writing back what it read (bit 56 of
    /// the page's value makes them clear on a write of 1).
    #[test]
    fn an_access_where_the_m1_maps_nothing_raises_an_serror_with_the_l2_error_registers() {
        let hcr = encoding(3, 4, 1, 1, 0);
        let sts = encoding(3, 3, 15, 8, 0);
        let program = [
            0x1000_4000, // adr x0, #0x800
            msr(encoding(3, 4, 12, 0, 0), 0),
            mrs(1, hcr),
            0xb27b_0021, // orr x1, x1, #0x20: AMO
            msr(hcr, 1),
            UNMASK_SERROR,
            ISB,
            movz(11, 2, 32),   // x11 = 0x2_0000_0000, in /arm-io
            0xf940_016c,       // ldr x12, [x11]
            movz(2, 0x10, 32), // x2 = 0x10_0000_0000, mapped by nothing
            0xf940_0043,       // ldr x3, [x2]
            LOOP,
        ];
        let handler = [
            mrs(4, encoding(3, 4, 5, 2, 0)),
            mrs(5, sts),
            mrs(6, encoding(3, 3, 15, 9, 0)),
            mrs(7, encoding(3, 3, 15, 10, 0)),
            mrs(8, encoding(3, 4, 4, 0, 1)),
            msr(sts, 5),
            mrs(10, sts),
            WFI,
            LOOP,
        ];
        let dir = tempfile::tempdir().unwrap();
        let assembled = machine(dir.path(), &program, &handler);
        let state = run_to_wfi(&assembled, 64);
        assert_eq!(state.x(12), 0, "a T3 address reads 0");
        assert_eq!(state.x(3), 0, "an unmapped address reads 0");
        assert_eq!(state.x(4), 0xbf00_0000, "ESR_EL2: class 0x2F, IL, IDS");
        assert_eq!(
            state.x(8),
            CODE + 11 * 4,
            "ELR_EL2: the instruction after the load"
        );
        let sts_value = state.x(5);
        assert_ne!(sts_value & cpu::L2C_ERR_STS_ACCESS, 0);
        assert_eq!(sts_value & cpu::L2C_ERR_STS_RECURSIVE, 0);
        assert_ne!(sts_value & cpu::L2C_ERR_STS_SERROR, 0);
        assert_eq!(
            state.x(6),
            0x10_0000_0000 | 6 << 55,
            "a data read of core 0"
        );
        assert_eq!(state.x(7), 1);
        assert_eq!(
            state.x(10),
            sts_value & !(cpu::L2C_ERR_STS_ACCESS | cpu::L2C_ERR_STS_RECURSIVE),
            "the fault bits clear on a write of 1"
        );
        assert_eq!(state.context.el, 2);
        assert_eq!(
            state.system.regs[reg::SPSR_EL2] & 0x10f,
            0x009,
            "from EL2h with A clear"
        );
    }

    /// N29 on a core whose `L2C_ERR_STS` has its SError bit clear: the
    /// error registers take the fault, and no SError comes.
    #[test]
    fn without_the_serror_bit_the_fault_is_recorded_and_nothing_is_raised() {
        let sts = encoding(3, 3, 15, 8, 0);
        let program = [
            0x1000_4000, // adr x0, #0x800
            msr(encoding(3, 4, 12, 0, 0), 0),
            mrs(1, encoding(3, 4, 1, 1, 0)),
            0xb27b_0021, // orr x1, x1, #0x20: AMO
            msr(encoding(3, 4, 1, 1, 0), 1),
            mrs(5, sts),
            0x9258_f8a5, // and x5, x5, #~(1 << 39)
            msr(sts, 5),
            UNMASK_SERROR,
            ISB,
            movz(2, 0x10, 32),
            0xf940_0043, // ldr x3, [x2]
            ISB,
            mrs(6, sts),
            WFI,
            LOOP,
        ];
        let handler = [movz(9, 1, 0), WFI, LOOP];
        let dir = tempfile::tempdir().unwrap();
        let assembled = machine(dir.path(), &program, &handler);
        let state = run_to_wfi(&assembled, 64);
        assert_eq!(state.x(9), 0, "no SError");
        assert_eq!(state.pc(), CODE + 15 * 4);
        assert_eq!(state.x(6) & cpu::L2C_ERR_STS_SERROR, 0);
        assert_ne!(state.x(6) & cpu::L2C_ERR_STS_ACCESS, 0);
    }

    /// The image of N28: x5 holds a value, `CYC_OVRD` forces the power
    /// down in `WFI` (bits 25:24 3), with the return disabled (bit 0) when
    /// `lose` says so, and the core waits.
    fn deep_wfi(lose: bool) -> Vec<u32> {
        let cyc_ovrd = cpu::CYC_OVRD;
        let mut program = vec![
            movz(5, 0x1234, 0),
            mrs(1, cyc_ovrd),
            0xb268_0421, // orr x1, x1, #0x3000000
        ];
        if lose {
            program.push(0xb240_0021); // orr x1, x1, #1
        } else {
            program.push(0x927f_f821); // and x1, x1, #~1
        }
        program.extend([msr(cyc_ovrd, 1), ISB, WFI, LOOP]);
        program
    }

    /// N28: with the retention off, a `WFI` that waits loses the state of
    /// the core: when it wakes it is at its reset address (the first CPU's,
    /// the page of the entry, B5), at EL2 with every interrupt masked, its
    /// registers and its Apple registers at their reset values. With the
    /// retention on, as m1n1 runs it, the `WFI` keeps the state.
    #[test]
    fn a_wfi_that_powers_the_core_down_without_retention_wakes_at_the_reset_address() {
        let dir = tempfile::tempdir().unwrap();
        let assembled = machine(dir.path(), &deep_wfi(true), &[]);
        let state = run_to_wfi(&assembled, 64);
        assert_eq!(state.pc(), CODE, "the reset address");
        assert_eq!(state.x(5), 0, "the registers are lost");
        assert_eq!(state.context.el, 2);
        assert_eq!(state.daif, 0xf);
        let virt = assembled.shared.virt.get().unwrap();
        let cores = &virt.apple.as_ref().unwrap().cores;
        assert_eq!(
            cores.value(0, cpu::CYC_OVRD),
            Some(0x200_0000),
            "the page's reset value"
        );
        assert!(!cores.loses_state_in_wfi(0));
        // Woken, the core runs the image again from its first word.
        let again = run_to_wfi(&assembled, 64);
        assert_eq!(again.pc(), CODE);

        let dir = tempfile::tempdir().unwrap();
        let assembled = machine(dir.path(), &deep_wfi(false), &[]);
        let state = run_to_wfi(&assembled, 64);
        let image = deep_wfi(false);
        assert_eq!(
            state.pc(),
            CODE + (image.len() as u64 - 1) * 4,
            "after the WFI"
        );
        assert_eq!(state.x(5), 0x1234, "the state is kept");
    }

    /// Card #3095: made-up code counts its starts in RAM, arms the timer of
    /// the system sleep and powers its core down. The machine is then
    /// suspended with every CPU off, and it does not sleep before that. A
    /// `resume` of the host starts the first CPU at its reset address, with
    /// RAM as it was: the count goes on, and the guest sleeps again. A
    /// second CPU that never ran does not hold the sleep.
    #[test]
    fn the_armed_timer_suspends_the_machine_and_a_wake_starts_the_first_cpu_again() {
        use vmlab_hv_proto::control::RunState;
        const COUNT: u64 = map::IMAGE + 0x8000 + 0x100;
        let mut program = load(0, COUNT);
        program.extend([
            0xf940_0001, // ldr x1, [x0]
            0x9100_0421, // add x1, x1, #1
            0xf900_0001, // str x1, [x0]
        ]);
        program.extend(load(0, map::PMGR_MINI + s2r::TIMER));
        program.extend([movz(1, 1, 0), 0xb900_0001]); // str w1, [x0]
        program.extend(deep_wfi(true));
        let dir = tempfile::tempdir().unwrap();
        let assembled = machine(dir.path(), &program, &[]);
        let shared = &assembled.shared;
        let virt = shared.virt.get().unwrap();
        let handle = crate::vm::VmHandle::from_shared(shared.clone());
        assert_eq!(handle.resume().unwrap(), RunState::Running);
        let count = || {
            let mut count = [0u8; 8];
            assembled
                .ram
                .mem
                .read_slice(&mut count, vm_memory::GuestAddress(COUNT))
                .unwrap();
            u64::from_le_bytes(count)
        };
        let before = count();
        for start in 1..=2 {
            virt.poll(shared).unwrap();
            assert_eq!(shared.status(), RunState::Running, "the timer is not armed");
            assert_eq!(run_to_wfi(&assembled, 64).pc(), CODE);
            assert_eq!(count(), before + start);
            virt.poll(shared).unwrap();
            assert_eq!(shared.status(), RunState::Suspended);
            assert!(!virt.powered(0));
            let apple = virt.apple.as_ref().unwrap();
            assert!(apple.sleeps(&[true]));
            assert!(!apple.sleeps(&[false]), "it never sleeps two times");
            virt.poll(shared).unwrap();
            assert_eq!(shared.status(), RunState::Suspended, "nothing wakes it");
            assert_eq!(handle.resume().unwrap(), RunState::Running);
            assert!(virt.powered(0));
        }
    }

    /// Card #3118: the system counter goes on in the sleep, as XNU takes
    /// the time asleep from it, and the watchdog stands still. A pause and a
    /// snapshot operation stop both, and leave a machine that sleeps as it
    /// was.
    #[test]
    fn the_counter_goes_on_in_the_sleep_and_stands_still_in_a_pause() {
        use vmlab_hv_proto::control::RunState;
        const PART: std::time::Duration = std::time::Duration::from_millis(60);
        let mut program = load(0, map::PMGR_MINI + s2r::TIMER);
        program.extend([movz(1, 1, 0), 0xb900_0001]); // str w1, [x0]
        program.extend(deep_wfi(true));
        let dir = tempfile::tempdir().unwrap();
        let assembled = machine(dir.path(), &program, &[]);
        let shared = &assembled.shared;
        let virt = shared.virt.get().unwrap();
        let handle = crate::vm::VmHandle::from_shared(shared.clone());
        let bus = shared.mmio_bus();
        let watchdog = || {
            let mut count = [0u8; 4];
            bus.read(map::WDT + 0x10, &mut count);
            u32::from_le_bytes(count)
        };
        // How far the system counter goes in `PART` of host time.
        let goes = || {
            let before = virt.clock.now_ns();
            std::thread::sleep(PART);
            u128::from(virt.clock.now_ns() - before)
        };
        let part = PART.as_nanos();
        handle.resume().unwrap();
        assert!(goes() >= part);
        handle.pause().unwrap();
        let (count, dog) = (virt.clock.count(), watchdog());
        assert_eq!(goes(), 0, "a pause stops the counter");
        assert_eq!((virt.clock.count(), watchdog()), (count, dog));
        handle.resume().unwrap();
        run_to_wfi(&assembled, 64);
        virt.poll(shared).unwrap();
        assert_eq!(shared.status(), RunState::Suspended);
        let dog = watchdog();
        assert!(goes() >= part, "the sleep does not");
        assert_eq!(watchdog(), dog);
        assert_eq!(handle.pause(), Ok(RunState::Suspended));
        assert!(goes() >= part, "a machine that sleeps is not paused");
        // The thread of the CPU, which is off.
        let cpu = {
            let shared = shared.clone();
            std::thread::spawn(move || shared.park(0))
        };
        let seconds = std::time::Duration::from_secs(10);
        let was = shared.stop_for_snapshot(seconds).unwrap();
        assert_eq!(was, RunState::Suspended);
        assert_eq!(goes(), 0, "a snapshot has one count");
        shared.finish_snapshot(crate::snapshot::format::RUN_SUSPENDED);
        assert!(goes() >= part);
        assert_eq!(watchdog(), dog);
        assert_eq!(handle.resume().unwrap(), RunState::Running);
        assert!(goes() >= part);
        assert!(watchdog() > dog, "the watchdog goes on after the wake");
        cpu.join().unwrap();
    }

    /// Card #3105: a pause at the moment of the sleep waits until the
    /// machine is suspended. Between the two the machine would be paused
    /// with every CPU off, and nothing would start one again.
    #[test]
    fn a_pause_at_the_moment_of_the_sleep_leaves_a_machine_that_wakes() {
        use vmlab_hv_proto::control::RunState;
        let mut program = load(0, map::PMGR_MINI + s2r::TIMER);
        program.extend([movz(1, 1, 0), 0xb900_0001]); // str w1, [x0]
        program.extend(deep_wfi(true));
        let dir = tempfile::tempdir().unwrap();
        let assembled = machine(dir.path(), &program, &[]);
        let shared = &assembled.shared;
        let virt = shared.virt.get().unwrap();
        let handle = crate::vm::VmHandle::from_shared(shared.clone());
        handle.resume().unwrap();
        run_to_wfi(&assembled, 64);
        let mut pause = None;
        assert!(shared.suspend_guest_when(|| {
            let down = virt.power_down(virt.apple.as_ref().unwrap());
            let handle = crate::vm::VmHandle::from_shared(shared.clone());
            let (tx, rx) = std::sync::mpsc::channel();
            pause = Some(std::thread::spawn(move || {
                tx.send(()).unwrap();
                handle.pause()
            }));
            rx.recv().unwrap();
            // Time for a pause that does not wait.
            std::thread::sleep(std::time::Duration::from_millis(50));
            down
        }));
        assert_eq!(pause.unwrap().join().unwrap(), Ok(RunState::Suspended));
        assert!(!virt.powered(0));
        assert_eq!(handle.resume().unwrap(), RunState::Running);
        assert!(virt.powered(0), "the wake starts the first CPU");
    }

    /// Card #3095: an armed timer waits for a core that still runs.
    #[test]
    fn the_armed_timer_waits_for_a_core_that_keeps_its_state() {
        use vmlab_hv_proto::control::RunState;
        let mut program = load(0, map::PMGR_MINI + s2r::TIMER);
        program.extend([movz(1, 1, 0), 0xb900_0001]); // str w1, [x0]
        program.extend(deep_wfi(false));
        let dir = tempfile::tempdir().unwrap();
        let assembled = machine(dir.path(), &program, &[]);
        let shared = &assembled.shared;
        crate::vm::VmHandle::from_shared(shared.clone())
            .resume()
            .unwrap();
        run_to_wfi(&assembled, 64);
        let virt = shared.virt.get().unwrap();
        virt.poll(shared).unwrap();
        assert_eq!(shared.status(), RunState::Running);
        assert!(virt.powered(0));
    }

    /// `movk xd, #imm, lsl #shift`
    fn movk(rd: u32, imm: u16, shift: u32) -> u32 {
        0xf280_0000 | (shift / 16) << 21 | u32::from(imm) << 5 | rd
    }

    /// The instructions that load `value` into `xd`.
    fn load(rd: u32, value: u64) -> Vec<u32> {
        let mut words = vec![movz(rd, value as u16, 0)];
        for shift in [16, 32, 48] {
            let part = (value >> shift) as u16;
            if part != 0 {
                words.push(movk(rd, part, shift));
            }
        }
        words
    }

    /// Card #2755 (MC6t): made-up code on the first CPU starts CPU 1 the
    /// way m1n1's `smp_start_cpu` does (`src/smp.c`), and CPU 1 runs from
    /// the address given. The order: a 64-bit write of the reset address
    /// into the first word of the CPU's implementation registers (the
    /// address of `cpu-impl-reg`), a 32-bit write of bit `4 * cluster +
    /// core` into the system word at +0x4 of the CPU start block, and a
    /// 32-bit write of bit `core` into the start word of the cluster at
    /// +0x8 + 4 * cluster. Then m1n1 waits for a flag that the started CPU
    /// sets in RAM: here the code of CPU 1 writes its `MPIDR_EL1` there.
    #[test]
    fn made_up_code_starts_cpu_1_as_m1n1_does_and_it_runs_from_the_address_given() {
        const SECONDARY: u64 = CODE + 0x1000;
        /// The flag, in the data segment of the image.
        const FLAG: u64 = map::IMAGE + 0x8000 + 0x100;
        const STR_X1_X0: u32 = 0xf900_0001; // str x1, [x0]
        const STR_W1_X0_4: u32 = 0xb900_0401; // str w1, [x0, #4]
        const STR_W1_X0_8: u32 = 0xb900_0801; // str w1, [x0, #8]
        let mut first = load(0, cpu_impl(1));
        first.extend(load(1, SECONDARY));
        first.push(STR_X1_X0);
        first.extend(load(0, map::PMGR + pmgr::CPU_START));
        first.extend([movz(1, 1 << 1, 0), STR_W1_X0_4, STR_W1_X0_8, WFI, LOOP]);
        let mut second = load(0, FLAG);
        second.extend([
            mrs(1, encoding(3, 0, 0, 0, 5)), // MPIDR_EL1
            STR_X1_X0,
            movz(5, 0x5678, 0),
            WFI,
            LOOP,
        ]);
        let mut words = vec![0u32; 0x2000 / 4];
        words[..first.len()].copy_from_slice(&first);
        words[0x1000 / 4..0x1000 / 4 + second.len()].copy_from_slice(&second);
        let code: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        let dir = tempfile::tempdir().unwrap();
        let mut desc = description(dir.path());
        std::fs::write(dir.path().join("m1n1.macho"), macho(&code)).unwrap();
        desc.cpu_model = Some("apple-m1".into());
        desc.vcpus = 2;
        let assembled = assemble(&desc).unwrap();
        let shared = &assembled.shared;
        let virt = shared.virt.get().unwrap();
        let flag = || {
            let mut flag = [0u8; 8];
            assembled
                .ram
                .mem
                .read_slice(&mut flag, vm_memory::GuestAddress(FLAG))
                .unwrap();
            u64::from_le_bytes(flag)
        };

        // The first CPU does the three writes and waits.
        let state = run_to_wfi(&assembled, 64);
        assert_eq!(state.pc(), CODE + (first.len() as u64 - 1) * 4);
        let bus = shared.mmio_bus();
        assert_eq!(bus_read64(bus, cpu_impl(1)), SECONDARY, "no lock bit");
        let word = |offset: u64| {
            let mut word = [0u8; 4];
            bus.read(map::PMGR + pmgr::CPU_START + offset, &mut word);
            u32::from_le_bytes(word)
        };
        assert_eq!(word(pmgr::START_SYSTEM), 1 << 1);
        assert_eq!(word(pmgr::START_CLUSTER), 1 << 1);
        assert!(!virt.powered(1), "the machine starts it at its poll");
        assert_eq!(flag(), 0);

        // The machine starts CPU 1 at its next poll, at the address given.
        virt.poll(shared).unwrap();
        assert!(virt.powered(1));
        let mut vcpu = assembled.vcpus[1].lock();
        let crate::vcpu::VcpuState::Aarch64(start) = vcpu.state().unwrap() else {
            panic!("no aarch64 CPU");
        };
        assert_eq!(start.pc(), SECONDARY);
        assert_eq!(start.context.el, 2);
        // And CPU 1 runs its code from there, to its WFI.
        let state = (0..64)
            .find_map(|_| match vcpu.run(true) {
                Exit::Halt => {
                    let crate::vcpu::VcpuState::Aarch64(state) = vcpu.state().unwrap() else {
                        panic!("no aarch64 CPU");
                    };
                    Some(*state)
                }
                Exit::Again => None,
                other => panic!("CPU 1 stopped: {other:?}"),
            })
            .expect("CPU 1 did not reach its WFI");
        assert_eq!(state.pc(), SECONDARY + (second.len() as u64 - 1) * 4);
        assert_eq!(state.x(5), 0x5678);
        assert_eq!(flag() & 0xff_ffff, 1, "core 1 of cluster 0 set the flag");
    }

    /// P2 of card MC5 (phase macos-m1): the rows that rest on a trace of
    /// the macOS kernel ([`super::super::trace_rows::TRACE_ROWS`], mark TR)
    /// keep what an image at EL2 writes, each its own value, as the kernel
    /// writes them at EL2 before it reads them back.
    #[test]
    fn the_rows_of_the_trace_keep_what_an_image_at_el2_writes() {
        let rows = super::super::trace_rows::TRACE_ROWS;
        assert!(rows.len() <= 8, "one source and one result register each");
        let mut program = Vec::new();
        for (at, row) in rows.iter().enumerate() {
            let source = 1 + at as u32;
            program.push(movz(source, 0x100 + at as u16, 0));
            program.push(msr(row.encoding, source));
        }
        for (at, row) in rows.iter().enumerate() {
            program.push(mrs(10 + at as u32, row.encoding));
        }
        program.extend([WFI, LOOP]);
        let dir = tempfile::tempdir().unwrap();
        let assembled = machine(dir.path(), &program, &[]);
        let state = run_to_wfi(&assembled, 64);
        assert_eq!(state.context.el, 2);
        for (at, row) in rows.iter().enumerate() {
            assert_eq!(
                state.x(10 + at),
                0x100 + at as u64,
                "{} reads back what was written",
                row.name
            );
        }
    }
}

/// m1n1's `dart_search` (W2 `src/dart.c`) over the tables in `ram` of the
/// first TTBR `ttbr`: the bus address of the first page entry that points
/// at `address`. It reads neither table's last entry, as m1n1 does not.
fn m1n1_search(ram: &GuestRam, ttbr: u32, address: u64) -> Option<u64> {
    let read = |at: u64| -> u64 {
        ram.mem
            .read_obj::<u64>(vm_memory::GuestAddress(at))
            .unwrap()
    };
    let l1 = u64::from(ttbr & 0x7fff_ffff) << 12;
    for i in 0..0x7ffu64 {
        let first = read(l1 + 8 * i);
        if first & 1 == 0 {
            continue;
        }
        let l2 = first & 0xff_ffff_c000;
        for j in 0..0x7ffu64 {
            let entry = read(l2 + 8 * j);
            if entry & 1 != 0 && entry & 0xff_ffff_c000 == address {
                return Some((i << 25) | (j << 14));
            }
        }
    }
    None
}

/// P3 of card Z24 for the boot stage's tables (I9, I10): the ADT names
/// the four carveouts that m1n1 v1.9.9 reads for the T8103, `/vram` and
/// both DARTs; the carveouts and the tables are below the framebuffer and
/// outside `mem_size`; and in RAM after the boot stage each DART
/// translates its streams of `DISPLAY_STREAMS` through tables in which
/// m1n1's `dart_search` finds each region it maps for that stream at one
/// bus address, mapped to its end, as `dart_get_mapping` checks, and in
/// which a region of another stream is absent.
#[test]
fn the_boot_stage_maps_the_display_memory_in_both_darts_and_names_it_in_the_adt() {
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path());
    let ram = desc.memory_mib << 20;
    let memory = DisplayMemory::of(ram).unwrap();
    let back = adt::decode(&adt::encode(&tree(&desc)).unwrap()).unwrap();
    // The carveouts as m1n1 reads them: two 64-bit words each.
    let map_node = back.at("/chosen/carveout-memory-map").unwrap();
    let fb = framebuffer_base(ram).unwrap();
    let mut end = memory.tables + 6 * 0x4000;
    for (id, _) in CARVEOUTS {
        let value = map_node.property(&format!("region-id-{id}")).unwrap();
        assert_eq!(value.len(), 16);
        let address = u64::from_le_bytes(value[..8].try_into().unwrap());
        let size = u64::from_le_bytes(value[8..].try_into().unwrap());
        assert_eq!((address, size), (end, 0x4000), "region {id}");
        end += size;
    }
    assert_eq!(end, fb, "the carveouts end at the framebuffer");
    // `/vram`, a child of the root in its cells, is the framebuffer.
    let vram = back.at("/vram").unwrap().property("reg").unwrap();
    let words: Vec<u64> = vram
        .chunks(4)
        .map(|c| u64::from(u32::from_le_bytes(c.try_into().unwrap())))
        .collect();
    assert_eq!(
        (words[0] | words[1] << 32, words[2] | words[3] << 32),
        (fb, 0x30_0000)
    );
    for (name, base) in [("dart-dcp", map::DCP_DART), ("dart-disp0", map::DISP0_DART)] {
        let path = format!("/arm-io/{name}");
        assert_eq!(resolve(&back, &path), (base, dart::SIZE));
        assert_eq!(
            back.at(&path).unwrap().property("compatible"),
            Some(&b"dart,t8020\0"[..])
        );
    }
    // The last node still ends the tree (card Z1).
    assert_eq!(back.children.last().unwrap().name(), Some("vmlab"));
    let file = macho(&[0x1f, 0x20, 0x03, 0xd5]);
    let stage = boot_stage(&file, &tree(&desc), ram, "", false).unwrap();
    assert_eq!(stage.args.mem_size, memory.tables - map::RAM);
    assert!(stage.args.top_of_kernel_data < memory.tables);

    // The machine after the boot stage, as m1n1 and Linux find it.
    let assembled = assemble(&desc).unwrap();
    let bus = assembled.shared.mmio_bus();
    let read32 = |address: u64| {
        let mut word = [0u8; 4];
        bus.read(address, &mut word);
        u32::from_le_bytes(word)
    };
    let regions: Vec<(u64, u64)> = memory
        .carveouts
        .iter()
        .map(|(_, address, size)| (*address, *size))
        .chain([memory.vram])
        .collect();
    for (n, (base, sid)) in DISPLAY_STREAMS.into_iter().enumerate() {
        let sid = sid as u64;
        assert_ne!(read32(base + dart::reg::STREAMS_ENABLE) & (1 << sid), 0);
        assert_eq!(read32(base + dart::reg::TCR + 4 * sid), dart::TCR_TRANSLATE);
        let ttbr = read32(base + dart::reg::TTBR + 16 * sid);
        assert_eq!(ttbr, dart::ttbr(memory.l1(n)), "stream {n}");
        assert_eq!(read32(base + dart::reg::CONFIG) & dart::CONFIG_LOCK, 0);
        let mapped = memory.regions(n);
        for region in &regions {
            let (address, size) = *region;
            let found = m1n1_search(&assembled.ram, ttbr, address);
            if !mapped.contains(region) {
                assert_eq!(found, None, "stream {n} maps {address:#x}");
                continue;
            }
            let iova = found.unwrap_or_else(|| panic!("stream {n} lacks {address:#x}"));
            assert_eq!(iova, memory.iova(address));
            assert!(iova + size <= 0xfc00_0000, "inside the window of `iommus`");
            // The device model's walk agrees with m1n1's, to the end.
            let mut probe = Dart::new("probe", assembled.ram.device_mem.clone(), true);
            probe.set_boot_streams(&[(sid as usize, ttbr)]);
            for offset in [0, size / 2, size - 8] {
                assert_eq!(
                    probe.translate(sid as usize, iova + offset, true),
                    Ok(address + offset)
                );
            }
        }
    }
    // Stream 0 of each DART maps the framebuffer at the same bus address,
    // as m1n1 wants it (`src/display.c`).
    assert_eq!(
        m1n1_search(&assembled.ram, dart::ttbr(memory.l1(0)), fb),
        m1n1_search(&assembled.ram, dart::ttbr(memory.l1(1)), fb)
    );
    // m1n1 locks `dart-disp0`; a reset of the machine unlocks it, and the
    // boot stage's streams are back.
    bus.write(
        map::DISP0_DART + dart::reg::CONFIG,
        &dart::CONFIG_LOCK.to_le_bytes(),
    );
    bus.write(map::DISP0_DART + dart::reg::TTBR, &0u32.to_le_bytes());
    assert_eq!(
        read32(map::DISP0_DART + dart::reg::TTBR),
        dart::ttbr(memory.l1(1))
    );
    assembled.reset().unwrap();
    assert_eq!(
        read32(map::DISP0_DART + dart::reg::CONFIG) & dart::CONFIG_LOCK,
        0
    );
    assert_eq!(
        read32(map::DISP0_DART + dart::reg::TTBR + 16 * 4),
        dart::ttbr(memory.l1(2))
    );
}

/// Card Z24 (I4): the DCP's ASC is on the bus at `dcp@231c00000`, its
/// CPU stopped until the driver sets `RUN`; then its HELLO is in the
/// mailbox and recv-not-empty, the fourth of AIC IRQs 427 to 430, is high.
/// Both DARTs drive AIC IRQ 445. A reset stops the CPU again, and a
/// snapshot keeps the DCP and its DARTs.
#[test]
fn the_dcp_waits_for_run_on_its_mailbox_behind_aic_irqs_427_to_430() {
    use vmlab_hv_devices::apple::rtkit::*;
    let dir = tempfile::tempdir().unwrap();
    let assembled = assemble(&description(dir.path())).unwrap();
    let shared = &assembled.shared;
    let bus = shared.mmio_bus();
    let read32 = |address: u64| {
        let mut word = [0u8; 4];
        bus.read(address, &mut word);
        u32::from_le_bytes(word)
    };
    let hw =
        |irq: usize| read32(map::AIC + aic::HW_STATE + (irq / 32 * 4) as u64) >> (irq % 32) & 1;
    let levels = || (0..4).map(|n| hw(map::DCP_IRQ + n)).collect::<Vec<_>>();
    assert_eq!(levels(), [1, 0, 1, 0]);
    assert_ne!(
        read32(map::DCP + asc::CPU_STATUS) & asc::CPU_STATUS_STOPPED,
        0
    );
    let ctrl = read32(map::DCP + asc::CPU_CTRL);
    bus.write(
        map::DCP + asc::CPU_CTRL,
        &(ctrl | asc::CPU_CTRL_START).to_le_bytes(),
    );
    assert_eq!(levels(), [1, 0, 0, 1], "recv-not-empty: the HELLO");
    let mbox = map::DCP + asc::MAILBOX;
    assert_eq!(
        (
            bus_read64(bus, mbox + mailbox::I2A_RECV0),
            bus_read64(bus, mbox + mailbox::I2A_RECV1) as u8
        ),
        (with_kind(MGMT_HELLO, 11 | (12 << 16)), EP_MGMT)
    );
    // A fault in either DART raises the one line.
    assert_eq!(hw(map::DISP_DART_IRQ), 0);
    let registry = shared.snapshot_registry().unwrap();
    let mut sections = Vec::new();
    for node in &registry.nodes {
        sections.extend(node.save().unwrap());
    }
    let names: Vec<&str> = sections.iter().map(|(name, _)| name.as_str()).collect();
    for name in [
        "apple/dcp@231c00000",
        "apple/dart@23130c000",
        "apple/dart@231304000",
    ] {
        assert!(names.contains(&name), "{name} in {names:?}");
    }
    assembled.reset().unwrap();
    assert_eq!(read32(map::DCP + asc::CPU_CTRL), 0);
    assert_eq!(levels(), [1, 0, 1, 0]);
    // A snapshot from before card Z24 lacks the sections: they reset.
    let mut saved = crate::snapshot::SavedSections::default();
    for (name, bytes) in sections {
        if !name.starts_with("apple/dcp") && !name.starts_with("apple/dart@2313") {
            saved.insert(name, bytes);
        }
    }
    for node in &registry.nodes {
        node.restore(&saved).unwrap();
    }
    assert_eq!(read32(map::DCP + asc::CPU_CTRL), 0);
}

/// Card YC4 of phase macos-m1: the description lists the EPIC endpoints
/// that the DCP has beside its four. A description without the list is
/// the DCP of card Z24, a list is checked, and the DCP of the machine has
/// each listed endpoint in the map it gives the AP.
#[test]
fn the_dcp_maps_the_endpoints_that_the_description_lists() {
    use vmlab_hv_devices::apple::rtkit::*;
    use vmlab_hv_proto::machine::AppleDcpEndpoint;
    let dir = tempfile::tempdir().unwrap();
    let listed = |endpoints: &[AppleDcpEndpoint]| {
        let mut desc = description(dir.path());
        desc.apple_dcp_endpoints = endpoints.to_vec();
        desc
    };
    validate(&listed(&AppleDcpEndpoint::ALL)).unwrap();
    crate::builder::validate(&listed(&AppleDcpEndpoint::ALL)).unwrap();
    let twice = listed(&[
        AppleDcpEndpoint::Av,
        AppleDcpEndpoint::Hdcp,
        AppleDcpEndpoint::Av,
    ]);
    let error = validate(&twice).unwrap_err().to_string();
    assert!(error.contains("the endpoint `av` twice"), "{error}");
    let mut other = listed(&[AppleDcpEndpoint::Av]);
    other.machine = vmlab_hv_proto::machine::Machine::Virt;
    let error = crate::builder::validate(&other).unwrap_err().to_string();
    assert!(error.contains("of an apple machine"), "{error}");

    // The endpoints from 0x20 to 0x3f in the map of the machine's DCP.
    let mapped = |endpoints: &[AppleDcpEndpoint]| {
        let assembled = assemble(&listed(endpoints)).unwrap();
        let bus = assembled.shared.mmio_bus();
        let mbox = map::DCP + asc::MAILBOX;
        let send = |msg: u64| {
            bus.write(mbox + mailbox::A2I_SEND0, &msg.to_le_bytes());
            bus.write(mbox + mailbox::A2I_SEND1, &u64::from(EP_MGMT).to_le_bytes());
        };
        let recv = || {
            let msg = bus_read64(bus, mbox + mailbox::I2A_RECV0);
            assert_eq!(bus_read64(bus, mbox + mailbox::I2A_RECV1) as u8, EP_MGMT);
            msg
        };
        bus.write(map::DCP + asc::CPU_CTRL, &asc::CPU_CTRL_START.to_le_bytes());
        assert_eq!(recv(), with_kind(MGMT_HELLO, 11 | (12 << 16)));
        send(with_kind(MGMT_HELLO_REPLY, 12 | (12 << 16)));
        let system = recv();
        assert_eq!((system >> 32) & 7, 0, "the group of the system endpoints");
        send(with_kind(MGMT_EPMAP, EPMAP_MORE));
        let group = recv();
        assert_eq!((group >> 32) & 7, 1, "the group from 0x20");
        assert_ne!(group & EPMAP_LAST, 0);
        (0..32u8)
            .filter(|bit| group & (1 << bit) != 0)
            .map(|bit| 0x20 + bit)
            .collect::<Vec<u8>>()
    };
    assert_eq!(mapped(&[]), asc::DCP_ENDPOINTS);
    assert_eq!(
        mapped(&[AppleDcpEndpoint::Remotealloc, AppleDcpEndpoint::Dcpexpert]),
        [0x20, 0x22, 0x23, 0x28, 0x2d, 0x37]
    );
    assert_eq!(
        mapped(&AppleDcpEndpoint::ALL),
        (0x20..=0x2d).chain([0x37]).collect::<Vec<u8>>()
    );
}

/// Card #2878 (MS6b): under a macOS kernel collection the DCP leaves the
/// endpoints of [`DCP_ENDPOINT_REMOVALS`] out of its map, `hdcp` first,
/// and keeps the others of the list in their order; under m1n1 it keeps
/// the list as it is. Each row has a reason for the boot log, and no
/// endpoint has two rows.
#[test]
fn a_macos_boot_leaves_the_removed_dcp_endpoints_out_of_the_map() {
    use vmlab_hv_proto::machine::AppleDcpEndpoint;
    let listed = [
        AppleDcpEndpoint::Test,
        AppleDcpEndpoint::Hdcp,
        AppleDcpEndpoint::Dpavctrl,
    ];
    let (kept, removed) = dcp_endpoints(&listed, true);
    assert_eq!(kept, [AppleDcpEndpoint::Test, AppleDcpEndpoint::Dpavctrl]);
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].endpoint, AppleDcpEndpoint::Hdcp);

    // Under m1n1 nothing is left out.
    let (kept, removed) = dcp_endpoints(&listed, false);
    assert_eq!(kept, listed);
    assert!(removed.is_empty());

    // A list without a removed endpoint is kept whole.
    let (kept, removed) = dcp_endpoints(&[AppleDcpEndpoint::Av], true);
    assert_eq!(kept, [AppleDcpEndpoint::Av]);
    assert!(removed.is_empty());

    // The whole list less the rows, in the order of the numbers.
    let (kept, removed) = dcp_endpoints(&AppleDcpEndpoint::ALL, true);
    assert_eq!(kept.len() + removed.len(), AppleDcpEndpoint::ALL.len());
    assert!(
        kept.iter()
            .all(|e| removed.iter().all(|r| r.endpoint != *e))
    );

    let mut seen = std::collections::BTreeSet::new();
    for row in DCP_ENDPOINT_REMOVALS {
        assert!(seen.insert(row.endpoint), "{row:?} twice");
        assert!(row.reason.contains("MS6b"), "{row:?}");
    }
}

/// Card YC3 of phase macos-m1 (MC16, YD7): the second display coprocessor
/// is on the bus at `dcp@271c00000`, its CPU stopped until the driver sets
/// `RUN`; then its HELLO is in the mailbox and recv-not-empty, the fourth
/// of AIC IRQs 466 to 469, is high, and the first DCP's lines have not
/// moved. Its two DARTs answer at their addresses with no stream
/// translating, on AIC IRQ 481. A reset stops the CPU again, a snapshot
/// keeps the three, and a snapshot from before the card resets them.
#[test]
fn the_second_dcp_waits_for_run_on_its_mailbox_behind_aic_irqs_466_to_469() {
    use vmlab_hv_devices::apple::rtkit::*;
    let dir = tempfile::tempdir().unwrap();
    let assembled = assemble(&description(dir.path())).unwrap();
    let shared = &assembled.shared;
    let bus = shared.mmio_bus();
    let read32 = |address: u64| {
        let mut word = [0u8; 4];
        bus.read(address, &mut word);
        u32::from_le_bytes(word)
    };
    let hw =
        |irq: usize| read32(map::AIC + aic::HW_STATE + (irq / 32 * 4) as u64) >> (irq % 32) & 1;
    let levels = |first: usize| (0..4).map(|n| hw(first + n)).collect::<Vec<_>>();
    assert_eq!(levels(map::DCPEXT_IRQ), [1, 0, 1, 0]);
    assert_ne!(
        read32(map::DCPEXT + asc::CPU_STATUS) & asc::CPU_STATUS_STOPPED,
        0
    );
    let ctrl = read32(map::DCPEXT + asc::CPU_CTRL);
    bus.write(
        map::DCPEXT + asc::CPU_CTRL,
        &(ctrl | asc::CPU_CTRL_START).to_le_bytes(),
    );
    assert_eq!(
        levels(map::DCPEXT_IRQ),
        [1, 0, 0, 1],
        "recv-not-empty: the HELLO"
    );
    assert_eq!(levels(map::DCP_IRQ), [1, 0, 1, 0], "the first DCP sleeps");
    assert_eq!(read32(map::DCP + asc::CPU_CTRL), 0);
    let mbox = map::DCPEXT + asc::MAILBOX;
    assert_eq!(
        (
            bus_read64(bus, mbox + mailbox::I2A_RECV0),
            bus_read64(bus, mbox + mailbox::I2A_RECV1) as u8
        ),
        (with_kind(MGMT_HELLO, 11 | (12 << 16)), EP_MGMT)
    );
    // The two DARTs: 16K pages, no stream of the boot stage, no fault.
    for base in [map::DCPEXT_DART, map::DISPEXT0_DART] {
        assert_eq!(
            read32(base + dart::reg::PARAMS1) >> dart::PARAMS1_PAGE_SHIFT,
            dart::PAGE_SHIFT
        );
        assert_eq!(read32(base + dart::reg::STREAMS_ENABLE), 0);
        assert_eq!(read32(base + dart::reg::TTBR), 0);
        assert_eq!(read32(base + dart::reg::CONFIG) & dart::CONFIG_LOCK, 0);
    }
    assert_eq!(hw(map::DISPEXT_DART_IRQ), 0);
    // A guest programs a stream of `dart-dispext0`, and a reset clears it.
    bus.write(
        map::DISPEXT0_DART + dart::reg::TCR,
        &dart::TCR_TRANSLATE.to_le_bytes(),
    );
    assert_eq!(
        read32(map::DISPEXT0_DART + dart::reg::TCR),
        dart::TCR_TRANSLATE
    );
    let registry = shared.snapshot_registry().unwrap();
    let mut sections = Vec::new();
    for node in &registry.nodes {
        sections.extend(node.save().unwrap());
    }
    let names: Vec<&str> = sections.iter().map(|(name, _)| name.as_str()).collect();
    let ours = [
        "apple/dcpext@271c00000",
        "apple/dart@27130c000",
        "apple/dart@271304000",
    ];
    for name in ours {
        assert_eq!(
            names.iter().filter(|n| **n == name).count(),
            1,
            "{name} in {names:?}"
        );
    }
    assembled.reset().unwrap();
    assert_eq!(read32(map::DCPEXT + asc::CPU_CTRL), 0);
    assert_eq!(levels(map::DCPEXT_IRQ), [1, 0, 1, 0]);
    assert_eq!(read32(map::DISPEXT0_DART + dart::reg::TCR), 0);
    // The snapshot restores the running coprocessor.
    let mut saved = crate::snapshot::SavedSections::default();
    for (name, bytes) in &sections {
        saved.insert(name.clone(), bytes.clone());
    }
    for node in &registry.nodes {
        node.restore(&saved).unwrap();
    }
    assert_ne!(read32(map::DCPEXT + asc::CPU_CTRL) & asc::CPU_CTRL_START, 0);
    assert_eq!(
        read32(map::DISPEXT0_DART + dart::reg::TCR),
        dart::TCR_TRANSLATE
    );
    // A snapshot from before card YC3 lacks the sections: they reset.
    let mut saved = crate::snapshot::SavedSections::default();
    for (name, bytes) in sections {
        if !ours.contains(&name.as_str()) {
            saved.insert(name, bytes);
        }
    }
    for node in &registry.nodes {
        node.restore(&saved).unwrap();
    }
    assert_eq!(read32(map::DCPEXT + asc::CPU_CTRL), 0);
    assert_eq!(read32(map::DISPEXT0_DART + dart::reg::TCR), 0);
}

/// Card GZ2: a description with the M1's GPU, `gpu = "agx"` on the boot
/// framebuffer with a render node (opened by no card before GZ5).
fn with_agx(dir: &Path) -> MachineDescription {
    let mut desc = description(dir);
    desc.display = Some(
        serde_json::from_value(serde_json::json!({
            "device": "apple-boot-fb", "gpu": "agx", "render_node": "/dev/dri/renderD129",
            "pci": {"bus": 0, "device": 0, "function": 0}, "rom": null,
        }))
        .unwrap(),
    );
    desc
}

/// Card #3655: a vCPU that is off, or whose machine is paused, sleeps in
/// `park` for as long as it takes. The watcher counts no gap for it.
#[test]
fn a_parked_vcpu_is_no_gap() {
    use vmlab_hv_tcg_aarch64::track;
    let dir = tempfile::tempdir().unwrap();
    let mut desc = description(dir.path());
    desc.vcpus = 2;
    let assembled = assemble(&desc).unwrap();
    let shared = &assembled.shared;
    let virt = shared.virt.get().unwrap();
    let stall = &virt.apple.as_ref().unwrap().stall;
    let handle = crate::vm::VmHandle::from_shared(shared.clone());
    let part = std::time::Duration::from_millis(400);
    let parked = |id: u8| {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let track = stall.track(usize::from(id));
        while track.doing().0 != track::What::Parked && std::time::Instant::now() < end {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        track.doing().0 == track::What::Parked
    };
    // Nothing is asserted before the machine ends: its threads stay parked
    // until then, and the scope waits for them.
    let (paused, off) = std::thread::scope(|scope| {
        let threads: Vec<_> = [0, 1]
            .map(|id| {
                scope.spawn(move || {
                    track::attach(Some(stall.track(usize::from(id))));
                    shared.park(id);
                })
            })
            .into();
        // Before the start the machine is paused.
        let paused = [parked(0), parked(1)];
        std::thread::sleep(part);
        // It runs, and its second CPU is off.
        handle.resume().unwrap();
        std::thread::sleep(part);
        let off = stall.track(1).doing().0;
        handle.quit();
        for thread in threads {
            thread.join().unwrap();
        }
        (paused, off)
    });
    assert_eq!(paused, [true; 2], "the machine is paused");
    assert_eq!(off, track::What::Parked, "the second CPU is off");
    for id in [0, 1] {
        assert!(stall.track(id).spent(track::What::Parked) >= part.as_nanos() as u64);
    }
    assert_eq!(stall.gaps(), 0);
}

/// Card #3182: the jobs of the GPU run beside the vCPUs, and in no state of
/// the machine in which guest memory must stand still: before the start, in a
/// pause, in a snapshot operation and after the end.
#[test]
fn the_machine_holds_the_jobs_of_the_gpu_while_it_does_not_run() {
    let dir = tempfile::tempdir().unwrap();
    let assembled = assemble(&with_agx(dir.path())).unwrap();
    let shared = &assembled.shared;
    let apple = shared.virt.get().unwrap().apple.as_ref().unwrap();
    let gpu = apple.gpu.as_ref().unwrap();
    let held = || gpu.lock().agx_function().unwrap().held();
    assert!(gpu.lock().agx_function().unwrap().beside());
    assert!(held(), "before the start");
    let handle = crate::vm::VmHandle::from_shared(shared.clone());
    handle.resume().unwrap();
    assert!(!held(), "the machine runs");
    handle.pause().unwrap();
    assert!(held(), "in a pause");
    handle.resume().unwrap();
    assert!(!held(), "after a pause");
    // A snapshot of the running machine, whose CPUs do nothing but park.
    let over = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        for id in 0..assembled.vcpus.len() as u8 {
            let over = &over;
            scope.spawn(move || {
                while !over.load(std::sync::atomic::Ordering::SeqCst) {
                    shared.park(id);
                    std::thread::yield_now();
                }
            });
        }
        let stopped = shared.stop_for_snapshot(std::time::Duration::from_secs(10));
        let during = held();
        shared.finish_snapshot(crate::snapshot::format::RUN_RUNNING);
        over.store(true, std::sync::atomic::Ordering::SeqCst);
        stopped.unwrap();
        assert!(during, "in a snapshot");
    });
    assert!(!held(), "after a snapshot");
    handle.quit();
    assert!(held(), "after the end");
}

/// Card #3182: a pause waits for the job of the GPU, and the vCPUs can run
/// until it is over. So the clock of the guest goes on in that wait: stopped
/// before it, the guest would see time run back after the pause.
#[test]
fn the_clock_goes_on_while_a_pause_waits_for_the_gpu() {
    let dir = tempfile::tempdir().unwrap();
    let assembled = assemble(&with_agx(dir.path())).unwrap();
    let shared = &assembled.shared;
    let virt = shared.virt.get().unwrap();
    let gpu = virt.apple.as_ref().unwrap().gpu.as_ref().unwrap();
    let handle = crate::vm::VmHandle::from_shared(shared.clone());
    handle.resume().unwrap();
    std::thread::scope(|scope| {
        // The pause waits here as it does for a job.
        let busy = gpu.lock();
        let pause = scope.spawn(|| handle.pause().unwrap());
        while shared.status() != vmlab_hv_proto::control::RunState::Paused {
            std::thread::yield_now();
        }
        let part = std::time::Duration::from_millis(50);
        std::thread::sleep(part);
        let before = virt.clock.now_ns();
        std::thread::sleep(part);
        let after = virt.clock.now_ns();
        drop(busy);
        pause.join().unwrap();
        assert!(u128::from(after - before) >= part.as_nanos());
    });
    let stopped = virt.clock.now_ns();
    std::thread::sleep(std::time::Duration::from_millis(5));
    assert_eq!(virt.clock.now_ns(), stopped, "the pause stops the clock");
}

/// Card GZ2: the apple machine takes `agx` with a render node and nothing
/// else of GPU acceleration.
#[test]
fn the_apple_machine_takes_the_agx_gpu_with_a_render_node_and_no_other() {
    let dir = tempfile::tempdir().unwrap();
    let good = with_agx(dir.path());
    validate(&good).unwrap();
    crate::builder::validate(&good).unwrap();
    let refused = |change: &dyn Fn(&mut MachineDescription), words: &str| {
        let mut desc = good.clone();
        change(&mut desc);
        let error = validate(&desc).unwrap_err().to_string();
        assert!(error.contains(words), "{error}");
    };
    refused(
        &|d| d.display.as_mut().unwrap().render_node = None,
        "the GPU and one of the two together",
    );
    refused(
        &|d| d.display.as_mut().unwrap().gpu = None,
        "the GPU and one of the two together",
    );
    // Card GZ11b: the software Vulkan in place of the render node, never
    // beside it, and never without the GPU.
    let mut software = good.clone();
    let display = software.display.as_mut().unwrap();
    display.render_node = None;
    display.render_device = Some(RenderDevice::Software);
    validate(&software).unwrap();
    crate::builder::validate(&software).unwrap();
    refused(
        &|d| d.display.as_mut().unwrap().render_device = Some(RenderDevice::Software),
        "the GPU and one of the two together",
    );
    refused(
        &|d| {
            let display = d.display.as_mut().unwrap();
            (display.gpu, display.render_node) = (None, None);
            display.render_device = Some(RenderDevice::Software);
        },
        "the GPU and one of the two together",
    );
    refused(
        &|d| d.display.as_mut().unwrap().gpu = Some(GpuMode::Venus),
        "virgl and venus are virtio-gpu's",
    );
    refused(
        &|d| d.display.as_mut().unwrap().vram_bytes = 8 << 30,
        "no vram_bytes",
    );
}

/// Card GZ2 (GS1-GPU.md, GF2): with the GPU the ADT has `/arm-io/sgx` as
/// m1n1 reads it, the power state `GFX` in the power manager's table, and
/// the three regions below the framebuffer and outside `mem_size`. Without
/// it the ADT and the boot arguments are as before.
#[test]
fn the_adt_of_card_gz2_names_the_sgx_with_its_perf_states_and_regions() {
    let dir = tempfile::tempdir().unwrap();
    let desc = with_agx(dir.path());
    let back = adt::decode(&adt::encode(&tree(&desc)).unwrap()).unwrap();
    let sgx = back.at("/arm-io/sgx").unwrap();
    let word =
        |name: &str| u32::from_le_bytes(sgx.property(name).unwrap()[..4].try_into().unwrap());
    let quad =
        |name: &str| u64::from_le_bytes(sgx.property(name).unwrap()[..8].try_into().unwrap());
    assert_eq!(resolve(&back, "/arm-io/sgx"), (map::SGX, agx::SGX_SIZE));
    assert_eq!(word("clock-gates"), PMGR_GFX);
    // m1n1's calc_power_t8103: seven states in one table.
    assert_eq!(word("perf-state-count"), 7);
    assert_eq!(word("perf-state-table-count"), 1);
    let states = sgx.property("perf-states").unwrap();
    assert_eq!(states.len(), 7 * 8);
    assert_eq!(sgx.property("perf-states-sram").unwrap(), states);
    let ram = desc.memory_mib << 20;
    let regions = gpu_regions(ram).unwrap();
    let fb = framebuffer_base(ram).unwrap();
    assert_eq!(quad("gfx-handoff-base"), regions.handoff);
    assert_eq!(quad("gfx-shared-region-base"), regions.pagetables);
    assert_eq!(quad("gpu-region-base"), regions.ttbs);
    for name in [
        "gfx-handoff-size",
        "gfx-shared-region-size",
        "gpu-region-size",
    ] {
        assert_eq!(quad(name), PAGE);
    }
    // Below the display memory of card Z24, which is below the framebuffer.
    let display = DisplayMemory::of(ram).unwrap();
    assert_eq!(regions.ttbs + PAGE, display.tables);
    // Each page-aligned and big enough for what the driver puts there.
    assert_eq!(regions.handoff % PAGE, 0);
    const { assert!(agx::uat::handoff::SIZE <= PAGE) };
    // The power manager's table names GFX at 0x3f8 with number 12.
    let devices = back
        .at("/arm-io/pmgr")
        .unwrap()
        .property("devices")
        .unwrap();
    let gfx = &devices[devices.len() - 48..];
    assert_eq!(&gfx[32..35], b"GFX");
    assert_eq!(u16::from_le_bytes([gfx[26], gfx[27]]), 12);
    assert_eq!(u32::from(gfx[10]) << 3, 0x3f8);
    // The boot arguments leave the regions out of m1n1's memory.
    let file = macho(&[0x1f, 0x20, 0x03, 0xd5]);
    let stage = boot_stage(&file, &tree(&desc), ram, "", true).unwrap();
    assert_eq!(stage.args.mem_size, regions.handoff - map::RAM);
    assert_eq!(stage.args.video.base, fb);
    // Without the GPU: no sgx, no GFX, and mem_size up to the display
    // memory.
    let plain = description(dir.path());
    let back = adt::decode(&adt::encode(&tree(&plain)).unwrap()).unwrap();
    assert!(back.at("/arm-io/sgx").is_none());
    let devices = back
        .at("/arm-io/pmgr")
        .unwrap()
        .property("devices")
        .unwrap();
    assert_eq!(devices.len(), PMGR_DEVICES.len() * 48);
    let stage = boot_stage(&file, &tree(&plain), ram, "", false).unwrap();
    assert_eq!(stage.args.mem_size, display.tables - map::RAM);
}

/// Card GZ2: on the assembled machine the `sgx` answers the driver's ID
/// registers, and the GPU's ASC starts on `RUN` with its magic number in
/// the handoff and its `HELLO` on the mailbox's AIC lines 575 to 578.
/// Without the GPU neither address decodes.
#[test]
fn the_gpu_answers_at_sgx_and_its_asc_writes_the_handoff_on_run() {
    use vmlab_hv_devices::apple::rtkit::*;
    let dir = tempfile::tempdir().unwrap();
    let desc = with_agx(dir.path());
    let assembled = assemble(&desc).unwrap();
    let bus = assembled.shared.mmio_bus();
    let read32 = |address: u64| {
        let mut word = [0u8; 4];
        bus.read(address, &mut word);
        u32::from_le_bytes(word)
    };
    assert_eq!(read32(map::SGX + agx::regs::ID_VERSION), agx::ID_VERSION);
    assert_eq!(read32(map::SGX + agx::regs::CORE_MASK_0), 0xff);
    let hw =
        |irq: usize| read32(map::AIC + aic::HW_STATE + (irq / 32 * 4) as u64) >> (irq % 32) & 1;
    let levels = || {
        (0..4)
            .map(|n| hw(map::GPU_MBOX_IRQ + n))
            .collect::<Vec<_>>()
    };
    assert_eq!(levels(), [1, 0, 1, 0]);
    let regions = gpu_regions(desc.memory_mib << 20).unwrap();
    let magic = || {
        let mut bytes = [0u8; 8];
        assembled
            .ram
            .mem
            .read_slice(&mut bytes, vm_memory::GuestAddress(regions.handoff + 8))
            .unwrap();
        u64::from_le_bytes(bytes)
    };
    assert_eq!(magic(), 0);
    bus.write(
        map::GPU_ASC + asc::CPU_CTRL,
        &asc::CPU_CTRL_START.to_le_bytes(),
    );
    assert_eq!(magic(), agx::uat::MAGIC);
    assert_eq!(levels(), [1, 0, 0, 1], "recv-not-empty: the HELLO");
    let mbox = map::GPU_ASC + asc::MAILBOX;
    assert_eq!(
        (
            bus_read64(bus, mbox + mailbox::I2A_RECV0),
            bus_read64(bus, mbox + mailbox::I2A_RECV1) as u8
        ),
        (with_kind(MGMT_HELLO, 11 | (12 << 16)), EP_MGMT)
    );
    // A reset stops the ASC's CPU again.
    assembled.reset().unwrap();
    assert_eq!(
        read32(map::GPU_ASC + asc::CPU_STATUS) & asc::CPU_STATUS_STOPPED,
        asc::CPU_STATUS_STOPPED
    );
    // Without the GPU nothing is there.
    let plain = assemble(&description(dir.path())).unwrap();
    let bus = plain.shared.mmio_bus();
    let mut word = [0u8; 4];
    bus.read(map::SGX + agx::regs::ID_VERSION, &mut word);
    assert_ne!(u32::from_le_bytes(word), agx::ID_VERSION, "no sgx decodes");
}

/// Card MC6y (stop Y1): the AES accelerator at the first `reg` of the
/// tree's `aes`, its DMA through stream 1 of `dart-sio`, and its barrier
/// on the AIC interrupt of the node. Keys, addresses and lengths of ours.
#[test]
fn the_aes_accelerator_encrypts_through_its_stream_of_dart_sio_and_raises_its_interrupt() {
    use vm_memory::{Bytes, GuestAddress};
    use vmlab_hv_devices::apple::aes::{self, cipher};
    let dir = tempfile::tempdir().unwrap();
    let assembled = assemble(&description(dir.path())).unwrap();
    let bus = assembled.shared.mmio_bus();
    let read32 = |address: u64| {
        let mut word = [0u8; 4];
        bus.read(address, &mut word);
        u32::from_le_bytes(word)
    };
    let write32 = |address: u64, value: u32| bus.write(address, &value.to_le_bytes());
    let ram = &assembled.ram.mem;
    let irq = map::AES_IRQ;
    let hw = || read32(map::AIC + aic::HW_STATE + (irq / 32 * 4) as u64) >> (irq % 32) & 1;
    let (dart_base, _) = map::IDLE_DARTS
        .iter()
        .find_map(|(name, blocks, irq)| (*name == map::AES_DART).then_some((blocks[0], irq)))
        .expect("the DART of the AES accelerator");
    let stream = map::AES_STREAM as u64;

    // The status says seeded, and nothing is pending.
    assert_eq!(read32(map::AES + aes::STATUS), aes::STATUS_SEEDED);
    assert_eq!(hw(), 0);

    // Bus page 3 of the stream is one page of RAM.
    let (l1, l2, page) = (
        map::RAM + 0x30_0000,
        map::RAM + 0x30_4000,
        map::RAM + 0x30_8000,
    );
    let (source, destination) = (0xc040u32, 0xc100u32);
    let plain = *b"two blocks of ours: 32 bytes ok.";
    ram.write_slice(&(l2 | dart::PTE_VALID).to_le_bytes(), GuestAddress(l1))
        .unwrap();
    ram.write_slice(&dart::pte(page).to_le_bytes(), GuestAddress(l2 + 3 * 8))
        .unwrap();
    ram.write_slice(&plain, GuestAddress(page + 0x40)).unwrap();
    let result = || {
        let mut bytes = [0u8; 32];
        ram.read_slice(&mut bytes, GuestAddress(page + 0x100))
            .unwrap();
        bytes
    };
    // Two blocks under the first key of the hardware, AES-128 in ECB, and
    // a barrier with its interrupt.
    let command = || {
        for word in [
            (aes::OP_SET_KEY << aes::OPCODE_SHIFT)
                | (aes::SELECT_UID << aes::KEY_SELECT_SHIFT)
                | aes::KEY_ENCRYPT,
            (aes::OP_CRYPT << aes::OPCODE_SHIFT) | 32,
            0,
            source,
            destination,
            (aes::OP_BARRIER << aes::OPCODE_SHIFT) | aes::BARRIER_IRQ,
        ] {
            write32(map::AES + aes::CMD_FIFO, word);
        }
    };
    write32(map::AES + aes::IRQ_ENABLE, aes::IRQ_FLAG);
    write32(map::AES + aes::CONTROL, aes::CONTROL_START);

    // The stream is off: the device reaches nothing of RAM, and the
    // barrier still comes.
    command();
    assert_eq!(result(), [0; 32]);
    assert_eq!(hw(), 1);
    write32(map::AES + aes::IRQ_STATUS, aes::IRQ_FLAG);
    assert_eq!(hw(), 0);

    // The read that did not translate is in the DART's error register.
    let error = read32(dart_base + dart::reg::ERROR);
    assert_ne!(error & dart::ERROR_FLAG, 0);
    write32(dart_base + dart::reg::ERROR, error);

    // With the stream's tables and its TCR the result is in RAM, with no
    // invalidation and no write of STREAMS_ENABLE, as the 13.5 kernel
    // does it (stop Y2): the stream is enabled from power-on, and the
    // device goes through the tables as they are.
    assert_eq!(read32(dart_base + dart::reg::STREAMS_ENABLE), 1 << stream);
    write32(dart_base + dart::reg::TTBR + 16 * stream, dart::ttbr(l1));
    write32(dart_base + dart::reg::TCR + 4 * stream, dart::TCR_TRANSLATE);
    command();
    let mut expected = plain;
    cipher::crypt(
        &cipher::Key::new(&aes::hardware_key(aes::SELECT_UID)[..16]).unwrap(),
        cipher::Mode::Ecb,
        true,
        &mut [0; 16],
        &mut expected,
    );
    assert_eq!(result(), expected);
    assert_eq!(hw(), 1);

    // A reset of the machine clears the device and its line.
    assembled.reset().unwrap();
    assert_eq!(hw(), 0);
    assert_eq!(read32(map::AES + aes::IRQ_ENABLE), 0);
    assert_eq!(read32(map::AES + aes::CONTROL), 0);
    // The DART is at power-on: the stream enabled, its TCR 0.
    assert_eq!(read32(dart_base + dart::reg::STREAMS_ENABLE), 1 << stream);
    assert_eq!(read32(dart_base + dart::reg::TCR + 4 * stream), 0);
}

/// Phase macos-m1 MC6q (card #2840): `apple_usb2_phy_gate` gates the
/// port of `apple_typec_host` on its USB 2.0 PHY, so it is refused without
/// one, and the machine with both assembles with the PHY blocks still at
/// the places m1n1 writes.
#[test]
fn the_usb2_phy_gate_needs_a_port_with_a_usb_host() {
    let dir = tempfile::tempdir().unwrap();
    let mut desc = description(dir.path());
    desc.apple_usb2_phy_gate = true;
    let error = validate(&desc).unwrap_err().to_string();
    assert!(error.contains("apple_usb2_phy_gate"), "{error}");
    desc.apple_typec_host = Some(1);
    validate(&desc).unwrap();
    let assembled = assemble(&desc).unwrap();
    let bus = assembled.shared.mmio_bus();
    for base in map::USB2PHY {
        bus.write(base + 4, &4u32.to_le_bytes());
        let mut word = [0u8; 4];
        bus.read(base + 4, &mut word);
        assert_eq!(u32::from_le_bytes(word), 4);
    }
}

/// Phase macos-m1 MC6s (card #2857): `apple_usb2_repeater_gate` gates the
/// port of `apple_typec_host` on its eUSB2 repeater, so it is refused
/// without one, and the machine with both assembles.
#[test]
fn the_usb2_repeater_gate_needs_a_port_with_a_usb_host() {
    let dir = tempfile::tempdir().unwrap();
    let mut desc = description(dir.path());
    desc.apple_usb2_repeater_gate = true;
    let error = validate(&desc).unwrap_err().to_string();
    assert!(error.contains("apple_usb2_repeater_gate"), "{error}");
    desc.apple_typec_host = Some(1);
    validate(&desc).unwrap();
    assemble(&desc).unwrap();
}

/// Phase macos-m1 MC6p (card #2813): `apple_typec_host` names the type C
/// port with a USB host on its cable. The description is checked, the
/// tree gives m1n1 what it starts its USB gadget by on that port alone,
/// and the port's DWC3 is the one with a device half.
#[test]
fn a_type_c_port_with_a_usb_host_on_its_cable_has_the_gadget_nodes_and_a_device_half() {
    let dir = tempfile::tempdir().unwrap();
    let with = |port: u8| {
        let mut desc = description(dir.path());
        desc.apple_typec_host = Some(port);
        desc
    };
    validate(&with(0)).unwrap();
    validate(&with(1)).unwrap();
    crate::builder::validate(&with(1)).unwrap();
    let error = validate(&with(2)).unwrap_err().to_string();
    assert!(error.contains("apple_typec_host is 0 or 1"), "{error}");
    // One USB network adapter is in port 0: the host is refused there and
    // taken on port 1.
    let mut adapter = with(0);
    adapter.nics = serde_json::from_value(serde_json::json!([
        {"model": "lan7800", "mac": "52:54:00:12:34:57",
         "attachment": {"kind": "stream", "socket": dir.path().join("a.sock")}}
    ]))
    .unwrap();
    let error = validate(&adapter).unwrap_err().to_string();
    assert!(error.contains("holds no device"), "{error}");
    adapter.apple_typec_host = Some(1);
    validate(&adapter).unwrap();
    let mut other = with(1);
    other.machine = vmlab_hv_proto::machine::Machine::Virt;
    let error = crate::builder::validate(&other).unwrap_err().to_string();
    assert!(error.contains("of an apple machine only"), "{error}");

    // The tree: the second DART and the mapper on port 1 alone.
    let desc = with(1);
    let back = adt::decode(&adt::encode(&tree(&desc)).unwrap()).unwrap();
    assert!(back.at("/arm-io/dart-usb0/mapper-usb0").is_none());
    assert!(back.at("/arm-io/dart-usb1/mapper-usb1").is_some());
    let plain = adt::decode(&adt::encode(&tree(&description(dir.path()))).unwrap()).unwrap();
    assert!(plain.at("/arm-io/dart-usb1/mapper-usb1").is_none());

    // The machine: port 1's DWC3 is a DWC_usb31, port 0's is as before.
    let assembled = assemble(&desc).unwrap();
    let bus = assembled.shared.mmio_bus();
    let id = |port: usize| {
        let mut word = [0u8; 4];
        bus.read(map::DWC3[port] + 0xc120, &mut word);
        u32::from_le_bytes(word)
    };
    assert_eq!(id(0), vmlab_hv_devices::usb::dwc3::SNPSID);
    assert_eq!(id(1), vmlab_hv_devices::usb::dwc3::SNPSID_USB31);
}

/// Card #2915 (MS5j of MS5-REPORT.md): the description's
/// `apple_pmp_clpc_name` reaches the PMP's device information as one more
/// record of list B, after the tree's perf domains; unset, list B holds
/// the tree's alone; a name not of 3 printable ASCII characters is refused
/// by an error that never shows it. "ZZZ" is a placeholder of ours, not
/// the real name, which vmlab never ships.
#[test]
fn the_pmp_clpc_name_of_the_description_reaches_list_b() {
    use vmlab_hv_proto::machine::ApplePmpName;
    let dir = tempfile::tempdir().unwrap();
    let mut desc = description(dir.path());
    let record = |name: &str, field: u16| {
        let mut bytes = vec![0; pmp::PERF_DOMAIN_RECORD];
        bytes[pmp::PERF_DOMAIN_FIELD..pmp::PERF_DOMAIN_FIELD + 2]
            .copy_from_slice(&field.to_le_bytes());
        bytes[pmp::PERF_DOMAIN_NAME..pmp::PERF_DOMAIN_NAME + name.len()]
            .copy_from_slice(name.as_bytes());
        bytes
    };
    let domains = [record("dom-a", 1), record("node-b", 0)].concat();
    let adt = Node::new("device-tree")
        .with(Node::new("arm-io").with(Node::new("pmgr").bytes(pmp::PERF_DOMAINS, &domains)));
    let b = |info: &[u8], n: usize| {
        let at = pmp::NODES + n * pmp::NODE_RECORD;
        let len = info[at..].iter().position(|byte| *byte == 0).unwrap();
        info[at..at + len].to_vec()
    };

    let unset = pmp_device_information(&adt, &desc).unwrap();
    assert_eq!(b(&unset, 0), b"node-b");
    assert_eq!(b(&unset, 1), b"");

    desc.apple_pmp_clpc_name = Some(ApplePmpName::new("ZZZ"));
    let set = pmp_device_information(&adt, &desc).unwrap();
    assert_eq!(b(&set, 0), b"node-b");
    assert_eq!(b(&set, 1), b"ZZZ");
    assert_eq!(b(&set, 2), b"");

    for bad in ["ZZ", "ZZZZ", "Z\tZ"] {
        desc.apple_pmp_clpc_name = Some(ApplePmpName::new(bad));
        let error = pmp_device_information(&adt, &desc).unwrap_err().to_string();
        assert!(
            error.contains("apple_pmp_clpc_name is set") && !error.contains(bad),
            "{error}"
        );
    }
}

/// Card #3712: only a boot with the monitors, macOS 27, has its unknown
/// requests of the credential manager answered. A boot of 13.5 and one by
/// m1n1 do not.
#[test]
fn only_a_boot_with_the_monitors_has_unknown_credentials_fail() {
    use vmlab_hv_proto::machine::AppleMonitors;
    let dir = tempfile::tempdir().unwrap();
    assert!(!unknown_credentials_fail(&description(dir.path()).boot));
    for monitors in [false, true] {
        let boot = Boot::AppleKernelCollection {
            kernelcache: "kernelcache".into(),
            trust_cache: "trustcache".into(),
            sep_firmware: "sep".into(),
            device_tree: None,
            stop_at_unknown: false,
            root_ramdisk: None,
            monitors: monitors.then(|| AppleMonitors {
                sptm: "sptm".into(),
                txm: "txm".into(),
            }),
            release: None,
            cmdline: String::new(),
        };
        assert_eq!(unknown_credentials_fail(&boot), monitors);
    }
}

/// Card #3267: the release of the boot set chooses the interface of the display
/// coprocessors. 13.5 needs no value, 27.3.1 has a display with the value alone,
/// and an unknown release is refused by its name. The number is a placeholder
/// of ours, not the real value, which vmlab never ships.
#[test]
fn the_release_of_the_boot_set_chooses_the_interface_of_the_display() {
    use vmlab_hv_proto::machine::{AppleDcpInterface, AppleMonitors};
    let dir = tempfile::tempdir().unwrap();
    let mut desc = description(dir.path());
    let boot = |release: Option<&str>, monitors: bool| Boot::AppleKernelCollection {
        kernelcache: "kernelcache".into(),
        trust_cache: "trustcache".into(),
        sep_firmware: "sep".into(),
        device_tree: None,
        stop_at_unknown: false,
        root_ramdisk: None,
        monitors: monitors.then(|| AppleMonitors {
            sptm: "sptm".into(),
            txm: "txm".into(),
        }),
        release: release.map(str::to_owned),
        cmdline: String::new(),
    };
    let chosen = |desc: &MachineDescription| {
        dcp_interface(desc)
            .map(|chosen| chosen.map(|(table, value)| (table.version, value)))
            .map_err(|error| error.to_string())
    };
    // A boot by m1n1 names no release.
    assert_eq!(chosen(&desc), Ok(Some(("13.5", 0))));
    for value in [None, Some(AppleDcpInterface::new("0x12345678"))] {
        desc.apple_dcp_interface = value.clone();
        for release in [None, Some("13.5"), Some("13.7.8")] {
            desc.boot = boot(release, false);
            assert_eq!(chosen(&desc), Ok(Some(("13.5", 0))), "{release:?}");
        }
        desc.boot = boot(None, true);
        assert_eq!(chosen(&desc), Ok(None), "a release that nobody named");
        desc.boot = boot(Some("27.3.1"), true);
        assert_eq!(chosen(&desc), Ok(value.map(|_| ("27.3.1", 0x1234_5678))));
        desc.boot = boot(Some("99.1"), true);
        let error = chosen(&desc).unwrap_err();
        assert!(error.contains("macOS 99.1"), "{error}");
        for (release, monitors) in [("27.3.1", false), ("13.5", true)] {
            desc.boot = boot(Some(release), monitors);
            let error = chosen(&desc).unwrap_err();
            assert!(error.contains("another release"), "{error}");
        }
    }
    desc.apple_dcp_interface = Some(AppleDcpInterface::new("not hex"));
    let error = chosen(&desc).unwrap_err();
    assert!(
        error.contains("apple_dcp_interface is set") && !error.contains("not hex"),
        "{error}"
    );
}

/// Card #3104, stop G660: the storage driver of macOS publishes the
/// namespace of the panic log only when identify has its type, which the
/// property `namespaces` of the user's tree gives. The numbers here are
/// ours.
#[test]
fn the_types_of_the_namespaces_come_from_the_tree() {
    let tree = |ans: Node| Node::new("device-tree").with(Node::new("arm-io").with(ans));
    let words = [1u32, 5, 0, 2, 6, 40].map(u32::to_le_bytes).concat();
    let ans = Node::new("ans").bytes("namespaces", &words);
    assert_eq!(namespace_types(&tree(ans)), [(1, 5), (2, 6)]);
    assert_eq!(namespace_types(&tree(Node::new("ans"))), []);
    assert_eq!(namespace_types(&Node::new("device-tree")), []);
}

/// Card #3260, stop G1510: the number is that of the tree, and a tree
/// without it, as that of 13.5, gives none.
#[test]
fn the_entries_of_the_storage_queues_come_from_the_tree() {
    let tree = |ans: Node| Node::new("device-tree").with(Node::new("arm-io").with(ans));
    let ans = |entries: u32| tree(Node::new("ans").u32("nvme-queue-entries", entries));
    assert_eq!(queue_entries(&ans(64)), Some(64));
    assert_eq!(queue_entries(&ans(0)), None);
    assert_eq!(queue_entries(&ans(u32::MAX)), None);
    assert_eq!(queue_entries(&tree(Node::new("ans"))), None);
    assert_eq!(queue_entries(&Node::new("device-tree")), None);
}

/// Card #3179: the check of the GPU's late writes is off in a machine under
/// the logger of vmlab-hv, whose recorder takes every record, with no
/// filter and with one that asks for the GPU's other lines. It is on with
/// the filter that its module names. Each filter needs a process of its
/// own: the child makes the machine and says what it has.
#[test]
fn the_check_of_late_writes_is_off_until_the_log_filter_asks_for_it() {
    const CHILD: &str = "VMLAB_HV_LATE_WRITES_TEST_CHILD";
    if std::env::var_os(CHILD).is_some() {
        crate::diagnostics::report::init_logging().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let assembled = assemble(&with_agx(dir.path())).unwrap();
        let apple = assembled.shared.virt.get().unwrap().apple.as_ref();
        let mut asc = apple.unwrap().gpu.as_ref().unwrap().lock();
        let on = asc.agx_function().unwrap().checks_late_writes();
        println!("the check is {}", if on { "on" } else { "off" });
        return;
    }
    let jobs = "warn,vmlab_hv_devices::apple::agx=info,vmlab_hv_devices::apple::agx::jobs=debug";
    let late = format!("warn,{}=debug", super::LATE_LOG);
    for (filter, state) in [(None, "off"), (Some(jobs), "off"), (Some(&*late), "on")] {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "apple::tests::the_check_of_late_writes_is_off_until_the_log_filter_asks_for_it",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env_remove("VMLAB_HV_LOG");
        if let Some(filter) = filter {
            child.env("VMLAB_HV_LOG", filter);
        }
        let output = child.output().unwrap();
        let said = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && said.contains(&format!("the check is {state}")),
            "with the filter {filter:?}: {said}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

/// Card #3201: the vCPUs of an `apple-m1` machine share one store of compiled
/// code by default, also after a reset. Those of the `virt` machine and of an
/// apple machine with the CPU model of the bring-up have caches of their own.
/// (The raspi machines: `raspi/tests.rs`. The riscv64 core has no such store.)
#[test]
fn only_the_vcpus_of_an_apple_m1_share_their_compiled_code() {
    if std::env::var_os("VMLAB_HV_JIT_SHARED").is_some() {
        eprintln!("SKIP: VMLAB_HV_JIT_SHARED is set");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let shares = |parts: &crate::virt::Assembled| -> Vec<bool> {
        parts
            .vcpus
            .iter()
            .map(|vcpu| vcpu.lock().cpu().shares_code())
            .collect()
    };
    let mut desc = description(dir.path());
    desc.vcpus = 2;
    assert_eq!(shares(&assemble(&desc).unwrap()), [false; 2], "bring-up");
    desc.cpu_model = Some("apple-m1".into());
    let apple = assemble(&desc).unwrap();
    assert_eq!(shares(&apple), [true; 2]);
    apple.reset().unwrap();
    assert_eq!(shares(&apple), [true; 2], "after a reset");

    let kernel = dir.path().join("kernel");
    std::fs::write(&kernel, [0x1f, 0x20, 0x03, 0xd5]).unwrap();
    let virt: MachineDescription = serde_json::from_value(serde_json::json!({
        "name": "virt", "arch": "aarch64", "accel": "tcg", "machine": "virt",
        "vcpus": 2, "memory_mib": 64,
        "boot": {"kind": "kernel", "kernel": kernel, "initrd": null, "cmdline": ""},
        "disks": [], "nics": [], "ports": [],
        "serial_log": dir.path().join("virt.log"),
    }))
    .unwrap();
    let virt =
        crate::virt::assemble(&virt, &crate::NoDevices, crate::virt::Options::default()).unwrap();
    assert_eq!(shares(&virt), [false; 2], "virt");
}
