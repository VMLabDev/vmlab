//! RO6 of phase raspi: the firmware stage on FAT images that the test
//! builds: both FAT types and both partition tables, every filter, every
//! honoured key, each kernel form, and each edit of the tree, field by
//! field. The `config.txt` and `cmdline.txt` of the two images are fixtures
//! (`fixtures/`, RU7), read from the images pinned in
//! `hv/docs/plans/phase-raspi/RC3-REPORT.md`.

use std::io::Write as _;

use super::config::{self, Placement};
use super::testing::{
    AUDIO_ON, FatKind, TREE_ARGS, Table, build, disable_bt_overlay, dwc2_overlay, phandle,
    pi4_tree, pi5_tree,
};
use super::tree::{Node, Tree};
use super::*;

const RASPIOS_CONFIG: &str = include_str!("fixtures/raspios-lite-2026-10-06/config.txt");
const RASPIOS_CMDLINE: &str = include_str!("fixtures/raspios-lite-2026-10-06/cmdline.txt");
const UBUNTU_CONFIG: &str = include_str!("fixtures/ubuntu-server-26.04.1/config.txt");
const UBUNTU_CMDLINE: &str = include_str!("fixtures/ubuntu-server-26.04.1/cmdline.txt");
const UBUNTU_AUTOBOOT: &str = include_str!("fixtures/ubuntu-server-26.04.1/autoboot.txt");

/// An image on a temporary file, opened read-only as the machine opens it.
struct Disk {
    _file: tempfile::NamedTempFile,
    image: vmlab_disk::raw::RawImage,
}

fn disk(bytes: &[u8]) -> Disk {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(bytes).unwrap();
    file.flush().unwrap();
    let image = vmlab_disk::raw::RawImage::open(file.path(), true).unwrap();
    Disk { _file: file, image }
}

// ---- Inputs ----------------------------------------------------------------

/// An arm64 image: the header with `text_offset` and `image_size`, then
/// a body.
fn arm64_kernel(text_offset: u64, image_size: u64, body: usize) -> Vec<u8> {
    let mut image = vec![0u8; 64 + body];
    image[8..16].copy_from_slice(&text_offset.to_le_bytes());
    image[16..24].copy_from_slice(&image_size.to_le_bytes());
    image[0x38..0x3c].copy_from_slice(b"ARM\x64");
    for (i, b) in image[64..].iter_mut().enumerate() {
        *b = i as u8;
    }
    image
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

fn board(memory_mib: u64, vcpus: u32) -> Board {
    let low = (memory_mib << 20).min(0xfc00_0000);
    let mut ram = vec![(0, low)];
    if memory_mib << 20 > low {
        ram.push((0x1_0000_0000, (memory_mib << 20) - low));
    }
    let mut seed = [0u8; 72];
    for (i, b) in seed.iter_mut().enumerate() {
        *b = i as u8 + 1;
    }
    Board {
        model: Model::Pi4b,
        memory_mib,
        vcpus,
        revision: 0x00c0_3115,
        serial: 0x1000_0000_7a6b_0001,
        mac: [0xdc, 0xa6, 0x32, 0x7a, 0x6b, 0x01],
        ram,
        seed,
    }
}

/// The boot partition of Raspberry Pi OS Lite as the test makes it: its own
/// `config.txt` and `cmdline.txt`, a gzip kernel and an initramfs.
fn raspios_files(kernel: &[u8], initramfs: &[u8], tree: &[u8]) -> Vec<(String, Vec<u8>)> {
    vec![
        ("config.txt".into(), RASPIOS_CONFIG.as_bytes().to_vec()),
        ("cmdline.txt".into(), RASPIOS_CMDLINE.as_bytes().to_vec()),
        ("kernel8.img".into(), kernel.to_vec()),
        ("kernel7l.img".into(), b"32-bit".to_vec()),
        ("initramfs8".into(), initramfs.to_vec()),
        ("bcm2711-rpi-4-b.dtb".into(), tree.to_vec()),
        ("overlays/vc4-kms-v3d.dtbo".into(), b"not applied".to_vec()),
    ]
}

fn image_of(files: &[(String, Vec<u8>)], kind: FatKind, table: Table) -> Vec<u8> {
    let refs: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(n, d)| (n.as_str(), d.as_slice()))
        .collect();
    build(&refs, kind, table)
}

fn run(files: &[(String, Vec<u8>)], board: &Board) -> Result<Prepared, Error> {
    let mut d = disk(&image_of(files, FatKind::Fat32, Table::Mbr));
    prepare(&mut d.image, board)
}

fn reg_of(tree: &Tree, path: &str) -> Vec<u32> {
    tree.node(path)
        .and_then(|n| n.property("reg"))
        .unwrap()
        .chunks(4)
        .map(|c| u32::from_be_bytes(c.try_into().unwrap()))
        .collect()
}

fn u64_of(bytes: &[u8]) -> u64 {
    u64::from_be_bytes(bytes.try_into().unwrap())
}

// ---- RF2: the partition and FAT --------------------------------------------

#[test]
fn both_fat_types_read_back_through_both_partition_tables() {
    let big: Vec<u8> = (0..70_000u32).map(|i| (i * 7) as u8).collect();
    let files: Vec<(&str, &[u8])> = vec![
        ("CONFIG.TXT", b"upper"),
        ("cmdline.txt", b"lower short name"),
        ("bcm2711-rpi-4-b.dtb", &big),
        (
            "a name of more than twenty-six characters.txt",
            b"three long entries",
        ),
        ("current/vmlinuz", b"in a directory"),
        ("current/overlays/README", b"two deep"),
        ("empty", b""),
    ];
    for kind in [FatKind::Fat16, FatKind::Fat32] {
        for table in [Table::Mbr, Table::Gpt] {
            let mut d = disk(&build(&files, kind, table));
            let mut fat = fat::Fat::open(&mut d.image).unwrap();
            for (path, data) in &files {
                assert_eq!(
                    fat.read_file(path, 1 << 20).unwrap().as_deref(),
                    Some(*data),
                    "{path}"
                );
                // The firmware compares names without case.
                let upper = path.to_ascii_uppercase();
                assert_eq!(
                    fat.read_file(&upper, 1 << 20).unwrap().as_deref(),
                    Some(*data),
                    "{upper}"
                );
            }
            assert_eq!(
                fat.read_file("config.txt", 1 << 20).unwrap().as_deref(),
                Some(&b"upper"[..])
            );
            assert_eq!(fat.read_file("missing.txt", 1 << 20).unwrap(), None);
            assert_eq!(fat.read_file("nodir/file", 1 << 20).unwrap(), None);
            assert_eq!(
                fat.read_file("current", 1 << 20).unwrap(),
                None,
                "a directory is no file"
            );
            let names: Vec<String> = fat.list("").unwrap().into_iter().map(|e| e.name).collect();
            assert!(names.contains(&"cmdline.txt".to_string()), "{names:?}");
            assert!(names.contains(&"a name of more than twenty-six characters.txt".to_string()));
            let sub: Vec<String> = fat
                .list("current")
                .unwrap()
                .into_iter()
                .map(|e| e.name)
                .collect();
            assert_eq!(sub, ["overlays", "vmlinuz"]);
            assert!(matches!(
                fat.read_file("bcm2711-rpi-4-b.dtb", 1000),
                Err(Error::TooLarge { .. })
            ));
        }
    }
}

#[test]
fn an_image_without_a_fat_partition_is_refused() {
    let mut d = disk(&vec![0u8; 1 << 20]);
    assert!(matches!(
        fat::Fat::open(&mut d.image),
        Err(Error::Partition(_))
    ));
    let mut image = vec![0u8; 1 << 20];
    image[0x1be + 4] = 0x83;
    image[0x1be + 8] = 8;
    image[510] = 0x55;
    image[511] = 0xaa;
    let mut d = disk(&image);
    let err = fat::Fat::open(&mut d.image).err().unwrap();
    assert_eq!(err, Error::Partition("the MBR has no FAT partition".into()));
}

// ---- RF3: config.txt -------------------------------------------------------

fn parse(text: &str, files: &[(&str, &str)]) -> (config::Config, Log) {
    let mut log = Log::default();
    let mut read = |name: &str| {
        files
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, t)| t.to_string())
    };
    let config = config::parse(text, &board(2048, 4), &mut read, &mut log);
    (config, log)
}

#[test]
fn every_filter_selects_what_a_pi_4b_reads() {
    let text = "\
gpu_mem=10
[pi3]
gpu_mem=30
[pi3+]
gpu_mem=31
[pi4]
gpu_mem=40
[pi400]
gpu_mem=400
[cm4]
gpu_mem=41
[pi5]
gpu_mem=50
[pi500]
gpu_mem=500
[cm5]
gpu_mem=51
[pi02]
gpu_mem=2
[all]
total_mem=1024
[board-type=0x11]
kernel=type.img
[board-type=0x8]
kernel=pi3.img
[none]
cmdline=none.txt
[all]
[tryboot]
os_prefix=new/
[all]
[pi4]
[tryboot]
enable_uart=0
[all]
[EDID=VSC-TD2220]
framebuffer_width=1
[all]
framebuffer_depth=16
";
    let (config, log) = parse(text, &[]);
    assert_eq!(config.get("gpu_mem"), Some("40"));
    assert_eq!(config.get("total_mem"), Some("1024"));
    assert_eq!(config.get("kernel"), Some("type.img"));
    assert_eq!(config.get("cmdline"), None, "[none]");
    assert_eq!(config.get("os_prefix"), None, "[tryboot] never holds");
    assert_eq!(
        config.get("enable_uart"),
        None,
        "[pi4] and [tryboot] are both needed"
    );
    assert_eq!(
        config.get("framebuffer_width"),
        None,
        "an unknown filter holds nothing"
    );
    assert_eq!(
        config.get("framebuffer_depth"),
        Some("16"),
        "[all] clears it"
    );
    assert!(
        log.ignored.iter().any(|l| l.contains("[EDID=VSC-TD2220]")),
        "{log:?}"
    );
}

