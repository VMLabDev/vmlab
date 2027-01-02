//! The fills of V3, the check of V4 and the node names of HM2 on made-up
//! trees only (macos-m1 F1): no user's tree and no Apple file.

use std::path::Path;

use vmlab_hv_firmware::apple::adt::{self, Foreign, Node};
use vmlab_hv_proto::machine::MachineDescription;

use super::testing::{
    ABSENT, BOARD_ID, PLACEHOLDER, SMC_REGS, UART0_PHANDLE, device, io, made_up_tree, with_gpu,
};
use super::*;
use crate::apple::{CHIP_ID, FIRMWARE_VERSION, TARGET_TYPE, map};

const RAM: u64 = 8 << 30;
const ID: u64 = 0x1122_3344_5566_7788;
const FRAMEBUFFER: (u64, u64) = (0x9_ff40_0000, 0x30_0000);
const PANIC_REGION: (u64, u64) = (0x9_ff3f_0000, 0x1_0000);

fn seed(bytes: &mut [u8]) {
    for (at, byte) in bytes.iter_mut().enumerate() {
        *byte = 0xa0 ^ at as u8;
    }
}

fn inputs() -> Inputs<'static> {
    Inputs {
        ram_base: map::RAM,
        ram_size: RAM,
        chip_id: CHIP_ID,
        unique_chip_id: ID,
        ethernet0: None,
        framebuffer: FRAMEBUFFER,
        panic_region: PANIC_REGION,
        pt_regions: &PT_REGIONS,
        io_ranges: &IO_RANGES,
        gpu_regions: &GPU_MEMORY,
        gpu_firmware: GPU_FIRMWARE,
        ans_firmware: None,
        dcp_firmware: None,
        pmp_firmware: None,
        boot_uuid: None,
        root_auth: None,
        cryptex_ticket: None,
        // A machine with `gpu`, so that the rows of `When::NoGpu` leave the
        // GPU's nodes of the made-up tree to the tests of their fills.
        gpu: true,
        monitored: false,
        // The M1's eight: the made-up tree names two CPUs, and no row
        // takes one out.
        vcpus: 8,
        seed,
    }
}

/// Five regions of made-up addresses for the GPU, of 1, 16, 1, 1 and 69
/// pages, and a made-up code segment of 19 pages.
const GPU_MEMORY: [(u64, u64); 5] = [
    (0x8_7100_0000, 0x4000),
    (0x8_7100_4000, 0x4_0000),
    (0x8_7104_4000, 0x4000),
    (0x8_7104_8000, 0x4000),
    (0x8_7104_c000, 0x11_4000),
];
const GPU_FIRMWARE: (u64, u64) = (0x8_7116_0000, 0x4_c000);

/// Two regions of made-up addresses on one DART and one on another.
const PT_REGIONS: [PtRegion; 3] = [
    PtRegion {
        node: "/arm-io/dart-disp0",
        stream: 0,
        start: 0x8_7000_0000,
        end: 0x8_7002_8000,
    },
    PtRegion {
        node: "/arm-io/dart-disp0",
        stream: 4,
        start: 0x8_7002_8000,
        end: 0x8_7003_0000,
    },
    PtRegion {
        node: "/arm-io/dart-dcp",
        stream: 0,
        start: 0x8_7003_0000,
        end: 0x8_7005_8000,
    },
];

/// Two made-up entries for `pmap-io-ranges`.
const IO_RANGES: [IoRange; 2] = [
    IoRange {
        address: 0x2_1005_0000,
        length: 0x4000,
        wimg: io_range::DEVICE,
        signature: *b"RVBR",
    },
    IoRange {
        address: 0x8_7000_0000,
        length: 0x2_8000,
        wimg: io_range::CARVEOUT_DISPLAY,
        signature: *b"CARV",
    },
];

fn machine() -> Identity {
    Identity {
        target_type: TARGET_TYPE,
        chip_id: CHIP_ID,
    }
}

fn description(nvme: bool) -> MachineDescription {
    let disks = if nvme {
        serde_json::json!([{
            "id": "disk0", "path": "/dev/null", "format": "raw", "read_only": false,
            "bus": "apple_nvme",
        }])
    } else {
        serde_json::json!([])
    };
    serde_json::from_value(serde_json::json!({
        "name": "j274", "arch": "aarch64", "accel": "tcg", "machine": {"apple": "j274"},
        "cpu_model": "apple-m1", "vcpus": 2, "memory_mib": RAM >> 20,
        "boot": {
            "kind": "apple_kernel_collection", "kernelcache": "/k",
            "trust_cache": "/t", "sep_firmware": "/s",
        },
        "disks": disks, "nics": [], "ports": [],
        "serial_log": Path::new("/dev/null"),
    }))
    .unwrap()
}

fn property<'a>(tree: &'a Node, path: &str, name: &str) -> &'a [u8] {
    tree.at(path)
        .unwrap_or_else(|| panic!("no {path}"))
        .property(name)
        .unwrap_or_else(|| panic!("no {path} {name}"))
}

#[test]
fn the_fills_write_the_table_of_v3_into_the_tree() {
    let tree = made_up_tree();
    let filled = fill(&tree, &inputs()).unwrap();
    let out = &filled.tree;

    // V3b: RAM, and a seed of the size the tree gives it.
    assert_eq!(
        property(out, "/chosen", "dram-base"),
        map::RAM.to_le_bytes()
    );
    assert_eq!(property(out, "/chosen", "dram-size"), RAM.to_le_bytes());
    let mut expected = vec![0; 32];
    seed(&mut expected);
    assert_eq!(property(out, "/chosen", "random-seed"), expected.as_slice());
    // V3c: the version string of 13.5.
    let version = property(out, "/chosen", "firmware-version");
    assert_eq!(version, format!("{FIRMWARE_VERSION}\0").as_bytes());
    // The tree lacks the second string, and the row writes it always.
    assert_eq!(property(out, "/chosen", "system-firmware-version"), version);
    // V3d: the chip and the board stay as the tree has them; the unique
    // number is the machine's.
    assert_eq!(property(out, "/chosen", "chip-id"), CHIP_ID.to_le_bytes());
    assert_eq!(property(out, "/chosen", "board-id"), BOARD_ID.to_le_bytes());
    assert_eq!(property(out, "/chosen", "unique-chip-id"), ID.to_le_bytes());
    // V3e: production, in the size of the tree's property.
    assert_eq!(
        property(out, "/chosen", "effective-production-status-ap"),
        1u32.to_le_bytes()
    );
    // ... and a name of V3e that the tree lacks is not added, but for the
    // security domain, which no file of a restore image has (card #3100).
    assert!(
        out.at("/chosen")
            .unwrap()
            .property("certificate-security-mode")
            .is_none()
    );
    assert_eq!(
        property(out, "/chosen", "security-domain"),
        1u32.to_le_bytes()
    );
    // V3f: pending, the placeholder stays, named by its card.
    assert!(
        property(out, "/chosen", "boot-manifest-hash")
            .iter()
            .all(|byte| *byte == PLACEHOLDER)
    );
    assert!(
        filled
            .pending
            .iter()
            .any(|(node, pending, _)| node == "/chosen" && pending == "boot-manifest-hash")
    );
    // V3g: an empty store of one bank. The image has the size that the
    // tree names, and the three numbers are added where the tree lacks
    // them, as this made-up tree does.
    let bank = property(out, "/chosen", "nvram-proxy-data");
    assert_eq!(bank, nvram::empty_bank().as_slice());
    assert_eq!(
        property(out, "/chosen", "nvram-bank-size"),
        u32::try_from(bank.len()).unwrap().to_le_bytes()
    );
    assert_eq!(
        property(out, "/chosen", "nvram-bank-count"),
        1u32.to_le_bytes()
    );
    assert_eq!(
        property(out, "/chosen", "nvram-current-bank"),
        0u32.to_le_bytes()
    );
    // ... and the size of all banks is not added.
    assert!(
        out.at("/chosen")
            .unwrap()
            .property("nvram-total-size")
            .is_none()
    );
    // V3g, card #2784: the NVRAM part of the flash, its offset and its size in 8
    // bytes. The other parts of the flash keep their empty `reg`.
    assert_eq!(
        property(out, "/arm-io/spi1/spinor/anvram", "reg"),
        [
            nvram::FLASH_OFFSET.to_le_bytes(),
            u32::try_from(bank.len()).unwrap().to_le_bytes()
        ]
        .concat()
    );
    assert!(property(out, "/arm-io/spi1/spinor/syscfg", "reg").is_empty());
    // V3i: the boot CPU runs, the others wait.
    assert_eq!(property(out, "/cpus/cpu0", "state"), b"running\0");
    assert_eq!(property(out, "/cpus/cpu1", "state"), b"waiting\0");
    // V3j: the m1n1 path's serial number, and a made-up MAC address.
    assert_eq!(
        property(out, "/", "serial-number"),
        format!("{}\0", serial_number(ID)).as_bytes()
    );
    assert_eq!(
        property(out, "/chosen", "mac-address-wifi0"),
        [0x02, 0x88, 0x77, 0x66, 0x55, 2]
    );
    // V3l: the framebuffer in the cells of the root.
    let mut vram = FRAMEBUFFER.0.to_le_bytes().to_vec();
    vram.extend(FRAMEBUFFER.1.to_le_bytes());
    assert_eq!(property(out, "/vram", "reg"), vram.as_slice());
    // V3n: the console is uart0.
    assert_eq!(
        property(out, "/defaults", "serial-device"),
        UART0_PHANDLE.to_le_bytes()
    );
    // V3a is the layout's: the fills leave the memory map's entries of the
    // layout to `kernel_collection::stage`.
    assert!(
        property(out, "/chosen/memory-map", "DeviceTree")
            .iter()
            .all(|byte| *byte == PLACEHOLDER)
    );
    // V3h, V3k: a template that no row names is zeros of its size.
    assert_eq!(property(out, "/chosen/memory-map", "preoslog"), [0; 16]);
    assert_eq!(
        property(out, "/arm-io/made-up0", "calibration-blob"),
        [0; 12]
    );
    let mut zeroed = filled.zeroed.clone();
    zeroed.sort();
    assert_eq!(
        zeroed,
        [
            (
                "/arm-io/made-up0".to_string(),
                "calibration-blob".to_string()
            ),
            ("/chosen/memory-map".to_string(), "preoslog".to_string()),
        ]
    );
    // What no row and no flag names stays.
    assert_eq!(property(out, "/chosen", "made-up-note"), b"kept\0");
    // Every template of the tree is filled, pending, the layout's or zeros.
    for (node, name) in &tree.templates {
        let done = filled
            .written
            .iter()
            .any(|(n, p, _)| n == node && p == name)
            || filled
                .pending
                .iter()
                .any(|(n, p, _)| n == node && p == name)
            || filled.zeroed.iter().any(|(n, p)| n == node && p == name)
            || node == "/chosen/memory-map";
        assert!(done, "{node} {name}");
    }
    // The filled tree is written and read back by the boot stage's form.
    let bytes = adt::encode(out).unwrap();
    assert_eq!(&adt::decode(&bytes).unwrap(), out);
}

/// MQ4 = O1 (card #2814): the fill takes the nodes of [`REMOVALS`] out of
/// the tree in memory and names each with its reason. The tree given to
/// it is not changed, and a tree without the node has no removal. The
/// nodes and properties here are made up.
#[test]
fn the_fill_takes_the_nodes_of_the_removal_table_out_and_names_them() {
    let mut tree = made_up_tree();
    let sep = tree.root.at_mut("/arm-io/sep").unwrap();
    *sep = sep.clone().with(
        Node::new("iop-sep-nub")
            .u32("made-up", 7)
            .with(Node::new("xART").u32("made-up", 1))
            .with(Node::new("made-up-child").u32("made-up", 2)),
    );
    let filled = fill(&tree, &inputs()).unwrap();
    let nub = filled.tree.at("/arm-io/sep/iop-sep-nub").unwrap();
    assert!(nub.child("xART").is_none());
    // The nub, its property and its other child stay.
    assert_eq!(nub.property("made-up"), Some(&7u32.to_le_bytes()[..]));
    assert!(nub.child("made-up-child").is_some());
    assert_eq!(
        filled.removed,
        [(
            "/arm-io/sep/iop-sep-nub/xART".to_string(),
            REMOVALS[0].reason
        )]
    );
    // The tree that the fill was given still has the node.
    assert!(tree.root.at("/arm-io/sep/iop-sep-nub/xART").is_some());

    // A tree that lacks the node: nothing is removed and nothing fails.
    let bare = fill(&made_up_tree(), &inputs()).unwrap();
    assert!(bare.removed.is_empty());

    // Every row has a parent, a node and a reason.
    for removal in REMOVALS {
        assert!(removal.parent.starts_with('/'), "{removal:?}");
        assert!(!removal.node.is_empty() && !removal.node.contains('/'));
        assert!(
            removal
                .properties
                .iter()
                .all(|p| !p.is_empty() && !p.contains('/'))
        );
        assert!(!removal.reason.is_empty());
    }
}

/// S29 (card #2847, MC12n): the two rows of the stop. `uart2` keeps its
/// node and its other properties and loses its three DMA properties;
/// `dp2hdmi-gpio` goes whole. Each is named with its reason, and a `uart2`
/// with no DMA property, as `uart0` is, has nothing removed. The values
/// are made up: three, four and two bytes, no word of a real tree.
#[test]
fn the_fill_takes_the_dma_properties_of_uart2_and_the_node_dp2hdmi_gpio_out() {
    let mut tree = made_up_tree();
    let arm_io = tree.root.at_mut("/arm-io").unwrap();
    *arm_io = arm_io
        .clone()
        .with(
            device("uart2", map::UART2, &[map::UART2_IRQ as u32])
                .bytes("dma-parent", &[1, 2, 3])
                .bytes("dma-channels", &[4, 5, 6, 7])
                .bytes("dma-types", &[8, 9])
                .u32("made-up", 3),
        )
        .with(Node::new("dp2hdmi-gpio").u32("made-up", 4));
    let filled = fill(&tree, &inputs()).unwrap();
    let uart2 = filled.tree.at("/arm-io/uart2").unwrap();
    for name in ["dma-parent", "dma-channels", "dma-types"] {
        assert!(uart2.property(name).is_none(), "{name}");
    }
    assert_eq!(uart2.property("made-up"), Some(&3u32.to_le_bytes()[..]));
    assert!(uart2.property("reg").is_some());
    assert!(filled.tree.at("/arm-io/dp2hdmi-gpio").is_none());
    let uart_row = REMOVALS.iter().find(|r| r.node == "uart2").unwrap();
    let hdmi_row = REMOVALS.iter().find(|r| r.node == "dp2hdmi-gpio").unwrap();
    assert_eq!(
        filled.removed,
        [
            ("/arm-io/uart2 dma-parent".to_string(), uart_row.reason),
            ("/arm-io/uart2 dma-channels".to_string(), uart_row.reason),
            ("/arm-io/uart2 dma-types".to_string(), uart_row.reason),
            ("/arm-io/dp2hdmi-gpio".to_string(), hdmi_row.reason),
        ]
    );
    // The tree that the fill was given is not changed.
    assert!(
        tree.root
            .at("/arm-io/uart2")
            .unwrap()
            .property("dma-parent")
            .is_some()
    );
    assert!(tree.root.at("/arm-io/dp2hdmi-gpio").is_some());

    // A uart2 with no DMA property, as uart0 is: nothing to remove.
    let mut plain = made_up_tree();
    let arm_io = plain.root.at_mut("/arm-io").unwrap();
    *arm_io = arm_io
        .clone()
        .with(device("uart2", map::UART2, &[map::UART2_IRQ as u32]));
    assert!(fill(&plain, &inputs()).unwrap().removed.is_empty());
}

