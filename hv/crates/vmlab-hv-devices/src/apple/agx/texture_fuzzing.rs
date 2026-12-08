//! The body of the fuzz target `apple_agx_texture` (card GZ10, GR8): the
//! texture, sampler and border descriptors (`texture.rs`), the layout of
//! the image a texture names and its conversion both ways (`miptree.rs`),
//! and the ETC2 and EAC decoder (`etc.rs`), on a guest's bytes.
//! `fuzz/fuzz_targets/apple_agx_texture.rs` compiles the files by their
//! paths and calls [`one`]. The tests of `texture_tests.rs` run it over a
//! seeded mutator of a descriptor in the form of Mesa's, so the merge bar
//! fuzzes the readers too, with no wall-clock limit.

use super::etc::Etc;
use super::texture;

/// The most guest bytes a run converts: past it the layout is still
/// computed, but no buffer is made, so a run stays short.
pub const MAX_CONVERT: u64 = 1 << 20;

/// Run one input: the input as a texture descriptor, and, when it is one,
/// its miptree, converted from the input's bytes after the descriptor to
/// the host form and back, decoded when its format is ETC2 or EAC; the
/// input as a sampler and a border; and the input as blocks of each ETC2
/// and EAC format. It must neither panic nor hang. The texture, when the
/// descriptor is one.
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
        if let Some(m) = &tree.metadata {
            let mut meta = vec![0u8; m.size as usize];
            tree.mark_uncompressed(&mut meta);
        }
    }
    Some(t)
}