#[test]
fn include_initramfs_and_ignored_keys() {
    let text = "\
include extra.txt
include missing.txt
initramfs initrd.img followkernel
arm_boost=1
arm_boost=0
dtoverlay=vc4-kms-v3d
dtparam=audio=on
not a setting
";
    let (config, log) = parse(
        text,
        &[("extra.txt", "kernel=from-include.img\ninclude extra.txt\n")],
    );
    assert_eq!(config.get("kernel"), Some("from-include.img"));
    assert_eq!(
        config.initramfs,
        Some(("initrd.img".into(), Placement::FollowKernel))
    );
    let arm_boost = log
        .ignored
        .iter()
        .filter(|l| l.contains("arm_boost"))
        .count();
    assert_eq!(arm_boost, 1, "an ignored key is named once: {log:?}");
    // RF7: the overlay lines are kept in order for the stage.
    assert_eq!(
        config.overlays,
        [
            overlay::Directive::Overlay {
                name: "vc4-kms-v3d".into(),
                params: vec![],
            },
            overlay::Directive::Params(vec![overlay::Param {
                name: "audio".into(),
                value: Some("on".into()),
            }]),
        ]
    );
    assert!(
        log.ignored
            .iter()
            .any(|l| l.contains("include missing.txt"))
    );
    assert!(
        log.ignored.iter().any(|l| l.contains("nests deeper")),
        "a loop of includes ends"
    );
    let (config, _) = parse("initramfs rd 0x2000000\n", &[]);
    assert_eq!(
        config.initramfs,
        Some(("rd".into(), Placement::Address(0x200_0000)))
    );
    let (config, _) = parse("initramfs rd\n", &[]);
    assert_eq!(
        config.initramfs,
        Some(("rd".into(), Placement::FollowKernel))
    );
}

/// RU7: the keys of the two images, and what the stage makes of them.
#[test]
fn the_config_txt_of_each_image() {
    let (config, log) = parse(RASPIOS_CONFIG, &[]);
    assert_eq!(config.get("auto_initramfs"), Some("1"));
    assert_eq!(config.get("arm_64bit"), Some("1"));
    assert_eq!(config.get("os_prefix"), None);
    assert_eq!(config.initramfs, None);
    for key in [
        "camera_auto_detect",
        "display_auto_detect",
        "max_framebuffers",
        "disable_fw_kms_setup",
        "disable_overscan",
        "arm_boost",
    ] {
        assert!(
            log.ignored
                .iter()
                .any(|l| l.contains(&format!("key {key} "))),
            "{key}: {log:?}"
        );
    }
    assert_eq!(
        config.overlays,
        [
            overlay::Directive::Params(overlay::parse_params("audio=on")),
            overlay::parse_overlay("vc4-kms-v3d"),
        ],
        "[cm5] and [pi5] do not hold on a Pi 4B"
    );
    assert!(
        !log.ignored.iter().any(|l| l.contains("otg_mode")),
        "{log:?}"
    );

    let (config, log) = parse(UBUNTU_CONFIG, &[]);
    assert_eq!(
        config.get("os_prefix"),
        Some("current/"),
        "[tryboot] new/ does not hold"
    );
    assert_eq!(config.get("kernel"), Some("vmlinuz"));
    assert_eq!(config.get("cmdline"), Some("cmdline.txt"));
    assert_eq!(config.get("enable_uart"), Some("1"));
    assert_eq!(
        config.initramfs,
        Some(("initrd.img".into(), Placement::FollowKernel))
    );
    // [pi4] holds: its keys are named; [pi3+], [pi02] and [cm4] do not.
    assert!(
        log.ignored
            .iter()
            .any(|l| l.contains("key max_framebuffers"))
    );
    assert_eq!(
        config.overlays,
        [
            overlay::Directive::Params(overlay::parse_params("audio=on")),
            overlay::Directive::Params(overlay::parse_params("i2c_arm=on")),
            overlay::Directive::Params(overlay::parse_params("spi=on")),
            overlay::Directive::Params(overlay::parse_params("watchdog=on")),
            overlay::parse_overlay("vc4-kms-v3d"),
            overlay::parse_overlay("dwc2"),
        ]
    );
    assert!(UBUNTU_AUTOBOOT.contains("tryboot_a_b=1"));
}

// ---- RF4 to RF6: the whole stage -------------------------------------------

#[test]
fn raspberry_pi_os_boots_its_kernel_initramfs_and_tree() {
    let kernel = arm64_kernel(0, 0x30_0000, 0x1_2345);
    let initramfs: Vec<u8> = (0..50_000u32).map(|i| (i % 251) as u8).collect();
    let files = raspios_files(&gzip(&kernel), &initramfs, &pi4_tree());
    for (kind, table) in [(FatKind::Fat32, Table::Mbr), (FatKind::Fat16, Table::Gpt)] {
        let mut d = disk(&image_of(&files, kind, table));
        let p = prepare(&mut d.image, &board(2048, 4)).unwrap();
        // The kernel unpacked at 0x20_0000 + text_offset, the initramfs
        // after the memory the kernel takes, the tree on the next 2 MiB.
        assert_eq!(p.entry, 0x20_0000);
        assert_eq!(p.loads[0], (0x20_0000, kernel.clone()));
        assert_eq!(p.loads[1], (0x50_0000, initramfs.clone()));
        assert_eq!(p.dtb, 0x60_0000);
        assert_eq!(p.loads[2].0, p.dtb);
        assert_eq!(Tree::parse(&p.loads[2].1).unwrap(), p.tree);

        let t = &p.tree;
        let chosen = t.node("/chosen").unwrap();
        let vc_base = (1u64 << 30) - (76 << 20);
        assert_eq!(
            chosen.string("bootargs").unwrap(),
            format!(
                "{TREE_ARGS} {AUDIO_ON} vc_mem.mem_base={vc_base:#x} vc_mem.mem_size=0x40000000 {}",
                RASPIOS_CMDLINE
                    .trim()
                    .replace("console=serial0,", "console=ttyAMA0,")
            )
        );
        assert_eq!(p.cmdline, chosen.string("bootargs").unwrap());
        assert_eq!(
            u64_of(chosen.property("linux,initrd-start").unwrap()),
            0x50_0000
        );
        assert_eq!(
            u64_of(chosen.property("linux,initrd-end").unwrap()),
            0x50_0000 + 50_000
        );
        assert_eq!(
            chosen.property("kaslr-seed").unwrap(),
            &board(2048, 4).seed[..8]
        );
        assert_eq!(chosen.property("rng-seed").unwrap().len(), 64);
        assert_eq!(chosen.string("stdout-path"), Some("serial0:115200n8"));
        assert_eq!(
            chosen.string("vmlab,agent-uart"),
            Some("/soc/serial@7e215040")
        );
        // `/memory@0`: 2 GiB less gpu_mem, two cells of address, one of size.
        assert_eq!(
            reg_of(t, "/memory@0"),
            [0, 0, vc_base as u32, 0, 0x4000_0000, 0x4000_0000]
        );
        assert_eq!(p.arm_memory, (0, vc_base as u32));
        assert_eq!(p.vc_memory, (vc_base as u32, 76 << 20));
        // The identity of the board.
        assert_eq!(t.root.string("serial-number"), Some("100000007a6b0001"));
        assert_eq!(reg_of_prop(t, "/system", "linux,revision"), [0x00c0_3115]);
        assert_eq!(
            reg_of_prop(t, "/system", "linux,serial"),
            [0x1000_0000, 0x7a6b_0001]
        );
        assert_eq!(
            t.node("ethernet0").unwrap().property("local-mac-address"),
            Some(&[0xdc, 0xa6, 0x32, 0x7a, 0x6b, 0x01][..])
        );
        // The stub page reserved once (RK6), the PMU gone (RK2).
        assert_eq!(t.reservations, [(0, 0x1000)]);
        assert!(t.node("/pmu").is_none());
        assert_eq!(t.node("/cpus").unwrap().children.len(), 4);
        // RF6: no radio, the PL011 is serial0 and the mini UART serial1.
        for path in [
            "/soc/serial@7e201000/bluetooth",
            "/soc/serial@7e215040/bluetooth",
            "/soc/mmcnr@7e300000/wifi@1",
            "/soc/mmcnr@7e300000",
        ] {
            assert_eq!(
                t.node(path).unwrap().string("status"),
                Some("disabled"),
                "{path}"
            );
        }
        assert_eq!(t.alias("serial0").as_deref(), Some("/soc/serial@7e201000"));
        assert_eq!(t.alias("serial1").as_deref(), Some("/soc/serial@7e215040"));
        assert_eq!(t.node("serial0").unwrap().string("status"), Some("okay"));
        assert_eq!(t.node("serial1").unwrap().string("status"), Some("okay"));
        // The log names what it honoured and what it ignored.
        assert!(p.log.honoured.iter().any(|l| l == "kernel: kernel8.img"));
        assert!(
            p.log
                .honoured
                .iter()
                .any(|l| l.starts_with("initramfs: initramfs8"))
        );
        assert!(
            p.log
                .ignored
                .iter()
                .any(|l| l.contains("dtoverlay=vc4-kms-v3d is never applied")),
            "{:?}",
            p.log
        );
        assert!(
            p.log
                .honoured
                .iter()
                .any(|l| l.starts_with("config.txt: dtparam audio=on of the base tree")),
            "{:?}",
            p.log
        );
    }
}

