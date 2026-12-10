//! The sparse page table reader of GZ27 (`sparse.rs`, GD20).
//!
//! The entry offsets are pinned by hand from the rule of
//! `ail_page_to_sparse_index_el` (`layout/layout.h`, read for facts under
//! D3), and the tables are written the way `hk_flush_bind` writes them: one
//! entry for each 16K page of a bind, so a standard 64K block of Vulkan is
//! four entries.

use super::miptree::{Element, Miptree, PAGE, Shape, Tiling};
use super::sparse::{
    ENTRY_BYTES, FOLIO_BYTES, MAX_TABLE_BYTES, Pages, Table, decode_entry, encode_entry,
};
use super::texture::{Dimension, Texture, decode_texture, encode_texture};

fn shape(tiling: Tiling, width: u32, height: u32, layers: u32) -> Shape {
    Shape {
        tiling,
        element: Element::pixel(4),
        width,
        height,
        layers,
        mipmapped: false,
        mipmapped_z: false,
        min_levels: 0,
        stride_levels: 0,
        linear_stride: if tiling == Tiling::Linear {
            width * 4
        } else {
            0
        },
        linear_layer_stride: 0,
        page_aligned_layers: layers > 1,
        compressed: false,
        samples: 1,
    }
}

/// Bind `count` pages from page `first` of layer `layer` at `va` on, as
/// `hk_flush_bind` does: the entry of each page enabled, `Unknown` with it.
fn bind(table: &Table, bytes: &mut [u8], layer: u32, first: u64, count: u64, va: Option<u64>) {
    for n in 0..count {
        let at = table.entry(layer, first + n) as usize;
        let entry = encode_entry(va.map(|v| v + n * PAGE));
        bytes[at..at + ENTRY_BYTES as usize].copy_from_slice(&entry);
    }
}

/// A guest whose byte at GPU address `va` is a hash of `va`, never zero.
fn byte_at(va: u64) -> u8 {
    ((va / 7) as u8) | 1
}

#[test]
fn the_entry_of_a_page_is_in_the_folio_of_its_layer() {
    // A layer of 6 MiB takes two folios; an array of three layers.
    let tree = Miptree::new(shape(Tiling::Gpu, 2048, 768, 3)).unwrap();
    assert_eq!(tree.layer_stride, 6 << 20);
    let t = Table::new(&tree).unwrap();
    assert_eq!(t.layers, 3);
    assert_eq!(t.pages_per_layer, 384);
    assert_eq!(t.folios_per_layer, 2);
    assert_eq!(t.bytes(), 6 * FOLIO_BYTES);
    assert_eq!(FOLIO_BYTES, 2048);
    // Word index ((z * folios + p / 256) * 512) + p % 256, in bytes.
    assert_eq!(t.entry(0, 0), 0);
    assert_eq!(t.entry(0, 255), 255 * 4);
    assert_eq!(t.entry(0, 256), 2048);
    assert_eq!(t.entry(0, 383), 2048 + 127 * 4);
    assert_eq!(t.entry(1, 0), 2 * 2048);
    assert_eq!(t.entry(2, 300), (2 * 2 + 1) * 2048 + 44 * 4);
    // One small layer still takes a whole folio.
    let small = Table::new(&Miptree::new(shape(Tiling::Gpu, 64, 64, 1)).unwrap()).unwrap();
    assert_eq!((small.pages_per_layer, small.folios_per_layer), (1, 1));
    assert_eq!(small.bytes(), FOLIO_BYTES);
}

#[test]
fn an_entry_is_an_enable_bit_and_the_address_of_a_page() {
    assert_eq!(decode_entry(&[0, 0, 0, 0]).unwrap(), None);
    let e = encode_entry(Some(0x15_2345_c000));
    // Address >> 14 in bits 0 to 25, Unknown in bit 30, Enabled in bit 31.
    assert_eq!(
        u32::from_le_bytes(e),
        0xc000_0000 | (0x15_2345_c000u64 >> 14) as u32
    );
    assert_eq!(decode_entry(&e).unwrap(), Some(0x15_2345_c000));
    // Disabled with an address left in it: not resident.
    let stale = (0x15_2345_c000u64 >> 14) as u32;
    assert_eq!(decode_entry(&stale.to_le_bytes()).unwrap(), None);
    // Bits that no field has are refused by name (GD8).
    assert!(decode_entry(&0x0400_0000u32.to_le_bytes()).is_err());
    assert!(decode_entry(&[0, 0, 0]).is_err());
}

