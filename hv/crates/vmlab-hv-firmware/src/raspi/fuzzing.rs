//! The body of the fuzz target `raspi_stage` (RC3 review F3, card #1525).
//!
//! The guest can rewrite `config.txt`, `cmdline.txt`, the kernel, the
//! device tree and the overlays on its SD card and then reset, so the
//! firmware stage parses hostile input in the host process at each reset
//! (RF9). [`one`] runs one input through the stage, and must neither panic
//! nor hang on any input. `fuzz/fuzz_targets/raspi_stage.rs` compiles this
//! module by its path and calls [`one`]; the tests below run it for a fixed
//! number of iterations over a seeded mutator, so the merge bar fuzzes the
//! stage too, with no wall-clock limit.
//!
//! The first byte of an input chooses what it is ([`Mode`], its low three
//! bits) and the board (the next two bits); the rest is the body:
//!
//! - [`Mode::Tree`]: a flattened device tree, parsed and written back; a
//!   tree that parses must read back the same.
//! - [`Mode::Config`]: a `config.txt`, each `include` reading the body
//!   again, its `dtoverlay` and `dtparam` lines applied to the board's tree.
//! - [`Mode::Overlay`]: an overlay, its parameters applied and then merged
//!   into the board's tree.
//! - [`Mode::Kernel`]: a kernel file, unpacked and its header read.
//! - [`Mode::Disk`]: a whole SD card image, through the partition table and
//!   the FAT reader to the stage.
//! - [`Mode::Stage`]: the files of a boot partition, separated by [`SEP`]
//!   (`config.txt`, `cmdline.txt`, the kernel, the tree, an overlay, the
//!   initial RAM disk), written to a FAT16 image that the stage then reads:
//!   this reaches the arithmetic of the layout through a valid FAT.

use vmlab_disk::DiskImage;

use super::config;
use super::overlay;
use super::testing::{FatKind, Table, build, disable_bt_overlay, dwc2_overlay, pi4_tree, pi5_tree};
use super::tree::Tree;
use super::{Board, Log, Model, Prepared, kernel_image, prepare};

/// The separator of the files of a [`Mode::Stage`] input.
pub const SEP: &[u8] = b"\n--vmlab-part--\n";

/// What an input is, from the low three bits of its first byte (modulo 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Tree,
    Config,
    Overlay,
    Kernel,
    Disk,
    Stage,
}

impl Mode {
    pub const ALL: [Mode; 6] = [
        Mode::Tree,
        Mode::Config,
        Mode::Overlay,
        Mode::Kernel,
        Mode::Disk,
        Mode::Stage,
    ];

    fn of(byte: u8) -> Mode {
        Mode::ALL[usize::from(byte & 7) % Mode::ALL.len()]
    }

    /// The first byte of an input of this mode on the board `board` (0 to 3).
    pub fn byte(self, board: u8) -> u8 {
        Mode::ALL.iter().position(|m| *m == self).unwrap() as u8 | ((board & 3) << 3)
    }
}

/// An input: its mode byte, then its body.
pub fn input(mode: Mode, board: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![mode.byte(board)];
    out.extend_from_slice(body);
    out
}

/// A [`Mode::Stage`] body from its files, in the order of [`SEP`]'s list.
pub fn stage_body(parts: &[&[u8]]) -> Vec<u8> {
    parts.join(SEP)
}

/// The four boards an input can choose: a Pi 4B of 1 GiB and of 8 GiB, a
/// Pi 5 of 4 GiB and a Zero 2 W of 512 MiB.
pub fn board(choice: u8) -> Board {
    let (model, memory_mib, vcpus) = match choice & 3 {
        0 => (Model::Pi4b, 1024, 4),
        1 => (Model::Pi4b, 8192, 2),
        2 => (Model::Pi5, 4096, 4),
        _ => (Model::Zero2w, 512, 4),
    };
    let ram = if model.is_b3() {
        vec![(0, memory_mib << 20)]
    } else {
        let low = (memory_mib << 20).min(0xfc00_0000);
        let mut ram = vec![(0, low)];
        if memory_mib << 20 > low {
            ram.push((0x1_0000_0000, (memory_mib << 20) - low));
        }
        ram
    };
    Board {
        model,
        memory_mib,
        vcpus,
        revision: 0x00c0_3115,
        serial: 0x1000_0000_0000_0001,
        mac: [0x02, 0, 0, 0, 0, 1],
        ram,
        seed: [7; 72],
    }
}

