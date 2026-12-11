//! The body of the fuzz target `apple_agx_texture` (card GZ10, GR8): the
//! texture, sampler and border descriptors (`texture.rs`), the layout of
//! the image a texture names and its conversion both ways (`miptree.rs`),
//! the ETC2 and EAC decoder (`etc.rs`), the ASTC LDR decoder (`astc.rs`),
//! and the sparse page table of
//! GZ27 (`sparse.rs`), on a guest's bytes.
//! `fuzz/fuzz_targets/apple_agx_texture.rs` compiles the files by their
//! paths and calls [`one`]. The tests of `texture_tests.rs` run it over a
//! seeded mutator of a descriptor in the form of Mesa's, so the merge bar
//! fuzzes the readers too, with no wall-clock limit.

use super::astc::Astc;
use super::etc::Etc;
use super::sparse;
use super::texture;

/// The most guest bytes a run converts: past it the layout is still
/// computed, but no buffer is made, so a run stays short.
pub const MAX_CONVERT: u64 = 1 << 20;

/// Run one input: the input as a texture descriptor, and, when it is one,
/// its miptree, converted from the input's bytes after the descriptor to
/// the host form and back, decoded when its format is ETC2, EAC or ASTC;
/// the input as a sampler and a border; and the input as blocks of each
/// ETC2 and EAC format and of three ASTC footprints. It must neither panic
/// nor hang. The texture, when the descriptor is one.
pub fn one(data: &[u8]) -> Option<texture::Texture> {
    let _ = texture::decode_sampler(data);
    let _ = texture::decode_border(data);
    for etc in [
        Etc::Rgb8,
        Etc::Rgb8A1,
        Etc::Rgba8,
        Etc::R11 { signed: true },
        Etc::Rg11 { signed: false },
    ] {
        let mut out = [0u8; 64];
        for block in data.chunks_exact(etc.block_bytes()).take(64) {
            etc.decode_block(block, &mut out);
        }
    }
    for (n, srgb) in [(0, false), (7, true), (13, false)] {
        let astc = Astc::of(0x60 + n, srgb).unwrap();
        let mut out = [0u8; 144 * 8];
        for block in data.as_chunks::<16>().0.iter().take(64) {
            astc.decode_block(block, &mut out);
        }
    }
    let t = texture::decode_texture(data).ok()?;
    let Ok(tree) = t.miptree() else {
        return Some(t);
    };
    assert!(tree.size <= super::miptree::MAX_IMAGE_BYTES);
    if tree.size <= MAX_CONVERT && tree.host_size() <= MAX_CONVERT {
        let mut guest: Vec<u8> = data
            .iter()
            .cycle()
            .take(tree.size as usize)
            .copied()
            .collect();
        let host = tree.to_host(&guest);
        tree.to_guest(&host, &mut guest);
        assert_eq!(tree.to_host(&guest), host);
        if let Some(etc) = Etc::of(t.channels, t.kind) {
            let _ = super::etc::decode_host(&tree, etc, &host);
        }
        if let Some(astc) = Astc::of(t.channels, t.srgb) {
            let _ = super::astc::decode_host(&tree, astc, &host);
        }
        if let Some(m) = &tree.metadata {
            let mut meta = vec![0u8; m.size as usize];
            tree.mark_uncompressed(&mut meta);
        }
    }
    sparse_table(data, &tree);
    Some(t)
}

/// The image of `tree` as a sparse texture (GZ27): the input's bytes read
/// as its page table, then a table of valid entries whose enable bits are
/// the input's, assembled and its residency made. Every texture's layout
/// is tried, sparse mode or not, so the mutator need not hit `Mode` 3.
fn sparse_table(data: &[u8], tree: &super::miptree::Miptree) {
    let Ok(table) = sparse::Table::new(tree) else {
        return;
    };
    assert!(table.bytes() <= sparse::MAX_TABLE_BYTES);
    if table.bytes() > MAX_CONVERT || tree.size > MAX_CONVERT || data.is_empty() {
        return;
    }
    let raw: Vec<u8> = data
        .iter()
        .cycle()
        .take(table.bytes() as usize)
        .copied()
        .collect();
    let _ = sparse::Pages::read(table, &raw);
    let mut made = vec![0u8; table.bytes() as usize];
    let mut n = 0usize;
    for z in 0..table.layers {
        for p in 0..table.pages_per_layer {
            let on = data[n % data.len()] & 1 == 1;
            n += 1;
            let at = table.entry(z, p) as usize;
            let entry = sparse::encode_entry(on.then_some(n as u64 * super::miptree::PAGE));
            made[at..at + 4].copy_from_slice(&entry);
        }
    }
    let pages = sparse::Pages::read(table, &made).expect("entries of Mesa's form");
    let guest = pages
        .assemble(tree, |va, into| {
            for (i, b) in into.iter_mut().enumerate() {
                *b = data[(va as usize + i) % data.len()];
            }
            Ok(())
        })
        .expect("a reader that does not fail");
    assert_eq!(guest.len() as u64, tree.size);
    let residency = pages.residency(tree);
    assert_eq!(residency.levels.len(), tree.levels.len());
}