fn reg_of_prop(tree: &Tree, path: &str, name: &str) -> Vec<u32> {
    tree.node(path)
        .and_then(|n| n.property(name))
        .unwrap()
        .chunks(4)
        .map(|c| u32::from_be_bytes(c.try_into().unwrap()))
        .collect()
}

#[test]
fn ubuntu_boots_from_its_os_prefix() {
    let kernel = arm64_kernel(0, 0, 0x8000);
    let tree = pi4_tree();
    let files: Vec<(String, Vec<u8>)> = vec![
        ("config.txt".into(), UBUNTU_CONFIG.as_bytes().to_vec()),
        ("autoboot.txt".into(), UBUNTU_AUTOBOOT.as_bytes().to_vec()),
        ("current/vmlinuz".into(), gzip(&kernel)),
        ("current/initrd.img".into(), b"initrd".to_vec()),
        (
            "current/cmdline.txt".into(),
            UBUNTU_CMDLINE.as_bytes().to_vec(),
        ),
        ("current/bcm2711-rpi-4-b.dtb".into(), tree.clone()),
        ("new/vmlinuz".into(), b"the tryboot set".to_vec()),
    ];
    let p = run(&files, &board(4096, 4)).unwrap();
    assert_eq!(p.loads[0], (0x20_0000, kernel.clone()));
    // `image_size` 0: the kernel takes its file's size.
    let initrd_at = (0x20_0000 + kernel.len() as u64).next_multiple_of(0x1000);
    assert_eq!(p.loads[1], (initrd_at, b"initrd".to_vec()));
    assert!(
        p.cmdline
            .ends_with(&UBUNTU_CMDLINE.trim().replace("serial0", "ttyAMA0")),
        "{}",
        p.cmdline
    );
    assert!(p.cmdline.contains("panic=10"));
    assert_eq!(p.enable_uart, Some(true));
    // 4 GiB: the first gigabyte less gpu_mem, then up to the peripherals,
    // then the rest above 4 GiB.
    let vc_base = (1u32 << 30) - (76 << 20);
    assert_eq!(
        reg_of(&p.tree, "/memory@0"),
        [
            0,
            0,
            vc_base,
            0,
            0x4000_0000,
            0xbc00_0000,
            1,
            0,
            0x0400_0000
        ]
    );
    // Without os_prefix the same partition has no kernel8.img.
    let mut no_prefix = files.clone();
    no_prefix[0].1 = b"arm_64bit=1\n".to_vec();
    let err = run(&no_prefix, &board(4096, 4)).unwrap_err();
    assert_eq!(
        err,
        Error::Kernel("the boot partition has no 64-bit kernel kernel8.img".into())
    );
}

#[test]
fn a_32_bit_kernel_is_refused_by_its_name() {
    let tree = pi4_tree();
    let files = |config: &str, kernels: &[(&str, &[u8])]| {
        let mut f: Vec<(String, Vec<u8>)> = vec![
            ("config.txt".into(), config.as_bytes().to_vec()),
            ("bcm2711-rpi-4-b.dtb".into(), tree.clone()),
        ];
        f.extend(kernels.iter().map(|(n, d)| (n.to_string(), d.to_vec())));
        f
    };
    let arm32 = vec![0u8; 0x100];
    let err = run(&files("", &[("kernel7l.img", &arm32)]), &board(2048, 4)).unwrap_err();
    assert_eq!(
        err,
        Error::Kernel(
            "the boot partition has no 64-bit kernel kernel8.img: kernel7l.img is a 32-bit \
             kernel, which does not run here"
                .into()
        )
    );
    let err = run(
        &files("kernel=zImage\n", &[("zImage", &arm32)]),
        &board(2048, 4),
    )
    .unwrap_err();
    assert_eq!(
        err,
        Error::Kernel("zImage is no arm64 image: a 32-bit kernel does not run here".into())
    );
    let err = run(
        &files("kernel=gz.img\n", &[("gz.img", &gzip(&arm32))]),
        &board(2048, 4),
    )
    .unwrap_err();
    assert_eq!(
        err,
        Error::Kernel("gz.img is no arm64 image: a 32-bit kernel does not run here".into())
    );
    let k = arm64_kernel(0, 0, 16);
    let err = run(
        &files("arm_64bit=0\n", &[("kernel8.img", &k)]),
        &board(2048, 4),
    )
    .unwrap_err();
    assert!(matches!(err, Error::Kernel(m) if m.contains("arm_64bit=0")));
}

#[test]
fn without_config_txt_the_defaults_apply() {
    let kernel = arm64_kernel(0x8_0000, 0, 0x100);
    let files: Vec<(String, Vec<u8>)> = vec![
        ("kernel8.img".into(), kernel.clone()),
        ("initramfs8".into(), b"not loaded".to_vec()),
        ("bcm2711-rpi-4-b.dtb".into(), pi4_tree()),
    ];
    let p = run(&files, &board(1024, 4)).unwrap();
    // A plain image at 0x20_0000 + its text_offset; no auto_initramfs, no
    // initramfs; no cmdline.txt.
    assert_eq!(p.loads.len(), 2);
    assert_eq!(p.loads[0], (0x28_0000, kernel));
    assert!(
        p.log
            .honoured
            .iter()
            .any(|l| l.contains("config.txt: absent"))
    );
    assert!(p.log.ignored.iter().any(|l| l.contains("no cmdline.txt")));
    assert!(
        p.tree
            .node("/chosen")
            .unwrap()
            .property("linux,initrd-start")
            .is_none()
    );
    // 1 GiB: one region.
    assert_eq!(reg_of(&p.tree, "/memory@0"), [0, 0, (1 << 30) - (76 << 20)]);
}

#[test]
fn memory_keys_and_the_command_line_tags() {
    let files = |config: &str| -> Vec<(String, Vec<u8>)> {
        vec![
            ("config.txt".into(), config.as_bytes().to_vec()),
            ("kernel8.img".into(), arm64_kernel(0, 0, 0x100)),
            (
                "cmdline.txt".into(),
                b"root=/dev/mmcblk0p2\nsecond line is not read\n".to_vec(),
            ),
            ("bcm2711-rpi-4-b.dtb".into(), pi4_tree()),
            ("my.dtb".into(), pi4_tree()),
            (
                "consoles.txt".into(),
                b"console=serial1 console=serial0,115200 console=tty1 console=serial2".to_vec(),
            ),
        ]
    };
    let p = run(
        &files("gpu_mem=128\ngpu_mem_1024=32\ntotal_mem=1024\n"),
        &board(8192, 4),
    )
    .unwrap();
    let vc_base = (1u32 << 30) - (32 << 20);
    assert_eq!(reg_of(&p.tree, "/memory@0"), [0, 0, vc_base]);
    assert_eq!(p.vc_memory, (vc_base, 32 << 20));
    let p = run(&files("gpu_mem=128\n"), &board(8192, 4)).unwrap();
    assert_eq!(
        reg_of(&p.tree, "/memory@0"),
        [
            0,
            0,
            (1 << 30) - (128 << 20),
            0,
            0x4000_0000,
            0xbc00_0000,
            // One size cell holds no more than 2 GiB a region.
            1,
            0,
            0x8000_0000,
            1,
            0x8000_0000,
            0x8000_0000,
            2,
            0,
            0x0400_0000,
        ]
    );
    let p = run(&files("cmdline=consoles.txt\n"), &board(2048, 4)).unwrap();
    assert!(
        p.cmdline
            .ends_with("console=ttyS0 console=ttyAMA0,115200 console=tty1 console=serial2"),
        "{}",
        p.cmdline
    );
    let p = run(&files("disable_commandline_tags=1\n"), &board(2048, 4)).unwrap();
    assert_eq!(p.cmdline, format!("{TREE_ARGS} root=/dev/mmcblk0p2"));
    let p = run(
        &files("framebuffer_width=1280\nframebuffer_height=720\nframebuffer_depth=32\ncmdline=nothing.txt\n"),
        &board(2048, 4),
    )
    .unwrap();
    assert_eq!(p.framebuffer, (Some(1280), Some(720), Some(32)));
    assert!(
        p.cmdline
            .contains("bcm2708_fb.fbwidth=1280 bcm2708_fb.fbheight=720 vc_mem"),
        "{}",
        p.cmdline
    );
    assert!(!p.cmdline.contains("root="));
    let p = run(&files("device_tree=my.dtb\n"), &board(2048, 4)).unwrap();
    assert!(p.log.honoured.iter().any(|l| l == "device tree: my.dtb"));
    let err = run(&files("device_tree=gone.dtb\n"), &board(2048, 4)).unwrap_err();
    assert_eq!(err, Error::NotFound("gone.dtb".into()));
}

#[test]
fn cpus_without_a_vcpu_leave_the_tree() {
    let files = raspios_files(&arm64_kernel(0, 0, 0x100), b"rd", &pi4_tree());
    let p = run(&files, &board(2048, 2)).unwrap();
    let cpus: Vec<&str> = p
        .tree
        .node("/cpus")
        .unwrap()
        .children
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    assert_eq!(cpus, ["cpu@0", "cpu@1"]);
}

#[test]
fn an_initramfs_on_the_kernel_is_refused_and_a_missing_one_named() {
    let files = |config: &str| -> Vec<(String, Vec<u8>)> {
        vec![
            ("config.txt".into(), config.as_bytes().to_vec()),
            ("kernel8.img".into(), arm64_kernel(0, 0x10_0000, 0x100)),
            ("rd".into(), b"ramdisk".to_vec()),
            ("bcm2711-rpi-4-b.dtb".into(), pi4_tree()),
        ]
    };
    let err = run(&files("initramfs rd 0x280000\n"), &board(2048, 4)).unwrap_err();
    assert!(matches!(err, Error::Layout(_)), "{err:?}");
    let p = run(&files("initramfs rd 0x1000000\n"), &board(2048, 4)).unwrap();
    assert_eq!(p.loads[1], (0x100_0000, b"ramdisk".to_vec()));
    assert_eq!(p.dtb, 0x120_0000);
    let err = run(&files("initramfs gone followkernel\n"), &board(2048, 4)).unwrap_err();
    assert!(matches!(err, Error::NotFound(m) if m.starts_with("gone")));
}

