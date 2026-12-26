//! The boot stage for a macOS kernel collection (phase macos-m1, L2c to
//! L2f, card MC3, `hv/docs/plans/phase-macos-m1/DESIGN.md`): what iBoot
//! leaves in RAM and in the first CPU when it enters the kernel, made by
//! vmlab-hv in its place (RA3), as a value (ADR-0003).
//!
//! **The layout (L2d)**, from `REGION`, each part 16K-aligned:
//!
//! | Part | Memory map name | Size in the map |
//! |---|---|---|
//! | The device tree | `DeviceTree` | its bytes, rounded to a page |
//! | The trust cache region, right after the tree: the table of its modules, then the static trust cache as module 0 | `TrustCache` | its bytes |
//! | The kernel collection, from its lowest segment to the end of its highest | `Kernel-mach_header` | 0 |
//! | The SEP firmware | `SEPFW` | its bytes |
//! | The RAM disk of a RAM disk root, when the boot names one | `RAMDisk` | its bytes |
//! | The boot arguments | `BootArgs` | one page |
//!
//! The tree is the user's tree file of the J274 when the boot names one,
//! checked and filled by `macos_tree` (card MC4), else the tree that the
//! machine makes for m1n1. The layout sets its entries of the memory
//! map in their places and keeps the tree's others.
//!
//! `top_of_kernel_data` is the end of the boot arguments' page. The order
//! is that of the m1n1 hypervisor's loader (M8), which puts the SEP
//! firmware before the boot arguments; the design's L2d lists the SEP
//! region last, and either order puts every part below
//! `top_of_kernel_data`. The trust cache starts where the tree's size in
//! the boot arguments ends: the published kernel requires that of a trust
//! cache below its image, on a chip that locks its read-only region (T3).
//! The region is the one of `vmlab_hv_firmware::apple::trust_cache` (card
//! MC6d): the kernel reads a count of modules and their offsets at its
//! start, as iBoot writes them, and the stage puts that table in front of
//! the one module it has. With no trust cache the region has the length
//! 0 and a page of zeros of its own, because the kernel reads a count at
//! the address of an empty region too and stops on one that is not 0.
//! Each entry of `/chosen/memory-map` is two 64-bit words, the physical
//! address and the size, as the kernel reads the trust cache's (T3) and
//! m1n1 writes every one (T2). `Kernel-mach_header` has the size 0, as
//! m1n1 writes it.
//!
//! **The RAM disk root (B6a, B1, card MC6u).** A boot that names a RAM
//! disk gets three things, and a boot that names none gets none of them.
//! The image is one more region, after the SEP firmware and below
//! `top_of_kernel_data`: the published kernel maps what lies between the
//! end of its image and `top_of_kernel_data` for the tree, a RAM disk and
//! the boot arguments, and it reaches the RAM disk through the static
//! mapping of that range (T3, `arm_vm_init.c` and `IOFindBSDRoot`). The
//! entry `RAMDisk` of the memory map names it, two 64-bit words like the
//! others: the kernel makes the memory device `md0` from it, counted in
//! units of 4096 bytes, so the region starts on a page and
//! `boot_set::ramdisk` takes only an image of whole units. The command
//! line carries [`ROOT_RAMDISK`], `rd=md0` ([`ramdisk_cmdline`]): the
//! kernel takes `md0` as its root only when `rd` is `md` and one digit,
//! and it stops when that device was not made. And the caller hands the
//! stage the trust cache of the RAM disk as module 0 in place of the one
//! of the system volume (B1: the trust cache of the root). m1n1's loader
//! loads no RAM disk (T2), so the place after the SEP firmware is ours.
//!
//! **The boot arguments (L2e)** are those of `asahi:V1`: revision 2 with a
//! command line of 608 bytes, as the published kernel's structure has them
//! (T3). The command line is where the kernel's structure has it, right
//! after the length of the tree (`BootArgs::encode_for_kernel`, card MC6y),
//! not at the 8-aligned place of m1n1's: a kernel handed that one reads an
//! empty command line and takes no `rd`. `phys_base` is the base of RAM, and `mem_size` runs to the
//! panic region right below the framebuffer at the top of RAM (V3o). `virt_base` is
//! [`KVA_BASE`] plus the slide plus the offset of `phys_base` in a 32 MiB
//! block, so that a physical address and its virtual address agree in
//! their low 25 bits, the block of a 16K granule's level 2 that the
//! kernel's first page tables map (T3). The slide is a multiple of 32 MiB
//! below [`SLIDES`] of them: random from the host at each boot
//! ([`random_slide`]), fixed under test. The kernel finds its own slide
//! from where it runs and from `virt_base` (M3).
//!
//! **The entry state (L2f).** The first CPU starts at the entry of the
//! `LC_UNIXTHREAD` as a physical address, with the MMU off, the
//! interrupts masked, at EL2 with E2H (`apple-m1`'s reset state, LE1,
//! LE2), `x0` the physical address of the boot arguments, and SPRR and GXF
//! on ([`entry_state`], LE3). Its reset address is the page of the entry,
//! locked (LE4, as for m1n1). Every other register is at its reset value
//! (LE5).
//!
//! Sources: T2, m1n1 v1.9.9 (MIT): `proxyclient/m1n1/hv/__init__.py`
//! (`load_raw`, `load_macho`: the layout, the memory map names and their
//! form, `virt_base`, SPRR and GXF set before the entry) and
//! `proxyclient/m1n1/macho.py` (the entry and the segments of a file set
//! from its outer header); T3, the XNU source of macOS 13.5
//! (`xnu-8796.141.3`), read for facts only, which are in factory memory:
//! the boot arguments' revision and command line, the trust cache's place
//! and its memory map entry, the 32 MiB blocks of the first page tables,
//! the RAM disk's memory map entry, its units and the `rd` argument.
//! Nothing copied. No Apple file was read.

