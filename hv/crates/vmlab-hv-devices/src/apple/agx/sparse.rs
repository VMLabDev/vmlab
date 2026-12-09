//! The sparse page table of a texture with sparse residency (phase asahi
//! GS3, card GZ27 of `hv/docs/plans/phase-asahi/GS1-GPU.md`, GP-m, GD20).
//!
//! A texture descriptor in sparse mode (`Mode` 3) does not name its image.
//! Its address names a **sparse page table** in guest memory, which Mesa's
//! Vulkan driver writes from the CPU at each bind. The table is an array of
//! folios of 2,048 bytes. Each folio maps 256 pages of 16 KiB of one layer:
//! its first half is 256 `Sparse block` entries of 4 bytes, each an enable
//! bit and the GPU address of one page, and its second half is not read
//! (probably counters). A layer takes whole folios, so the entry of page
//! `p` of layer `z` is word `((z * folios_per_layer + p / 256) * 512) +
//! p % 256` from the table. The table works on addresses, not texels: page
//! `p` of a layer is the image's bytes from `p * 16384` of that layer, in
//! the image's own tiling.
//!
//! The model emulates sparse in the copy (GD20): the conversion reads the
//! table, then each enabled page by its own address, and gives zero for a
//! page that is not enabled, which is what strict non-resident reads state.
//! The residency of each tile of each level, one byte each, is a value made
//! from the same table ([`Pages::residency`]). The pages of the table are
//! part of the texture's guest ranges, so a bind, which writes the table,
//! converts the texture again.
//!
//! Sources: GW2, Mesa at `mesa-26.3.1` (the facts are the same at 26.1):
//! `docs/drivers/asahi.rst` ("Sparse page tables"), `layout/layout.h`
//! (`AIL_PAGES_PER_FOLIO`, `AIL_FOLIO_SIZE_EL`,
//! `ail_page_to_sparse_index_el`), `layout/layout.c`
//! (`ail_initialize_sparse_table`: the folios of a layer from its layer
//! stride), `vulkan/hk_queue.c` (`hk_flush_bind`: one entry for each 16K
//! page bound, `Unknown` set with `Enabled`, the address of the bound page)
//! and `vulkan/hk_image_view.c` (the descriptor's address is the entry of
//! the view's first layer, sparse mode only for a level before the mip
//! tail). Read for facts under D3, nothing copied.
//!
//! Bounds (GR8): a table past [`MAX_TABLE_BYTES`] is refused by name before
//! anything is read, and so are the forms the Vulkan driver does not write
//! (a linear image, layers that are not whole pages).

use super::cmdbuf::by_name;
use super::miptree::{Miptree, PAGE, Tiling};

/// The pages one folio maps (`AIL_PAGES_PER_FOLIO`).
pub const PAGES_PER_FOLIO: u64 = 256;
/// The bytes of one entry (`AIL_SPARSE_ELSIZE_B`).
pub const ENTRY_BYTES: u64 = 4;
/// The bytes of one folio: the entries and as many words after them
/// (`AIL_FOLIO_SIZE_B`).
pub const FOLIO_BYTES: u64 = PAGES_PER_FOLIO * 2 * ENTRY_BYTES;
/// The most bytes of a table that the model reads for one texture (GR8):
/// 1,024 folios, which map 4 GiB, past the `MAX_IMAGE_BYTES` of any image
/// in one layer and enough for an array of 1,024 layers of up to 4 MiB.
pub const MAX_TABLE_BYTES: u64 = 1024 * FOLIO_BYTES;

/// The shape of the table of one image, from the view's first layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Table {
    pub layers: u32,
    /// The pages of one layer that hold bytes of the image.
    pub pages_per_layer: u64,
    /// The folios of one layer (`sparse_folios_per_layer`).
    pub folios_per_layer: u64,
}

impl Table {
    /// The table of `tree`, or the reason it is refused.
    pub fn new(tree: &Miptree) -> Result<Table, String> {
        if tree.shape.tiling == Tiling::Linear {
            return Err("a sparse texture that is linear".into());
        }
        let layers = tree.shape.layers;
        // One layer spans its bytes; in an array each layer starts on a
        // page, as Mesa's bind divides the image by its layer stride in
        // pages.
        let span = if layers == 1 {
            tree.size
        } else if !tree.layer_stride.is_multiple_of(PAGE) {
            return Err(format!(
                "a sparse texture of {layers} layers {:#x} bytes apart, not whole pages",
                tree.layer_stride
            ));
        } else {
            tree.layer_stride
        };
        let pages_per_layer = span.div_ceil(PAGE);
        let folios_per_layer = span.div_ceil(PAGE * PAGES_PER_FOLIO).max(1);
        let table = Table {
            layers,
            pages_per_layer,
            folios_per_layer,
        };
        if table.bytes() > MAX_TABLE_BYTES {
            return Err(format!(
                "a sparse page table of {} bytes, past the {MAX_TABLE_BYTES} the model reads (GR8)",
                table.bytes()
            ));
        }
        Ok(table)
    }