#[test]
fn a_tree_reads_back_as_it_was_written() {
    let blob = pi4_tree();
    let tree = Tree::parse(&blob).unwrap();
    assert_eq!(tree.to_blob(), blob);
    assert!(Tree::parse(&blob[..20]).is_err());
}

// ---- RC7: the Pi 400 and the CM4 -------------------------------------------

/// The Raspberry Pi OS boot partition with the tree of `model` under its own
/// name.
fn files_for(model: Model) -> Vec<(String, Vec<u8>)> {
    let kernel = gzip(&arm64_kernel(0, 0x20_0000, 4096));
    let mut files = raspios_files(&kernel, b"initramfs", &pi4_tree());
    for (name, _) in &mut files {
        if name == "bcm2711-rpi-4-b.dtb" {
            *name = model.tree().into();
        }
    }
    files
}

#[test]
fn the_pi_400_and_the_cm4_read_their_own_sections_and_trees() {
    let text = "\
[pi4]
gpu_mem=40
total_mem=4096
[pi400]
gpu_mem=400
[cm4]
gpu_mem=41
[all]
[board-type=0x13]
kernel=type13.img
[board-type=0x14]
kernel=type14.img
";
    let at = |model: Model| {
        let mut log = Log::default();
        let mut read = |_: &str| None;
        let mut board = board(4096, 4);
        board.model = model;
        config::parse(text, &board, &mut read, &mut log)
    };
    let pi4b = at(Model::Pi4b);
    assert_eq!(pi4b.get("gpu_mem"), Some("40"));
    assert_eq!(pi4b.get("kernel"), None);
    // [pi4] holds on all three; [pi400] and [cm4] each on its own board.
    let pi400 = at(Model::Pi400);
    assert_eq!(pi400.get("gpu_mem"), Some("400"));
    assert_eq!(pi400.get("total_mem"), Some("4096"));
    assert_eq!(pi400.get("kernel"), Some("type13.img"));
    let cm4 = at(Model::Cm4);
    assert_eq!(cm4.get("gpu_mem"), Some("41"));
    assert_eq!(cm4.get("kernel"), Some("type14.img"));
    for (model, tree) in [
        (Model::Pi4b, "bcm2711-rpi-4-b.dtb"),
        (Model::Pi400, "bcm2711-rpi-400.dtb"),
        (Model::Cm4, "bcm2711-rpi-cm4.dtb"),
    ] {
        assert_eq!(model.tree(), tree);
        let mut board = board(4096, 4);
        board.model = model;
        let prepared = run(&files_for(model), &board).unwrap();
        assert!(
            prepared
                .log
                .honoured
                .contains(&format!("device tree: {tree}")),
            "{:?}",
            prepared.log
        );
        // The console and the agent's port are where they are on a 4B.
        assert_eq!(
            prepared.tree.node("/aliases").unwrap().string("serial1"),
            Some("/soc/serial@7e215040")
        );
    }
    // A Pi 400 does not read the tree of a 4B.
    let mut pi400 = board(4096, 4);
    pi400.model = Model::Pi400;
    assert_eq!(
        run(&files_for(Model::Pi4b), &pi400).unwrap_err(),
        Error::NotFound("bcm2711-rpi-400.dtb".into())
    );
}

#[test]
fn otg_mode_makes_the_socs_xhci_the_usb_host_of_a_cm4_only() {
    let status = |prepared: &Prepared, path: &str| {
        prepared
            .tree
            .node(path)
            .and_then(|n| n.string("status"))
            .map(str::to_string)
    };
    // The `config.txt` of Raspberry Pi OS says otg_mode=1 under [cm4].
    let mut cm4 = board(4096, 4);
    cm4.model = Model::Cm4;
    let prepared = run(&files_for(Model::Cm4), &cm4).unwrap();
    assert_eq!(
        status(&prepared, "/scb/xhci@7e9c0000").as_deref(),
        Some("okay")
    );
    assert_eq!(
        status(&prepared, "/soc/usb@7e980000").as_deref(),
        Some("disabled")
    );
    assert!(
        prepared.log.honoured.iter().any(|l| l
            == "tree: otg_mode=1: /scb/xhci@7e9c0000 is the USB host, /soc/usb@7e980000 is off"),
        "{:?}",
        prepared.log
    );
    // The 4B and the 400 skip the [cm4] section: both hosts stay off.
    for model in [Model::Pi4b, Model::Pi400] {
        let mut board = board(4096, 4);
        board.model = model;
        let prepared = run(&files_for(model), &board).unwrap();
        assert_eq!(
            status(&prepared, "/scb/xhci@7e9c0000").as_deref(),
            Some("disabled")
        );
    }
    // otg_mode=1 where it holds on a 4B is named and not applied.
    let mut files = files_for(Model::Pi4b);
    files[0].1 = b"otg_mode=1\n".to_vec();
    let prepared = run(&files, &board(4096, 4)).unwrap();
    assert_eq!(
        status(&prepared, "/scb/xhci@7e9c0000").as_deref(),
        Some("disabled")
    );
    assert!(
        prepared
            .log
            .ignored
            .iter()
            .any(|l| l.contains("otg_mode=1 is not applied")),
        "{:?}",
        prepared.log
    );
    // A CM4 without the key keeps both hosts off; otg_mode=0 too.
    for text in ["", "otg_mode=0\n"] {
        let mut files = files_for(Model::Cm4);
        files[0].1 = text.as_bytes().to_vec();
        let prepared = run(&files, &cm4).unwrap();
        assert_eq!(
            status(&prepared, "/scb/xhci@7e9c0000").as_deref(),
            Some("disabled"),
            "{text:?}"
        );
    }
}

/// The six boards of group B1 (card RC13): each reads its own sections of
/// `config.txt` and its own tree, keeps 64 MiB for the VideoCore without
/// `gpu_mem`, and on 512 MiB gives the ARM what is below it.
#[test]
fn the_boards_of_group_b1_read_their_sections_trees_and_memory() {
    let text = "\
[pi4]
kernel=pi4.img
[pi3]
kernel=pi3.img
[pi3+]
kernel=pi3plus.img
[pi02]
kernel=pi02.img
[all]
[board-type=0xa]
initramfs cm3.img followkernel
";
    let at = |model: Model| {
        let mut log = Log::default();
        let mut read = |_: &str| None;
        let mut board = board(1024, 4);
        board.model = model;
        config::parse(text, &board, &mut read, &mut log)
    };
    for (model, kernel, tree, board_type) in [
        (Model::Pi3b, "pi3.img", "bcm2710-rpi-3-b.dtb", 0x08),
        (
            Model::Pi3bplus,
            "pi3plus.img",
            "bcm2710-rpi-3-b-plus.dtb",
            0x0d,
        ),
        (
            Model::Pi3aplus,
            "pi3plus.img",
            "bcm2710-rpi-3-b-plus.dtb",
            0x0e,
        ),
        (Model::Cm3, "pi3.img", "bcm2710-rpi-cm3.dtb", 0x0a),
        (Model::Cm3plus, "pi3.img", "bcm2710-rpi-cm3.dtb", 0x10),
        (Model::Zero2w, "pi02.img", "bcm2710-rpi-zero-2-w.dtb", 0x12),
    ] {
        assert!(!model.is_b2());
        assert_eq!(model.tree(), tree);
        assert_eq!(model.board_type(), board_type);
        let config = at(model);
        assert_eq!(config.get("kernel"), Some(kernel), "{model:?}");
        assert_eq!(config.initramfs.is_some(), model == Model::Cm3, "{model:?}");
        let memory = if matches!(model, Model::Pi3aplus | Model::Zero2w) {
            512
        } else {
            1024
        };
        let mut board = board(memory, 4);
        board.model = model;
        let prepared = run(&files_for(model), &board).unwrap();
        assert!(
            prepared
                .log
                .honoured
                .contains(&format!("device tree: {tree}")),
            "{:?}",
            prepared.log
        );
        // 64 MiB for the VideoCore at the top of the RAM.
        let vc_base = ((memory - 64) << 20) as u32;
        assert_eq!(prepared.arm_memory, (0, vc_base), "{model:?}");
        assert_eq!(prepared.vc_memory, (vc_base, 64 << 20), "{model:?}");
        // Two address cells and one size cell, as the test tree has them.
        assert_eq!(
            reg_of(&prepared.tree, "/memory@0"),
            [0, 0, vc_base],
            "{model:?}"
        );
        // RF6 as on B2: the PL011 is the console, the mini UART the agent's.
        let aliases = prepared.tree.node("/aliases").unwrap();
        assert_eq!(aliases.string("serial0"), Some("/soc/serial@7e201000"));
        assert_eq!(aliases.string("serial1"), Some("/soc/serial@7e215040"));
    }
    // otg_mode on a board of B1 is named and not applied: its USB host is
    // the DWC2.
    let mut files = files_for(Model::Pi3b);
    files[0].1 = b"otg_mode=1\n".to_vec();
    let mut pi3b = board(1024, 4);
    pi3b.model = Model::Pi3b;
    let prepared = run(&files, &pi3b).unwrap();
    assert!(
        prepared.log.ignored.iter().any(
            |l| l.contains("otg_mode=1 is not applied: the USB host of this board is its DWC2")
        ),
        "{:?}",
        prepared.log
    );
}