use vmlab_hv_firmware::apple::adt::{self, Node};
use vmlab_hv_firmware::apple::boot_args::{self, BootArgs};
use vmlab_hv_firmware::apple::macho;
use vmlab_hv_firmware::apple::trust_cache;
use vmlab_hv_tcg_aarch64::State;
use vmlab_hv_tcg_aarch64::gxf;

use super::{FB_DEPTH, FB_HEIGHT, FB_STRIDE, FB_WIDTH, IbootMemory, PAGE, framebuffer_base, map};

pub mod monitors;

/// Where the layout starts: 16 MiB into RAM, as the m1n1 hypervisor starts
/// its guest 16 MiB into its region (T2).
pub const REGION: u64 = map::RAM + (16 << 20);
/// The virtual base of RAM before the slide: the one the m1n1 hypervisor
/// gives its guest (T2).
pub const KVA_BASE: u64 = 0xffff_fe00_1000_0000;
/// The block of the kernel's first page tables, and the step of the slide.
pub const BLOCK: u64 = 32 << 20;
/// The count of slides: the slide is below 1 GiB.
pub const SLIDES: u64 = 32;

/// The names of the memory map, in the order of the layout.
pub const DEVICE_TREE: &str = "DeviceTree";
pub const TRUST_CACHE: &str = "TrustCache";
pub const KERNEL: &str = "Kernel-mach_header";
pub const SEP_FIRMWARE: &str = "SEPFW";
pub const RAMDISK: &str = "RAMDisk";
pub const BOOT_ARGS: &str = "BootArgs";

/// The argument of the command line that makes the kernel take the first
/// memory device, the one of the `RAMDisk` region, as its root (T3).
pub const ROOT_RAMDISK: &str = "rd=md0";

/// The command line of a boot with a RAM disk root, from the command line
/// `cmdline` of the description: with [`ROOT_RAMDISK`] added when it names
/// no `rd`. An `rd` of another value is refused: the kernel would look for
/// that root and leave the RAM disk alone.
pub fn ramdisk_cmdline(cmdline: &str) -> Result<String, String> {
    let wanted = ROOT_RAMDISK.strip_prefix("rd=").expect("an rd argument");
    let named = cmdline
        .split_whitespace()
        .find_map(|argument| argument.strip_prefix("rd="));
    match named {
        Some(root) if root == wanted => Ok(cmdline.to_string()),
        Some(root) => Err(format!(
            "the command line names the root rd={root}, and a RAM disk root is {ROOT_RAMDISK}"
        )),
        None if cmdline.trim().is_empty() => Ok(ROOT_RAMDISK.to_string()),
        None => Ok(format!("{} {ROOT_RAMDISK}", cmdline.trim_end())),
    }
}

