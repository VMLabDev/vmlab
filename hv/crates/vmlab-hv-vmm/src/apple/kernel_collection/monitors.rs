//! The boot stage of a kernel that runs under the two monitors (phase
//! macos-m1, card #3258): the page table monitor (SPTM) and the trusted
//! execution monitor (TXM), which the restore image of macOS 27.3.1 names
//! for the J274 beside its kernel.
//!
//! The kernel file says which stage it needs, not a version: a kernel
//! built for the monitors has the segment [`SPTM_SEGMENT`]
//! ([`wants_monitors`]). One without it, as the kernel of 13.5, takes the
//! stage of the module above, unchanged.
//!
//! **The layout** is that of the m1n1 hypervisor's loader for such a kernel
//! (T2, `load_macos_sptm`): each of the three Mach-Os is cut into ranges of
//! one kind of access, and the ranges lie in this order, each on a page and
//! each under its name in `/chosen/memory-map`:
//!
//! `TXM-ro TXM-rx TXM-bx TrustCache BootKC-rx BootKC-bx BootKC-ro BootKC-rs
//! DeviceTree SPTM-ro SPTM-rx SPTM-rw SPTM-le CL4-dummypage TXM-rw TXM-le
//! BootKC-rw BootKC-le SEPFW BootArgs`
//!
//! With a RAM disk root, `RAMDisk` lies between the last two (card #3267).
//!
//! Beside them the map has names that hold no range: `slide` (the base of
//! RAM and the distance of the layout from it), `TXM-entry` and
//! `BootKC-entry` (the offset of each entry in its Mach-O), `TXM-virt` and
//! `BootKC-virt` (zeros, which the monitor fills) and `SPTM-rm` (the four
//! ranges of the page table monitor as one). `CL4-dummypage` is a page of
//! zeros in the place of a kernel that the J274 has no file for, and
//! the other `CL4-` names are empty for the same reason. The layout starts
//! [`REGION`] into RAM, and `/chosen/hibernation` gets the two keys that the monitor asks for, from the host's random source.
//!
//! **The entry.** The first CPU enters the page table monitor, with `x0` the
//! physical address of the boot arguments, in the entry state of a kernel
//! collection. The monitor starts the kernel (T3, `start_sptm.s`).
//! The boot arguments are of revision 3, whose command line has 1024
//! bytes. `virt_base` has no random slide: T2 gives none, and `slide` of
//! the map says where the layout is.
//!
//! **What m1n1 writes and this stage does not** (ST5): `lp-sip0` of
//! `/chosen/asmb`, a value of the local policy that turns checks of the
//! guest off.
//!
//! Sources: T2, m1n1 (MIT) at `1c6e5d891462`,
//! `proxyclient/m1n1/hv/__init__.py` and `tgtypes.py`; T3, the published
//! XNU `xnu-12377.121.6`, `osfmk/arm64/sptm/`. Read for facts, nothing
//! copied. The names of the segments are those of the user's files.

use vmlab_hv_firmware::apple::adt::{self, Node};
use vmlab_hv_firmware::apple::boot_args::{self, BootArgs};
use vmlab_hv_firmware::apple::{macho, trust_cache};

use super::{BLOCK, KVA_BASE, Stage, set_memory_map};
use crate::apple::{
    FB_DEPTH, FB_HEIGHT, FB_STRIDE, FB_WIDTH, IbootMemory, PAGE, framebuffer_base, map,
};

/// The segment that a kernel built for the monitors has.
pub const SPTM_SEGMENT: &str = "__DATA_SPTM";
/// Where the layout starts: 32 MiB into RAM (T2: all its mappings need
/// that distance from the start of RAM).
pub const REGION: u64 = map::RAM + BLOCK;
/// The bytes of each key of `/chosen/hibernation`.
pub const KEY: usize = 0x30;
/// The two keys: of the page table monitor and of the kernel.
pub const KEY_NAMES: [&str; 2] = ["key-sptm-ctrr", "key-xnu-ctrr"];