/// RF6 on a tree whose `bootargs` lack `8250.nr_uarts` (the CM3's, card
/// RC13): the stage adds one port for the agent's mini UART; a tree or a
/// `cmdline.txt` that has the key keeps its own.
#[test]
fn the_agents_mini_uart_has_an_8250_port_on_every_board() {
    let mut tree = Tree::parse(&pi4_tree()).unwrap();
    tree.root.child_or_new("chosen").set_string(
        "bootargs",
        "coherent_pool=1M snd_bcm2835.enable_headphones=0",
    );
    let mut files = files_for(Model::Cm3);
    for (name, bytes) in &mut files {
        if name == Model::Cm3.tree() {
            *bytes = tree.to_blob();
        }
    }
    let mut cm3 = board(1024, 4);
    cm3.model = Model::Cm3;
    let prepared = run(&files, &cm3).unwrap();
    // After the tree's arguments (and what `dtparam` added to them), before
    // what the firmware adds.
    let at = prepared
        .cmdline
        .find(" 8250.nr_uarts=1 ")
        .expect("the port");
    assert!(prepared.cmdline.starts_with("coherent_pool=1M "));
    assert!(at < prepared.cmdline.find("vc_mem.mem_base").unwrap());
    assert_eq!(prepared.cmdline.matches("8250.nr_uarts=").count(), 1);
    // The 4B's tree has it: nothing is added.
    let prepared = run(&files_for(Model::Pi4b), &board(4096, 4)).unwrap();
    assert_eq!(prepared.cmdline.matches("8250.nr_uarts=1").count(), 1);
    assert!(
        !prepared
            .log
            .honoured
            .iter()
            .any(|line| line.contains("8250.nr_uarts=1, the port")),
        "{:?}",
        prepared.log
    );
}

// ---- RC14: the Pi 5 ----------------------------------------------------------

/// A Pi 5 with `memory_mib` of RAM from 0 without a hole (RD4).
fn pi5(memory_mib: u64, vcpus: u32) -> Board {
    let mut board = board(memory_mib, vcpus);
    board.model = Model::Pi5;
    board.revision = 0x00c0_4170;
    board.ram = vec![(0, memory_mib << 20)];
    board
}

/// The boot partition of Raspberry Pi OS Lite for a Pi 5: both kernels and
/// both initial RAM disks, as the image has them, and the Pi 5's tree.
fn pi5_files() -> Vec<(String, Vec<u8>)> {
    let kernel8 = gzip(&arm64_kernel(0, 0x20_0000, 4096));
    let kernel_2712 = gzip(&arm64_kernel(0, 0x30_0000, 8192));
    vec![
        ("config.txt".into(), RASPIOS_CONFIG.as_bytes().to_vec()),
        ("cmdline.txt".into(), RASPIOS_CMDLINE.as_bytes().to_vec()),
        ("kernel8.img".into(), kernel8),
        ("kernel_2712.img".into(), kernel_2712),
        ("initramfs8".into(), b"initramfs8".to_vec()),
        ("initramfs_2712".into(), b"initramfs_2712".to_vec()),
        ("bcm2711-rpi-4-b.dtb".into(), pi4_tree()),
        ("bcm2712-rpi-5-b.dtb".into(), pi5_tree()),
    ]
}

#[test]
fn a_pi_5_boots_kernel_2712_on_its_own_tree_with_the_debug_uart_as_console() {
    let prepared = run(&pi5_files(), &pi5(4096, 2)).unwrap();
    let log = &prepared.log;
    // RF4: kernel_2712.img before kernel8.img, and its initial RAM disk.
    assert!(
        log.honoured.iter().any(|l| l == "kernel: kernel_2712.img"),
        "{log:?}"
    );
    assert!(
        log.honoured
            .iter()
            .any(|l| l.starts_with("initramfs: initramfs_2712 at")),
        "{log:?}"
    );
    assert!(
        log.honoured
            .iter()
            .any(|l| l == "device tree: bcm2712-rpi-5-b.dtb"),
        "{log:?}"
    );
    // The [pi5] section of Raspberry Pi OS holds: its overlay is named.
    assert!(
        log.ignored
            .iter()
            .chain(&log.honoured)
            .any(|l| l.contains("nospi10")),
        "{log:?}"
    );
    let tree = &prepared.tree;
    // RF6: the debug PL011 is serial0 and the console, its other aliases go
    // and `stdout-path` follows; console=serial0 is ttyAMA0.
    let aliases = tree.node("/aliases").unwrap();
    assert_eq!(
        aliases.string("serial0"),
        Some("/soc@107c000000/serial@7d001000")
    );
    assert_eq!(aliases.string("serial10"), None);
    assert_eq!(aliases.string("uart10"), None);
    // RC16: RP1's `uart0` is serial1, on and named as the agent's port.
    const UART0: &str = "/axi/pcie@1000120000/rp1/serial@30000";
    assert_eq!(aliases.string("serial1"), Some(UART0));
    assert_eq!(aliases.string("uart0"), Some(UART0));
    assert_eq!(tree.node(UART0).unwrap().string("status"), Some("okay"));
    let chosen = tree.node("/chosen").unwrap();
    assert_eq!(chosen.string("stdout-path"), Some("serial0:115200n8"));
    assert_eq!(chosen.string("vmlab,agent-uart"), Some(UART0));
    let bootargs = chosen.string("bootargs").unwrap();
    assert!(
        bootargs.starts_with("reboot=w coherent_pool=1M"),
        "{bootargs}"
    );
    assert!(bootargs.contains("console=ttyAMA0,115200"), "{bootargs}");
    // No radio: the Bluetooth UART, its child and the radio's SD host.
    for path in [
        "/soc@107c000000/serial@7d50c000",
        "/soc@107c000000/serial@7d50c000/bluetooth",
        "/axi/mmc@1100000",
        "/axi/mmc@1100000/wifi@1",
        // The SPI of `spi10`, whose `spidev` waits on each transfer.
        "/soc@107c000000/spi@7d004000",
        // RP1's PIO waits for firmware behind its mailbox.
        "/axi/pcie@1000120000/rp1/pio@178000",
        "/rp1_firmware",
    ] {
        assert_eq!(status_of(tree, path).as_deref(), Some("disabled"), "{path}");
    }
    assert_eq!(
        status_of(tree, "/soc@107c000000/serial@7d001000").as_deref(),
        Some("okay")
    );
    // PSCI, not a spin table: no stub page is reserved.
    assert!(tree.reservations.is_empty(), "{:?}", tree.reservations);
    // RK7: the CPUs beyond the vCPUs go, whose `reg` is the MPIDR (n << 8).
    assert!(tree.node("/cpus/cpu@1").is_some());
    assert!(tree.node("/cpus/cpu@2").is_none());
    assert!(tree.node("/arm-pmu").is_none());
    // RF5: the RAM below the VideoCore's 64 MiB, then the rest from 1 GiB,
    // in cells of two.
    assert_eq!(
        reg_of(tree, "/memory@0"),
        [0, 0, 0, 0x3c00_0000, 0, 0x4000_0000, 0, 0xc000_0000]
    );
    // The revision code of the board.
    assert_eq!(cells_of(tree, "/system", "linux,revision"), [0x00c0_4170]);
}

#[test]
fn a_pi_5_takes_kernel8_without_kernel_2712_and_reads_only_the_pi5_section() {
    let mut files = pi5_files();
    files.retain(|(name, _)| name != "kernel_2712.img");
    files[0].1 = b"[pi4]\ngpu_mem=40\n[pi5]\ngpu_mem=128\n[board-type=0x17]\ntotal_mem=2048\n[all]\nauto_initramfs=1\n".to_vec();
    let prepared = run(&files, &pi5(4096, 4)).unwrap();
    let log = &prepared.log;
    assert!(
        log.honoured.iter().any(|l| l == "kernel: kernel8.img"),
        "{log:?}"
    );
    assert!(
        log.honoured
            .iter()
            .any(|l| l.starts_with("initramfs: initramfs8 at")),
        "{log:?}"
    );
    // [pi5] and [board-type=0x17] hold, [pi4] does not.
    assert_eq!(prepared.vc_memory, (0x3800_0000, 128 << 20));
    assert_eq!(
        reg_of(&prepared.tree, "/memory@0"),
        [0, 0, 0, 0x3800_0000, 0, 0x4000_0000, 0, 0x4000_0000]
    );
}

// ---- RC17: the Pi 500 and the CM5 ---------------------------------------------