/// The tree a board boots without a tree of the input's.
fn default_tree(board: &Board) -> Vec<u8> {
    if board.model.is_b3() {
        pi5_tree()
    } else {
        pi4_tree()
    }
}

/// A disk image held in memory, read only.
pub struct MemDisk(pub Vec<u8>);

fn unsupported<T>() -> vmlab_disk::Result<T> {
    Err(vmlab_disk::Error::Unsupported(
        "a fuzz input is read only".into(),
    ))
}

impl DiskImage for MemDisk {
    fn size(&self) -> u64 {
        self.0.len() as u64
    }
    fn read_only(&self) -> bool {
        true
    }
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> vmlab_disk::Result<()> {
        let bytes = usize::try_from(offset)
            .ok()
            .and_then(|start| self.0.get(start..start.checked_add(buf.len())?))
            .ok_or_else(|| vmlab_disk::Error::Unsupported("a read past the image".into()))?;
        buf.copy_from_slice(bytes);
        Ok(())
    }
    fn write_at(&mut self, _: u64, _: &[u8]) -> vmlab_disk::Result<()> {
        unsupported()
    }
    fn flush(&mut self) -> vmlab_disk::Result<()> {
        Ok(())
    }
    fn discard(&mut self, _: u64, _: u64) -> vmlab_disk::Result<()> {
        Ok(())
    }
    fn snapshots(&self) -> vmlab_disk::Result<Vec<vmlab_disk::SnapshotInfo>> {
        Ok(Vec::new())
    }
    fn snapshot_create(&mut self, _: &str, _: u64, _: u64) -> vmlab_disk::Result<()> {
        unsupported()
    }
    fn snapshot_apply(&mut self, _: &str) -> vmlab_disk::Result<vmlab_disk::SnapshotInfo> {
        unsupported()
    }
    fn snapshot_delete(&mut self, _: &str) -> vmlab_disk::Result<()> {
        unsupported()
    }
    fn write_vmstate(&mut self, _: u64, _: &[u8]) -> vmlab_disk::Result<()> {
        unsupported()
    }
    fn read_vmstate(&mut self, _: u64, _: &mut [u8]) -> vmlab_disk::Result<()> {
        unsupported()
    }
}

/// Run one input through the stage. Panics only where the stage breaks a
/// property that holds on every input.
pub fn one(data: &[u8]) {
    let Some((&first, body)) = data.split_first() else {
        return;
    };
    let board = board(first >> 3);
    match Mode::of(first) {
        Mode::Tree => tree(body),
        Mode::Config => config_text(body, &board),
        Mode::Overlay => overlay_blob(body, &board),
        Mode::Kernel => {
            let _ = kernel_image(body.to_vec(), "kernel8.img");
        }
        Mode::Disk => disk(body, &board),
        Mode::Stage => {
            let _ = stage(body, &board);
        }
    }
}

/// A tree that parses writes a blob that reads back as the same tree.
fn tree(body: &[u8]) {
    if let Ok(tree) = Tree::parse(body) {
        let again = Tree::parse(&tree.to_blob()).expect("a written tree parses");
        assert_eq!(again, tree, "a tree reads back as it was written");
    }
}

/// The files an overlay or an include can name: the two overlays of the
/// images, else the body itself.
fn reader(body: &[u8]) -> impl FnMut(&str) -> Option<Vec<u8>> + '_ {
    move |name: &str| {
        if name.ends_with("disable-bt.dtbo") {
            Some(disable_bt_overlay())
        } else if name.ends_with("dwc2.dtbo") {
            Some(dwc2_overlay())
        } else if name.ends_with("overlay_map.dtb") {
            None
        } else {
            Some(body.to_vec())
        }
    }
}

fn config_text(body: &[u8], board: &Board) {
    let text = String::from_utf8_lossy(body);
    let mut log = Log::default();
    let mut include = |_: &str| Some(text.to_string());
    let config = config::parse(&text, board, &mut include, &mut log);
    let _ = config.number("total_mem");
    let mut tree = Tree::parse(&default_tree(board)).expect("the board's tree parses");
    overlay::apply_all(
        &mut tree,
        &config.overlays,
        "overlays/",
        &mut reader(body),
        &mut log,
    );
    written_tree_parses(&tree);
}