/// MS6b (card #2878): both DCP nodes lose the property `audio`, which
/// names their DisplayPort audio node, and keep the others; the audio
/// nodes stay. Each is named with its reason, on a machine with and
/// without `gpu`. The values are made up: four bytes each, no word of a
/// real tree.
#[test]
fn the_fill_takes_the_audio_property_off_both_dcp_nodes() {
    let mut tree = made_up_tree();
    let arm_io = tree.root.at_mut("/arm-io").unwrap();
    *arm_io = arm_io
        .clone()
        .with(Node::new("dcp").u32("audio", 1).u32("made-up", 2))
        .with(Node::new("dcpext").u32("audio", 3).u32("made-up", 4))
        .with(Node::new("dp-audio0").u32("made-up", 5));
    let headless = Inputs {
        gpu: false,
        ..inputs()
    };
    for machine in [inputs(), headless] {
        let filled = fill(&tree, &machine).unwrap();
        for (node, kept) in [("/arm-io/dcp", 2u32), ("/arm-io/dcpext", 4)] {
            let node = filled.tree.at(node).unwrap();
            assert!(node.property("audio").is_none());
            assert_eq!(node.property("made-up"), Some(&kept.to_le_bytes()[..]));
        }
        assert!(filled.tree.at("/arm-io/dp-audio0").is_some());
        let row = |node: &str| REMOVALS.iter().find(|r| r.node == node).unwrap();
        let audio: Vec<_> = filled
            .removed
            .iter()
            .filter(|(path, _)| path.ends_with(" audio"))
            .cloned()
            .collect();
        assert_eq!(
            audio,
            [
                ("/arm-io/dcp audio".to_string(), row("dcp").reason),
                ("/arm-io/dcpext audio".to_string(), row("dcpext").reason),
            ]
        );
        assert!(row("dcp").reason.contains("MS6b"));
    }
    // The tree that the fill was given is not changed.
    assert!(
        tree.root
            .at("/arm-io/dcp")
            .unwrap()
            .property("audio")
            .is_some()
    );
}

/// G363 (card #3002): the audio converters go whole, the control node on
/// the I2C bus with the data node below the I2S cluster, on a machine with
/// and without `gpu`, and the buses and the clusters with their other
/// children stay. The properties are made up.
#[test]
fn the_fill_takes_the_audio_converters_out_with_their_control_nodes() {
    const CONTROLS: [(&str, &str); 2] = [
        ("i2c1", "audio-tas5770L-speaker"),
        ("i2c2", "audio-codec-output"),
    ];
    const LEAVES: [(&str, &str, &str); 4] = [
        ("mca0", "mca0a", "audio-loopback"),
        ("mca1", "mca1a", "audio-tas5770L-speaker"),
        ("mca3", "mca3a", "audio-codec-output"),
        ("mca3", "mca3b", "audio-codec-input"),
    ];
    let mut tree = made_up_tree();
    let arm_io = tree.root.at_mut("/arm-io").unwrap();
    for cluster in ["mca0", "mca1", "mca3"] {
        let mut node = Node::new(cluster).u32("made-up", 1);
        for (_, port, leaf) in LEAVES.iter().filter(|(c, _, _)| *c == cluster) {
            node = node.with(
                Node::new(port)
                    .u32("made-up", 2)
                    .with(Node::new(leaf).u32("made-up", 3))
                    .with(Node::new("made-up-child").u32("made-up", 4)),
            );
        }
        *arm_io = arm_io.clone().with(node);
    }
    for (bus, control) in CONTROLS {
        let bus = tree.root.at_mut(&format!("/arm-io/{bus}")).unwrap();
        *bus = bus
            .clone()
            .with(Node::new(control).u32("made-up", 5))
            .with(Node::new("made-up-child").u32("made-up", 6));
    }
    let headless = Inputs {
        gpu: false,
        ..inputs()
    };
    for machine in [inputs(), headless] {
        let filled = fill(&tree, &machine).unwrap();
        for (bus, control) in CONTROLS {
            let node = filled.tree.at(&format!("/arm-io/{bus}")).unwrap();
            assert!(node.child(control).is_none(), "{bus}/{control}");
            assert!(node.child("made-up-child").is_some());
            let gone = format!("/arm-io/{bus}/{control}");
            assert!(filled.removed.iter().any(|(p, _)| *p == gone));
        }
        for (cluster, port, leaf) in LEAVES {
            let path = format!("/arm-io/{cluster}/{port}");
            let node = filled.tree.at(&path).unwrap();
            assert!(node.child(leaf).is_none(), "{path}/{leaf}");
            assert!(node.child("made-up-child").is_some());
            assert_eq!(node.property("made-up"), Some(&2u32.to_le_bytes()[..]));
            let gone = format!("{path}/{leaf}");
            let (_, reason) = filled.removed.iter().find(|(p, _)| *p == gone).unwrap();
            assert!(reason.contains("G363"));
        }
    }
}

/// A made-up tree with the CPUs of an M1: eight, `cpu-id` 0 to 7, CPUs 0
/// to 3 of cluster 0 (E) and 4 to 7 of cluster 1 (P), as vmlab-hv's
/// machine numbers them (`apple/cpu.rs`, from Asahi's tree of the M1);
/// `#main-cpus` of `/arm-io/aic` the count of CPUs and `clusters` of
/// `/arm-io/pmgr` the count of cores of each cluster, the shapes that
/// MS5f measured in the user's tree by name and size (card #2886). Each
/// CPU and each node also holds a made-up property that stays.
fn tree_of_eight_cpus() -> Foreign {
    let mut tree = made_up_tree();
    let mut cpus = Node::new("cpus").u32("made-up", 9);
    for id in 0..8u32 {
        cpus = cpus.with(
            Node::new(&format!("cpu{id}"))
                .u32("cpu-id", id)
                .u32("cluster-id", id / 4)
                .bytes("state", &[0; 8])
                .u32("made-up", 100 + id),
        );
    }
    *tree.root.at_mut("/cpus").unwrap() = cpus;
    let aic = tree.root.at_mut("/arm-io/aic").unwrap();
    aic.set("#main-cpus", 8u32.to_le_bytes().to_vec());
    aic.set("made-up", 1u32.to_le_bytes().to_vec());
    let pmgr = tree.root.at_mut("/arm-io/pmgr").unwrap();
    pmgr.set(
        "clusters",
        [4u32, 4].iter().flat_map(|w| w.to_le_bytes()).collect(),
    );
    tree
}

fn words_of(node: &Node, name: &str) -> Vec<u32> {
    node.property(name)
        .unwrap()
        .chunks(4)
        .map(|w| u32::from_le_bytes(w.try_into().unwrap()))
        .collect()
}

/// MS5f (card #2886, S36): a machine of 4 vCPUs keeps CPUs 0 to 3 (the E
/// cluster), one of 2 keeps CPUs 0 and 1. The others go, each named with
/// the reason of the row, and `#main-cpus` and `clusters` count the CPUs
/// that stay, the P cluster's word dropping off. The CPUs that stay are as
/// they were.
#[test]
fn a_machine_of_fewer_vcpus_keeps_the_first_cpus_of_the_tree() {
    let tree = tree_of_eight_cpus();
    let row = REMOVALS
        .iter()
        .find(|r| r.when == When::CpuBeyondVcpus)
        .unwrap();
    assert_eq!((row.parent, row.node), ("/cpus", "*"));
    assert!(row.reason.contains("S36"));
    for (vcpus, clusters) in [(4u32, vec![4u32]), (2, vec![2])] {
        let machine = Inputs { vcpus, ..inputs() };
        let filled = fill(&tree, &machine).unwrap();
        let cpus = filled.tree.at("/cpus").unwrap();
        let names: Vec<_> = cpus.children.iter().map(|c| c.name().unwrap()).collect();
        let kept: Vec<String> = (0..vcpus).map(|id| format!("cpu{id}")).collect();
        assert_eq!(names, kept, "{vcpus} vCPUs");
        for (id, cpu) in cpus.children.iter().enumerate() {
            assert_eq!(words_of(cpu, "cpu-id"), [id as u32]);
            assert_eq!(words_of(cpu, "made-up"), [100 + id as u32]);
        }
        assert_eq!(words_of(cpus, "made-up"), [9]);
        let gone: Vec<_> = (vcpus..8)
            .map(|id| (format!("/cpus/cpu{id}"), row.reason))
            .collect();
        assert_eq!(filled.removed, gone, "{vcpus} vCPUs");
        let aic = filled.tree.at("/arm-io/aic").unwrap();
        assert_eq!(words_of(aic, "#main-cpus"), [vcpus]);
        assert_eq!(words_of(aic, "made-up"), [1]);
        let pmgr = filled.tree.at("/arm-io/pmgr").unwrap();
        assert_eq!(words_of(pmgr, "clusters"), clusters);
        assert_eq!(
            filled.recounted,
            [
                (
                    "/arm-io/aic".to_string(),
                    "#main-cpus".to_string(),
                    row.reason
                ),
                (
                    "/arm-io/pmgr".to_string(),
                    "clusters".to_string(),
                    row.reason
                ),
            ]
        );
        assert!(check_cpus(&filled.tree, vcpus).is_ok());
    }
    // A machine of 6 vCPUs keeps both clusters, the P cluster with two.
    let six = fill(
        &tree,
        &Inputs {
            vcpus: 6,
            ..inputs()
        },
    )
    .unwrap();
    assert_eq!(
        words_of(six.tree.at("/arm-io/pmgr").unwrap(), "clusters"),
        [4, 2]
    );
    // The tree that the fill was given is not changed.
    assert_eq!(tree.root.at("/cpus").unwrap().children.len(), 8);
}

/// MS5f (card #2886): a machine of the tree's 8 CPUs, or of more vCPUs
/// than a tree names, keeps every CPU and both counts as they were, and
/// nothing is named.
#[test]
fn a_machine_of_as_many_vcpus_as_the_tree_keeps_its_cpus_and_counts() {
    let tree = tree_of_eight_cpus();
    let filled = fill(&tree, &inputs()).unwrap();
    for path in ["/cpus", "/arm-io/aic", "/arm-io/pmgr"] {
        let before = tree.root.at(path).unwrap();
        let after = filled.tree.at(path).unwrap();
        assert_eq!(before.children.len(), after.children.len(), "{path}");
        for name in ["#main-cpus", "clusters", "made-up"] {
            assert_eq!(before.property(name), after.property(name), "{path} {name}");
        }
    }
    assert!(filled.removed.is_empty());
    assert!(filled.recounted.is_empty());
    assert!(check_cpus(&filled.tree, 8).is_ok());
    // The made-up tree of two CPUs on 3 vCPUs: the same.
    let small = fill(
        &made_up_tree(),
        &Inputs {
            vcpus: 3,
            ..inputs()
        },
    )
    .unwrap();
    assert_eq!(small.tree.at("/cpus").unwrap().children.len(), 2);
    assert!(small.removed.is_empty() && small.recounted.is_empty());
}

/// MS5f (card #2886): a count that does not hold the tree's CPUs is left
/// as it is, and a CPU without a `cpu-id` stays, so that `check_cpus`
/// refuses the machine by both counts.
#[test]
fn a_tree_that_cannot_be_trimmed_is_refused_and_a_foreign_count_kept() {
    let mut tree = tree_of_eight_cpus();
    let pmgr = tree.root.at_mut("/arm-io/pmgr").unwrap();
    pmgr.set(
        "clusters",
        [3u32, 5].iter().flat_map(|w| w.to_le_bytes()).collect(),
    );
    let filled = fill(
        &tree,
        &Inputs {
            vcpus: 4,
            ..inputs()
        },
    )
    .unwrap();
    assert_eq!(
        words_of(filled.tree.at("/arm-io/pmgr").unwrap(), "clusters"),
        [3, 5]
    );
    assert_eq!(filled.recounted.len(), 1);
    assert!(check_cpus(&filled.tree, 4).is_ok());

    let mut tree = tree_of_eight_cpus();
    let cpu7 = tree.root.at_mut("/cpus/cpu7").unwrap();
    cpu7.properties.retain(|(name, _)| name != "cpu-id");
    let filled = fill(
        &tree,
        &Inputs {
            vcpus: 4,
            ..inputs()
        },
    )
    .unwrap();
    let cpus = filled.tree.at("/cpus").unwrap();
    assert_eq!(cpus.children.len(), 5);
    assert!(cpus.child("cpu7").is_some());
    let error = check_cpus(&filled.tree, 4).unwrap_err();
    assert!(
        error.contains("the tree names 5 CPUs under /cpus") && error.contains("4 vCPUs"),
        "{error}"
    );
}

/// Card #3258, G1463: on a boot under the monitors the PCIe hosts of the
/// type C ports and their DARTs go, and no other boot loses them.
#[test]
fn the_type_c_pcie_and_the_dp_audio_go_only_under_the_monitors() {
    const NODES: [&str; 8] = [
        "apciec0",
        "apciec1",
        "dart-apciec0",
        "dart-apciec1",
        "apciec0-piodma",
        "apciec1-piodma",
        "dp-audio0",
        "dp-audio1",
    ];
    let mut tree = made_up_tree();
    let arm_io = tree.root.at_mut("/arm-io").unwrap();
    arm_io.children.extend(NODES.map(Node::new));
    let monitored = Inputs {
        monitored: true,
        ..inputs()
    };
    let gone = |inputs: &Inputs<'_>| {
        let filled = fill(&tree, inputs).unwrap();
        NODES
            .into_iter()
            .filter(|node| filled.tree.at(&format!("/arm-io/{node}")).is_none())
            .filter(|node| {
                let path = format!("/arm-io/{node}");
                filled.removed.iter().any(|(removed, _)| *removed == path)
            })
            .count()
    };
    assert_eq!(gone(&monitored), 8);
    assert_eq!(gone(&inputs()), 0);
}

/// G3101 (card #3748): both units of the JPEG decoder go whole, for a kernel
/// of 13.5 and of 27 and with and without `gpu`, and their DARTs stay. The
/// property is made up.
#[test]
fn the_fill_takes_the_jpeg_decoder_out_and_keeps_its_darts() {
    let mut tree = made_up_tree();
    let arm_io = tree.root.at_mut("/arm-io").unwrap();
    for name in ["jpeg0", "jpeg1", "dart-jpeg0", "dart-jpeg1"] {
        arm_io.children.retain(|child| child.name() != Some(name));
        *arm_io = arm_io.clone().with(Node::new(name).u32("made-up", 1));
    }
    let monitored = Inputs {
        monitored: true,
        ..inputs()
    };
    let headless = Inputs {
        gpu: false,
        ..inputs()
    };
    for machine in [inputs(), monitored, headless] {
        let filled = fill(&tree, &machine).unwrap();
        let removed: Vec<_> = filled
            .removed
            .iter()
            .filter(|(_, reason)| reason.contains("G3101"))
            .map(|(path, _)| path.as_str())
            .collect();
        assert_eq!(removed, ["/arm-io/jpeg0", "/arm-io/jpeg1"]);
        for name in ["jpeg0", "jpeg1"] {
            assert!(filled.tree.at(&format!("/arm-io/{name}")).is_none());
            let dart = filled.tree.at(&format!("/arm-io/dart-{name}")).unwrap();
            assert_eq!(dart.property("made-up"), Some(&1u32.to_le_bytes()[..]));
        }
    }
}