    /// The bytes of the table, every layer.
    pub fn bytes(&self) -> u64 {
        self.folios_per_layer * u64::from(self.layers) * FOLIO_BYTES
    }

    /// The offset in the table of the entry of page `page` of layer
    /// `layer` (`ail_page_to_sparse_index_el`, in bytes).
    pub fn entry(&self, layer: u32, page: u64) -> u64 {
        let folio = u64::from(layer) * self.folios_per_layer + page / PAGES_PER_FOLIO;
        (folio * PAGES_PER_FOLIO * 2 + page % PAGES_PER_FOLIO) * ENTRY_BYTES
    }
}

/// The table, read: for each layer and page of the image, the GPU address
/// that the page is bound at, or `None` when it is not enabled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pages {
    pub table: Table,
    /// `layers * pages_per_layer` entries, layer by layer.
    pub pages: Vec<Option<u64>>,
}

/// One `Sparse block`: the address of its page when it is enabled.
pub fn decode_entry(bytes: &[u8]) -> Result<Option<u64>, String> {
    let s = by_name("Sparse block").unpack(bytes)?;
    Ok(s.flag("Enabled").then(|| s.get("Address")))
}

/// A `Sparse block` of the form Mesa's bind writes, for the tests and the
/// scenes that stand in for Mesa.
pub fn encode_entry(address: Option<u64>) -> [u8; 4] {
    let fields: Vec<(&str, u64)> = match address {
        Some(a) => vec![("Address", a), ("Unknown", 1), ("Enabled", 1)],
        None => Vec::new(),
    };
    let packed = by_name("Sparse block").pack(&fields);
    [packed[0], packed[1], packed[2], packed[3]]
}

impl Pages {
    /// Read `bytes`, the table from the descriptor's address
    /// ([`Table::bytes`] of them).
    pub fn read(table: Table, bytes: &[u8]) -> Result<Pages, String> {
        if (bytes.len() as u64) < table.bytes() {
            return Err(format!(
                "a sparse page table of {} bytes where it takes {}",
                bytes.len(),
                table.bytes()
            ));
        }
        let mut pages =
            Vec::with_capacity((u64::from(table.layers) * table.pages_per_layer) as usize);
        for z in 0..table.layers {
            for p in 0..table.pages_per_layer {
                let at = table.entry(z, p) as usize;
                let entry = decode_entry(&bytes[at..at + ENTRY_BYTES as usize])
                    .map_err(|e| format!("layer {z}, page {p}: {e}"))?;
                pages.push(entry);
            }
        }
        Ok(Pages { table, pages })
    }

    /// The address that page `page` of layer `layer` is bound at.
    pub fn page(&self, layer: u32, page: u64) -> Option<u64> {
        if layer >= self.table.layers || page >= self.table.pages_per_layer {
            return None;
        }
        self.pages[(u64::from(layer) * self.table.pages_per_layer + page) as usize]
    }

    /// The pieces of the image's span (`Miptree::size` bytes from the
    /// first layer) that enabled pages give: the offset in the span, the
    /// GPU address it is read from, and the length. In order, each inside
    /// one page.
    pub fn spans(&self, tree: &Miptree) -> Vec<(u64, u64, u64)> {
        let mut out = Vec::new();
        for z in 0..self.table.layers {
            for p in 0..self.table.pages_per_layer {
                let at = u64::from(z) * tree.layer_stride + p * PAGE;
                if at >= tree.size {
                    break;
                }
                if let Some(va) = self.page(z, p) {
                    out.push((at, va, PAGE.min(tree.size - at)));
                }
            }
        }
        out
    }

    /// The image's span with every page that is not enabled zero, the rest
    /// read by `read(address, into)`.
    pub fn assemble(
        &self,
        tree: &Miptree,
        mut read: impl FnMut(u64, &mut [u8]) -> Result<(), String>,
    ) -> Result<Vec<u8>, String> {
        let mut out = vec![0u8; tree.size as usize];
        for (at, va, len) in self.spans(tree) {
            read(va, &mut out[at as usize..(at + len) as usize])
                .map_err(|e| format!("the sparse page at {va:#x}: {e}"))?;
        }
        Ok(out)
    }