/// Whether the kernel `kc` runs under the monitors.
pub fn wants_monitors(kc: &macho::Image) -> bool {
    kc.segments.iter().any(|s| s.name == SPTM_SEGMENT)
}

/// The ranges of a Mach-O, each a name of the memory map with its bytes:
/// `cuts` names each range with its first segment, in the order of the
/// file, and a range ends where the next one starts. Zeros fill what a
/// segment has no bytes for.
fn ranges(
    what: &str,
    image: &macho::Image,
    cuts: &[(&'static str, &str)],
) -> Result<Vec<(&'static str, Vec<u8>)>, String> {
    let base = image.base();
    let mut starts = Vec::with_capacity(cuts.len() + 1);
    for (index, (_, segment)) in cuts.iter().enumerate() {
        let found = image
            .segments
            .iter()
            .find(|s| s.name == *segment)
            .ok_or_else(|| format!("the {what} has no segment {segment}"))?;
        if index == 0 && found.vmaddr != base {
            return Err(format!("the {what} does not start with {segment}"));
        }
        starts.push(found.vmaddr - base);
    }
    starts.push(image.end() - base);
    if starts.iter().any(|at| !at.is_multiple_of(PAGE)) || !starts.is_sorted() {
        return Err(format!(
            "the segments of the {what} are not in the order and on the pages that the memory \
             map needs"
        ));
    }
    let mut bytes = vec![0u8; (image.end() - base) as usize];
    for segment in &image.segments {
        let at = (segment.vmaddr - base) as usize;
        bytes[at..at + segment.bytes.len()].copy_from_slice(&segment.bytes);
    }
    Ok(cuts
        .iter()
        .zip(starts.windows(2))
        .map(|((name, _), at)| (*name, bytes[at[0] as usize..at[1] as usize].to_vec()))
        .collect())
}

/// Lay out a boot of the kernel collection `kc` under the monitors `sptm`
/// and `txm`, with the static trust cache module `static_trust_cache`, the
/// SEP firmware `sep_firmware`, the RAM disk `ramdisk` of a RAM disk root
/// (empty for none) and the tree `tree`, in RAM of `ram` bytes,
/// with the command line `cmdline` and the two `keys` of the hibernation
/// node.
#[allow(clippy::too_many_arguments)]
pub fn stage(
    kc: &macho::Image,
    sptm: &macho::Image,
    txm: &macho::Image,
    static_trust_cache: &[u8],
    sep_firmware: &[u8],
    ramdisk: &[u8],
    tree: &Node,
    ram: u64,
    cmdline: &str,
    keys: &[[u8; KEY]; 2],
) -> Result<Stage, String> {
    let framebuffer = framebuffer_base(ram).ok_or("RAM has no room for the framebuffer")?;
    let mut kernel = ranges(
        "kernel collection",
        kc,
        &[
            ("BootKC-ro", "__TEXT"),
            ("BootKC-rs", SPTM_SEGMENT),
            ("BootKC-rx", "__TEXT_EXEC"),
            ("BootKC-bx", "__TEXT_BOOT_EXEC"),
            ("BootKC-rw", "__PRELINK_INFO"),
            ("BootKC-le", "__LINKEDIT"),
        ],
    )?;
    let mut monitor = ranges(
        "page table monitor",
        sptm,
        &[
            ("SPTM-ro", "__TEXT"),
            ("SPTM-rx", "__TEXT_EXEC"),
            ("SPTM-rw", "__LAST"),
            ("SPTM-le", "__LINKEDIT"),
        ],
    )?;
    let mut trusted = ranges(
        "trusted execution monitor",
        txm,
        &[
            ("TXM-ro", "__TEXT"),
            ("TXM-rx", "__TEXT_EXEC"),
            ("TXM-bx", "__TEXT_BOOT_EXEC"),
            ("TXM-rw", "__DATA"),
            ("TXM-le", "__LINKEDIT"),
        ],
    )?;
    let mut take = |name: &str| {
        for ranges in [&mut kernel, &mut monitor, &mut trusted] {
            if let Some(at) = ranges.iter().position(|(n, _)| *n == name) {
                return ranges.swap_remove(at);
            }
        }
        unreachable!("a range of the layout that no Mach-O gives")
    };
    let mut trust = if static_trust_cache.is_empty() {
        Vec::new()
    } else {
        trust_cache::region(&[static_trust_cache])?
    };
    // G1451: the page table monitor walks the ranges up to the tree and
    // panics where one does not start at the end of the range before it. So
    // the range of the trust cache has whole pages, as those of the
    // Mach-Os have.
    trust.resize(trust.len().max(1).next_multiple_of(PAGE as usize), 0);
    // The tree's bytes and the boot arguments come last: both hold
    // addresses of this layout.
    const TREE: &str = super::DEVICE_TREE;
    let mut parts: Vec<(&'static str, Vec<u8>)> = vec![
        take("TXM-ro"),
        take("TXM-rx"),
        take("TXM-bx"),
        (super::TRUST_CACHE, trust),
        take("BootKC-rx"),
        take("BootKC-bx"),
        take("BootKC-ro"),
        take("BootKC-rs"),
        (TREE, Vec::new()),
        take("SPTM-ro"),
        take("SPTM-rx"),
        take("SPTM-rw"),
        take("SPTM-le"),
        ("CL4-dummypage", vec![0; PAGE as usize]),
        take("TXM-rw"),
        take("TXM-le"),
        take("BootKC-rw"),
        take("BootKC-le"),
        (super::SEP_FIRMWARE, sep_firmware.to_vec()),
        (super::BOOT_ARGS, vec![0; PAGE as usize]),
    ];
    // A RAM disk root (card #3267) lies before the boot arguments, as in the
    // stage without monitors, and the kernel takes it by the command line.
    let cmdline = if ramdisk.is_empty() {
        cmdline.to_string()
    } else {
        parts.insert(parts.len() - 1, (super::RAMDISK, ramdisk.to_vec()));
        super::ramdisk_cmdline(cmdline)?
    };
    const NO_RANGE: [&str; 12] = [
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
    ];

    let mut filled = tree.clone();
    let chosen = filled
        .at_mut("/chosen")
        .ok_or("the device tree has no /chosen")?;
    if chosen.child("hibernation").is_none() {
        chosen.children.push(Node::new("hibernation"));
    }
    let hibernation = chosen.at_mut("hibernation").expect("the node");
    for (name, key) in KEY_NAMES.iter().zip(keys) {
        hibernation.set(name, key.to_vec());
    }
    let zeros: Vec<(&str, u64, u64)> = parts
        .iter()
        .map(|(name, _)| *name)
        .chain(NO_RANGE)
        .map(|name| (name, 0, 0))
        .collect();
    set_memory_map(&mut filled, &zeros)?;
    let tree_room = (adt::encode(&filled)?.len() as u64).next_multiple_of(PAGE);

    let mut memory_map = Vec::with_capacity(zeros.len());
    let mut at = REGION;
    for (name, bytes) in &parts {
        let size = if *name == TREE {
            tree_room
        } else {
            bytes.len() as u64
        };
        memory_map.push((*name, at, size));
        // An empty range keeps a page, as in the stage without monitors.
        at += size.max(1).next_multiple_of(PAGE);
    }
    let top = at;
    let iboot =
        IbootMemory::under_monitors(ram).ok_or("RAM has no room for the boot stage's regions")?;
    if top > iboot.base {
        return Err(format!(
            "the boot set needs RAM up to {top:#x}, past the boot stage's regions at {:#x}",
            iboot.base
        ));
    }
    let of = |name: &str| {
        let (_, at, size) = memory_map
            .iter()
            .find(|(n, ..)| *n == name)
            .expect("a range of the layout");
        (*at, *size)
    };
    let (sptm_at, _) = of("SPTM-ro");
    let (sptm_last, sptm_last_size) = of("SPTM-le");
    let (tree_at, _) = of(TREE);
    let (dummy_at, _) = of("CL4-dummypage");
    let (boot_args_at, _) = of(super::BOOT_ARGS);
    let phys_base = map::RAM;
    memory_map.extend([
        ("slide", phys_base, REGION - phys_base),
        ("TXM-entry", txm.entry - txm.base(), 0),
        ("TXM-virt", 0, 0),
        ("BootKC-entry", kc.entry - kc.base(), 0),
        ("BootKC-virt", 0, 0),
        ("SPTM-rm", sptm_at, sptm_last + sptm_last_size - sptm_at),
        // G1454: the monitor asks for the names of a cL4 kernel on a board
        // without one, and panics where one is missing. Its ranges are
        // empty, each at its place in the order of T2, so that the walk
        // over the ranges finds no gap.
        ("CL4-entry", 0, 0),
        ("CL4-virt", 0, 0),
        ("CL4-rx", tree_at, 0),
        ("CL4-ro", tree_at, 0),
        ("CL4-rw", dummy_at, 0),
        ("CL4-le", dummy_at, 0),
    ]);
    set_memory_map(&mut filled, &memory_map)?;
    let mut tree_bytes = adt::encode(&filled)?;
    if tree_bytes.len() as u64 > tree_room {
        return Err("the device tree grew when its memory map was filled".into());
    }
    tree_bytes.resize(tree_room as usize, 0);

    let virt_base = KVA_BASE + (phys_base % BLOCK);
    let args = BootArgs {
        virt_base,
        phys_base,
        mem_size: iboot.base - phys_base,
        top_of_kernel_data: top,
        video: boot_args::Video {
            base: framebuffer,
            display: 0,
            stride: FB_STRIDE,
            width: FB_WIDTH,
            height: FB_HEIGHT,
            depth: FB_DEPTH,
        },
        machine_type: 0,
        devtree: virt_base + (tree_at - phys_base),
        devtree_size: u32::try_from(tree_room)
            .map_err(|_| format!("the device tree of {tree_room:#x} bytes is too large"))?,
        cmdline,
        boot_flags: 0,
        mem_size_actual: ram,
    };
    let mut loads: Vec<(u64, Vec<u8>)> = parts
        .into_iter()
        .zip(&memory_map)
        .filter(|((name, bytes), _)| {
            !bytes.is_empty() && *name != TREE && *name != super::BOOT_ARGS
        })
        .map(|((_, bytes), (_, at, _))| (*at, bytes))
        .collect();
    loads.push((tree_at, tree_bytes));
    loads.push((boot_args_at, args.encode_revision_3()?));
    loads.extend(iboot.loads(ram));
    Ok(Stage {
        loads,
        entry: sptm_at + (sptm.entry - sptm.base()),
        boot_args: boot_args_at,
        args,
        memory_map,
    })
}

/// The read-only region of `stage`, from its first byte to the one after
/// its last: the ranges from `TXM-ro` to `SPTM-rx`, which is the reason for
/// the order of the layout. The memory controller holds it (G1453).
pub fn read_only(stage: &Stage) -> (u64, u64) {
    let of = |name| stage.memory_map.iter().find(|(n, ..)| *n == name);
    let (_, start, _) = of("TXM-ro").expect("a range of the layout");
    let (_, last, size) = of("SPTM-rx").expect("a range of the layout");
    (*start, last + size)
}

/// The regions of the guest trace of a boot under the monitors: each range
/// of code of `stage`, at its physical address and at the address that
/// `virt_base` gives it.
pub fn trace_regions(stage: &Stage) -> Vec<vmlab_hv_tcg_aarch64::trace::Region> {
    let to_virtual = stage.args.virt_base - stage.args.phys_base;
    stage
        .memory_map
        .iter()
        .filter(|(name, _, size)| *size > 0 && (name.ends_with("-rx") || name.ends_with("-bx")))
        .flat_map(|(name, at, size)| {
            [
                (format!("{name}-phys"), *at),
                (name.to_string(), at + to_virtual),
            ]
            .map(|(name, start)| vmlab_hv_tcg_aarch64::trace::Region {
                name,
                start,
                end: start + size,
            })
        })
        .collect()
}