/// Card #2859: a row of [`REMOVALS`] may depend on the machine. A row of
/// [`When::NoGpu`] applies to a machine that declares no `gpu` and not to
/// one that does; a row of [`When::Always`] applies to both. The node and
/// its property are made up.
#[test]
fn a_removal_of_no_gpu_applies_without_gpu_and_not_with_it() {
    assert!(When::Always.applies(&inputs()));
    assert!(!When::NoGpu.applies(&inputs()));
    let headless = Inputs {
        gpu: false,
        ..inputs()
    };
    assert!(When::Always.applies(&headless));
    assert!(When::NoGpu.applies(&headless));

    // The xART row (`Always`) is taken on both machines.
    let mut tree = made_up_tree();
    let sep = tree.root.at_mut("/arm-io/sep").unwrap();
    *sep = sep
        .clone()
        .with(Node::new("iop-sep-nub").with(Node::new("xART").u32("made-up", 1)));
    for machine in [inputs(), headless] {
        let filled = fill(&tree, &machine).unwrap();
        assert!(filled.tree.at("/arm-io/sep/iop-sep-nub/xART").is_none());
    }
}

/// S32 (card #2859, MC12p; MC12o's Q1 = O1): a machine without `gpu` loses
/// `sgx` and `gfx-asc` with its nub, each named with its reason, and no
/// row of V3w, V3ad, V3x or V3ae writes on them. A machine with `gpu`
/// keeps both and their fills. The boot log's line names each node and
/// its reason.
#[test]
fn a_machine_without_gpu_loses_the_gpus_nodes_and_one_with_gpu_keeps_them() {
    let tree = with_gpu(made_up_tree());
    let headless = Inputs {
        gpu: false,
        ..inputs()
    };
    let filled = fill(&tree, &headless).unwrap();
    assert!(filled.tree.at(SGX).is_none());
    assert!(filled.tree.at(GPU_ASC).is_none());
    assert!(filled.tree.at(GPU_NUB).is_none());
    let row = |node: &str| REMOVALS.iter().find(|r| r.node == node).unwrap();
    for node in ["sgx", "gfx-asc"] {
        assert_eq!(row(node).when, When::NoGpu, "{node}");
        assert_eq!(row(node).parent, "/arm-io");
        assert!(row(node).properties.is_empty(), "{node} goes whole");
    }
    assert_eq!(
        filled.removed,
        [
            (SGX.to_string(), row("sgx").reason),
            (GPU_ASC.to_string(), row("gfx-asc").reason),
        ]
    );
    for (node, _, _) in &filled.written {
        assert!(
            !node.starts_with(SGX) && !node.starts_with(GPU_ASC),
            "{node}"
        );
    }
    for (node, _, _) in &filled.pending {
        assert!(
            !node.starts_with(SGX) && !node.starts_with(GPU_ASC),
            "{node}"
        );
    }
    // The boot log names each node and its reason.
    for (removed, reason) in &filled.removed {
        let line = removal_line(removed, reason);
        assert!(line.contains(&format!("node {removed} ")), "{line}");
        assert!(line.ends_with(reason) && reason.contains("S32"), "{line}");
    }
    // The tree that the fill was given still has both.
    assert!(tree.root.at(SGX).is_some() && tree.root.at(GPU_NUB).is_some());

    // With `gpu`: both stay, nothing is removed, and the fills write them.
    let kept = fill(&tree, &inputs()).unwrap();
    assert!(kept.tree.at(SGX).is_some() && kept.tree.at(GPU_NUB).is_some());
    assert!(kept.removed.is_empty());
    assert!(kept.written.iter().any(|(node, _, _)| node == SGX));
    assert!(kept.written.iter().any(|(node, _, _)| node == GPU_NUB));
}

/// The boot log's line of a removed property names the property and its
/// node; that of a node names the node. The path and reason are made up.
#[test]
fn the_removal_line_names_a_node_or_a_property_of_a_node() {
    assert_eq!(
        removal_line("/arm-io/made-up made-up-property", "made-up reason"),
        "the device tree's property made-up-property of /arm-io/made-up is taken out of the \
         tree in memory, the file is not changed (MQ4): made-up reason"
    );
    assert!(
        removal_line("/arm-io/made-up", "r")
            .starts_with("the device tree's node /arm-io/made-up is")
    );
}

/// Card #3277, stop G1701: the node of the Broadcom function gets the MAC
/// of the NIC as 6 bytes, which is the size of a filled MAC property on a
/// real Mac (sizes read with `ioreg` on a J293), whatever the size of the
/// placeholder. The placeholder here is made up. Without a NIC it stays.
#[test]
fn the_node_of_the_broadcom_function_gets_the_mac_of_the_nic() {
    const NODE: &str = "/arm-io/apcie/pci-bridge2/lan-1gb";
    let mut tree = made_up_tree();
    let arm_io = tree.root.at_mut("/arm-io").unwrap();
    arm_io.children.retain(|node| node.name() != Some("apcie"));
    arm_io.children.push(Node::new("apcie").with(
        Node::new("pci-bridge2").with(Node::new("lan-1gb").bytes("local-mac-address", &[0; 11])),
    ));
    let mut with_nic = inputs();
    with_nic.ethernet0 = Some([0x52, 0x54, 0, 1, 2, 3]);
    let filled = fill(&tree, &with_nic).unwrap();
    assert_eq!(
        property(&filled.tree, NODE, "local-mac-address"),
        [0x52, 0x54, 0, 1, 2, 3]
    );
    assert_eq!(inputs().ethernet0, None);
    let filled = fill(&tree, &inputs()).unwrap();
    assert_eq!(property(&filled.tree, NODE, "local-mac-address"), [0; 11]);
}

#[test]
fn the_network_function_gives_ethernet0_and_a_tree_without_chosen_is_refused() {
    let mut tree = made_up_tree();
    tree.root
        .at_mut("/chosen")
        .unwrap()
        .set("mac-address-ethernet0", vec![0; 6]);
    let mut with_nic = inputs();
    with_nic.ethernet0 = Some([0x52, 0x54, 0, 1, 2, 3]);
    let filled = fill(&tree, &with_nic).unwrap();
    assert_eq!(
        property(&filled.tree, "/chosen", "mac-address-ethernet0"),
        [0x52, 0x54, 0, 1, 2, 3]
    );

    let mut bare = made_up_tree();
    bare.root
        .children
        .retain(|node| node.name() != Some("chosen"));
    let error = fill(&bare, &inputs()).unwrap_err();
    assert!(error.contains("no /chosen"), "{error}");
}

#[test]
fn the_panic_region_is_filled_where_the_tree_lacks_its_size() {
    // A restore image's tree: `/pram` with a `reg` of zeros, and `/chosen`
    // without `embedded-panic-log-size` (MS1).
    let mut tree = made_up_tree();
    tree.root = tree.root.with(Node::new("pram").bytes("reg", &[0; 16]));
    assert!(
        tree.root
            .at("/chosen")
            .unwrap()
            .property("embedded-panic-log-size")
            .is_none()
    );
    let filled = fill(&tree, &inputs()).unwrap();
    let out = &filled.tree;

    // The size: a 32-bit integer, the region's size in bytes, as the
    // published kernel reads it (T3). Not zero: a panic has room.
    let size = property(out, "/chosen", "embedded-panic-log-size");
    assert_eq!(size, (PANIC_REGION.1 as u32).to_le_bytes());
    assert_ne!(PANIC_REGION.1, 0);
    // The region: its base and size in the two cells each of the root.
    let mut region = PANIC_REGION.0.to_le_bytes().to_vec();
    region.extend(PANIC_REGION.1.to_le_bytes());
    assert_eq!(property(out, "/pram", "reg"), region.as_slice());
    for name in ["reg", "embedded-panic-log-size"] {
        assert!(
            filled
                .written
                .iter()
                .any(|(_, written, code)| written == name && *code == "V3o"),
            "{name}"
        );
    }
    // A size that the tree has is replaced in the same form.
    let mut with_size = tree.clone();
    with_size
        .root
        .at_mut("/chosen")
        .unwrap()
        .set("embedded-panic-log-size", vec![PLACEHOLDER; 4]);
    let refilled = fill(&with_size, &inputs()).unwrap();
    assert_eq!(
        property(&refilled.tree, "/chosen", "embedded-panic-log-size"),
        size
    );
    // The filled tree is written and read back by the boot stage's form.
    let bytes = adt::encode(out).unwrap();
    assert_eq!(&adt::decode(&bytes).unwrap(), out);

    // A tree without `/pram` gets the size and no `/pram`: the fills make
    // no node.
    let bare = fill(&made_up_tree(), &inputs()).unwrap();
    assert!(bare.tree.at("/pram").is_none());
    assert_eq!(
        property(&bare.tree, "/chosen", "embedded-panic-log-size"),
        size
    );
}

#[test]
fn the_lock_regs_of_the_memory_controller_are_filled_from_the_reading() {
    use vmlab_hv_devices::apple::amcc::M1;
    // A restore image's tree: `/chosen/lock-regs/amcc` and its child
    // `amcc-ctrr-a`, each with a made-up phandle and nothing else (MS1).
    let mut tree = made_up_tree();
    let ctrr = Node::new("amcc-ctrr-a").bytes("AAPL,phandle", &0x71u32.to_le_bytes());
    let amcc = Node::new("amcc")
        .bytes("AAPL,phandle", &0x72u32.to_le_bytes())
        .with(ctrr);
    let lock_regs = Node::new("lock-regs")
        .bytes("AAPL,phandle", &0x73u32.to_le_bytes())
        .with(amcc);
    let chosen = tree.root.at_mut("/chosen").unwrap();
    *chosen = chosen.clone().with(lock_regs);
    let filled = fill(&tree, &inputs()).unwrap();
    let out = &filled.tree;

    let word = |value: u32| value.to_le_bytes().to_vec();
    let aperture: [(&str, Vec<u8>); 11] = [
        ("aperture-count", word(M1.aperture_count)),
        (
            "aperture-phys-addr",
            M1.aperture_phys_addr.to_le_bytes().to_vec(),
        ),
        ("aperture-size", word(M1.aperture_size)),
        ("plane-count", word(M1.plane_count)),
        ("plane-stride", word(M1.plane_stride)),
        ("broadcast-reg-offset", word(M1.broadcast.offset as u32)),
        ("broadcast-reg-mask", word(M1.broadcast.mask)),
        ("broadcast-reg-value", word(M1.broadcast.value)),
        (
            "cache-status-reg-offset",
            word(M1.cache_status.offset as u32),
        ),
        ("cache-status-reg-mask", word(M1.cache_status.mask)),
        ("cache-status-reg-value", word(M1.cache_status.value)),
    ];
    let region: [(&str, Vec<u8>); 11] = [
        ("lower-limit-reg-offset", word(M1.lower_limit.offset as u32)),
        ("lower-limit-reg-mask", word(M1.lower_limit.mask)),
        ("upper-limit-reg-offset", word(M1.upper_limit.offset as u32)),
        ("upper-limit-reg-mask", word(M1.upper_limit.mask)),
        ("enable-reg-offset", word(M1.enable.offset as u32)),
        ("enable-reg-mask", word(M1.enable.mask)),
        ("enable-reg-value", word(M1.enable.value)),
        ("lock-reg-offset", word(M1.lock.offset as u32)),
        ("lock-reg-mask", word(M1.lock.mask)),
        ("lock-reg-value", word(M1.lock.value)),
        ("page-size-shift", word(M1.page_size_shift)),
    ];
    for (path, rows) in [(LOCK_REGS_AMCC, &aperture), (LOCK_REGS_CTRR_A, &region)] {
        for (name, value) in rows {
            assert_eq!(property(out, path, name), value.as_slice(), "{path} {name}");
            assert!(
                filled
                    .written
                    .iter()
                    .any(|(at, written, code)| at == path && written == name && *code == "V3p"),
                "{path} {name}"
            );
        }
        // The phandle stays, and no other property is made.
        assert_eq!(out.at(path).unwrap().properties.len(), 11 + 2, "{path}");
    }
    assert_eq!(
        property(out, LOCK_REGS_AMCC, "AAPL,phandle"),
        0x72u32.to_le_bytes()
    );
    // The layout is the block the machine places: one aperture, the
    // planes inside it.
    assert_eq!(M1.aperture_count, 1);
    assert!(u64::from(M1.plane_count) * u64::from(M1.plane_stride) <= u64::from(M1.aperture_size));
    assert!(M1.broadcast.offset < u64::from(M1.aperture_size));
    // The filled tree is written and read back by the boot stage's form.
    let bytes = adt::encode(out).unwrap();
    assert_eq!(&adt::decode(&bytes).unwrap(), out);

    // A tree without `/chosen/lock-regs` gets none: the fills make no node.
    let bare = fill(&made_up_tree(), &inputs()).unwrap();
    assert!(bare.tree.at("/chosen/lock-regs").is_none());
    assert!(!bare.written.iter().any(|(_, _, code)| *code == "V3p"));
}

/// A name of the local policy that lowers the security of the machine, and
/// another that the 13.5 kext asks the manifest nodes for (MC6c S3, S4;
/// T6): the fills write none of them (Q8 = O2).
const NEVER_WRITTEN: [&str; 2] = ["lp-smb1", "love"];

/// The only two properties of the local policy that the fills write, and
/// only for a disk with the board's cryptex ticket (question 42 of #3092).
const POLICY: [&str; 2] = [REDUCED_SECURITY_NAME, CRYPTEX_TICKET_NAME];

/// Every node of `tree` with its path.
fn nodes<'a>(node: &'a Node, path: &str, out: &mut Vec<(String, &'a Node)>) {
    out.push((path.to_string(), node));
    for child in &node.children {
        let name = child.name().expect("a named node");
        let at = if path == "/" {
            format!("/{name}")
        } else {
            format!("{path}/{name}")
        };
        nodes(child, &at, out);
    }
}

#[test]
fn the_boot_nonce_hash_is_the_one_manifest_property_that_the_fills_write() {
    // A restore image's tree: `/chosen/manifest-properties` and
    // `manifest-object-properties` with placeholder properties that carry
    // the template flag, the other manifest nodes and `/chosen/asmb` with a
    // made-up phandle only (MC6c).
    let slots = |name: &str| {
        Node::new(name)
            .bytes("AAPL,phandle", &0x81u32.to_le_bytes())
            .bytes("made-up-slot0", &[PLACEHOLDER; 8])
            .bytes("made-up-slot1", &[PLACEHOLDER; 8])
    };
    let bare = |name: &str| Node::new(name).bytes("AAPL,phandle", &0x82u32.to_le_bytes());
    let mut tree = made_up_tree();
    let chosen = tree.root.at_mut("/chosen").unwrap();
    *chosen = chosen
        .clone()
        .with(slots("manifest-properties"))
        .with(slots("manifest-object-properties"))
        .with(bare("boot-object-manifests"))
        .with(bare("secure-boot-hashes"))
        .with(bare("asmb"));
    for node in ["manifest-properties", "manifest-object-properties"] {
        for slot in ["made-up-slot0", "made-up-slot1"] {
            tree.templates
                .push((format!("/chosen/{node}"), slot.to_string()));
        }
    }
    let before = tree.root.clone();
    let filled = fill(&tree, &inputs()).unwrap();
    let out = &filled.tree;

    // The property is there with 48 bytes of ours.
    assert_eq!(BOOT_NONCE_HASH_SIZE, 48);
    assert_eq!(
        property(out, MANIFEST_PROPERTIES, "BNCH"),
        BOOT_NONCE_HASH.as_slice()
    );
    assert_eq!(property(out, MANIFEST_PROPERTIES, "BNCH").len(), 48);
    assert!(
        filled
            .written
            .iter()
            .any(|(at, name, code)| at == MANIFEST_PROPERTIES && name == "BNCH" && *code == "V3q")
    );

    // It is the only property that the fills add under a manifest node or
    // the policy node, and the only one of the whole tree with class V3q.
    let (mut old, mut new) = (Vec::new(), Vec::new());
    nodes(&before, "/", &mut old);
    nodes(out, "/", &mut new);
    assert_eq!(old.len(), new.len(), "the fills make no node");
    let mut added = Vec::new();
    for ((path, was), (_, now)) in old.iter().zip(&new) {
        for (name, _) in &now.properties {
            if was.property(name).is_none() {
                added.push((path.clone(), name.clone()));
            }
        }
    }
    let guarded = |path: &str| {
        [
            "/chosen/manifest-properties",
            "/chosen/manifest-object-properties",
            "/chosen/boot-object-manifests",
            "/chosen/secure-boot-hashes",
            "/chosen/asmb",
        ]
        .contains(&path)
    };
    let manifest: Vec<_> = added.iter().filter(|(path, _)| guarded(path)).collect();
    assert_eq!(
        manifest,
        [&(MANIFEST_PROPERTIES.to_string(), "BNCH".to_string())]
    );
    assert_eq!(
        filled
            .written
            .iter()
            .filter(|(at, _, code)| guarded(at) || *code == "V3q")
            .count(),
        1
    );

    // No property of the local policy is anywhere in the filled tree.
    for (path, node) in &new {
        for (name, _) in &node.properties {
            assert!(!name.starts_with("lp-"), "{path} {name}");
            assert!(!NEVER_WRITTEN.contains(&name.as_str()), "{path} {name}");
        }
    }
    // The placeholder slots of the two property nodes become zeros of
    // their size, as every template that no row names (V3h), and the
    // phandles stay.
    for node in [MANIFEST_PROPERTIES, "/chosen/manifest-object-properties"] {
        assert_eq!(property(out, node, "made-up-slot0"), [0; 8]);
        assert_eq!(property(out, node, "AAPL,phandle"), 0x81u32.to_le_bytes());
    }
    // The filled tree is written and read back by the boot stage's form.
    let bytes = adt::encode(out).unwrap();
    assert_eq!(&adt::decode(&bytes).unwrap(), out);

    // A tree without the node gets none: the fills make no node.
    let none = fill(&made_up_tree(), &inputs()).unwrap();
    assert!(none.tree.at(MANIFEST_PROPERTIES).is_none());
    assert!(!none.written.iter().any(|(_, _, code)| *code == "V3q"));
}