fn overlay_blob(body: &[u8], board: &Board) {
    let Ok(mut overlay) = Tree::parse(body) else {
        return;
    };
    let params: Vec<String> = overlay
        .node("/__overrides__")
        .map(|o| o.properties.iter().map(|(n, _)| n.clone()).collect())
        .unwrap_or_default();
    for name in params.iter().take(64) {
        for value in [
            None,
            Some("off"),
            Some("0xffffffff"),
            Some("18446744073709551615"),
        ] {
            let _ = overlay::apply_param(&mut overlay, name, value);
        }
    }
    let mut base = Tree::parse(&default_tree(board)).expect("the board's tree parses");
    let before = base.clone();
    match overlay::apply_overlay(&mut base, overlay) {
        Ok(_) => written_tree_parses(&base),
        Err(_) => assert_eq!(base, before, "a refused overlay leaves the tree unchanged"),
    }
}

/// The trees the stage edits stay within what a parse accepts.
fn written_tree_parses(tree: &Tree) {
    if let Err(e) = Tree::parse(&tree.to_blob()) {
        panic!("an edited tree does not parse again: {e}");
    }
}

fn disk(body: &[u8], board: &Board) {
    let mut image = MemDisk(body.to_vec());
    if let Ok(mut fat) = super::fat::Fat::open(&mut image)
        && let Ok(entries) = fat.list("/")
    {
        for entry in entries.iter().take(16) {
            let _ = fat.read_file(&entry.name, 1 << 20);
        }
    }
    if let Ok(prepared) = prepare(&mut image, board) {
        laid_out(&prepared);
    }
}

/// Run the stage over the files of a [`Mode::Stage`] body.
pub fn stage(body: &[u8], board: &Board) -> Result<Prepared, super::Error> {
    let mut parts = split(body).into_iter();
    let mut next = || parts.next().unwrap_or_default();
    let (config, cmdline, kernel, dtb, extra, initramfs) =
        (next(), next(), next(), next(), next(), next());
    let kernel = if kernel.is_empty() {
        let mut image = vec![0u8; 128];
        image[16..24].copy_from_slice(&0x20_0000u64.to_le_bytes());
        image[0x38..0x3c].copy_from_slice(b"ARM\x64");
        image
    } else {
        kernel.to_vec()
    };
    let dtb = if dtb.is_empty() {
        default_tree(board)
    } else {
        dtb.to_vec()
    };
    let bt = disable_bt_overlay();
    let dwc2 = dwc2_overlay();
    let mut files: Vec<(&str, &[u8])> = vec![
        ("config.txt", config),
        ("cmdline.txt", cmdline),
        ("bt.txt", config),
        ("overlays/disable-bt.dtbo", &bt),
        ("overlays/dwc2.dtbo", &dwc2),
        ("overlays/fuzz.dtbo", extra),
        ("initramfs8", initramfs),
        (board.model.tree(), &dtb),
    ];
    for name in board.model.kernels() {
        files.push((name, &kernel));
    }
    let mut image = MemDisk(build(&files, FatKind::Fat16, Table::Mbr));
    let prepared = prepare(&mut image, board)?;
    laid_out(&prepared);
    Ok(prepared)
}

fn split(body: &[u8]) -> Vec<&[u8]> {
    let mut parts = Vec::new();
    let mut rest = body;
    while let Some(at) = rest.windows(SEP.len()).position(|w| w == SEP) {
        parts.push(&rest[..at]);
        rest = &rest[at + SEP.len()..];
    }
    parts.push(rest);
    parts
}

/// What a stage that succeeds hands the machine: every image inside the
/// ARM's memory, the tree last and parsable.
fn laid_out(prepared: &Prepared) {
    let arm_end = u64::from(prepared.arm_memory.1);
    for (at, bytes) in &prepared.loads {
        let end = at.checked_add(bytes.len() as u64);
        assert!(
            end.is_some_and(|end| end <= arm_end),
            "a load at {at:#x} of {} bytes is past the ARM's memory at {arm_end:#x}",
            bytes.len()
        );
    }
    let (at, blob) = prepared.loads.last().expect("the tree is loaded");
    assert_eq!(*at, prepared.dtb, "the tree is the last load");
    if let Err(e) = Tree::parse(blob) {
        panic!("the loaded tree does not parse: {e}");
    }
}

#[cfg(test)]
mod tests;