/// The Pi 500 and the CM5 are the Pi 5's stage with their own tree,
/// filters and board type: `[pi5]` holds on both, `[pi500]` and `[cm5]`
/// on their own board, `[board-type=]` on their type (0x19, 0x18).
#[test]
fn the_pi_500_and_the_cm5_load_their_own_tree_and_read_their_own_sections() {
    for (model, tree_name, board_type, own, other) in [
        (Model::Pi500, "bcm2712-rpi-500.dtb", 0x19, "pi500", "cm5"),
        (
            Model::Cm5,
            "bcm2712-rpi-cm5-cm5io.dtb",
            0x18,
            "cm5",
            "pi500",
        ),
    ] {
        assert_eq!(model.tree(), tree_name);
        assert_eq!(model.board_type(), board_type);
        assert!(model.is_b3() && !model.spin_table());
        assert_eq!(model.kernels(), ["kernel_2712.img", "kernel8.img"]);
        let mut files = pi5_files();
        files.push((tree_name.into(), pi5_tree()));
        files[0].1 = format!(
            "[pi5]\ngpu_mem=96\n[{other}]\ngpu_mem=32\n[{own}]\nauto_initramfs=1\n\
             [board-type={board_type:#x}]\ngpu_mem=128\n[pi4]\ngpu_mem=40\n"
        )
        .into_bytes();
        let mut board = pi5(4096, 4);
        board.model = model;
        let prepared = run(&files, &board).unwrap();
        let log = &prepared.log;
        assert!(
            log.honoured
                .iter()
                .any(|l| *l == format!("device tree: {tree_name}")),
            "{log:?}"
        );
        assert!(
            log.honoured.iter().any(|l| l == "kernel: kernel_2712.img"),
            "{log:?}"
        );
        // [{own}] holds: its `auto_initramfs` loads `initramfs_2712`.
        assert!(
            log.honoured
                .iter()
                .any(|l| l.starts_with("initramfs: initramfs_2712 at")),
            "{log:?}"
        );
        // [board-type=] holds last; [pi4] and the other board do not.
        assert_eq!(prepared.vc_memory, (0x3800_0000, 128 << 20), "{model:?}");
        // RF6 as on the Pi 5: the debug PL011 is the console, RP1's `uart0`
        // the agent's port.
        let chosen = prepared.tree.node("/chosen").unwrap();
        assert_eq!(
            chosen.string("vmlab,agent-uart"),
            Some("/axi/pcie@1000120000/rp1/serial@30000")
        );
        assert!(prepared.tree.reservations.is_empty());
    }
}

// ---- RF7: dtparam and dtoverlay --------------------------------------------

fn status_of(tree: &Tree, path: &str) -> Option<String> {
    tree.node(path)
        .and_then(|n| n.string("status"))
        .map(str::to_string)
}

fn cells_of(tree: &Tree, path: &str, name: &str) -> Vec<u32> {
    tree.node(path)
        .and_then(|n| n.property(name))
        .unwrap_or_default()
        .chunks(4)
        .map(|c| u32::from_be_bytes(c.try_into().unwrap()))
        .collect()
}

/// The parameters of the base tree, in each form the two images use, and
/// the other forms of an override.
#[test]
fn the_parameters_of_the_base_tree() {
    let base = Tree::parse(&pi4_tree()).unwrap();
    let mut t = base.clone();
    overlay::apply_param(&mut t, "spi", Some("on")).unwrap();
    overlay::apply_param(&mut t, "i2c_arm", None).unwrap();
    assert_eq!(status_of(&t, "/soc/spi@7e204000").as_deref(), Some("okay"));
    assert_eq!(status_of(&t, "/soc/i2c@7e804000").as_deref(), Some("okay"));
    overlay::apply_param(&mut t, "i2c_arm", Some("off")).unwrap();
    assert_eq!(
        status_of(&t, "/soc/i2c@7e804000").as_deref(),
        Some("disabled")
    );
    // `early-watchdog?`: a truth that sets or removes an empty property.
    overlay::apply_param(&mut t, "watchdog", Some("on")).unwrap();
    let wdt = "/soc/watchdog@7e100000";
    assert_eq!(
        t.node(wdt).unwrap().property("early-watchdog"),
        Some(&[][..])
    );
    overlay::apply_param(&mut t, "watchdog", Some("0")).unwrap();
    assert_eq!(t.node(wdt).unwrap().property("early-watchdog"), None);
    // `audio`: the table's entry, added to the end of `bootargs`.
    overlay::apply_param(&mut t, "audio", Some("on")).unwrap();
    assert_eq!(
        t.node("/chosen").unwrap().string("bootargs"),
        Some(format!("{TREE_ARGS} {AUDIO_ON}").as_str())
    );
    let mut off = base.clone();
    overlay::apply_param(&mut off, "audio", Some("off")).unwrap();
    assert_eq!(
        off.node("/chosen").unwrap().string("bootargs"),
        Some(
            format!("{TREE_ARGS} snd_bcm2835.enable_headphones=0 snd_bcm2835.enable_hdmi=0")
                .as_str()
        )
    );
    assert!(overlay::apply_param(&mut off, "audio", Some("loud")).is_err());
    assert_eq!(
        overlay::apply_param(&mut off, "no_such", None).unwrap_err(),
        "the tree has no parameter no_such"
    );

    // The other forms, on a parameter table of the test's own.
    let mut t = base.clone();
    let overrides = t.root.child_or_new("__overrides__");
    let entries = |list: &[(u32, &str)]| -> Vec<u8> {
        list.iter()
            .flat_map(|(p, s)| super::testing::override_entry(*p, s))
            .collect()
    };
    let uart0 = phandle::UART0;
    overrides.set("cell", entries(&[(uart0, "clock:4")]));
    overrides.set("half", entries(&[(uart0, "half;2")]));
    overrides.set("byte", entries(&[(uart0, "byte.1")]));
    overrides.set("wide", entries(&[(uart0, "wide#0")]));
    overrides.set("bytes", entries(&[(uart0, "mac[")]));
    overrides.set("inverse", entries(&[(uart0, "broken!")]));
    overrides.set(
        "literal",
        entries(&[(uart0, "label=fixed"), (uart0, "status")]),
    );
    overrides.set("name", entries(&[(uart0, "label")]));
    let uart = "/soc/serial@7e201000";
    // A cell may start inside a property or right at its end, never past
    // it: each of these starts at the end of what is there.
    let node = t.node_mut(uart).unwrap();
    node.set("clock", vec![0; 4]);
    node.set("half", vec![0; 2]);
    node.set("byte", vec![0; 1]);
    overlay::apply_param(&mut t, "cell", Some("0x1234")).unwrap();
    assert_eq!(cells_of(&t, uart, "clock"), [0, 0x1234]);
    overlay::apply_param(&mut t, "half", Some("258")).unwrap();
    assert_eq!(
        t.node(uart).unwrap().property("half"),
        Some(&[0, 0, 1, 2][..])
    );
    overlay::apply_param(&mut t, "byte", Some("7")).unwrap();
    assert_eq!(t.node(uart).unwrap().property("byte"), Some(&[0, 7][..]));
    overlay::apply_param(&mut t, "wide", Some("0x100000002")).unwrap();
    assert_eq!(cells_of(&t, uart, "wide"), [1, 2]);
    overlay::apply_param(&mut t, "bytes", Some("dca632")).unwrap();
    assert_eq!(
        t.node(uart).unwrap().property("mac"),
        Some(&[0xdc, 0xa6, 0x32][..])
    );
    assert!(overlay::apply_param(&mut t, "bytes", Some("abc")).is_err());
    overlay::apply_param(&mut t, "inverse", Some("off")).unwrap();
    assert_eq!(t.node(uart).unwrap().property("broken"), Some(&[][..]));
    overlay::apply_param(&mut t, "literal", Some("off")).unwrap();
    assert_eq!(t.node(uart).unwrap().string("label"), Some("fixed"));
    assert_eq!(status_of(&t, uart).as_deref(), Some("disabled"));
    overlay::apply_param(&mut t, "name", Some("console")).unwrap();
    assert_eq!(t.node(uart).unwrap().string("label"), Some("console"));
    assert!(overlay::apply_param(&mut t, "cell", Some("many")).is_err());
    // A value that is no ASCII is refused, not sliced.
    assert!(overlay::apply_param(&mut t, "bytes", Some("\u{e9}0")).is_err());
}

/// Review F1 and F2 of RC18: the offsets and phandles of overlays and
/// parameters come from files the guest can write before a reset. Each
/// hostile value is an error (one line of the log), never a panic or a
/// large allocation.
#[test]
fn hostile_offsets_and_phandles_are_refused() {
    let base = Tree::parse(&pi4_tree()).unwrap();
    let uart0 = phandle::UART0;
    // Parameter offsets past the end of the property, and one whose sum
    // overflows.
    for spec in [
        "clock:8",
        "clock:100000000000",
        "clock:18446744073709551612",
        "clock#18446744073709551615",
    ] {
        let mut t = base.clone();
        t.node_mut("/soc/serial@7e201000")
            .unwrap()
            .set("clock", vec![0; 4]);
        t.root
            .child_or_new("__overrides__")
            .set("p", super::testing::override_entry(uart0, spec));
        let before = t.clone();
        let err = overlay::apply_param(&mut t, "p", Some("1")).unwrap_err();
        assert!(err.contains("past"), "{spec}: {err}");
        assert_eq!(t, before, "{spec}");
    }
    // A fixup offset outside the cell that dtc wrote, and one that
    // overflows, in `disable-bt`.
    for place in [
        "/fragment@1/__overlay__:pinctrl-0:4",
        "/fragment@1/__overlay__:pinctrl-0:100000000000",
        "/fragment@1/__overlay__:reg:18446744073709551612",
    ] {
        let mut overlay = Tree::parse(&disable_bt_overlay()).unwrap();
        let mut value = place.as_bytes().to_vec();
        value.push(0);
        overlay
            .root
            .child_mut("__fixups__")
            .unwrap()
            .set("uart0_pins", value);
        let mut t = base.clone();
        let err = overlay::apply_overlay(&mut t, overlay).unwrap_err();
        assert!(err.contains("past"), "{place}: {err}");
        assert_eq!(t, base, "{place}");
    }
    // An overlay phandle that the move above the base tree's would carry
    // past the last phandle, as a node's phandle and through a local fixup.
    let mut overlay = Tree::parse(&dwc2_overlay()).unwrap();
    overlay.root.children[0].children[0].set_cells("phandle", &[u32::MAX - 1]);
    let mut t = base.clone();
    let err = overlay::apply_overlay(&mut t, overlay).unwrap_err();
    assert!(err.contains("past the last phandle"), "{err}");
    assert_eq!(t, base);
    let mut overlay = Tree::parse(&dwc2_overlay()).unwrap();
    overlay.root.children[1].set(
        "dr_mode",
        super::testing::override_entry(u32::MAX - 1, "dr_mode"),
    );
    let mut t = base.clone();
    let err = overlay::apply_overlay(&mut t, overlay).unwrap_err();
    assert!(err.contains("past the last phandle"), "{err}");
    // A base tree whose largest phandle leaves no room for a new one,
    // where a fixup names a label without a phandle.
    let mut t = base.clone();
    t.node_mut("/soc/serial@7e215040")
        .unwrap()
        .remove("phandle");
    t.node_mut("/soc/spi@7e204000")
        .unwrap()
        .set_cells("phandle", &[u32::MAX - 1]);
    let before = t.clone();
    let err =
        overlay::apply_overlay(&mut t, Tree::parse(&disable_bt_overlay()).unwrap()).unwrap_err();
    assert!(err.contains("past the last phandle"), "{err}");
    assert_eq!(t, before);
    // Through the stage, a hostile overlay is one line of the log and the
    // boot goes on with the tree RF6 gives.
    let mut hostile = Tree::parse(&disable_bt_overlay()).unwrap();
    hostile.root.child_mut("__fixups__").unwrap().set(
        "uart1",
        b"/fragment@0:target:18446744073709551612\0".to_vec(),
    );
    let files = raspios_with(&[("overlays/disable-bt.dtbo", hostile.to_blob())]);
    let p = run(
        &with_config(files, "arm_64bit=1\ndtoverlay=disable-bt\n"),
        &board(2048, 4),
    )
    .unwrap();
    assert!(
        p.log
            .ignored
            .iter()
            .any(|l| l.starts_with("config.txt: dtoverlay=disable-bt is not applied")),
        "{:?}",
        p.log
    );
    assert_eq!(
        p.tree.alias("serial0").as_deref(),
        Some("/soc/serial@7e201000")
    );
}