#[test]
fn the_table_names_two_policy_properties_and_one_manifest_property() {
    // By the table itself, whatever tree it meets: one row under a manifest
    // node, and it is `BNCH`. Two rows under the policy node, `lp-smb0` and
    // `lp-spih` (question 42 of #3092), and no other row names a property
    // of the local policy.
    let manifest = |node: &str| {
        node.contains("manifest") || node.contains("secure-boot-hashes") || node.contains("asmb")
    };
    // And one row under `secure-boot-hashes`: the root hash of the volume
    // on the machine's disk (card MC12d, stop S9), which is no property of
    // a manifest or of the policy.
    let mut rows: Vec<&Fill> = FILLS.iter().filter(|fill| manifest(fill.node)).collect();
    rows.sort_by_key(|fill| fill.node);
    assert_eq!(rows.len(), 4, "{rows:?}");
    for (row, name, source) in [
        (rows[0], "lp-smb0", Source::ReducedSecurity),
        (rows[1], "lp-spih", Source::CryptexTicket),
    ] {
        assert_eq!(row.node, LOCAL_POLICY);
        assert_eq!(row.property, name);
        assert_eq!(row.code, "V3af");
        assert_eq!(row.source, source);
    }
    assert_eq!(rows[2].node, MANIFEST_PROPERTIES);
    assert_eq!(rows[2].property, "BNCH");
    assert_eq!(rows[2].code, "V3q");
    assert_eq!(rows[2].source, Source::BootNonceHash);
    assert_eq!(rows[3].node, SECURE_BOOT_HASHES);
    assert_eq!(rows[3].property, ROOT_HASH_NAME);
    assert_eq!(rows[3].source, Source::RootHash);
    for fill in FILLS {
        assert_eq!(
            fill.property.starts_with("lp-"),
            fill.node == LOCAL_POLICY && POLICY.contains(&fill.property),
            "{fill:?}"
        );
        assert!(!NEVER_WRITTEN.contains(&fill.property), "{fill:?}");
        // The value of ours has one row.
        assert_eq!(
            fill.source == Source::BootNonceHash,
            fill.property == "BNCH",
            "{fill:?}"
        );
    }
}

#[test]
fn the_panic_region_of_a_boot_is_below_the_framebuffer_and_outside_the_kernel() {
    use crate::apple::{PANIC_SIZE, framebuffer_base, panic_base};
    let base = panic_base(RAM).unwrap();
    assert_eq!(base + PANIC_SIZE, framebuffer_base(RAM).unwrap());
    assert_eq!(base % 0x4000, 0);
    assert!(PANIC_SIZE <= u64::from(u32::MAX));
    // RAM with no room under the framebuffer has no panic region.
    assert!(panic_base(0).is_none());
}

#[test]
fn every_row_of_the_table_is_a_class_of_v3() {
    let classes: BTreeSet<&str> = FILLS.iter().map(|fill| fill.code).collect();
    // V3h, V3k and V3m are the zeros of a template that no row names.
    let expected: BTreeSet<&str> = [
        "V3a", "V3b", "V3c", "V3d", "V3e", "V3f", "V3g", "V3i", "V3j", "V3l", "V3n", "V3o", "V3p",
        "V3q", "V3r", "V3s", "V3t", "V3u", "V3v", "V3w", "V3x", "V3y", "V3z", "V3aa", "V3ab",
        "V3ac", "V3ad", "V3ae", "V3af", "V3ag",
    ]
    .into_iter()
    .collect();
    assert_eq!(classes, expected);
    for fill in FILLS {
        assert!(fill.node.starts_with('/'), "{fill:?}");
        assert!(!fill.property.is_empty(), "{fill:?}");
        // A security value is never 0: no row turns a check off (ST5).
        if let Source::Production(value) = fill.source {
            assert_ne!(value, 0, "{fill:?}");
        }
    }
}

#[test]
fn the_made_up_tree_agrees_with_the_machine() {
    // With the GPU's two nodes: the machine has the GPU under every kernel
    // collection (card #2829, stop G7), so the map names them.
    let tree = with_gpu(made_up_tree());
    let missing = check(
        &tree.root,
        &crate::apple::model_map(&description(false)),
        &machine(),
    )
    .unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    // With an NVMe disk the map has `ans` and `sart-ans`, which the tree
    // lacks: no difference, the nodes are named.
    let missing = check(
        &tree.root,
        &crate::apple::model_map(&description(true)),
        &machine(),
    )
    .unwrap();
    assert_eq!(missing, ["/arm-io/ans", "/arm-io/sart-ans"]);
}

/// The made-up tree with its child of `/arm-io` of the name of `node`
/// replaced by `node`.
fn with_node(node: Node) -> Foreign {
    let mut tree = made_up_tree();
    let arm_io = tree.root.at_mut("/arm-io").unwrap();
    let name = node.name().unwrap().to_string();
    let at = arm_io
        .children
        .iter()
        .position(|child| child.name() == Some(name.as_str()))
        .unwrap();
    arm_io.children[at] = node;
    tree
}

#[test]
fn a_tree_that_disagrees_with_the_map_is_refused_by_name() {
    let map = crate::apple::model_map(&description(false));
    let refused = |tree: &Foreign| check(&tree.root, &map, &machine()).unwrap_err();

    // The serial port one page off.
    let moved = with_node(device(
        "uart0",
        map::UART0 + 0x4000,
        &[map::UART0_IRQ as u32],
    ));
    let error = refused(&moved);
    assert!(error.contains("macos-m1 V4"), "{error}");
    assert!(
        error.contains("/arm-io/uart0 reg 0 is not at 0x235200000"),
        "{error}"
    );
    // The tree's own value is in no message (V6).
    assert!(!error.contains("235204000"), "{error}");

    // The watchdog on another interrupt, and an I2C controller without one.
    let mut tree = with_node(device("wdt", map::WDT, &[map::WDT_IRQ as u32 + 1]));
    let i2c = tree.root.at_mut("/arm-io/i2c3").unwrap();
    i2c.properties.retain(|(name, _)| name != "interrupts");
    let error = refused(&tree);
    assert!(
        error.contains("/arm-io/wdt interrupt 0 is not 338"),
        "{error}"
    );
    assert!(
        error.contains("/arm-io/i2c3 interrupt 0 is not 630"),
        "{error}"
    );
    assert!(!error.contains("uart0"), "{error}");

    // A reg outside the ranges of /arm-io.
    let outside = with_node(Node::new("aic").cells("reg", &[0, 0x10, 0x4000, 0]));
    let error = refused(&outside);
    assert!(
        error.contains("/arm-io/aic reg: it is outside the ranges of its parents"),
        "{error}"
    );

    // The tree of another board, and of another chip.
    let mut other = made_up_tree();
    other.root.set("target-type", b"J293\0".to_vec());
    other
        .root
        .at_mut("/chosen")
        .unwrap()
        .set("chip-id", 0x8112u32.to_le_bytes().to_vec());
    let error = refused(&other);
    assert!(error.contains("/ target-type is not J274"), "{error}");
    assert!(error.contains("/chosen chip-id is not 0x8103"), "{error}");
}

#[test]
fn a_reg_is_translated_through_the_ranges_and_cells_of_its_parents() {
    let tree = made_up_tree();
    assert_eq!(
        reg(&tree.root, "/arm-io/uart0").unwrap(),
        [(map::UART0, 0x4000)]
    );
    // The child address of the low range is the physical one less its base.
    assert_eq!(io(0x2_0640_0000), 0x0640_0000);
    // One-word cells, and a bus inside the bus with its own ranges.
    let root = Node::new("device-tree").with(
        Node::new("soc")
            .u32("#address-cells", 1)
            .u32("#size-cells", 1)
            .cells("ranges", &[0x1000, 0, 2, 0x100])
            .with(
                Node::new("bus")
                    .u32("#address-cells", 1)
                    .u32("#size-cells", 1)
                    .cells("ranges", &[0, 0x1040, 0x40])
                    .with(Node::new("leaf").cells("reg", &[0x8, 0x4, 0x10, 0x4])),
            ),
    );
    assert_eq!(
        reg(&root, "/soc/bus/leaf").unwrap(),
        [(0x2_0000_0048, 4), (0x2_0000_0050, 4)]
    );
    // Cells of three words are refused, and so is a node with no reg.
    let wide = Node::new("device-tree").with(
        Node::new("soc")
            .u32("#address-cells", 3)
            .with(Node::new("leaf").cells("reg", &[0; 5])),
    );
    assert!(reg(&wide, "/soc/leaf").is_err());
    assert!(reg(&tree.root, "/chosen").is_err());
}

#[test]
fn an_address_is_named_by_the_smallest_node_that_holds_it() {
    let tree = made_up_tree();
    let names = address_names(&tree.root);
    assert_eq!(node_of(&names, ABSENT + 0x10), Some("/arm-io/made-up0"));
    assert_eq!(node_of(&names, map::UART0), Some("/arm-io/uart0"));
    assert_eq!(node_of(&names, ABSENT + 0x4000), None);
    // The subtrees of /cpus and /chosen name no addresses.
    assert!(
        names
            .iter()
            .all(|(_, _, path)| !path.starts_with("/cpus") && !path.starts_with("/chosen"))
    );
    // A node inside another's range is the one named.
    let wide = vec![
        (0x1000, 0x1000, "/big".to_string()),
        (0x1800, 0x100, "/small".to_string()),
    ];
    assert_eq!(node_of(&wide, 0x1810), Some("/small"));
    assert_eq!(node_of(&wide, 0x1010), Some("/big"));
}

#[test]
fn a_range_that_would_overflow_is_outside() {
    // A range whose parent base plus the offset passes 2^64 places nothing.
    let root = Node::new("device-tree").with(
        Node::new("soc")
            .cells("ranges", &[0, 0, u32::MAX, u32::MAX, 0x1000, 0])
            .with(Node::new("leaf").cells("reg", &[0x800, 0, 0x10, 0])),
    );
    let error = reg(&root, "/soc/leaf").unwrap_err();
    assert!(error.contains("outside the ranges"), "{error}");
}

#[test]
fn a_moved_usb_controller_pcie_host_or_smc_is_refused_by_name() {
    use super::testing::{apcie, device_regs, usb_drd};
    let map = crate::apple::model_map(&description(false));
    let refused = |tree: &Foreign| check(&tree.root, &map, &machine()).unwrap_err();

    // The DWC3 of the first type C port one block off.
    let error = refused(&with_node(usb_drd(0, map::DWC3[0] + 0x10_0000)));
    assert!(
        error.contains("/arm-io/usb-drd0 reg 0 is not at 0x382280000"),
        "{error}"
    );
    assert!(!error.contains("usb-drd1"), "{error}");

    // The PCIe host's ECAM elsewhere.
    let error = refused(&with_node(apcie(map::APCIE_CONFIG + 0x100_0000)));
    assert!(
        error.contains("/arm-io/apcie reg 0 is not at 0x690000000"),
        "{error}"
    );

    // The SMC's ASC elsewhere, and its mailbox without its last
    // interrupt.
    let error = refused(&with_node(device_regs(
        "smc",
        &[map::SMC + 0x4000, SMC_REGS[1], SMC_REGS[2]],
        &[400, 401, 402],
    )));
    assert!(
        error.contains("/arm-io/smc reg 0 is not at 0x23e400000"),
        "{error}"
    );
    assert!(
        error.contains("/arm-io/smc has no interrupt 403"),
        "{error}"
    );

    // The order of the mailbox's interrupts is not checked.
    let reordered = with_node(device_regs("smc", &SMC_REGS, &[403, 402, 401, 400]));
    assert!(check(&reordered.root, &map, &machine()).is_ok());
}

/// MC2, D2: the real tree's `smc` has three `reg` entries, the ASC first
/// and the SRAM window of our map at none of them. V4 checks the ASC only,
/// and the SRAM stays a region of our map.
#[test]
fn the_smc_is_checked_by_its_first_reg_and_not_by_the_sram() {
    use super::testing::device_regs;
    let map = crate::apple::model_map(&description(false));
    let smc = map
        .iter()
        .find(|expect| expect.path == "/arm-io/smc")
        .unwrap();
    assert_eq!(smc.regs, [(0, map::SMC)]);

    // The made-up tree's three-entry node agrees.
    let tree = made_up_tree();
    assert_eq!(reg(&tree.root, "/arm-io/smc").unwrap().len(), 3);
    assert!(check(&tree.root, &map, &machine()).is_ok());

    // A node that has the ASC alone agrees too, and one with the SRAM
    // window as its second entry, as our own tree has it.
    let irqs = [400, 401, 402, 403];
    for regs in [&[map::SMC][..], &[map::SMC, map::SMC_SRAM][..]] {
        let tree = with_node(device_regs("smc", regs, &irqs));
        assert!(check(&tree.root, &map, &machine()).is_ok(), "{regs:x?}");
    }
}