/// What the boot stage writes into RAM, and where the CPU starts.
#[derive(Debug)]
pub struct Stage {
    pub loads: Vec<(u64, Vec<u8>)>,
    /// The physical address of the entry.
    pub entry: u64,
    /// The boot arguments, which `x0` points at.
    pub boot_args: u64,
    pub args: BootArgs,
    /// `/chosen/memory-map`: each name with its address and size.
    pub memory_map: Vec<(&'static str, u64, u64)>,
}

/// Set the entries of `/chosen/memory-map` of `root` that the layout
/// names to `entries`, each in its place where the node has it, as m1n1's
/// loader sets them in iBoot's tree (T2): the other entries of a user's
/// tree stay (card MC4). The node is made when `/chosen` lacks it.
fn set_memory_map(root: &mut Node, entries: &[(&str, u64, u64)]) -> Result<(), String> {
    let chosen = root
        .at_mut("/chosen")
        .ok_or("the device tree has no /chosen")?;
    if chosen.child("memory-map").is_none() {
        chosen.children.push(Node::new("memory-map"));
    }
    let map = chosen.at_mut("memory-map").expect("the memory map");
    for (name, address, size) in entries {
        let mut value = address.to_le_bytes().to_vec();
        value.extend(size.to_le_bytes());
        map.set(name, value);
    }
    Ok(())
}

/// Lay out a boot of the kernel collection `kc` with the static trust
/// cache module `static_trust_cache` (empty for none), the SEP firmware
/// `sep_firmware`, the RAM disk `ramdisk` of a RAM disk root (empty for
/// none) and the tree `tree`, in
/// RAM of `ram` bytes, with the command line `cmdline` and the slide
/// `slide`. With a RAM disk, `static_trust_cache` is the trust cache of
/// that disk, and the command line gets [`ROOT_RAMDISK`].
#[allow(clippy::too_many_arguments)]
pub fn stage(
    kc: &macho::Image,
    static_trust_cache: &[u8],
    sep_firmware: &[u8],
    ramdisk: &[u8],
    tree: &Node,
    ram: u64,
    cmdline: &str,
    slide: u64,
) -> Result<Stage, String> {
    if !slide.is_multiple_of(BLOCK) || slide >= SLIDES * BLOCK {
        return Err(format!(
            "the slide {slide:#x} is not a multiple of {BLOCK:#x} below {:#x}",
            SLIDES * BLOCK
        ));
    }
    let framebuffer = framebuffer_base(ram).ok_or("RAM has no room for the framebuffer")?;
    // The tree's size does not depend on the values of its memory map: lay
    // it out with zeros first, then with the addresses.
    let cmdline = if ramdisk.is_empty() {
        cmdline.to_string()
    } else {
        ramdisk_cmdline(cmdline)?
    };
    // The tree names a RAM disk only when the boot has one.
    let names = [
        Some(DEVICE_TREE),
        Some(TRUST_CACHE),
        Some(KERNEL),
        Some(SEP_FIRMWARE),
        (!ramdisk.is_empty()).then_some(RAMDISK),
        Some(BOOT_ARGS),
    ];
    let mut filled = tree.clone();
    let zeros: Vec<(&str, u64, u64)> = names.iter().flatten().map(|name| (*name, 0, 0)).collect();
    set_memory_map(&mut filled, &zeros)?;
    let tree_room = (adt::encode(&filled)?.len() as u64).next_multiple_of(PAGE);

    // The trust cache region: the table, then the static module.
    let trust_cache = if static_trust_cache.is_empty() {
        Vec::new()
    } else {
        trust_cache::region(&[static_trust_cache])?
    };
    // An empty region keeps a page: its first word is the count 0.
    let trust_cache_room = (trust_cache.len() as u64).max(1).next_multiple_of(PAGE);

    let base = kc.base();
    let span = kc.end() - base;
    let tree_at = REGION;
    let trust_cache_at = tree_at + tree_room;
    let image_at = trust_cache_at + trust_cache_room;
    let sep_at = (image_at + span).next_multiple_of(PAGE);
    let ramdisk_at = (sep_at + sep_firmware.len() as u64).next_multiple_of(PAGE);
    let boot_args_at = (ramdisk_at + ramdisk.len() as u64).next_multiple_of(PAGE);
    let top = boot_args_at + PAGE;
    // What the boot stage keeps for the kernel by name is below the panic
    // region and outside `mem_size` (card #2757): the kernel refuses an
    // entry of `pmap-io-ranges` inside the memory it manages (T3,
    // `pmap_data.c`).
    let iboot = IbootMemory::of(ram).ok_or("RAM has no room for the boot stage's regions")?;
    if top > iboot.base {
        return Err(format!(
            "the boot set needs RAM up to {top:#x}, past the boot stage's regions at {:#x}",
            iboot.base
        ));
    }
    let mut memory_map = vec![
        (DEVICE_TREE, tree_at, tree_room),
        (TRUST_CACHE, trust_cache_at, trust_cache.len() as u64),
        (KERNEL, image_at, 0),
        (SEP_FIRMWARE, sep_at, sep_firmware.len() as u64),
    ];
    if !ramdisk.is_empty() {
        memory_map.push((RAMDISK, ramdisk_at, ramdisk.len() as u64));
    }
    memory_map.push((BOOT_ARGS, boot_args_at, PAGE));
    set_memory_map(&mut filled, &memory_map)?;
    let mut tree_bytes = adt::encode(&filled)?;
    if tree_bytes.len() as u64 > tree_room {
        return Err("the device tree grew when its memory map was filled".into());
    }
    tree_bytes.resize(tree_room as usize, 0);
    let tree_size = u32::try_from(tree_room)
        .map_err(|_| format!("the device tree of {tree_room:#x} bytes is too large"))?;

    let phys_base = map::RAM;
    let virt_base = KVA_BASE + slide + (phys_base % BLOCK);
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
        devtree_size: tree_size,
        cmdline,
        boot_flags: 0,
        mem_size_actual: ram,
    };
    let mut loads = vec![(tree_at, tree_bytes)];
    if !trust_cache.is_empty() {
        loads.push((trust_cache_at, trust_cache));
    }
    for segment in &kc.segments {
        if !segment.bytes.is_empty() {
            loads.push((image_at + (segment.vmaddr - base), segment.bytes.clone()));
        }
    }
    if !sep_firmware.is_empty() {
        loads.push((sep_at, sep_firmware.to_vec()));
    }
    if !ramdisk.is_empty() {
        loads.push((ramdisk_at, ramdisk.to_vec()));
    }
    // The kernel's layout, not m1n1's: the command line at +108 (MC6y).
    loads.push((boot_args_at, args.encode_for_kernel()?));
    loads.extend(iboot.loads(ram));
    Ok(Stage {
        loads,
        entry: image_at + (kc.entry - base),
        boot_args: boot_args_at,
        args,
        memory_map,
    })
}