/// Fragments that a parameter turns on and off (phandle 0).
#[test]
fn a_parameter_turns_fragments_on_and_off() {
    let body = |name: &str| Node {
        name: name.into(),
        properties: vec![("status".into(), b"okay\0".to_vec())],
        children: vec![],
    };
    let fragment = |n: u32, inner: &str| Node {
        name: format!("fragment@{n}"),
        properties: vec![("target-path".into(), b"/soc/spi@7e204000\0".to_vec())],
        children: vec![body(inner)],
    };
    let mut entry = vec![0, 0, 0, 0];
    entry.extend_from_slice(b"+0-1=2!3\0");
    let overlay = Tree {
        reservations: vec![],
        root: Node {
            name: String::new(),
            properties: vec![],
            children: vec![
                fragment(0, "__dormant__"),
                fragment(1, "__overlay__"),
                fragment(2, "__dormant__"),
                fragment(3, "__overlay__"),
                Node {
                    name: "__overrides__".into(),
                    properties: vec![("pick".into(), entry)],
                    children: vec![],
                },
            ],
        },
        boot_cpu: 0,
    };
    let inner = |t: &Tree, n: u32| t.root.children[n as usize].children[0].name.clone();
    let mut on = overlay.clone();
    overlay::apply_param(&mut on, "pick", Some("on")).unwrap();
    assert_eq!(
        (0..4).map(|n| inner(&on, n)).collect::<Vec<_>>(),
        ["__overlay__", "__dormant__", "__overlay__", "__dormant__"]
    );
    // False: `+` and `-` do nothing, `=` and `!` set the opposite.
    let mut off = overlay.clone();
    overlay::apply_param(&mut off, "pick", Some("off")).unwrap();
    assert_eq!(
        (0..4).map(|n| inner(&off, n)).collect::<Vec<_>>(),
        ["__dormant__", "__overlay__", "__dormant__", "__overlay__"]
    );
    // A dormant fragment is not merged.
    let mut base = Tree::parse(&pi4_tree()).unwrap();
    let mut only = overlay.clone();
    for n in 0..4 {
        only.root.children[n].children[0].name = "__dormant__".into();
    }
    assert_eq!(
        overlay::apply_overlay(&mut base, only).unwrap(),
        Vec::<String>::new()
    );
    assert_eq!(base, Tree::parse(&pi4_tree()).unwrap());
}

fn with_config(mut files: Vec<(String, Vec<u8>)>, config: &str) -> Vec<(String, Vec<u8>)> {
    files[0].1 = config.as_bytes().to_vec();
    files
}

fn raspios_with(extra: &[(&str, Vec<u8>)]) -> Vec<(String, Vec<u8>)> {
    let kernel = gzip(&arm64_kernel(0, 0x20_0000, 4096));
    let mut files = raspios_files(&kernel, b"initramfs", &pi4_tree());
    for (name, bytes) in extra {
        files.push((name.to_string(), bytes.clone()));
    }
    files
}

/// The proof of RC18: `dtoverlay=disable-bt` gives the tree that RF6
/// gives. The overlay's other edits are the pins of the PL011 and the
/// radio, which no model reads; with them put back the trees are equal.
#[test]
fn disable_bt_gives_the_tree_that_rf6_gives() {
    let files = raspios_with(&[("overlays/disable-bt.dtbo", disable_bt_overlay())]);
    let without = run(
        &with_config(files.clone(), "arm_64bit=1\n"),
        &board(2048, 4),
    )
    .unwrap();
    let with = run(
        &with_config(files, "arm_64bit=1\ndtoverlay=disable-bt\n"),
        &board(2048, 4),
    )
    .unwrap();
    assert!(
        with.log.honoured.iter().any(|l| l
            == "config.txt: dtoverlay=disable-bt merged into /soc/serial@7e215040, \
                           /soc/serial@7e201000, /soc/serial@7e201000/bluetooth, \
                           /soc/gpio@7e200000/uart0_pins, /soc/gpio@7e200000/bt_pins, /aliases"),
        "{:?}",
        with.log
    );
    // What RF6 is about, field by field.
    for t in [&with.tree, &without.tree] {
        for path in [
            "/soc/serial@7e201000/bluetooth",
            "/soc/serial@7e215040/bluetooth",
            "/soc/mmcnr@7e300000",
        ] {
            assert_eq!(status_of(t, path).as_deref(), Some("disabled"), "{path}");
        }
        assert_eq!(status_of(t, "serial0").as_deref(), Some("okay"));
        assert_eq!(status_of(t, "serial1").as_deref(), Some("okay"));
        assert_eq!(t.alias("serial0").as_deref(), Some("/soc/serial@7e201000"));
        assert_eq!(t.alias("serial1").as_deref(), Some("/soc/serial@7e215040"));
        assert_eq!(
            t.node("/chosen").unwrap().string("vmlab,agent-uart"),
            Some("/soc/serial@7e215040")
        );
    }
    assert_eq!(with.cmdline, without.cmdline);
    // The overlay's own edits: the PL011 on the pins of GPIO 14 and 15
    // only, both pin groups emptied, and the fixups resolved to the base
    // tree's phandles.
    let uart0 = "/soc/serial@7e201000";
    assert_eq!(
        cells_of(&with.tree, uart0, "pinctrl-0"),
        [phandle::UART0_PINS]
    );
    for pins in [
        "/soc/gpio@7e200000/uart0_pins",
        "/soc/gpio@7e200000/bt_pins",
    ] {
        assert_eq!(
            with.tree.node(pins).unwrap().property("brcm,pins"),
            Some(&[][..])
        );
    }
    let mut patched = with.tree.clone();
    for (path, name) in [
        (uart0, "pinctrl-0"),
        ("/soc/gpio@7e200000/uart0_pins", "brcm,pins"),
        ("/soc/gpio@7e200000/uart0_pins", "brcm,function"),
        ("/soc/gpio@7e200000/uart0_pins", "brcm,pull"),
        ("/soc/gpio@7e200000/bt_pins", "brcm,pins"),
        ("/soc/gpio@7e200000/bt_pins", "brcm,function"),
        ("/soc/gpio@7e200000/bt_pins", "brcm,pull"),
    ] {
        let value = without
            .tree
            .node(path)
            .unwrap()
            .property(name)
            .unwrap()
            .to_vec();
        patched.node_mut(path).unwrap().set(name, value);
    }
    assert_eq!(patched, without.tree);
}