/// MC2, D1: a `chip-id` of zeros is what iBoot fills. The unfilled tree
/// would be refused, the fills write the machine's chip there, and the
/// filled tree is accepted. A chip that is not zero is kept by the fills
/// and still refused: the check moved after the fill, it was not dropped.
#[test]
fn a_chip_id_of_zeros_is_filled_and_then_checked() {
    let map = crate::apple::model_map(&description(false));
    let mut zeros = made_up_tree();
    zeros
        .root
        .at_mut("/chosen")
        .unwrap()
        .set("chip-id", vec![0; 4]);
    let error = check(&zeros.root, &map, &machine()).unwrap_err();
    assert!(error.contains("/chosen chip-id is not 0x8103"), "{error}");

    let filled = fill(&zeros, &inputs()).unwrap();
    assert_eq!(
        property(&filled.tree, "/chosen", "chip-id"),
        CHIP_ID.to_le_bytes()
    );
    assert!(
        filled
            .written
            .iter()
            .any(|(node, name, code)| node == "/chosen" && name == "chip-id" && *code == "V3d")
    );
    assert!(check(&filled.tree, &map, &machine()).is_ok());

    // A chip of zeros in 8 bytes is filled in 8.
    let mut wide = made_up_tree();
    wide.root
        .at_mut("/chosen")
        .unwrap()
        .set("chip-id", vec![0; 8]);
    let filled = fill(&wide, &inputs()).unwrap();
    assert_eq!(
        property(&filled.tree, "/chosen", "chip-id"),
        u64::from(CHIP_ID).to_le_bytes()
    );

    // Another chip stays, and the filled tree is refused.
    let mut other = made_up_tree();
    other
        .root
        .at_mut("/chosen")
        .unwrap()
        .set("chip-id", 0x8112u32.to_le_bytes().to_vec());
    let filled = fill(&other, &inputs()).unwrap();
    assert_eq!(
        property(&filled.tree, "/chosen", "chip-id"),
        0x8112u32.to_le_bytes()
    );
    let error = check(&filled.tree, &map, &machine()).unwrap_err();
    assert!(error.contains("/chosen chip-id is not 0x8103"), "{error}");

    // A tree without a chip gets none: the row is `IfPresent`.
    let mut none = made_up_tree();
    none.root
        .at_mut("/chosen")
        .unwrap()
        .properties
        .retain(|(name, _)| name != "chip-id");
    let filled = fill(&none, &inputs()).unwrap();
    assert!(
        filled
            .tree
            .at("/chosen")
            .unwrap()
            .property("chip-id")
            .is_none()
    );
}

#[test]
fn the_map_has_every_modelled_device_at_a_fixed_address() {
    let paths = |desc: &MachineDescription| -> Vec<String> {
        crate::apple::model_map(desc)
            .into_iter()
            .map(|expect| expect.path)
            .collect()
    };
    let plain = paths(&description(false));
    for path in [
        "/arm-io/uart0",
        "/arm-io/aic",
        "/arm-io/pmgr",
        "/arm-io/wdt",
        "/arm-io/apcie",
        "/arm-io/smc",
        "/arm-io/dart-dcp",
        "/arm-io/dart-disp0",
        "/arm-io/dart-dcpext",
        "/arm-io/dart-dispext0",
        "/arm-io/i2c4",
        "/arm-io/atc-phy0",
        "/arm-io/atc-phy1",
        "/arm-io/dart-usb0",
        "/arm-io/dart-usb1",
        "/arm-io/usb-drd0",
        "/arm-io/usb-drd1",
    ] {
        assert!(plain.iter().any(|p| p == path), "{path} in {plain:?}");
    }
    assert!(!plain.iter().any(|p| p == "/arm-io/ans"));
    // The GPU's `sgx` and coprocessor without `gpu = "agx"` (card #2829,
    // stop G7): the tree names them to Apple's driver in every boot.
    for path in ["/arm-io/sgx", "/arm-io/gfx-asc"] {
        assert!(plain.iter().any(|p| p == path), "{path} in {plain:?}");
    }
    // The ANS2 with its mailbox and NVMe interrupts, with an NVMe disk.
    let map = crate::apple::model_map(&description(true));
    let ans = map.iter().find(|e| e.path == "/arm-io/ans").unwrap();
    assert_eq!(ans.among, [583, 584, 585, 586, 590]);
}

/// The six frequencies that the kernel reads from the node of the running
/// CPU (T3, `pexpert/arm/pe_identify_machine.c`).
const CPU_FREQUENCIES: [&str; 6] = [
    "timebase-frequency",
    "bus-frequency",
    "memory-frequency",
    "peripheral-frequency",
    "fixed-frequency",
    "clock-frequency",
];

#[test]
fn the_power_managers_node_gets_the_board_and_the_halves_of_the_chip_revision() {
    // V3s (card #2739). A made-up tree with a power manager, a board in
    // `/chosen` and a chip revision of our own in `/arm-io`.
    let mut tree = made_up_tree();
    {
        let arm_io = tree.root.at_mut("/arm-io").unwrap();
        arm_io.set("chip-revision", 0xb7u32.to_le_bytes().to_vec());
        if arm_io.at("pmgr").is_none() {
            arm_io.children.push(Node::new("pmgr"));
        }
    }
    let filled = fill(&tree, &inputs()).unwrap();
    let out = &filled.tree;
    assert_eq!(
        property(out, "/arm-io/pmgr", "tunableh-board-id"),
        BOARD_ID.to_le_bytes()
    );
    assert_eq!(
        property(out, "/arm-io/pmgr", "tunableh-major-rev"),
        0xbu32.to_le_bytes()
    );
    assert_eq!(
        property(out, "/arm-io/pmgr", "tunableh-minor-rev"),
        0x7u32.to_le_bytes()
    );
    let rows: Vec<_> = filled
        .written
        .iter()
        .filter(|(_, _, code)| *code == "V3s")
        .map(|(at, name, _)| (at.as_str(), name.as_str()))
        .collect();
    assert_eq!(
        rows,
        [
            ("/arm-io/pmgr", TUNABLE_BOARD_NAME),
            ("/arm-io/pmgr", TUNABLE_MAJOR_NAME),
            ("/arm-io/pmgr", TUNABLE_MINOR_NAME),
        ]
    );
    // The board in `/chosen` and the revision in `/arm-io` stay as they
    // were: the rows copy them and change neither.
    assert_eq!(property(out, "/chosen", "board-id"), BOARD_ID.to_le_bytes());
    assert_eq!(
        property(out, "/arm-io", "chip-revision"),
        0xb7u32.to_le_bytes()
    );

    // A tree with no chip revision gets the board alone, and a tree with
    // no power manager gets none of the three, on any node.
    let mut bare = made_up_tree();
    {
        let arm_io = bare.root.at_mut("/arm-io").unwrap();
        arm_io
            .properties
            .retain(|(name, _)| name != "chip-revision");
        if arm_io.at("pmgr").is_none() {
            arm_io.children.push(Node::new("pmgr"));
        }
    }
    let filled = fill(&bare, &inputs()).unwrap();
    let pmgr = filled.tree.at("/arm-io/pmgr").unwrap();
    assert!(pmgr.property(TUNABLE_BOARD_NAME).is_some());
    assert!(pmgr.property(TUNABLE_MAJOR_NAME).is_none());
    assert!(pmgr.property(TUNABLE_MINOR_NAME).is_none());
    let mut none = made_up_tree();
    none.root
        .at_mut("/arm-io")
        .unwrap()
        .children
        .retain(|node| node.name() != Some("pmgr"));
    let filled = fill(&none, &inputs()).unwrap();
    assert!(!filled.written.iter().any(|(_, _, code)| *code == "V3s"));

    // By the table itself: three rows, all on the power manager's node.
    let rows: Vec<&Fill> = FILLS.iter().filter(|fill| fill.code == "V3s").collect();
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|fill| fill.node == "/arm-io/pmgr"));
}

/// The 32-bit words of a property.
fn words(bytes: &[u8]) -> Vec<u32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|word| u32::from_le_bytes(*word))
        .collect()
}

#[test]
fn the_power_managers_node_gets_the_four_tables_of_operating_points() {
    // V3t (card #2744). A made-up tree with a power manager that has none
    // of the four tables, as the file of a restore image.
    let mut tree = made_up_tree();
    {
        let arm_io = tree.root.at_mut("/arm-io").unwrap();
        if arm_io.at("pmgr").is_none() {
            arm_io.children.push(Node::new("pmgr"));
        }
    }
    let filled = fill(&tree, &inputs()).unwrap();
    let out = &filled.tree;
    // The E cluster: the five operating points of Linux's `t8103.dtsi`,
    // each a period (65 536 000 by the MHz, the form read on the J293) and
    // a voltage in mV of our rule.
    assert_eq!(
        words(property(out, "/arm-io/pmgr", "voltage-states1")),
        [
            109_226, 575, 67_423, 621, 49_201, 666, 38_460, 713, 31_751, 758
        ]
    );
    // The P cluster: fifteen, from 600 MHz to 3204 MHz.
    let p = words(property(out, "/arm-io/pmgr", "voltage-states5"));
    assert_eq!(p.len(), 30);
    assert_eq!(p[..4], [109_226, 575, 79_149, 603]);
    assert_eq!(p[28..], [20_454, 900]);
    // Table 8: twelve frequencies in Hz, each with a word of all ones.
    let t8 = words(property(out, "/arm-io/pmgr", "voltage-states8"));
    assert_eq!(t8.len(), 24);
    assert_eq!(t8[..4], [432_000_000, u32::MAX, 492_000_000, u32::MAX]);
    assert_eq!(t8[22..], [1_464_000_000, u32::MAX]);
    // Table 11: three entries of the number 1 and a voltage of ours.
    assert_eq!(
        words(property(out, "/arm-io/pmgr", "voltage-states11")),
        [1, 600, 1, 700, 1, 800]
    );
    let rows: Vec<_> = filled
        .written
        .iter()
        .filter(|(_, _, code)| *code == "V3t")
        .map(|(at, name, _)| (at.as_str(), name.as_str()))
        .collect();
    assert_eq!(
        rows,
        [
            ("/arm-io/pmgr", "voltage-states1"),
            ("/arm-io/pmgr", "voltage-states5"),
            ("/arm-io/pmgr", "voltage-states8"),
            ("/arm-io/pmgr", "voltage-states11"),
        ]
    );

    // A table that the user's tree has stays as it is, and the three
    // others are written.
    let mut own = tree.clone();
    own.root
        .at_mut("/arm-io/pmgr")
        .unwrap()
        .set("voltage-states5", vec![7; 16]);
    let filled = fill(&own, &inputs()).unwrap();
    assert_eq!(
        property(&filled.tree, "/arm-io/pmgr", "voltage-states5"),
        [7; 16]
    );
    assert_eq!(
        filled
            .written
            .iter()
            .filter(|(_, _, code)| *code == "V3t")
            .count(),
        3
    );

    // A tree with no power manager gets no table, on any node.
    let mut none = made_up_tree();
    none.root
        .at_mut("/arm-io")
        .unwrap()
        .children
        .retain(|node| node.name() != Some("pmgr"));
    let filled = fill(&none, &inputs()).unwrap();
    assert!(!filled.written.iter().any(|(_, _, code)| *code == "V3t"));
}

#[test]
fn every_table_of_operating_points_has_the_form_that_the_kext_takes() {
    // By the tables themselves (cards #2744 and #2754): entries of two
    // words in the table's form, at least one entry, and the frequencies
    // and the voltages rising.
    assert_eq!(
        VOLTAGE_STATES.map(|table| (table.name, table.form, table.mhz.len())),
        [
            ("voltage-states1", VoltageForm::Period, 5),
            ("voltage-states5", VoltageForm::Period, 15),
            ("voltage-states8", VoltageForm::Hertz, 12),
            ("voltage-states11", VoltageForm::Level, 3),
        ]
    );
    for table in &VOLTAGE_STATES {
        let words = words(&voltage_states(table));
        assert_eq!(words.len(), 2 * table.mhz.len(), "{}", table.name);
        assert!(!words.is_empty(), "{}: a table of no entry", table.name);
        assert!(table.mhz.windows(2).all(|pair| pair[0] < pair[1]));
        for (entry, mhz) in words.chunks(2).zip(table.mhz) {
            match table.form {
                VoltageForm::Period => {
                    // The period times the frequency is 65 536 000, less
                    // what the division drops.
                    let product = u64::from(entry[0]) * u64::from(*mhz);
                    assert!(product <= 65_536_000 && 65_536_000 - product < u64::from(*mhz));
                    assert_eq!(entry[1], voltage_of_ours(*mhz));
                }
                VoltageForm::Hertz => {
                    assert_eq!(u64::from(entry[0]), u64::from(*mhz) * 1_000_000);
                    assert_eq!(entry[1], u32::MAX);
                }
                VoltageForm::Level => {
                    assert_eq!(entry[0], 1);
                    assert_eq!(entry[1], voltage_of_ours(*mhz));
                }
            }
        }
        if table.form != VoltageForm::Hertz {
            let volts: Vec<u32> = words.chunks(2).map(|entry| entry[1]).collect();
            assert!(volts.windows(2).all(|pair| pair[0] < pair[1]));
            assert!(volts.iter().all(|volt| (500..1000).contains(volt)));
        }
    }
    // The clusters: both from 600 MHz (T4, `t8103.dtsi`).
    assert_eq!(VOLTAGE_STATES[0].mhz[0], VOLTAGE_STATES[1].mhz[0]);
    assert_eq!(period_of(600), 109_226);
    // The rule of the voltages: ours.
    assert_eq!(voltage_of_ours(600), 575);
    assert_eq!(voltage_of_ours(3204), 900);
    // One row for each table, all on the power manager's node.
    let rows: Vec<&Fill> = FILLS.iter().filter(|fill| fill.code == "V3t").collect();
    assert_eq!(rows.len(), VOLTAGE_STATES.len());
    for (index, row) in rows.iter().enumerate() {
        assert_eq!(row.node, "/arm-io/pmgr");
        assert_eq!(row.property, VOLTAGE_STATES[index].name);
        assert_eq!(row.source, Source::VoltageStates(index));
    }
}

#[test]
fn the_cpu_that_boots_gets_the_fixed_clock_of_24_mhz_and_no_other_frequency() {
    // V3r (card MC6j). The made-up tree has no frequency on a CPU, as the
    // file of a restore image, a watchdog that names the clock number 4,
    // and a table of clocks in `/arm-io` that the fills must leave alone.
    let mut tree = made_up_tree();
    let table = vec![0u8; 24];
    {
        let arm_io = tree.root.at_mut("/arm-io").unwrap();
        arm_io.set("clock-frequencies", table.clone());
        arm_io
            .at_mut("wdt")
            .unwrap()
            .set("clock-ids", 4u32.to_le_bytes().to_vec());
    }
    let filled = fill(&tree, &inputs()).unwrap();
    let out = &filled.tree;

    // The value: 24 MHz, the rate of the model's watchdog and of the
    // machine's counter, in 8 bytes.
    assert_eq!(FIXED_FREQUENCY, 24_000_000);
    assert_eq!(FIXED_FREQUENCY, vmlab_hv_devices::apple::wdt::FREQUENCY);
    assert_eq!(FIXED_FREQUENCY, crate::apple::COUNTER_FREQUENCY);
    assert_eq!(
        property(out, "/cpus/cpu0", "fixed-frequency"),
        24_000_000u64.to_le_bytes()
    );
    // On the CPU that boots and on no other.
    assert!(
        out.at("/cpus/cpu1")
            .unwrap()
            .property("fixed-frequency")
            .is_none()
    );
    let rows: Vec<_> = filled
        .written
        .iter()
        .filter(|(_, _, code)| *code == "V3r")
        .collect();
    assert_eq!(
        rows,
        [&(
            "/cpus/cpu0".to_string(),
            "fixed-frequency".to_string(),
            "V3r"
        )]
    );
    // No other frequency of the node is written, on any CPU.
    for cpu in ["/cpus/cpu0", "/cpus/cpu1"] {
        for name in CPU_FREQUENCIES {
            assert_eq!(
                out.at(cpu).unwrap().property(name).is_some(),
                cpu == "/cpus/cpu0" && name == "fixed-frequency",
                "{cpu} {name}"
            );
        }
    }
    // The table of `/arm-io` and the watchdog's clock number stay.
    assert_eq!(property(out, "/arm-io", "clock-frequencies"), table);
    assert_eq!(
        property(out, "/arm-io/wdt", "clock-ids"),
        4u32.to_le_bytes()
    );
    // The filled tree is written and read back by the boot stage's form.
    let bytes = adt::encode(out).unwrap();
    assert_eq!(&adt::decode(&bytes).unwrap(), out);
}