/// Half the pages of a 2D image bound, sampled, then the rest: what the seam
/// of `gs3-vk sparse` does, as values. A GPU-tiled image of 4-byte pixels
/// has one page to a 64 by 64 tile, so the top half of 256 by 256 is its
/// first eight pages and the residency follows the tiles exactly.
#[test]
fn half_a_sparse_image_bound_reads_zero_and_not_resident_in_the_rest() {
    let tree = Miptree::new(shape(Tiling::Gpu, 256, 256, 1)).unwrap();
    let table = Table::new(&tree).unwrap();
    assert_eq!(table.pages_per_layer, 16);
    let mut bytes = vec![0u8; table.bytes() as usize];
    // Two 64K blocks of Vulkan: eight entries, the memory at 0x1_0000_0000.
    bind(&table, &mut bytes, 0, 0, 8, Some(0x1_0000_0000));
    let read = |va: u64, into: &mut [u8]| {
        for (i, b) in into.iter_mut().enumerate() {
            *b = byte_at(va + i as u64);
        }
        Ok(())
    };
    let pages = Pages::read(table, &bytes).unwrap();
    assert_eq!(pages.spans(&tree).len(), 8);
    let guest = pages.assemble(&tree, read).unwrap();
    assert_eq!(guest.len() as u64, tree.size);
    for (at, b) in guest.iter().enumerate() {
        let at = at as u64;
        if at < 8 * PAGE {
            assert_eq!(*b, byte_at(0x1_0000_0000 + at), "byte {at:#x}");
        } else {
            assert_eq!(*b, 0, "byte {at:#x}");
        }
    }
    let r = pages.residency(&tree);
    assert_eq!(r.levels.len(), 1);
    assert_eq!((r.levels[0].across, r.levels[0].down), (4, 4));
    for y in [0, 63, 64, 127, 128, 200, 255] {
        for x in [0, 100, 255] {
            assert_eq!(r.code(0, 0, x, y), u8::from(y >= 128), "({x}, {y})");
        }
    }
    assert_eq!(r.code(0, 0, 256, 0), 1);
    assert_eq!(r.code(1, 0, 0, 0), 1);

    // The rest bound, at other memory: every page resident, every byte read.
    bind(&table, &mut bytes, 0, 8, 8, Some(0x2_0000_0000));
    let pages = Pages::read(table, &bytes).unwrap();
    let guest = pages.assemble(&tree, read).unwrap();
    assert_eq!(
        guest[(9 * PAGE + 5) as usize],
        byte_at(0x2_0000_0000 + PAGE + 5)
    );
    assert!(guest.iter().all(|b| *b != 0));
    assert!(pages.residency(&tree).codes.iter().all(|c| *c == 0));

    // Unbound again (the bind of no memory): zero once more.
    bind(&table, &mut bytes, 0, 4, 4, None);
    let pages = Pages::read(table, &bytes).unwrap();
    let guest = pages.assemble(&tree, read).unwrap();
    assert!(
        guest[(4 * PAGE) as usize..(8 * PAGE) as usize]
            .iter()
            .all(|b| *b == 0)
    );
    assert_eq!(pages.residency(&tree).code(0, 0, 0, 64), 1);
}

#[test]
fn each_layer_of_an_array_has_its_own_pages() {
    let tree = Miptree::new(shape(Tiling::Gpu, 128, 128, 2)).unwrap();
    assert_eq!(tree.layer_stride, 4 * PAGE);
    let table = Table::new(&tree).unwrap();
    let mut bytes = vec![0u8; table.bytes() as usize];
    // Layer 1 only, its second page.
    bind(&table, &mut bytes, 1, 1, 1, Some(0x40_0000));
    let pages = Pages::read(table, &bytes).unwrap();
    assert_eq!(pages.page(1, 1), Some(0x40_0000));
    assert_eq!(pages.page(0, 1), None);
    assert_eq!(pages.spans(&tree), vec![(5 * PAGE, 0x40_0000, PAGE)]);
    let r = pages.residency(&tree);
    assert_eq!(r.code(0, 1, 64, 0), 0);
    assert_eq!(r.code(0, 1, 0, 0), 1);
    assert_eq!(r.code(0, 0, 64, 0), 1);
}

#[test]
fn a_mipmapped_sparse_image_has_the_residency_of_each_level() {
    let mut s = shape(Tiling::Gpu, 256, 256, 1);
    s.mipmapped = true;
    let tree = Miptree::new(s).unwrap();
    let table = Table::new(&tree).unwrap();
    let mut bytes = vec![0u8; table.bytes() as usize];
    // Level 0 is pages 0 to 15; level 1 (128 by 128, four tiles) is next.
    assert_eq!(tree.levels[1].offset, 16 * PAGE);
    bind(&table, &mut bytes, 0, 16, 1, Some(0x80_0000));
    let pages = Pages::read(table, &bytes).unwrap();
    let r = pages.residency(&tree);
    assert_eq!(r.levels.len(), tree.levels.len());
    assert_eq!(r.code(0, 0, 0, 0), 1);
    assert_eq!(r.code(1, 0, 0, 0), 0);
    assert_eq!(r.code(1, 0, 64, 0), 1);
}