/// The overlays and parameters of the Ubuntu image: four parameters of the
/// base tree, `vc4-kms-v3d` never applied, and `dwc2` merged from its
/// `os_prefix`, with `dtparam` lines after it as its parameters.
#[test]
fn the_overlays_of_the_ubuntu_image() {
    let kernel = arm64_kernel(0, 0, 0x8000);
    let files: Vec<(String, Vec<u8>)> = vec![
        ("config.txt".into(), UBUNTU_CONFIG.as_bytes().to_vec()),
        ("current/vmlinuz".into(), gzip(&kernel)),
        ("current/initrd.img".into(), b"initrd".to_vec()),
        (
            "current/cmdline.txt".into(),
            UBUNTU_CMDLINE.as_bytes().to_vec(),
        ),
        ("current/bcm2711-rpi-4-b.dtb".into(), pi4_tree()),
        ("current/overlays/dwc2.dtbo".into(), dwc2_overlay()),
        (
            "current/overlays/vc4-kms-v3d.dtbo".into(),
            b"never read".to_vec(),
        ),
        ("overlays/dwc2.dtbo".into(), b"not under os_prefix".to_vec()),
    ];
    let p = run(&files, &board(4096, 4)).unwrap();
    let t = &p.tree;
    assert_eq!(status_of(t, "/soc/spi@7e204000").as_deref(), Some("okay"));
    assert_eq!(status_of(t, "/soc/i2c@7e804000").as_deref(), Some("okay"));
    assert!(
        t.node("/soc/watchdog@7e100000")
            .unwrap()
            .property("early-watchdog")
            .is_some()
    );
    assert!(
        p.cmdline.starts_with(&format!("{TREE_ARGS} {AUDIO_ON} ")),
        "{}",
        p.cmdline
    );
    let usb = "/soc/usb@7e980000";
    assert_eq!(status_of(t, usb).as_deref(), Some("okay"));
    assert_eq!(t.node(usb).unwrap().string("dr_mode"), Some("otg"));
    assert_eq!(
        t.node(usb).unwrap().string("compatible"),
        Some("brcm,bcm2835-usb")
    );
    assert_eq!(cells_of(t, usb, "g-rx-fifo-size"), [0x22e]);
    // The base node keeps its phandle; the overlay's label joins the
    // base tree's at the node's path.
    assert_eq!(cells_of(t, usb, "phandle"), [phandle::USB]);
    assert_eq!(
        t.node("/__symbols__").unwrap().string("dwc2_usb"),
        Some(usb)
    );
    assert!(
        p.log
            .ignored
            .iter()
            .any(|l| l.starts_with("config.txt: dtoverlay=vc4-kms-v3d is never applied")),
        "{:?}",
        p.log
    );
    assert!(
        p.log
            .honoured
            .iter()
            .any(|l| l == "config.txt: dtoverlay=dwc2 merged into /soc/usb@7e980000"),
        "{:?}",
        p.log
    );

    // `dtoverlay=dwc2,dr_mode=host` under [cm4], and parameters after an
    // overlay are its own until `dtoverlay=` ends them.
    let config = "\
os_prefix=current/
kernel=vmlinuz
dtoverlay=dwc2,dr_mode=host
dtparam=g-rx-fifo-size=256
dtparam=spi=on
dtoverlay=
dtparam=i2c_arm=on
";
    let p = run(&with_config(files.clone(), config), &board(4096, 4)).unwrap();
    let t = &p.tree;
    assert_eq!(t.node(usb).unwrap().string("dr_mode"), Some("host"));
    assert_eq!(cells_of(t, usb, "g-rx-fifo-size"), [256]);
    assert_eq!(
        status_of(t, "/soc/spi@7e204000").as_deref(),
        Some("disabled"),
        "spi is no parameter of dwc2"
    );
    assert!(
        p.log
            .ignored
            .iter()
            .any(|l| l.contains("dtparam spi=on of the overlay dwc2 is not applied")),
        "{:?}",
        p.log
    );
    assert_eq!(status_of(t, "/soc/i2c@7e804000").as_deref(), Some("okay"));
}

/// An overlay that is absent, broken, never applied, mapped, or names a
/// label that the base tree lacks: each is named in the log, and the tree
/// stays as it was without it.
#[test]
fn overlays_that_are_not_applied_are_named() {
    let mut no_label = Tree::parse(&disable_bt_overlay()).unwrap();
    let fixups = no_label.root.child_mut("__fixups__").unwrap();
    fixups.set("nowhere", b"/fragment@0:target:0\0".to_vec());
    let mut map = Tree::parse(&pi4_tree()).unwrap();
    map.root.children = vec![
        Node {
            name: "old-bt".into(),
            properties: vec![("renamed".into(), b"disable-bt\0".to_vec())],
            children: vec![],
        },
        Node {
            name: "vc4-kms-v3d".into(),
            properties: vec![("bcm2711".into(), b"vc4-kms-v3d-pi4\0".to_vec())],
            children: vec![],
        },
    ];
    map.root.properties.clear();
    let files = raspios_with(&[
        ("overlays/broken.dtbo", b"no tree".to_vec()),
        ("overlays/no-label.dtbo", no_label.to_blob()),
        ("overlays/disable-bt.dtbo", disable_bt_overlay()),
        ("overlays/overlay_map.dtb", map.to_blob()),
    ]);
    let config = "\
dtoverlay=absent
dtparam=foo=1
dtoverlay=broken
dtoverlay=no-label
dtoverlay=vc4-fkms-v3d
dtoverlay=imx708
dtoverlay=vc4-kms-dsi-7inch
dtoverlay=old-bt
";
    let p = run(&with_config(files, config), &board(2048, 4)).unwrap();
    let says = |part: &str| p.log.ignored.iter().any(|l| l.contains(part));
    for part in [
        "dtoverlay=absent is not applied: the boot partition has no overlays/absent.dtbo",
        "dtparam=foo=1 is not applied: it is a parameter of the overlay absent",
        "dtoverlay=broken is not applied: overlays/broken.dtbo",
        "dtoverlay=no-label is not applied: the base tree has no label nowhere",
        "dtoverlay=vc4-fkms-v3d is never applied",
        "dtoverlay=imx708 is never applied",
        "dtoverlay=vc4-kms-dsi-7inch is never applied",
    ] {
        assert!(says(part), "{part}: {:?}", p.log);
    }
    assert!(
        p.log
            .honoured
            .iter()
            .any(|l| l == "overlay map: old-bt is disable-bt here"),
        "{:?}",
        p.log
    );
    assert!(
        p.log
            .honoured
            .iter()
            .any(|l| l.starts_with("config.txt: dtoverlay=old-bt merged into")),
        "{:?}",
        p.log
    );
    // `camera_auto_detect` and `display_auto_detect` load nothing.
    let (_, log) = parse(RASPIOS_CONFIG, &[]);
    assert!(
        log.ignored
            .iter()
            .any(|l| l.contains("camera_auto_detect is ignored: the machine has no camera")),
        "{log:?}"
    );
    for name in [
        "vc4-kms-v3d",
        "vc4-kms-v3d-pi4",
        "vc4-fkms-v3d",
        "imx219",
        "ov5647",
    ] {
        assert!(overlay::never_applied(name).is_some(), "{name}");
    }
    for name in ["dwc2", "disable-bt", "disable-wifi", "i2c-rtc"] {
        assert!(overlay::never_applied(name).is_none(), "{name}");
    }
}

/// RO6 with the overlays and trees of the images themselves, when
/// `VMLAB_HV_TEST_RASPI_DT` names a directory with `raspios/` and
/// `ubuntu/`, each holding `bcm2711-rpi-4-b.dtb`, `disable-bt.dtbo` and
/// `dwc2.dtbo` copied from the image (RC18 report). Nothing of them is
/// committed. Without the variable the test passes without running.
#[test]
fn the_overlays_and_trees_of_the_images() {
    let Some(dir) = std::env::var_os("VMLAB_HV_TEST_RASPI_DT") else {
        eprintln!("VMLAB_HV_TEST_RASPI_DT is not set: skipped");
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    for image in ["raspios", "ubuntu"] {
        let read = |name: &str| std::fs::read(dir.join(image).join(name)).unwrap();
        let (tree, bt, dwc2) = (
            read("bcm2711-rpi-4-b.dtb"),
            read("disable-bt.dtbo"),
            read("dwc2.dtbo"),
        );
        // The test's overlays are the images' overlays.
        assert_eq!(
            Tree::parse(&bt).unwrap(),
            Tree::parse(&disable_bt_overlay()).unwrap()
        );
        assert_eq!(
            Tree::parse(&dwc2).unwrap(),
            Tree::parse(&dwc2_overlay()).unwrap()
        );
        let mut files = raspios_with(&[
            ("overlays/disable-bt.dtbo", bt),
            ("overlays/dwc2.dtbo", dwc2),
        ]);
        for (name, bytes) in &mut files {
            if name == "bcm2711-rpi-4-b.dtb" {
                *bytes = tree.clone();
            }
        }
        // The image's own config.txt, with and without disable-bt.
        let without = run(&files, &board(4096, 4)).unwrap();
        let with = run(
            &with_config(
                files.clone(),
                &format!("{RASPIOS_CONFIG}\n[all]\ndtoverlay=disable-bt\n"),
            ),
            &board(4096, 4),
        )
        .unwrap();
        eprintln!("{image}: {:#?}", with.log);
        for t in [&with.tree, &without.tree] {
            for path in [
                "/soc/serial@7e201000/bluetooth",
                "/soc/serial@7e215040/bluetooth",
            ] {
                assert_eq!(
                    status_of(t, path).as_deref(),
                    Some("disabled"),
                    "{image} {path}"
                );
            }
            assert_eq!(t.alias("serial0").as_deref(), Some("/soc/serial@7e201000"));
            assert_eq!(t.alias("serial1").as_deref(), Some("/soc/serial@7e215040"));
            assert_eq!(status_of(t, "serial0").as_deref(), Some("okay"));
            assert_eq!(status_of(t, "serial1").as_deref(), Some("okay"));
        }
        assert!(
            with.log
                .honoured
                .iter()
                .any(|l| l.starts_with("config.txt: dtoverlay=disable-bt merged")),
            "{image}: {:?}",
            with.log
        );
        assert!(
            with.cmdline.contains(AUDIO_ON),
            "{image}: dtparam=audio=on: {}",
            with.cmdline
        );
        // dwc2 through the Ubuntu config's lines.
        let ubuntu = run(
            &with_config(
                files.clone(),
                "arm_64bit=1\ndtparam=spi=on\ndtoverlay=dwc2,dr_mode=host\n",
            ),
            &board(4096, 4),
        )
        .unwrap();
        let usb = "/soc/usb@7e980000";
        assert_eq!(
            status_of(&ubuntu.tree, usb).as_deref(),
            Some("okay"),
            "{image}"
        );
        assert_eq!(
            ubuntu.tree.node(usb).unwrap().string("dr_mode"),
            Some("host")
        );
        assert_eq!(
            status_of(&ubuntu.tree, "/soc/spi@7e204000").as_deref(),
            Some("okay")
        );
    }
}