#[test]
fn the_fixed_clock_follows_the_cpu_that_boots_and_the_size_of_the_tree() {
    // The CPU that boots is the one whose `cpu-id` is 0, wherever it
    // stands, and a tree that has the property in 4 bytes keeps 4 bytes.
    let mut tree = made_up_tree();
    {
        let cpus = tree.root.at_mut("/cpus").unwrap();
        cpus.at_mut("cpu0")
            .unwrap()
            .set("cpu-id", 1u32.to_le_bytes().to_vec());
        let cpu1 = cpus.at_mut("cpu1").unwrap();
        cpu1.set("cpu-id", 0u32.to_le_bytes().to_vec());
        cpu1.set("fixed-frequency", vec![PLACEHOLDER; 4]);
    }
    let filled = fill(&tree, &inputs()).unwrap();
    let out = &filled.tree;
    assert_eq!(property(out, "/cpus/cpu1", "state"), b"running\0");
    assert_eq!(
        property(out, "/cpus/cpu1", "fixed-frequency"),
        24_000_000u32.to_le_bytes()
    );
    assert!(
        out.at("/cpus/cpu0")
            .unwrap()
            .property("fixed-frequency")
            .is_none()
    );
}

#[test]
fn the_table_has_one_row_of_a_clock_and_it_is_the_fixed_one() {
    // By the table itself: one row of class V3r, on the CPUs, and no row
    // names another frequency of a CPU or the clock table of `/arm-io`.
    let rows: Vec<&Fill> = FILLS.iter().filter(|fill| fill.code == "V3r").collect();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].node, "/cpus/*");
    assert_eq!(rows[0].property, FIXED_FREQUENCY_NAME);
    assert_eq!(rows[0].source, Source::FixedFrequency);
    for fill in FILLS {
        assert_eq!(
            fill.source == Source::FixedFrequency,
            fill.property == "fixed-frequency",
            "{fill:?}"
        );
        assert!(
            !CPU_FREQUENCIES.contains(&fill.property) || fill.property == "fixed-frequency",
            "{fill:?}"
        );
        assert!(!fill.property.starts_with("clock-frequencies"), "{fill:?}");
    }
}

/// A DART's node as the fills of V3u know one: `device_type` is `dart`.
fn dart_node(name: &str, base: u64) -> Node {
    device(name, base, &[]).string("device_type", "dart")
}

/// A made-up tree with three DARTs among the children of `/arm-io` and a
/// made-up `pmap-io-ranges` of `ranges` in `/defaults`.
fn tree_with_darts(ranges: Option<&[IoRange]>) -> Foreign {
    let mut tree = made_up_tree();
    let arm_io = tree.root.at_mut("/arm-io").unwrap();
    // The made-up tree's own `dart-dcp` and `dart-disp0` have no
    // `device_type`: these replace them, with a device between them.
    arm_io
        .children
        .retain(|node| !matches!(node.name(), Some("dart-dcp" | "dart-disp0")));
    arm_io.children.push(dart_node("dart-other", 0x2_3500_4000));
    arm_io
        .children
        .push(dart_node("dart-disp0", map::DISP0_DART));
    arm_io
        .children
        .push(device("not-a-dart", 0x2_3600_0000, &[]));
    arm_io.children.push(dart_node("dart-dcp", map::DCP_DART));
    if let Some(ranges) = ranges {
        let bytes: Vec<u8> = ranges.iter().flat_map(IoRange::encode).collect();
        tree.root
            .at_mut("/defaults")
            .unwrap()
            .set(IO_RANGES_NAME, bytes);
    }
    tree
}

fn pair(bytes: &[u8]) -> (u64, u64) {
    assert_eq!(bytes.len(), 16);
    (
        u64::from_le_bytes(bytes[..8].try_into().unwrap()),
        u64::from_le_bytes(bytes[8..].try_into().unwrap()),
    )
}

/// V3u (card #2757): each display DART's node gets the region of page
/// tables of each of its streams, the two tables at the region's start,
/// and every DART of `/arm-io` its number in the order of the tree.
#[test]
fn the_display_darts_get_their_regions_their_tables_and_their_numbers() {
    let filled = fill(&tree_with_darts(None), &inputs()).unwrap();
    let out = &filled.tree;
    let disp0 = "/arm-io/dart-disp0";
    assert_eq!(
        pair(property(out, disp0, "pt-region-0")),
        (PT_REGIONS[0].start, PT_REGIONS[0].end)
    );
    assert_eq!(
        pair(property(out, disp0, "l2-tt-0")),
        (PT_REGIONS[0].start, L2_TABLES)
    );
    assert_eq!(
        pair(property(out, disp0, "pt-region-4")),
        (PT_REGIONS[1].start, PT_REGIONS[1].end)
    );
    assert_eq!(
        pair(property(out, disp0, "l2-tt-4")),
        (PT_REGIONS[1].start, 2)
    );
    let dcp = out.at("/arm-io/dart-dcp").unwrap();
    assert_eq!(
        pair(dcp.property("pt-region-0").unwrap()),
        (PT_REGIONS[2].start, PT_REGIONS[2].end)
    );
    assert_eq!(
        pair(dcp.property("l2-tt-0").unwrap()),
        (PT_REGIONS[2].start, 2)
    );
    // The machine gave no region for stream 4 of the DCP's DART.
    assert_eq!(dcp.property("pt-region-4"), None);
    assert_eq!(dcp.property("l2-tt-4"), None);

    // The numbers count the DARTs and skip a node that is none.
    for (name, id) in [("dart-other", 0u32), ("dart-disp0", 1), ("dart-dcp", 2)] {
        assert_eq!(
            property(out, &format!("/arm-io/{name}"), DART_ID_NAME),
            id.to_le_bytes(),
            "{name}"
        );
    }
    for name in ["not-a-dart", "uart0", "dart-usb0"] {
        let node = out.at(&format!("/arm-io/{name}")).unwrap();
        assert_eq!(node.property(DART_ID_NAME), None, "{name}");
        assert_eq!(node.property("pt-region-0"), None, "{name}");
    }
    for name in [
        "pt-region-0",
        "l2-tt-0",
        "pt-region-4",
        "l2-tt-4",
        "dart-id",
    ] {
        assert!(
            filled
                .written
                .contains(&(disp0.to_string(), name.to_string(), "V3u")),
            "{name}"
        );
    }

    // A tree whose DART has no node gets no node: the rows write only
    // where the node is.
    let mut bare = tree_with_darts(None);
    bare.root
        .at_mut("/arm-io")
        .unwrap()
        .children
        .retain(|node| node.name() != Some("dart-dcp"));
    let filled = fill(&bare, &inputs()).unwrap();
    assert!(filled.tree.at("/arm-io/dart-dcp").is_none());
    assert_eq!(
        property(&filled.tree, disp0, DART_ID_NAME),
        1u32.to_le_bytes()
    );
}

/// V3v (card #2757): the boot stage's entries follow the tree's own in
/// `pmap-io-ranges`, each in the 24 bytes of T3's `pmap_io_range_t`, and
/// an address that the tree names already is not added again.
#[test]
fn the_io_ranges_get_the_boot_stages_entries_after_the_trees_own() {
    let own = [
        IoRange {
            address: 0x2_3130_4000,
            length: 0x4000,
            wimg: io_range::DEVICE,
            signature: *b"DART",
        },
        // The address of the first entry of the machine's.
        IoRange {
            address: IO_RANGES[0].address,
            length: 0x8000,
            wimg: io_range::DEVICE,
            signature: *b"MADE",
        },
    ];
    let filled = fill(&tree_with_darts(Some(&own)), &inputs()).unwrap();
    let bytes = property(&filled.tree, "/defaults", IO_RANGES_NAME);
    let expected: Vec<u8> = [own[0], own[1], IO_RANGES[1]]
        .iter()
        .flat_map(IoRange::encode)
        .collect();
    assert_eq!(bytes, expected);
    // The form of an entry: the address, the length, the attributes, and
    // the signature as a 32-bit integer.
    let last = &bytes[2 * IO_RANGE_SIZE..];
    assert_eq!(last[..8], 0x8_7000_0000u64.to_le_bytes());
    assert_eq!(last[8..16], 0x2_8000u64.to_le_bytes());
    assert_eq!(last[16..20], 0x6000_4016u32.to_le_bytes());
    assert_eq!(&last[20..], b"VRAC");
    assert!(
        filled
            .written
            .contains(&("/defaults".to_string(), IO_RANGES_NAME.to_string(), "V3v"))
    );

    // A tree without the property gets none.
    let filled = fill(&tree_with_darts(None), &inputs()).unwrap();
    assert_eq!(
        filled
            .tree
            .at("/defaults")
            .unwrap()
            .property(IO_RANGES_NAME),
        None
    );
}

/// The 28 entries of V3v as read on the J293: the counts of each
/// signature, in the tree's order.
#[test]
fn the_table_of_the_boot_stages_io_ranges_has_the_counts_of_the_j293() {
    let signatures: Vec<&[u8; 4]> = IBOOT_IO_RANGES.iter().map(|(name, _)| *name).collect();
    let runs: Vec<(&[u8; 4], usize)> = signatures
        .chunk_by(|a, b| a == b)
        .map(|run| (run[0], run.len()))
        .collect();
    assert_eq!(
        runs,
        [
            (b"RVBR", 8),
            (b"CPMU", 8),
            (b"SMKD", 1),
            (b"CARV", 6),
            (b"GUAT", 5)
        ]
    );
    let tables: Vec<usize> = IBOOT_IO_RANGES
        .iter()
        .filter_map(|(_, kind)| match kind {
            IbootRange::DisplayTables(n) => Some(*n),
            _ => None,
        })
        .collect();
    assert_eq!(tables, [0, 1, 2, 3, 4, 5]);
}

/// A description of the machine with the M1's GPU on the macOS path.
fn description_with_agx() -> MachineDescription {
    let mut desc = description(false);
    desc.display = Some(
        serde_json::from_value(serde_json::json!({
            "device": "apple-boot-fb", "gpu": "agx", "render_device": "software",
            "pci": {"bus": 0, "device": 0, "function": 0}, "rom": null,
        }))
        .unwrap(),
    );
    desc
}

/// GPU YC2 (card #2765), V3w and V3x: the GPU's node gets the base and
/// the size of its five regions, the two empty regions, the firmware's
/// address space and the page number of the context table, and its
/// coprocessor's node the two segments. What the file has stays.
#[test]
fn the_gpus_nodes_get_their_regions_and_the_firmwares_segments() {
    let tree = with_gpu(made_up_tree());
    let filled = fill(&tree, &inputs()).unwrap();
    let quad = |name: &str| pair_of(property(&filled.tree, SGX, name));
    fn pair_of(bytes: &[u8]) -> u64 {
        u64::from_le_bytes(bytes.try_into().expect("8 bytes"))
    }
    for (index, name) in GPU_REGIONS.iter().enumerate() {
        assert_eq!(quad(&format!("{name}-base")), GPU_MEMORY[index].0, "{name}");
        assert_eq!(quad(&format!("{name}-size")), GPU_MEMORY[index].1, "{name}");
    }
    for name in ["gfx-data-shared-ro", "gfx-data-shared-rw"] {
        assert_eq!(quad(&format!("{name}-base")), 0);
        assert_eq!(quad(&format!("{name}-size")), 0);
    }
    // The firmware's half of the address space ends where the kernel's
    // starts (T1, T2).
    assert_eq!(quad("rtkit-private-vm-region-base"), 0xffff_ff80_0000_0000);
    assert_eq!(
        quad("rtkit-private-vm-region-base").wrapping_add(quad("rtkit-private-vm-region-size")),
        0xffff_ffa0_0000_0000
    );
    // The context table's address in 16K pages, 4 bytes.
    assert_eq!(
        property(&filled.tree, SGX, CONTEXT_TABLE_PAGE_NAME),
        ((GPU_MEMORY[0].0 >> 14) as u32).to_le_bytes()
    );
    // What the file has stays: the made-up value, `reg`, `interrupts`.
    let before = tree.root.at(SGX).unwrap();
    for name in ["gpu-made-up-gain", "reg", "interrupts"] {
        assert_eq!(
            property(&filled.tree, SGX, name),
            before.property(name).unwrap()
        );
    }
    // 17 names of V3w and `perf-state-table-count` of V3ad are new.
    assert_eq!(
        filled.tree.at(SGX).unwrap().properties.len(),
        before.properties.len() + 18
    );

    // The segments: 32 bytes each, the code and then the data.
    assert_eq!(
        property(&filled.tree, GPU_ASC, SEGMENT_NAMES_NAME),
        b"__TEXT;__DATA\0"
    );
    let ranges = property(&filled.tree, GPU_ASC, SEGMENT_RANGES_NAME);
    assert_eq!(ranges.len(), 2 * SEGMENT_RANGE_SIZE);
    let entry = |n: usize| {
        let bytes = &ranges[n * SEGMENT_RANGE_SIZE..][..SEGMENT_RANGE_SIZE];
        (
            pair_of(&bytes[..8]),
            pair_of(&bytes[8..16]),
            pair_of(&bytes[16..24]),
            u32::from_le_bytes(bytes[24..28].try_into().unwrap()),
            u32::from_le_bytes(bytes[28..].try_into().unwrap()),
        )
    };
    let (code, data) = (GPU_FIRMWARE, GPU_MEMORY[4]);
    assert_eq!(
        entry(0),
        (code.0, FIRMWARE_VM_BASE, code.0, code.1 as u32, 1)
    );
    assert_eq!(
        entry(1),
        (data.0, FIRMWARE_VM_BASE + code.1, data.0, data.1 as u32, 0)
    );
    // The data segment is the region `gfx-data`.
    assert_eq!(GPU_REGIONS[4], "gfx-data");
    let before = tree.root.at(GPU_ASC).unwrap();
    assert_eq!(
        filled.tree.at(GPU_ASC).unwrap().properties.len(),
        before.properties.len() + 2
    );

    let count = |code: &str| {
        filled
            .written
            .iter()
            .filter(|(_, _, class)| *class == code)
            .count()
    };
    assert_eq!((count("V3w"), count("V3x")), (17, 2));

    // A value that the tree already holds is replaced: the addresses are
    // the machine's, never the file's.
    let mut held = with_gpu(made_up_tree());
    let sgx = held.root.at_mut(SGX).unwrap();
    sgx.set("gfx-handoff-base", 0x1234_5678u64.to_le_bytes().to_vec());
    let filled = fill(&held, &inputs()).unwrap();
    assert_eq!(
        pair_of(property(&filled.tree, SGX, "gfx-handoff-base")),
        GPU_MEMORY[3].0
    );

    // A tree without the two nodes gets neither, and no row adds a node.
    let filled = fill(&made_up_tree(), &inputs()).unwrap();
    assert!(filled.tree.at(SGX).is_none());
    assert!(filled.tree.at(GPU_ASC).is_none());
    assert!(
        filled
            .written
            .iter()
            .all(|(_, _, class)| *class != "V3w" && *class != "V3x")
    );

    // A machine that gives no regions writes none of the rows.
    let none = Inputs {
        gpu_regions: &[],
        ..inputs()
    };
    let filled = fill(&tree, &none).unwrap();
    for name in ["gpu-region-base", "gfx-data-size", CONTEXT_TABLE_PAGE_NAME] {
        assert!(filled.tree.at(SGX).unwrap().property(name).is_none());
    }
    assert!(
        filled
            .tree
            .at(GPU_ASC)
            .unwrap()
            .property(SEGMENT_RANGES_NAME)
            .is_none()
    );
    assert!(
        filled
            .tree
            .at(GPU_ASC)
            .unwrap()
            .property(SEGMENT_NAMES_NAME)
            .is_none()
    );
}