    /// Whether every byte of the `len` bytes at `at` of layer `layer` is
    /// on an enabled page.
    fn resident(&self, layer: u32, at: u64, len: u64) -> bool {
        let first = at / PAGE;
        let last = (at + len.max(1) - 1) / PAGE;
        (first..=last).all(|p| self.page(layer, p).is_some())
    }

    /// The residency of each tile of each level and layer of `tree`, in
    /// the order of the host form (level by level, layer by layer, rows of
    /// tiles): 0 for a tile whose bytes are all on enabled pages, 1 for
    /// one that is not (the hardware's residency code, bit 0, is 1 for not
    /// resident). The tiles are the level's (`Level::tile`), whose bytes
    /// are contiguous in both non-linear layouts.
    pub fn residency(&self, tree: &Miptree) -> Residency {
        let bytes = u64::from(tree.shape.element.bytes);
        let mut levels = Vec::with_capacity(tree.levels.len());
        let mut codes = Vec::new();
        for (l, lv) in tree.levels.iter().enumerate() {
            let (tw, th) = lv.tile;
            let across = lv.width_el.div_ceil(tw);
            let down = lv.height_el.div_ceil(th);
            levels.push(ResidencyLevel {
                offset: codes.len() as u64,
                across,
                down,
                tile: lv.tile,
                layers: lv.layers,
            });
            let tile_bytes = u64::from(tw) * u64::from(th) * bytes;
            for z in 0..lv.layers {
                for ty in 0..down {
                    for tx in 0..across {
                        // The offset in layer `z`, whose pages are its
                        // own in the table.
                        let at = tree.offset(l as u32, z, tx * tw, ty * th)
                            - u64::from(z) * tree.layer_stride;
                        codes.push(u8::from(!self.resident(z, at, tile_bytes)));
                    }
                }
            }
        }
        Residency { levels, codes }
    }
}

/// One level of a [`Residency`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResidencyLevel {
    /// The level's first code in [`Residency::codes`].
    pub offset: u64,
    /// Tiles across and down.
    pub across: u32,
    pub down: u32,
    /// The tile, in elements.
    pub tile: (u32, u32),
    pub layers: u32,
}

/// The residency codes of a sparse texture, one byte for each tile of each
/// level and layer: what the sparse form of a sample reads (GD20).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Residency {
    pub levels: Vec<ResidencyLevel>,
    pub codes: Vec<u8>,
}

impl Residency {
    /// The code of the tile that element (`x`, `y`) of layer `layer` of
    /// level `level` is in; 1 (not resident) outside the image.
    pub fn code(&self, level: u32, layer: u32, x: u32, y: u32) -> u8 {
        let Some(lv) = self.levels.get(level as usize) else {
            return 1;
        };
        let (tx, ty) = (x / lv.tile.0, y / lv.tile.1);
        if layer >= lv.layers || tx >= lv.across || ty >= lv.down {
            return 1;
        }
        let i = lv.offset
            + (u64::from(layer) * u64::from(lv.down) + u64::from(ty)) * u64::from(lv.across)
            + u64::from(tx);
        self.codes[i as usize]
    }
}

impl Residency {
    /// The residency block of the translator (GZ27b,
    /// `vmlab_hv_agx::translate::residency_block`) for a view of levels
    /// `first` to `last` of `tree`: those levels' codes, each level's
    /// tiles, tile and size in texels. Refused: a view past the levels,
    /// levels of unequal layers (a 3D image, which has no sparse
    /// residency), and what the block refuses (GR8).
    pub fn block(&self, tree: &Miptree, first: u32, last: u32) -> Result<Vec<u32>, String> {
        let (first, last) = (first as usize, last as usize);
        if first > last || last >= self.levels.len() || last >= tree.levels.len() {
            return Err(format!(
                "the residency of levels {first} to {last} of an image of {}",
                self.levels.len()
            ));
        }
        let el = tree.shape.element;
        let layers = self.levels[first].layers;
        let mut levels = Vec::with_capacity(last - first + 1);
        let mut codes = Vec::new();
        for l in first..=last {
            let r = self.levels[l];
            let lv = tree.levels[l];
            if r.layers != layers {
                return Err(format!(
                    "the residency of levels of {} and {} layers",
                    layers, r.layers
                ));
            }
            levels.push(vmlab_hv_agx::translate::ResidencyLevel {
                across: r.across,
                down: r.down,
                tile: (r.tile.0 * el.width, r.tile.1 * el.height),
                size: (lv.width, lv.height),
            });
            let n = u64::from(r.across) * u64::from(r.down) * u64::from(r.layers);
            let start = r.offset as usize;
            codes.extend_from_slice(&self.codes[start..start + n as usize]);
        }
        vmlab_hv_agx::translate::residency_block(&levels, layers, &codes)
    }
}