#[test]
fn the_forms_mesas_vulkan_driver_does_not_write_are_refused_by_name() {
    let linear = Miptree::new(shape(Tiling::Linear, 64, 64, 1)).unwrap();
    assert!(Table::new(&linear).unwrap_err().contains("linear"));
    // Layers that are not whole pages.
    let mut s = shape(Tiling::Gpu, 16, 16, 2);
    s.page_aligned_layers = false;
    let tree = Miptree::new(s).unwrap();
    assert!(Table::new(&tree).unwrap_err().contains("not whole pages"));
    let tree = Miptree::new(shape(Tiling::Gpu, 128, 128, 1)).unwrap();
    let table = Table::new(&tree).unwrap();
    // A short table, and an entry with stray bits.
    assert!(
        Pages::read(table, &[0u8; 16])
            .unwrap_err()
            .contains("takes")
    );
    let mut bytes = vec![0u8; table.bytes() as usize];
    bytes[4..8].copy_from_slice(&encode_entry(Some(0x4000)));
    assert!(Pages::read(table, &bytes).is_ok());
    bytes[8..12].copy_from_slice(&0x2000_0000u32.to_le_bytes());
    assert!(Pages::read(table, &bytes).unwrap_err().contains("page 2"));
}

#[test]
fn a_table_past_its_bound_is_refused_before_it_is_read() {
    // 1,025 one-folio layers.
    let tree = Miptree::new(shape(Tiling::Gpu, 64, 64, 1025)).unwrap();
    let e = Table::new(&tree).unwrap_err();
    assert!(e.contains("GR8"), "{e}");
    let tree = Miptree::new(shape(Tiling::Gpu, 64, 64, 1024)).unwrap();
    assert_eq!(Table::new(&tree).unwrap().bytes(), MAX_TABLE_BYTES);
}

#[test]
fn a_descriptor_in_sparse_mode_names_its_table() {
    let t = Texture {
        dimension: Dimension::D2,
        channels: 0x27,
        kind: 0,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        first_level: 0,
        last_level: 0,
        address: 0x1234_4000,
        acceleration: None,
        sparse: true,
        shape: shape(Tiling::Gpu, 256, 256, 1),
    };
    let bytes = encode_texture(&t);
    assert_eq!(super::cmdbuf::bits(&bytes, 104, 2), 3);
    assert_eq!(decode_texture(&bytes).unwrap(), t);
}

/// GZ27b: the residency block the renderer hands the translator gives,
/// through the translator's lookup, the code of `Residency::code` at every
/// tile of every level and layer of a view, and clamps a texel past a
/// level, a layer past the view and a level past it to the view's own.
#[test]
fn the_residency_block_looks_up_the_code_of_the_tile_a_texel_is_in() {
    use vmlab_hv_agx::translate::{RESIDENCY_WORDS, residency_lookup};
    let mut s = shape(Tiling::Gpu, 512, 256, 2);
    s.mipmapped = true;
    let tree = Miptree::new(s).unwrap();
    let table = Table::new(&tree).unwrap();
    let mut bytes = vec![0u8; table.bytes() as usize];
    // Every third page of layer 0 bound, and the first half of layer 1.
    for p in (0..table.pages_per_layer).step_by(3) {
        bind(&table, &mut bytes, 0, p, 1, Some(0x1_0000_0000 + p * PAGE));
    }
    bind(
        &table,
        &mut bytes,
        1,
        0,
        table.pages_per_layer / 2,
        Some(0x3_0000_0000),
    );
    let pages = Pages::read(table, &bytes).unwrap();
    let r = pages.residency(&tree);
    assert!(r.codes.contains(&0) && r.codes.contains(&1));
    let last = tree.levels.len() as u32 - 1;
    for first in [0, 2] {
        let block = r.block(&tree, first, last).unwrap();
        assert_eq!(block.len(), RESIDENCY_WORDS as usize);
        for l in first..=last {
            let lv = tree.levels[l as usize];
            let (tw, th) = lv.tile;
            for z in 0..2 {
                for y in (0..lv.height).step_by(th.min(lv.height) as usize) {
                    for x in (0..lv.width).step_by(tw.min(lv.width) as usize) {
                        let want = u32::from(r.code(l, z, x, y));
                        // The block's levels count from the view's first.
                        let got = residency_lookup(&block, l - first, z, x, y);
                        assert_eq!(got, want, "view {first}, level {l}, layer {z}, ({x}, {y})");
                        let inner = residency_lookup(&block, l - first, z, x + tw - 1, y + th - 1);
                        let want_inner = u32::from(r.code(
                            l,
                            z,
                            (x + tw - 1).min(lv.width - 1),
                            (y + th - 1).min(lv.height - 1),
                        ));
                        assert_eq!(inner, want_inner, "the far texel of the tile");
                    }
                }
            }
        }
        // Past the level, the layers and the levels: clamped to the view.
        let l0 = tree.levels[first as usize];
        assert_eq!(
            residency_lookup(&block, 0, 9, l0.width + 100, 0),
            u32::from(r.code(first, 1, l0.width - 1, 0))
        );
        assert_eq!(
            residency_lookup(&block, 40, 0, 0, 0),
            u32::from(r.code(last, 0, 0, 0))
        );
    }
    // A view past the image is refused.
    assert!(r.block(&tree, 0, last + 1).is_err());
    // A texture that is not sparse has a zero block: every code resident.
    let zero = vec![0u32; RESIDENCY_WORDS as usize];
    assert_eq!(residency_lookup(&zero, 0, 0, 5, 5), 0);
}