/// The rows of V3w name the five regions in the order of the `GUAT`
/// entries, and no row writes what GPU YC2 leaves to a trace: the
/// operating points and the flag `gptbat-ready`.
#[test]
fn the_table_names_the_gpus_regions_in_the_order_of_the_io_ranges() {
    let guat = IBOOT_IO_RANGES
        .iter()
        .filter(|(_, kind)| matches!(kind, IbootRange::Gpu(..)))
        .count();
    assert_eq!(guat, GPU_REGIONS.len());
    for (index, name) in GPU_REGIONS.iter().enumerate() {
        let source = |suffix: &str| {
            let property = format!("{name}-{suffix}");
            FILLS
                .iter()
                .find(|fill| fill.node == SGX && fill.property == property)
                .unwrap_or_else(|| panic!("no row for {property}"))
                .source
        };
        assert_eq!(source("base"), Source::GpuRegionBase(index));
        assert_eq!(source("size"), Source::GpuRegionSize(index));
    }
    for fill in FILLS.iter().filter(|fill| fill.node == SGX) {
        assert!(matches!(fill.code, "V3w" | "V3ad"), "{fill:?}");
        assert_ne!(fill.property, "gptbat-ready", "{fill:?}");
    }
    // A size past 32 bits has no entry of `segment-ranges`.
    assert!(segment_ranges((0x8_0000_0000, 1 << 32), (0x8_1000_0000, 0x4000)).is_none());
}

/// V3ad (GPU YC4, stop G2): the GPU's operating points replace the zeros
/// of the file, with the three counts that go with them. The base state
/// of Apple's driver, 3 where the tree names none, is inside the count
/// that the driver reads, and a machine without the GPU keeps the file's
/// values.
#[test]
fn the_gpus_operating_points_replace_the_zeros_of_the_file() {
    let tree = with_gpu(made_up_tree());
    let filled = fill(&tree, &inputs()).unwrap();
    let word = |name: &str| {
        u32::from_le_bytes(
            property(&filled.tree, SGX, name)
                .try_into()
                .expect("4 bytes"),
        )
    };
    let points = crate::apple::GPU_PERF_STATES;
    let states = property(&filled.tree, SGX, "perf-states");
    assert_eq!(states.len(), 8 * points.len());
    for (entry, (freq, volt)) in states.chunks(8).zip(points) {
        assert_eq!(entry[..4], freq.to_le_bytes());
        assert_eq!(entry[4..], volt.to_le_bytes());
    }
    // The first point is the GPU off, and every other one is a state.
    assert_eq!(points[0].0, 0);
    assert!(
        points[1..]
            .iter()
            .all(|(freq, volt)| *freq != 0 && *volt != 0)
    );
    assert_eq!(word("perf-state-count") as usize, points.len());
    assert_eq!(word(GPU_STATE_COUNT_NAME) as usize, points.len() - 1);
    assert_eq!(word("perf-state-table-count"), 1);
    // The driver's base state where the tree has no
    // `gpu-perf-base-pstate`: the trace of card #2806 shows the panic of
    // G2 where it is past the count, and the fills write no such name.
    const BASE_STATE: u32 = 3;
    assert!(BASE_STATE <= word(GPU_STATE_COUNT_NAME));
    assert!(
        filled
            .tree
            .at(SGX)
            .unwrap()
            .property("gpu-perf-base-pstate")
            .is_none()
    );
    for name in [
        "perf-state-count",
        "perf-state-table-count",
        GPU_STATE_COUNT_NAME,
        "perf-states",
    ] {
        assert!(
            filled
                .written
                .iter()
                .any(|(node, written, code)| node == SGX && written == name && *code == "V3ad"),
            "{name}"
        );
    }

    // Without the GPU the node is as the file has it.
    let bare = Inputs {
        gpu_regions: &[],
        ..inputs()
    };
    let filled = fill(&tree, &bare).unwrap();
    let before = tree.root.at(SGX).unwrap();
    for name in ["perf-state-count", GPU_STATE_COUNT_NAME, "perf-states"] {
        assert_eq!(
            property(&filled.tree, SGX, name),
            before.property(name).unwrap()
        );
    }
    assert!(
        filled
            .tree
            .at(SGX)
            .unwrap()
            .property("perf-state-table-count")
            .is_none()
    );
    assert!(filled.written.iter().all(|(_, _, class)| *class != "V3ad"));
}

/// V3ae (GPU YC4, stop G3): the nub of the GPU's coprocessor says that
/// its firmware is loaded, with the segments of V3x, and never that it
/// runs. A machine without the GPU leaves the nub as the file has it.
#[test]
fn the_nub_of_the_gpus_coprocessor_says_that_its_firmware_is_loaded() {
    let tree = with_gpu(made_up_tree());
    let filled = fill(&tree, &inputs()).unwrap();
    let nub = filled.tree.at(GPU_NUB).unwrap();
    assert_eq!(
        property(&filled.tree, GPU_NUB, "pre-loaded"),
        1u32.to_le_bytes()
    );
    assert!(nub.property("running").is_none());
    for name in [SEGMENT_NAMES_NAME, SEGMENT_RANGES_NAME] {
        assert_eq!(
            property(&filled.tree, GPU_NUB, name),
            property(&filled.tree, GPU_ASC, name),
            "{name}"
        );
    }
    assert_eq!(
        property(&filled.tree, GPU_NUB, SEGMENT_RANGES_NAME).len(),
        2 * SEGMENT_RANGE_SIZE
    );
    assert_eq!(
        property(&filled.tree, GPU_NUB, "made-up-flag"),
        5u32.to_le_bytes()
    );
    let written = filled
        .written
        .iter()
        .filter(|(node, _, class)| node == GPU_NUB && *class == "V3ae")
        .count();
    assert_eq!(written, 3);

    let bare = Inputs {
        gpu_regions: &[],
        ..inputs()
    };
    let filled = fill(&tree, &bare).unwrap();
    assert_eq!(
        filled.tree.at(GPU_NUB).unwrap().properties.len(),
        tree.root.at(GPU_NUB).unwrap().properties.len()
    );
    assert!(filled.written.iter().all(|(_, _, class)| *class != "V3ae"));
}

/// V4 on the macOS path with `gpu = "agx"`: the map holds the GPU's two
/// nodes, a tree that has them at the machine's addresses passes, and
/// one that moves the GPU or lacks an interrupt of its mailbox is refused
/// by name. Without `gpu = "agx"` in the description both are checked the
/// same way (card #2829, stop G7): the device is there in both cases.
#[test]
fn the_gpus_nodes_are_checked_against_the_map_with_and_without_a_declared_gpu() {
    let desc = description_with_agx();
    assert!(crate::apple::has_agx(&desc));
    let map_with = crate::apple::model_map(&desc);
    let tree = with_gpu(made_up_tree());
    let filled = fill(&tree, &inputs()).unwrap();
    let missing = check(&filled.tree, &map_with, &machine()).unwrap();
    assert!(
        !missing.iter().any(|node| node == SGX || node == GPU_ASC),
        "{missing:?}"
    );
    // A tree without the nodes is not refused: they are named as missing.
    let missing = check(&made_up_tree().root, &map_with, &machine()).unwrap();
    assert!(missing.iter().any(|node| node == SGX));
    assert!(missing.iter().any(|node| node == GPU_ASC));

    // The GPU moved, and the mailbox without its first interrupt.
    let mut moved = made_up_tree();
    let irqs: Vec<u32> = (1..4).map(|n| (map::GPU_MBOX_IRQ + n) as u32).collect();
    let arm_io = moved.root.at_mut("/arm-io").unwrap();
    *arm_io = arm_io
        .clone()
        .with(device("sgx", map::SGX + 0x10_0000, &[]))
        .with(device("gfx-asc", map::GPU_ASC, &irqs));
    let error = check(&moved.root, &map_with, &machine()).unwrap_err();
    assert!(
        error.contains(&format!("/arm-io/sgx reg 0 is not at {:#x}", map::SGX)),
        "{error}"
    );
    assert!(
        error.contains(&format!(
            "/arm-io/gfx-asc has no interrupt {}",
            map::GPU_MBOX_IRQ
        )),
        "{error}"
    );
    // The tree's value is in no message (V6).
    assert!(
        !error.contains(&format!("{:x}", map::SGX + 0x10_0000)),
        "{error}"
    );

    // Without `gpu = "agx"` the machine has the device all the same, and
    // V4 refuses the same tree with the same words.
    let plain = description(false);
    assert!(!crate::apple::has_agx(&plain));
    assert_eq!(
        check(&moved.root, &crate::apple::model_map(&plain), &machine()).unwrap_err(),
        error
    );
}

/// V3y: the count of stream ids of the DARTs of the two PCIe controllers
/// is the count that the 13.5 kernel takes from the DART (W3 of MC6x),
/// [`STREAM_ID_COUNT`], and the list of stream ids is the node's own
/// `sids-a0`. The counts and the bytes of the made-up nodes below are
/// ours: 40 and 24 are the counts of no Apple tree, and the lists are
/// placeholder bytes and bytes of our own.
#[test]
fn the_darts_of_the_pcie_controllers_get_the_stream_id_count_of_the_kernel() {
    /// The made-up `sids-a0` of a node: four bytes of ours.
    const FORM: [u8; 4] = [0x51, 0x52, 0x53, 0x54];

    // The made-up tree has neither node: no row of V3y writes.
    let filled = fill(&made_up_tree(), &inputs()).unwrap();
    assert!(!filled.written.iter().any(|(_, _, code)| *code == "V3y"));

    // A tree with both nodes and one more DART with the same properties.
    let dart = |name: &str| {
        let mut node = Node::new(name);
        node.set("sid-count", 40u32.to_le_bytes().to_vec());
        node.set("sids", vec![PLACEHOLDER; 8]);
        node.set("sid-count-a0", 24u32.to_le_bytes().to_vec());
        node.set("sids-a0", FORM.to_vec());
        node
    };
    let mut tree = made_up_tree();
    {
        let arm_io = tree.root.at_mut("/arm-io").unwrap();
        arm_io.children.push(dart("dart-apciec0"));
        arm_io.children.push(dart("dart-apciec1"));
        arm_io.children.push(dart("dart-other"));
    }
    let filled = fill(&tree, &inputs()).unwrap();
    let out = &filled.tree;
    for path in ["/arm-io/dart-apciec0", "/arm-io/dart-apciec1"] {
        assert_eq!(
            property(out, path, "sid-count"),
            STREAM_ID_COUNT.to_le_bytes()
        );
        assert_eq!(property(out, path, "sids"), FORM);
        // The two `-a0` properties stay as the file has them.
        assert_eq!(property(out, path, "sid-count-a0"), 24u32.to_le_bytes());
        assert_eq!(property(out, path, "sids-a0"), FORM);
    }
    // A DART of another name keeps its count and its list.
    assert_eq!(
        property(out, "/arm-io/dart-other", "sid-count"),
        40u32.to_le_bytes()
    );
    assert_eq!(
        property(out, "/arm-io/dart-other", "sids"),
        [PLACEHOLDER; 8]
    );
    let rows: Vec<_> = filled
        .written
        .iter()
        .filter(|(_, _, code)| *code == "V3y")
        .map(|(at, name, _)| (at.as_str(), name.as_str()))
        .collect();
    assert_eq!(
        rows,
        [
            ("/arm-io/dart-apciec0", STREAM_ID_COUNT_NAME),
            ("/arm-io/dart-apciec1", STREAM_ID_COUNT_NAME),
            ("/arm-io/dart-apciec0", STREAM_IDS_NAME),
            ("/arm-io/dart-apciec1", STREAM_IDS_NAME),
        ]
    );
    // Under the monitors no row writes a count (card #3258, G1461).
    let monitored = Inputs {
        monitored: true,
        ..inputs()
    };
    let filled = fill(&tree, &monitored).unwrap();
    assert!(!filled.written.iter().any(|(_, _, code)| *code == "V3y"));

    // A node without `sids-a0` keeps its list and still gets the count.
    let mut plain = made_up_tree();
    {
        let mut node = dart("dart-apciec0");
        node.properties.retain(|(name, _)| name != "sids-a0");
        plain.root.at_mut("/arm-io").unwrap().children.push(node);
    }
    let filled = fill(&plain, &inputs()).unwrap();
    let out = &filled.tree;
    assert_eq!(
        property(out, "/arm-io/dart-apciec0", "sid-count"),
        STREAM_ID_COUNT.to_le_bytes()
    );
    assert_eq!(
        property(out, "/arm-io/dart-apciec0", "sids"),
        [PLACEHOLDER; 8]
    );

    // A node that lacks both properties gets neither: no row adds one.
    let mut bare = made_up_tree();
    {
        let mut node = Node::new("dart-apciec0");
        node.set("sids-a0", FORM.to_vec());
        bare.root.at_mut("/arm-io").unwrap().children.push(node);
    }
    let filled = fill(&bare, &inputs()).unwrap();
    assert!(!filled.written.iter().any(|(_, _, code)| *code == "V3y"));
    let node = filled.tree.at("/arm-io/dart-apciec0").unwrap();
    assert!(node.property("sid-count").is_none());
    assert!(node.property("sids").is_none());

    // By the table itself: four rows, each on a property that the node
    // must have.
    let rows: Vec<&Fill> = FILLS.iter().filter(|fill| fill.code == "V3y").collect();
    assert_eq!(rows.len(), 4);
    assert!(rows.iter().all(|fill| fill.presence == IfPresent));
}

/// MC12c (card #2782), V3z: where the machine has the ANS2, the nub of its
/// coprocessor says what iBoot says of a coprocessor that it loaded, with
/// the two segments and the region at the machine's addresses. Without the
/// ANS2 the four names stay away and the region is zeros.
/// Card #2782, stop S6: `/chosen` names the system volume of the machine's
/// disk as the root, in the text form that the published `IOFindBSDRoot`
/// reads (a C string of 36 characters), whether the file has the property
/// or not; a machine whose disk has no system volume gets none.
#[test]
fn chosen_names_the_system_volume_of_the_disk_as_the_root() {
    let tree = made_up_tree();
    assert!(
        tree.root
            .at("/chosen")
            .unwrap()
            .property("boot-uuid")
            .is_none()
    );
    let without = fill(&tree, &inputs()).unwrap();
    let chosen = without.tree.at("/chosen").unwrap();
    assert!(chosen.property("boot-uuid").is_none());

    let uuid: [u8; 16] = std::array::from_fn(|n| 0xa0 + n as u8);
    assert!(chosen.property("apfs-preboot-uuid").is_none());
    let with = Inputs {
        boot_uuid: Some(uuid),
        ..inputs()
    };
    let filled = fill(&tree, &with).unwrap();
    assert_eq!(
        property(&filled.tree, "/chosen", "boot-uuid"),
        b"A0A1A2A3-A4A5-A6A7-A8A9-AAABACADAEAF\0"
    );
    // The driver that publishes the root's media takes the same volume
    // from `apfs-preboot-uuid` (stop S7).
    assert_eq!(
        property(&filled.tree, "/chosen", "apfs-preboot-uuid"),
        property(&filled.tree, "/chosen", "boot-uuid")
    );
    assert!(
        filled
            .written
            .iter()
            .any(|(node, name, code)| node == "/chosen" && name == "boot-uuid" && *code == "V3f")
    );
    // A placeholder of the file is replaced.
    let mut tree = made_up_tree();
    tree.root
        .at_mut("/chosen")
        .unwrap()
        .set("boot-uuid", vec![PLACEHOLDER; 16]);
    let filled = fill(&tree, &with).unwrap();
    assert_eq!(property(&filled.tree, "/chosen", "boot-uuid").len(), 37);
}