/// The regions of the guest trace (card MC6b): each segment of the
/// kernel collection `kc` at the virtual address that `stage` gives it, by
/// the segment's name, so that a trace names its addresses as offsets that
/// do not move with the slide.
pub fn trace_regions(kc: &macho::Image, stage: &Stage) -> Vec<vmlab_hv_tcg_aarch64::trace::Region> {
    let Some(&(_, image_at, _)) = stage.memory_map.iter().find(|(name, ..)| *name == KERNEL) else {
        return Vec::new();
    };
    let base = kc.base();
    let virtual_of = |vmaddr: u64| {
        stage
            .args
            .virt_base
            .wrapping_add(image_at + (vmaddr - base) - stage.args.phys_base)
    };
    kc.segments
        .iter()
        .filter(|segment| segment.vmsize > 0)
        .map(|segment| {
            let start = virtual_of(segment.vmaddr);
            vmlab_hv_tcg_aarch64::trace::Region {
                name: segment.name.clone(),
                start,
                end: start.wrapping_add(segment.vmsize),
            }
        })
        .collect()
}

/// A slide from the host's random source: a multiple of [`BLOCK`] below
/// [`SLIDES`] of them. Without a random source the slide is 0, with a
/// warning.
pub fn random_slide() -> u64 {
    let mut bytes = [0u8; 8];
    // SAFETY: `bytes` is a writable buffer of its length.
    let read = unsafe { libc::getrandom(bytes.as_mut_ptr().cast(), bytes.len(), 0) };
    if read != bytes.len() as isize {
        log::warn!("apple: getrandom failed: the kernel collection boots with the slide 0");
        return 0;
    }
    (u64::from_le_bytes(bytes) % SLIDES) * BLOCK
}

/// LE3: SPRR and GXF on in the first CPU at the entry, as the m1n1
/// hypervisor sets them before it enters a kernel collection (T2), and as
/// the design infers of iBoot (MU2).
pub fn entry_state(state: &mut State) {
    state.gxf.sprr_config = gxf::config::EN;
    state.gxf.gxf_config = gxf::GXF_EN;
    // The context of a block names both.
    state.refresh();
}

#[cfg(test)]
mod tests;