/// Card #3100 (G640): a tree with a board of zeros, as the file of a restore
/// image has it, gets the machine's board, and the power manager's node the
/// same one (V3s). A tree with a board of its own keeps it.
#[test]
fn a_board_of_zeros_becomes_the_board_of_the_machine() {
    let mut tree = made_up_tree();
    let kept = fill(&tree, &inputs()).unwrap();
    assert_eq!(
        property(&kept.tree, "/chosen", "board-id"),
        BOARD_ID.to_le_bytes()
    );
    tree.root
        .at_mut("/chosen")
        .unwrap()
        .set("board-id", vec![0; 4]);
    let arm_io = tree.root.at_mut("/arm-io").unwrap();
    if arm_io.at("pmgr").is_none() {
        arm_io.children.push(Node::new("pmgr"));
    }
    let filled = fill(&tree, &inputs()).unwrap();
    let board = crate::apple::BOARD_ID.to_le_bytes();
    assert_ne!(crate::apple::BOARD_ID, BOARD_ID);
    assert_eq!(property(&filled.tree, "/chosen", "board-id"), board);
    assert_eq!(
        property(&filled.tree, "/arm-io/pmgr", TUNABLE_BOARD_NAME),
        board
    );
}

/// Card #3100: a machine whose disk has the board's cryptex ticket says
/// Reduced Security and gives the hash of the ticket, and nothing else of
/// the local policy. A disk without one gives neither. The hash is made up.
#[test]
fn the_local_policy_names_reduced_security_only_with_a_board_ticket() {
    let mut tree = made_up_tree();
    let chosen = tree.root.at_mut("/chosen").unwrap();
    *chosen = chosen.clone().with(Node::new("asmb"));
    let policy = |filled: &Filled| -> Vec<(String, Vec<u8>)> {
        let mut all = Vec::new();
        nodes(&filled.tree, "/", &mut all);
        all.iter()
            .flat_map(|(path, node)| node.properties.iter().map(move |p| (path, p)))
            .filter(|(path, (name, _))| {
                name.starts_with("lp-") || (*path == LOCAL_POLICY && name != "name")
            })
            .map(|(path, (name, _))| (name.clone(), property(&filled.tree, path, name).to_vec()))
            .collect()
    };
    assert!(policy(&fill(&tree, &inputs()).unwrap()).is_empty());

    let with = Inputs {
        cryptex_ticket: Some([0x5a; 48]),
        ..inputs()
    };
    let mut found = policy(&fill(&tree, &with).unwrap());
    found.sort();
    assert_eq!(
        found,
        [
            ("lp-smb0".to_string(), 1u32.to_le_bytes().to_vec()),
            ("lp-spih".to_string(), vec![0x5a; 48]),
        ]
    );
    // A tree without the node gets neither: the fills make no node.
    let none = fill(&made_up_tree(), &with).unwrap();
    assert!(policy(&none).is_empty());
}

/// Card MC12d (#2787), stop S9: where the machine's disk gives what
/// authenticates the root, `/chosen` names the snapshot to root from as a
/// C string and `/chosen/secure-boot-hashes` holds the root hash blob as
/// the disk gave it, whether the file has the properties or not; a disk
/// that gives none leaves both away. Every value is made up.
#[test]
fn chosen_hands_the_kernel_the_root_hash_and_the_snapshot_of_the_disk() {
    let mut tree = made_up_tree();
    let chosen = tree.root.at_mut("/chosen").unwrap();
    *chosen = chosen.clone().with(Node::new("secure-boot-hashes"));
    let without = fill(&tree, &inputs()).unwrap();
    assert!(
        without
            .tree
            .at("/chosen")
            .unwrap()
            .property("root-snapshot-name")
            .is_none()
    );
    assert!(
        without
            .tree
            .at(SECURE_BOOT_HASHES)
            .unwrap()
            .property(ROOT_HASH_NAME)
            .is_none()
    );

    let blob: Vec<u8> = (0..208u32).map(|n| (n * 7 + 3) as u8).collect();
    let with = Inputs {
        root_auth: Some(RootAuth {
            snapshot: "made-up-snapshot",
            blob: &blob,
        }),
        ..inputs()
    };
    let filled = fill(&tree, &with).unwrap();
    assert_eq!(
        property(&filled.tree, "/chosen", "root-snapshot-name"),
        b"made-up-snapshot\0"
    );
    assert_eq!(
        property(&filled.tree, SECURE_BOOT_HASHES, ROOT_HASH_NAME),
        blob
    );
    for name in ["root-snapshot-name", ROOT_HASH_NAME] {
        assert!(
            filled
                .written
                .iter()
                .any(|(_, written, code)| written == name && *code == "V3f"),
            "{name}"
        );
    }
    // A tree without the node gets the name and no blob: the fills make
    // no node.
    let filled = fill(&made_up_tree(), &with).unwrap();
    assert!(filled.tree.at(SECURE_BOOT_HASHES).is_none());
}

/// MC7c (card #2789), V3aa: the nub of the SMC says that the coprocessor
/// is loaded and runs, as iBoot leaves it, whatever the file says, and it
/// gets no segment: the SMC's firmware is its own. The sizes (4 bytes
/// each) are the J293's.
#[test]
fn the_nub_of_the_smc_says_that_the_coprocessor_runs() {
    let mut tree = made_up_tree();
    let nub = Node::new("iop-smc-nub")
        .bytes("pre-loaded", &0u32.to_le_bytes())
        .bytes("region-size", &[0x11; 8]);
    let arm_io = tree.root.at_mut("/arm-io").unwrap();
    let smc = match arm_io.children.iter().position(|n| n.name() == Some("smc")) {
        Some(at) => &mut arm_io.children[at],
        None => {
            arm_io.children.push(Node::new("smc"));
            arm_io.children.last_mut().unwrap()
        }
    };
    smc.children.push(nub);
    let filled = fill(&tree, &inputs()).unwrap();
    let get = |name: &str| property(&filled.tree, SMC_NUB, name).to_vec();
    assert_eq!(get("pre-loaded"), 1u32.to_le_bytes());
    assert_eq!(get("running"), 1u32.to_le_bytes());
    // What the file has stays, and no segment is named.
    assert_eq!(get("region-size"), [0x11; 8]);
    let nub = filled.tree.at(SMC_NUB).unwrap();
    assert!(nub.property(SEGMENT_NAMES_NAME).is_none());
    assert!(nub.property(SEGMENT_RANGES_NAME).is_none());
    let count = filled
        .written
        .iter()
        .filter(|(_, _, class)| *class == "V3aa")
        .count();
    assert_eq!(count, 2);

    // A tree without the nub gets no node.
    let filled = fill(&made_up_tree(), &inputs()).unwrap();
    assert!(filled.tree.at(SMC_NUB).is_none());
}

/// Card #2802 (GPU YC3, stop G1), V3ab: the nub of the power manager's
/// coprocessor says that its firmware is loaded, and not that it runs, so
/// that RTBuddy starts its CPU. What the file has stays.
#[test]
fn the_nub_of_the_pmp_says_that_its_firmware_is_loaded() {
    let mut tree = made_up_tree();
    let nub = Node::new("iop-pmp-nub").bytes("region-size", &[0x22; 8]);
    // The made-up tree has the PMP's node, without a nub.
    let pmp = tree.root.at_mut("/arm-io/pmp").unwrap();
    pmp.children.push(nub);
    let filled = fill(&tree, &inputs()).unwrap();
    let nub = filled.tree.at(PMP_NUB).unwrap();
    assert_eq!(
        property(&filled.tree, PMP_NUB, "pre-loaded"),
        1u32.to_le_bytes()
    );
    assert!(nub.property("running").is_none());
    assert_eq!(property(&filled.tree, PMP_NUB, "region-size"), [0x22; 8]);
    let classes: Vec<_> = filled
        .written
        .iter()
        .filter(|(_, _, class)| *class == "V3ab")
        .collect();
    assert_eq!(classes.len(), 1);

    // A tree without the nub gets no node.
    let filled = fill(&made_up_tree(), &inputs()).unwrap();
    assert!(filled.tree.at(PMP_NUB).is_none());

    // V3ag (card #3258, G1458): on a boot under the monitors it runs too,
    // and names the two segments. The addresses are made up.
    let firmware = LoadedFirmware {
        code: (0x9_f0ff_4000, 0x4000),
        data: (0x9_f0ff_8000, 0x8000),
        region: (0, 0),
    };
    let with = Inputs {
        pmp_firmware: Some(firmware),
        ..inputs()
    };
    let filled = fill(&tree, &with).unwrap();
    let get = |name: &str| property(&filled.tree, PMP_NUB, name).to_vec();
    assert_eq!(get("pre-loaded"), 1u32.to_le_bytes());
    assert_eq!(get("running"), 1u32.to_le_bytes());
    assert_eq!(get(SEGMENT_NAMES_NAME), b"__TEXT;__DATA\0");
    let ranges = get(SEGMENT_RANGES_NAME);
    assert_eq!(ranges.len(), 2 * SEGMENT_RANGE_SIZE);
    let word = |at: usize| u64::from_le_bytes(ranges[at..at + 8].try_into().unwrap());
    assert_eq!((word(0), word(32)), (firmware.code.0, firmware.data.0));
    assert_eq!(get("region-size"), [0x22; 8]);
}

#[test]
fn the_nub_of_the_nvme_coprocessor_says_that_its_firmware_is_loaded() {
    let mut tree = made_up_tree();
    let nub = Node::new("iop-ans-nub")
        .bytes("region-base", &[0xee; 8])
        .bytes("region-size", &[0xee; 8])
        .bytes("power-managed", &1u32.to_le_bytes());
    let arm_io = tree.root.at_mut("/arm-io").unwrap();
    arm_io.children.push(Node::new("ans").with(nub));
    let firmware = LoadedFirmware {
        code: (0x9_f000_0000, 0x4000),
        data: (0x9_f000_4000, 0x8000),
        region: (0x9_f000_c000, 0x1_0000),
    };
    let with = Inputs {
        ans_firmware: Some(firmware),
        ..inputs()
    };
    let filled = fill(&tree, &with).unwrap();
    let get = |name: &str| property(&filled.tree, ANS_NUB, name).to_vec();
    assert_eq!(get("pre-loaded"), 1u32.to_le_bytes());
    assert_eq!(get("running"), 1u32.to_le_bytes());
    assert_eq!(get(SEGMENT_NAMES_NAME), b"__TEXT;__DATA\0");
    let ranges = get(SEGMENT_RANGES_NAME);
    assert_eq!(ranges.len(), 2 * SEGMENT_RANGE_SIZE);
    let word = |at: usize| u64::from_le_bytes(ranges[at..at + 8].try_into().unwrap());
    // The code: physical, the coprocessor's address 0, remapped, size, 1.
    assert_eq!(
        (word(0), word(8), word(16), word(24)),
        (firmware.code.0, 0, firmware.code.0, 0x4000 | 1 << 32)
    );
    // The data follows the code in the coprocessor's space, last word 0.
    assert_eq!(
        (word(32), word(40), word(48), word(56)),
        (firmware.data.0, 0x4000, firmware.data.0, 0x8000)
    );
    assert_eq!(get("region-base"), firmware.region.0.to_le_bytes());
    assert_eq!(get("region-size"), firmware.region.1.to_le_bytes());
    // What the file has stays.
    assert_eq!(get("power-managed"), 1u32.to_le_bytes());
    let count = filled
        .written
        .iter()
        .filter(|(_, _, class)| *class == "V3z")
        .count();
    assert_eq!(count, 6);

    // A machine without the ANS2: none of the four names, and the region
    // of the file is zeros.
    let filled = fill(&tree, &inputs()).unwrap();
    let nub = filled.tree.at(ANS_NUB).unwrap();
    for name in [
        "pre-loaded",
        "running",
        SEGMENT_NAMES_NAME,
        SEGMENT_RANGES_NAME,
    ] {
        assert!(nub.property(name).is_none(), "{name}");
    }
    assert_eq!(nub.property("region-base").unwrap(), [0; 8]);
    assert_eq!(nub.property("region-size").unwrap(), [0; 8]);

    // A tree without the nub gets no node.
    let filled = fill(&made_up_tree(), &with).unwrap();
    assert!(filled.tree.at(ANS_NUB).is_none());
}

/// V3ac (card #2804, YC7 of MC16): the nubs of the two display
/// coprocessors say that iBoot loaded each one's firmware and that it
/// runs, with its two segments, whatever the file says. The nubs of the
/// J274's file have none of the four names. The addresses are made up.
#[test]
fn the_nubs_of_the_display_coprocessors_say_that_their_firmware_is_loaded() {
    let mut tree = made_up_tree();
    let arm_io = tree.root.at_mut("/arm-io").unwrap();
    arm_io
        .children
        .push(Node::new("dcp").with(Node::new("iop-dcp-nub").bytes("coredump-enable", &[0x22; 4])));
    arm_io
        .children
        .push(Node::new("dcpext").with(Node::new("iop-dcpext-nub")));
    let dcp = LoadedFirmware {
        code: (0x9_f100_0000, 0x4000),
        data: (0x9_f100_4000, 0x8000),
        region: (0, 0),
    };
    let dcpext = LoadedFirmware {
        code: (0x9_f100_c000, 0x4000),
        data: (0x9_f101_0000, 0x8000),
        region: (0, 0),
    };
    let with = Inputs {
        dcp_firmware: Some([dcp, dcpext]),
        ..inputs()
    };
    let filled = fill(&tree, &with).unwrap();
    for (nub, firmware) in [(DCP_NUB, dcp), (DCPEXT_NUB, dcpext)] {
        let get = |name: &str| property(&filled.tree, nub, name).to_vec();
        assert_eq!(get("pre-loaded"), 1u32.to_le_bytes(), "{nub}");
        assert_eq!(get("running"), 1u32.to_le_bytes(), "{nub}");
        assert_eq!(get(SEGMENT_NAMES_NAME), b"__TEXT;__DATA\0", "{nub}");
        let ranges = get(SEGMENT_RANGES_NAME);
        assert_eq!(ranges.len(), 2 * SEGMENT_RANGE_SIZE, "{nub}");
        let word = |at: usize| u64::from_le_bytes(ranges[at..at + 8].try_into().unwrap());
        assert_eq!(
            (word(0), word(8), word(16), word(24)),
            (firmware.code.0, 0, firmware.code.0, 0x4000 | 1 << 32),
            "{nub}"
        );
        assert_eq!(
            (word(32), word(40), word(48), word(56)),
            (firmware.data.0, 0x4000, firmware.data.0, 0x8000),
            "{nub}"
        );
        // No region: the nub has none to fill.
        assert!(
            filled
                .tree
                .at(nub)
                .unwrap()
                .property("region-base")
                .is_none()
        );
    }
    // What the file has stays.
    assert_eq!(
        property(&filled.tree, DCP_NUB, "coredump-enable"),
        [0x22; 4]
    );
    let count = filled
        .written
        .iter()
        .filter(|(_, _, class)| *class == "V3ac")
        .count();
    assert_eq!(count, 8);

    // Without the memory none of the four names is written.
    let filled = fill(&tree, &inputs()).unwrap();
    for nub in [DCP_NUB, DCPEXT_NUB] {
        let node = filled.tree.at(nub).unwrap();
        for name in [
            "pre-loaded",
            "running",
            SEGMENT_NAMES_NAME,
            SEGMENT_RANGES_NAME,
        ] {
            assert!(node.property(name).is_none(), "{nub} {name}");
        }
    }

    // A tree without the nubs gets no node.
    let filled = fill(&made_up_tree(), &with).unwrap();
    assert!(filled.tree.at(DCP_NUB).is_none());
    assert!(filled.tree.at(DCPEXT_NUB).is_none());
}
