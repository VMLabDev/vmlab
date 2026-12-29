//! The imageblock of a kernel (GZ18c, F4 of `GZ18b-REPORT.md`): a kernel
//! whose `USC Shared` word has the 32x32 imageblock layout, as Mesa's
//! compute blit has (`asahi_blit_compute_shader`). Each thread writes the
//! pixel of the block its coordinate names with `st_tile` and explicit
//! coordinates, the group meets at a barrier, and one thread writes the
//! whole block into an image with `imgwblk` and explicit coordinates, as
//! the end-of-tile program of a render pass writes its tile. The copy
//! kernel of Mesa's Vulkan driver (`build_image_copy_shader`) has the same
//! form into a 2D array, the layer the third coordinate (GZ28).
//!
//! The block is work group memory of the host: an array of four-component
//! texels of the class of the tile format, in rows, of the size that the layout
//! of the kernel's `USC Shared` word names ([`super::Imageblock::size`]). G2401
//! (card #3597), mark TR: a group can be smaller than that. A kernel of 27.3.1
//! has 20 by 20 threads, each of which stores 2 by 2 texels of a block of 32 by
//! 32. The `imgwblk` is a loop over that array, each texel written to the storage
//! image of its PBE slot at the coordinate plus its place in the block. One
//! thread runs the `imgwblk`, but all threads of the group share the loop
//! ([`Tx::write_together`], card #3641). A texel past the extent of the
//! image ([`super::Imageblock::extents`]) is not written: the host's storage
//! image takes no write outside it. A block held as texels, not as the
//! bytes of the tile format, rounds where the image's format rounds, once.

use super::{Class, Imageblock, LEVEL_STATUS_BLOCK, Tx, format_class, vec4};
use crate::isa::{Instr, Kind, Op, Operand, enum_name};
use crate::spirv::{Id, Type, num, op, u32_type};

const SC_WORKGROUP: u32 = 4;
const SCOPE_WORKGROUP: u32 = 2;

/// An `imgwblk` that a thread asks its group to write (card #3641): the
/// variables of the thread and, for each image and block it may name, what is
/// written.
#[derive(Default)]
pub(super) struct Together {
    /// Whether this thread runs the `imgwblk`, which of `writes` it names, and
    /// the numbers of [`Part`].
    asks: Option<(Id, Id, [Id; Part::WORDS])>,
    writes: Vec<BlockWrite>,
}

/// What a write of a block does, but for the numbers that the thread names.
struct BlockWrite {
    var: Id,
    class: Class,
    /// The raw words of the block are floats ([`Tx::raw_floats`]): whether
    /// they are halves.
    raw: Option<bool>,
    slot: u32,
    image: Class,
    target: Target,
    extent: [u32; 2],
    arrayed: bool,
}

/// The numbers that the thread names: the place in the image, the part of the
/// block and its place in the block, each in 32 bits.
#[derive(Clone, Copy)]
struct Part([Id; Part::WORDS]);

impl Part {
    /// x, y and layer in the image, the width and height of the part, and x
    /// and y of its first texel in the block.
    const WORDS: usize = 7;
}

impl Tx<'_> {
    /// The block of tile offset `offset`, made when first named.
    fn block(&mut self, offset: u32, class: Class) -> Result<Id, String> {
        if let Some((var, known)) = self.ks.blocks.get(&offset) {
            if *known != class {
                return Err(format!("the block at tile offset {offset} in two classes"));
            }
            return Ok(*var);
        }
        let texels = self.block_texels()?;
        let var = self
            .m
            .variable(SC_WORKGROUP, &Type::Array(Box::new(vec4(class)), texels));
        self.ks.blocks.insert(offset, (var, class));
        Ok(var)
    }

    /// The texels of a block.
    fn block_texels(&self) -> Result<u32, String> {
        let [_, _, z] = self.bindings.local_size;
        let [x, y] = self.block_size();
        if x == 0 || y == 0 || z != 1 {
            return Err(format!(
                "an imageblock in a group of {x} by {y} by {z}, not one of rows"
            ));
        }
        Ok(x * y)
    }

    /// The width and height of a block.
    fn block_size(&self) -> [u32; 2] {
        self.bindings.imageblock.as_ref().map_or([0; 2], |b| b.size)
    }

    /// The width and height of what `ins`, an `imgwblk`, writes of its block.
    ///
    /// G2401 (card #3597), mark TR: with bit 68 set, the two halves behind the
    /// tile offset hold it, the width from bit 12 and the height from bit 22.
    /// The kernels of 27.3.1 have the size of their block there, or build the
    /// value from the size of a picture. Without that bit, and with a size of
    /// 0, which no kernel has shown, it is the group.
    fn written_size(&mut self, ins: &Instr) -> Result<[Id; 2], String> {
        let [x, y, _] = self.bindings.local_size;
        let group = [x, y].map(|n| self.m.constant_u32(n));
        if !Self::names_its_part(ins) {
            return Ok(group);
        }
        let u = u32_type();
        let half = |n: i64| Operand {
            value: ins.srcs[0].value + n,
            ..ins.srcs[0]
        };
        let low = self.read(&half(1), 0, false).ok_or("the size of a block")?;
        let high = self.read(&half(2), 0, false).ok_or("the size of a block")?;
        let sixteen = self.m.constant_u32(16);
        let high = self.m.emit(op::SHIFT_LEFT_LOGICAL, &u, &[high, sixteen]);
        let named = self.m.emit(op::BITWISE_OR, &u, &[low, high]);
        let (twelve, ten, field) = (
            self.m.constant_u32(12),
            self.m.constant_u32(22),
            self.m.constant_u32(0x3ff),
        );
        let w = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[named, twelve]);
        let w = self.m.emit(op::BITWISE_AND, &u, &[w, field]);
        let h = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[named, ten]);
        let zero = self.m.constant_u32(0);
        let some_w = self.m.emit(op::I_NOT_EQUAL, &Type::Bool, &[w, zero]);
        let some_h = self.m.emit(op::I_NOT_EQUAL, &Type::Bool, &[h, zero]);
        let some = self.m.emit(op::LOGICAL_AND, &Type::Bool, &[some_w, some_h]);
        let block = self.block_size();
        let mut size = [w, h];
        for (n, size) in size.iter_mut().enumerate() {
            let most = self.m.constant_u32(block[n]);
            let past = self.m.emit(op::U_GREATER_THAN, &Type::Bool, &[*size, most]);
            let inside = self.m.emit(op::SELECT, &u, &[past, most, *size]);
            *size = self.m.emit(op::SELECT, &u, &[some, inside, group[n]]);
        }
        Ok(size)
    }

    /// Whether the two halves behind the tile offset of `ins`, an `imgwblk`,
    /// say what part of the block it writes: bit 68 without bit 67 (G2401,
    /// G2833).
    fn names_its_part(ins: &Instr) -> bool {
        ins.bytes.get(8).is_some_and(|b| (b >> 3) & 3 == 0b10)
    }

    /// The tile offset that `ins`, an `imgwblk`, names, or `None` where only the
    /// run knows it, and the place in the block of the first texel that it
    /// writes.
    ///
    /// G2561 (card #3640), mark TR: the part of the block starts at the x in
    /// bits 8 to 17 of the three halves and at the y in bits 18 to 27, in front
    /// of its size (G2401). The kernel of 13.5 for the levels of a texture
    /// keeps each level beside the one before, and computes the place of each
    /// and with it the tile offset below.
    fn block_place(&mut self, ins: &Instr) -> Result<(Option<u32>, [Id; 2]), String> {
        let first = ins.srcs[0];
        if first.kind == Kind::Imm {
            let zero = self.m.constant_u32(0);
            return Ok((Some(first.value as u32), [zero, zero]));
        }
        let known = self.known.get(&(first.value as u16)).copied();
        if !Self::names_its_part(ins) {
            let offset = known.ok_or("a tile offset that is not a known constant")?;
            let zero = self.m.constant_u32(0);
            return Ok((Some(offset.into()), [zero, zero]));
        }
        let offset = known.map(|half| u32::from(half & 0xff));
        let u = u32_type();
        let second = Operand {
            value: first.value + 1,
            ..first
        };
        let low = self.read(&first, 0, false).ok_or("the place in a block")?;
        let high = self.read(&second, 0, false).ok_or("the place in a block")?;
        let [two, eight, below, field] = [2, 8, 0x300, 0x3ff].map(|n| self.m.constant_u32(n));
        let x = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[low, eight]);
        let more = self.m.emit(op::SHIFT_LEFT_LOGICAL, &u, &[high, eight]);
        let more = self.m.emit(op::BITWISE_AND, &u, &[more, below]);
        let x = self.m.emit(op::BITWISE_OR, &u, &[x, more]);
        let y = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[high, two]);
        let y = self.m.emit(op::BITWISE_AND, &u, &[y, field]);
        Ok((offset, [x, y]))
    }

    /// The class of the texels an `st_tile` of `format` puts into a block:
    /// the format's, but signed for an integer format when an image the
    /// kernel writes its block into is signed (GZ28n). Mesa's blit into a
    /// signed image of 8 or 16 bits a channel clamps each value and
    /// truncates it to 16 bits (`asahi_blit_compute_shader`'s `nir_u2u16`),
    /// so the register holds the value's low 16 bits, which the block
    /// widens with their sign, as a fragment program's signed tile does
    /// (GZ28e).
    ///
    /// G622 (card #3097), mark TR: the raw `i16` halves of a kernel whose
    /// images are all of floats are half floats, as those of a render target
    /// are (G45). Metal's compiler stores and writes the block of our own
    /// `kernel_block_*` so, and a real M1 has the floats in the image. G2065
    /// (card #3484), mark TR: so are raw `i32` words 32-bit floats. A kernel of
    /// 27.3.1 stores the 32-bit registers of a sample so, into an image of 16
    /// bits a channel, unorm.
    fn block_class(&self, format: u32, size: u8) -> Class {
        let class = format_class(format);
        if class != Class::Uint {
            return class;
        }
        let Some(block) = &self.bindings.imageblock else {
            return class;
        };
        let mut images = block
            .extents
            .iter()
            .map(|(slot, _)| match self.address_image(*slot) {
                Some(img) => img.format.class(),
                None => self.image_class(*slot).unwrap_or(class),
            })
            .peekable();
        let floats = matches!(
            (enum_name(crate::isa::FORMAT, format), size),
            (Some("i16"), 16) | (Some("i32"), 32)
        );
        if images.peek().is_none() {
            class
        } else if floats && images.clone().all(|c| c == Class::Float) {
            Class::Float
        } else if images.any(|c| c == Class::Sint) {
            Class::Sint
        } else {
            class
        }
    }

    /// `st_tile` with explicit coordinates in a kernel with an imageblock:
    /// the texel of the block at the coordinate, its components in the
    /// mask from the value.
    pub(super) fn st_tile_block(&mut self, ins: &Instr) -> Result<(), String> {
        if self.bindings.imageblock.is_none() {
            return Err("st_tile in a kernel with no imageblock".into());
        }
        if ins.modifier("explicit_coords") != Some(1) {
            return Err("st_tile in a kernel without explicit coordinates".into());
        }
        let value = ins.srcs[0];
        let (ptr, inside, class) = self.block_texel(ins, value.size, [ins.srcs[1], ins.srcs[2]])?;
        let t = vec4(class);
        let mask = ins.modifier("mask").unwrap_or(0);
        // A thread outside the block stores nothing: not the first texel
        // either, which another thread stores (card #3641).
        let merge = self.when(inside);
        let old = self.m.emit(op::LOAD, &t, &[ptr]);
        let new = self.tile_texel(&value, mask, class, old)?;
        self.m.emit_void(op::STORE, &[ptr, new]);
        self.close(merge);
        Ok(())
    }

    /// G624 (card #3097), mark TR: `ld_tile` in a kernel with an imageblock,
    /// at the place that its register names (bit 34, G620): the texel of the
    /// block there. Our own `kernel_block_part` reads so what another thread
    /// of the group stored. A place outside the block, which no thread
    /// stores, reads the first texel (D).
    pub(super) fn ld_tile_block(&mut self, ins: &Instr) -> Result<(), String> {
        if self.bindings.imageblock.is_none() {
            return Err("ld_tile in a kernel with no imageblock".into());
        }
        if ins.immediate("offset").unwrap_or(0) as u32 & super::TILE_PLACE == 0 {
            return Err("ld_tile in a kernel without a place in its block".into());
        }
        if ["x1", "y1"].iter().any(|b| ins.modifier(b) == Some(1)) {
            return Err("ld_tile in a kernel at a place with one added (G86)".into());
        }
        let size = ins.dests[0].size;
        let (ptr, _, class) = self.block_texel(ins, size, [ins.srcs[0], ins.srcs[1]])?;
        let texel = self.m.emit(op::LOAD, &vec4(class), &[ptr]);
        self.loaded_texel(ins, texel, class)
    }

    /// The texel of the block that `ins` names by `coord` and `samples`: its
    /// pointer (of the first texel for a place outside the block), whether
    /// the place is inside, and the class of the block.
    fn block_texel(
        &mut self,
        ins: &Instr,
        size: u8,
        [coord, samples]: [Operand; 2],
    ) -> Result<(Id, Id, Class), String> {
        if coord.kind != Kind::Reg || coord.size != 16 {
            return Err("the coordinate of a block is not in 16-bit registers".into());
        }
        // The block holds one sample: a mask naming sample 0.
        if samples.kind != Kind::Imm || samples.value & 1 == 0 {
            return Err("a block for no sample or a computed one".into());
        }
        // A sample holds at most 64 bytes (`MAX_BYTES_PER_SAMPLE` of Mesa's
        // `agx_tilebuffer.c`), so the 64 is no place in one. It is bit 34, which
        // says that a register names the pixel (G100, G524 of card #3046, R1 of
        // card #2944), mark TR. The kernel of G2561 (card #3640) stores its block
        // without the bit and loads it with the bit.
        let offset = ins.immediate("offset").unwrap_or(0) as u32 & !super::TILE_PLACE;
        let class = self.block_class(ins.modifier("format").unwrap_or(0), size);
        let var = self.block(offset, class)?;
        if ins.op == Op::StTile {
            let format = ins.modifier("format").unwrap_or(0);
            let first = *self.ks.block_formats.entry(offset).or_insert(format);
            if first != format {
                // No format: a block of two is of neither.
                self.ks.block_formats.insert(offset, u32::MAX);
            }
        }
        let u = u32_type();
        let b = Type::Bool;
        // G2561 (card #3640), mark TR: in a group that is a tile, an access with
        // bit 34 clear is at the thread's own pixel and does not read its
        // register, as in a fragment function (G620). The kernel of 13.5 for the
        // levels of a texture stores its first level so, from every thread, and
        // its register holds one place for all of them.
        let named = ins.immediate("offset").unwrap_or(0) as u32 & super::TILE_PLACE != 0;
        let [x, mut y] = if self.bindings.tile_threads && !named {
            [self.kernel_sr(48)?, self.kernel_sr(49)?]
        } else {
            [
                self.read(&coord, 0, false).ok_or("coordinate")?,
                self.read(&coord, 1, false).ok_or("coordinate")?,
            ]
        };
        // G2473 (card #3597), mark TR: a kernel of 27.3.1 with 16 by 16 threads
        // stores the lower half of its block of 16 by 32 so.
        if ins.modifier("y16") == Some(1) {
            let sixteen = self.m.constant_u32(16);
            y = self.m.emit(op::I_ADD, &u, &[y, sixteen]);
        }
        let [w, h] = self.block_size();
        let wc = self.m.constant_u32(w);
        let hc = self.m.constant_u32(h);
        let in_x = self.m.emit(op::U_LESS_THAN, &b, &[x, wc]);
        let in_y = self.m.emit(op::U_LESS_THAN, &b, &[y, hc]);
        let inside = self.m.emit(op::LOGICAL_AND, &b, &[in_x, in_y]);
        let row = self.m.emit(op::I_MUL, &u, &[y, wc]);
        let at = self.m.emit(op::I_ADD, &u, &[row, x]);
        let zero = self.m.constant_u32(0);
        let at = self.m.emit(op::SELECT, &u, &[inside, at, zero]);
        let ptr = self.m.emit(
            op::ACCESS_CHAIN,
            &Type::Pointer(SC_WORKGROUP, Box::new(vec4(class))),
            &[var, at],
        );
        Ok((ptr, inside, class))
    }

    /// `imgwblk` with explicit coordinates in a kernel with an imageblock:
    /// every texel of the block into the image of the PBE slot, at the
    /// coordinate plus its place in the block, inside the image.
    pub(super) fn imgwblk_block(&mut self, ins: &Instr) -> Result<(), String> {
        let Some(block) = self.bindings.imageblock.clone() else {
            return Err("imgwblk in a kernel with no imageblock".into());
        };
        let (heap, texture, lod) = (ins.srcs[1], ins.srcs[2], ins.srcs[4]);
        if heap.kind != Kind::None || texture.kind != Kind::Ts {
            return Err("only a texture state slot".into());
        }
        let slot = texture.value as u32;
        // G2059: the image of each level the write may name, level 0 first.
        let mut slots = vec![slot];
        slots.extend(
            block
                .levels
                .iter()
                .filter(|(s, _)| *s == slot)
                .flat_map(|(_, later)| later),
        );
        // G2054 (card #3484), mark TR: the level is also a 16-bit register. The
        // kernels of the setup window of 27.3.1 load it from memory in their
        // preamble, so only the run knows it: each level the image has is
        // written where the thread names it, and a thread with a level past
        // them sets a word by which the renderer refuses the job.
        let known = match lod.kind {
            Kind::Imm => Some(lod.value as usize),
            Kind::Reg if lod.size == 16 && lod.count == 1 => {
                self.known.get(&(lod.value as u16)).map(|l| (*l).into())
            }
            _ => return Err("a level that is not a 16-bit register".into()),
        };
        let Some(level) = known else {
            let level = self.read(&lod, 0, false).ok_or("the level")?;
            self.check_level(level, slots.len() as u32);
            for (n, slot) in slots.into_iter().enumerate() {
                let n = self.m.constant_u32(n as u32);
                let named = self.m.emit(op::I_EQUAL, &Type::Bool, &[level, n]);
                let merge = self.when(named);
                self.write_block(ins, &block, slot)?;
                self.close(merge);
            }
            return Ok(());
        };
        let slot = *slots
            .get(level)
            .ok_or_else(|| format!("only level 0 to {}, not level {level}", slots.len() - 1))?;
        self.write_block(ins, &block, slot)
    }

    /// The floats whose bits are the words of `texel`, a texel of a block of
    /// integer class `class`: 32-bit ones, or `half` floats in the low 16 bits
    /// (G2392).
    fn raw_floats(&mut self, texel: Id, class: Class, half: bool) -> Id {
        let comps = [0, 1, 2, 3].map(|c| {
            let v = self.m.emit(
                op::COMPOSITE_EXTRACT,
                &super::class_type(class),
                &[texel, c],
            );
            let bits = match class {
                Class::Uint => v,
                _ => self.m.emit(op::BITCAST, &u32_type(), &[v]),
            };
            if half {
                self.unhalf(bits)
            } else {
                self.m.emit(op::BITCAST, &Type::Float, &[bits])
            }
        });
        self.m
            .emit(op::COMPOSITE_CONSTRUCT, &vec4(Class::Float), &comps)
    }

    /// The write of [`Tx::imgwblk_block`] into the image of one level, of
    /// slot `slot`. G2561 (card #3640), mark TR: the kernel of 13.5 for the
    /// levels of a texture keeps two blocks, at the tile offsets 0 and 4, and
    /// computes which one it writes. So each block that the kernel stores is
    /// written where the thread names its offset, and a thread with an offset
    /// of none sets a word by which the renderer refuses the job.
    fn write_block(&mut self, ins: &Instr, block: &Imageblock, slot: u32) -> Result<(), String> {
        let coord = ins.srcs[3];
        if ins.modifier("explicit_coords") != Some(1) {
            return Err("an imgwblk of a kernel without explicit coordinates".into());
        }
        // GZ28: the copy kernel of Mesa's Vulkan driver writes its block
        // into a 2D array always, the layer the third coordinate. G2067
        // (card #3484), mark TR: so does a kernel of 27.3.1 into a 3D image,
        // the slice the third coordinate.
        if !matches!(
            enum_name(crate::isa::DIM, ins.modifier("dim").unwrap_or(0)),
            Some("2d" | "2d_array" | "3d")
        ) {
            return Err(
                "an imgwblk of a kernel into an image other than 2D, a 2D array or 3D".into(),
            );
        }
        if coord.kind != Kind::Reg || coord.size != 32 {
            return Err("the coordinate of a block is not in 32-bit registers".into());
        }
        let (offset, from) = self.block_place(ins)?;
        if let Some(offset) = offset {
            return self.write_block_at(ins, block, slot, offset & !super::TILE_PLACE, from);
        }
        let mut stored: Vec<u32> = self.ks.blocks.keys().copied().collect();
        stored.sort_unstable();
        let (u, b) = (u32_type(), Type::Bool);
        let named = self.read(&ins.srcs[0], 0, false).ok_or("tile offset")?;
        let bits = self.m.constant_u32(0xff & !super::TILE_PLACE);
        let named = self.m.emit(op::BITWISE_AND, &u, &[named, bits]);
        let mut hit = self.m.constant_bool(false);
        for offset in stored {
            let here = self.m.constant_u32(offset);
            let here = self.m.emit(op::I_EQUAL, &b, &[named, here]);
            hit = self.m.emit(op::LOGICAL_OR, &b, &[hit, here]);
            let merge = self.when(here);
            self.write_block_at(ins, block, slot, offset, from)?;
            self.close(merge);
        }
        let missed = self.m.emit(op::LOGICAL_NOT, &b, &[hit]);
        self.set_level_status(missed, LEVEL_STATUS_BLOCK);
        Ok(())
    }

    /// The write of [`Tx::write_block`] of the block at tile offset `offset`,
    /// from the texel at `from` in it.
    fn write_block_at(
        &mut self,
        ins: &Instr,
        block: &Imageblock,
        slot: u32,
        offset: u32,
        [from_x, from_y]: [Id; 2],
    ) -> Result<(), String> {
        let coord = ins.srcs[3];
        // G514 (card #3046), mark TR: the Metal compiler of the guest sets
        // the rounding toward zero in the `imgwblk` of our own kernels, as
        // in their `imgw` (G101).
        let toward_zero = ins.modifier("rtz") == Some(1);
        let arrayed = enum_name(crate::isa::DIM, ins.modifier("dim").unwrap_or(0)) != Some("2d");
        let [width, height] = block
            .extents
            .iter()
            .find(|(s, _)| *s == slot)
            .map(|(_, e)| *e)
            .ok_or_else(|| format!("no extent of the image of ts{slot}"))?;
        // GZ28n: an integer format names the block's bits as they are, which
        // is how Mesa's compiler writes the `imgwblk` of a block that the
        // `st_tile` before it filled as `f16` (`i16`): the block keeps the
        // class its texels were stored in.
        let format = ins.modifier("format").unwrap_or(0);
        let tile_class = match self.ks.blocks.get(&offset) {
            Some((_, stored)) if format_class(format) == Class::Uint => *stored,
            Some(_) => format_class(format),
            // R1 (card #2944): the image would take a block of no value.
            None => {
                return Err(format!(
                    "an imgwblk of the block at tile offset {offset}, where the kernel stores \
                     none: it stores at {:?}",
                    self.ks.blocks.keys().collect::<Vec<_>>()
                ));
            }
        };
        let var = self.block(offset, tile_class)?;
        // GZ28n: the image of a slot the device names by address (a format
        // with no host storage image, GZ16c) is written in guest memory.
        let address = self
            .address_image(slot)
            .map(|img| img.rounded(toward_zero))
            .transpose()?;
        if toward_zero && address.is_none() {
            return Err("rtz into a storage image, whose conversion is the host's (G101)".into());
        }
        let class = match &address {
            Some(img) => img.format.class(),
            None => {
                self.copy_in_by_address()?;
                self.image_class(slot)?
            }
        };
        // G2392 (card #3580), mark TR: a kernel of 27.3.1 writes images of
        // floats and of integers, so its block holds the raw words
        // ([`Tx::block_class`]). They are the floats of a float image, as in a
        // kernel with only such images (G622, G2065).
        let raw = match enum_name(crate::isa::FORMAT, format) {
            _ if class != Class::Float || tile_class == Class::Float => None,
            Some(raw @ ("i16" | "i32")) if self.ks.block_formats.get(&offset) == Some(&format) => {
                Some(raw)
            }
            _ => None,
        };
        if (class == Class::Float) != (tile_class == Class::Float || raw.is_some()) {
            return Err(format!(
                "a block of {tile_class:?} texels into an image of {class:?} ones"
            ));
        }
        let target = match address {
            Some(img) => Target::Address(img),
            None => {
                let shape = Self::storage_shape(ins.modifier("dim").unwrap_or(0))?;
                let (var, t) = self.storage_image(slot, class, shape)?;
                Target::Storage(var, t)
            }
        };
        let x0 = self.read(&coord, 0, false).ok_or("coordinate")?;
        let y0 = self.read(&coord, 1, false).ok_or("coordinate")?;
        let layer = if arrayed {
            self.read(&coord, 2, false).ok_or("layer")?
        } else {
            self.m.constant_u32(0)
        };
        let [across, down] = self.written_size(ins)?;
        let part = Part([x0, y0, layer, across, down, from_x, from_y]);
        let write = BlockWrite {
            var,
            class: tile_class,
            raw: raw.map(|raw| raw == "i16"),
            slot,
            image: class,
            target,
            extent: [width, height],
            arrayed,
        };
        // The thread asks its group to write the block, behind the selection.
        if let Some((asks, which, words)) = self.ks.together.as_ref().and_then(|t| t.asks) {
            let yes = self.m.constant_bool(true);
            self.m.emit_void(op::STORE, &[asks, yes]);
            for (var, word) in words.into_iter().zip(part.0) {
                self.m.emit_void(op::STORE, &[var, word]);
            }
            let together = self.ks.together.as_mut().expect("asked above");
            together.writes.push(write);
            let n = together.writes.len() as u32 - 1;
            let n = self.m.constant_u32(n);
            self.m.emit_void(op::STORE, &[which, n]);
            return Ok(());
        }
        let zero = self.m.constant_u32(0);
        let one = self.m.constant_u32(1);
        self.write_texels(&write, part, zero, one)
    }

    /// Whether the group can write the block of an `imgwblk` together: every
    /// thread reaches the place, so a barrier may be there. That is a kernel whose
    /// threads past the global size only have a flag ([`Tx::kernel_guard`]),
    /// outside its loops.
    pub(super) fn writes_together(&self) -> bool {
        self.stage == super::Stage::Kernel
            && !self.in_preamble
            && self.loops == 0
            && self.ks.active.is_some()
            && self.ks.resume.is_none()
            && self.group_threads() > 1
    }

    fn group_threads(&self) -> u32 {
        self.bindings.local_size.iter().product()
    }

    /// `imgwblk` in a kernel, whose block all threads of the group write (card
    /// #3641). `run` translates the instruction under the selection of the
    /// threads that run it.
    ///
    /// The kernels run it in one thread, which wrote up to 1024 texels one after
    /// the other while the rest of its group waited: 9 of 10 parts of the time
    /// of such a kernel on the host. That thread now puts the place and the size
    /// into memory of the group, and each thread writes the texels of its own
    /// number. When not exactly one thread runs the instruction, each that does
    /// writes its block alone, as before.
    pub(super) fn write_together<E>(
        &mut self,
        run: impl FnOnce(&mut Self) -> Result<(), E>,
        bad: impl FnOnce(String) -> E,
    ) -> Result<(), E> {
        let (u, b) = (u32_type(), Type::Bool);
        let private = |tx: &mut Self, t: &Type| tx.m.variable(num::SC_PRIVATE, t);
        let asks = private(self, &b);
        let which = private(self, &u);
        let words: [Id; Part::WORDS] = std::array::from_fn(|_| private(self, &u));
        let zero = self.m.constant_u32(0);
        let one = self.m.constant_u32(1);
        let no = self.m.constant_bool(false);
        self.m.emit_void(op::STORE, &[asks, no]);
        self.m.emit_void(op::STORE, &[which, zero]);
        for var in words {
            self.m.emit_void(op::STORE, &[var, zero]);
        }
        self.ks.together = Some(Together {
            asks: Some((asks, which, words)),
            writes: Vec::new(),
        });
        let ran = run(self);
        let writes = self.ks.together.take().map_or(Vec::new(), |t| t.writes);
        ran?;
        self.write_asked(&writes, (asks, which, words), (zero, one))
            .map_err(bad)
    }

    /// The writes that [`Tx::write_together`] found, in every thread.
    fn write_asked(
        &mut self,
        writes: &[BlockWrite],
        (asks, which, words): (Id, Id, [Id; Part::WORDS]),
        (zero, one): (Id, Id),
    ) -> Result<(), String> {
        let (u, b) = (u32_type(), Type::Bool);
        let shared = |tx: &mut Self| tx.m.variable(SC_WORKGROUP, &u);
        let count = shared(self);
        let shared_which = shared(self);
        let shared_words: [Id; Part::WORDS] = std::array::from_fn(|_| shared(self));
        let index = self.host_index();
        // The memory of the group starts undefined.
        let first = self.m.emit(op::I_EQUAL, &b, &[index, zero]);
        let merge = self.when(first);
        self.m.emit_void(op::STORE, &[count, zero]);
        self.close(merge);
        self.barrier()?;
        // A thread past the global size is no thread.
        let active = self.ks.active.expect("a kernel with a barrier has it");
        let active_now = self.m.emit(op::LOAD, &b, &[active]);
        let asked = self.m.emit(op::LOAD, &b, &[asks]);
        let mine = self.m.emit(op::LOGICAL_AND, &b, &[asked, active_now]);
        let own_which = self.m.emit(op::LOAD, &u, &[which]);
        let own: Vec<Id> = words
            .iter()
            .map(|var| self.m.emit(op::LOAD, &u, &[*var]))
            .collect();
        let merge = self.when(mine);
        let scope = self.m.constant_u32(SCOPE_WORKGROUP);
        let had = self.m.emit(
            super::memory::OP_ATOMIC_I_ADD,
            &u,
            &[count, scope, zero, one],
        );
        let first = self.m.emit(op::I_EQUAL, &b, &[had, zero]);
        let tells = self.when(first);
        self.m.emit_void(op::STORE, &[shared_which, own_which]);
        for (var, word) in shared_words.iter().zip(&own) {
            self.m.emit_void(op::STORE, &[*var, *word]);
        }
        self.close(tells);
        self.close(merge);
        self.barrier()?;
        let count = self.m.emit(op::LOAD, &u, &[count]);
        let single = self.m.emit(op::I_EQUAL, &b, &[count, one]);
        let pick = |tx: &mut Self, var: Id, own: Id| {
            let told = tx.m.emit(op::LOAD, &u, &[var]);
            tx.m.emit(op::SELECT, &u, &[single, told, own])
        };
        let which = pick(self, shared_which, own_which);
        let part = Part(std::array::from_fn(|n| pick(self, shared_words[n], own[n])));
        let threads = self.m.constant_u32(self.group_threads());
        let from = self.m.emit(op::SELECT, &u, &[single, index, zero]);
        let step = self.m.emit(op::SELECT, &u, &[single, threads, one]);
        let runs = self.m.emit(op::LOGICAL_OR, &b, &[single, mine]);
        // A thread past the global size writes its texels too, which are those
        // of a thread that is not.
        let guard = self.ks.active.take();
        let mut done = Ok(());
        for (n, write) in writes.iter().enumerate() {
            let n = self.m.constant_u32(n as u32);
            let named = self.m.emit(op::I_EQUAL, &b, &[which, n]);
            let named = self.m.emit(op::LOGICAL_AND, &b, &[named, runs]);
            let merge = self.when(named);
            done = done.and_then(|()| self.write_texels(write, part, from, step));
            self.close(merge);
        }
        self.ks.active = guard;
        // What the thread stores into its block next is not what is written, and
        // what it reads of the image next is.
        self.barrier_of_images()?;
        done
    }

    /// The texels `from`, `from + step` and so on of a part of a block into an
    /// image, inside the image.
    fn write_texels(
        &mut self,
        write: &BlockWrite,
        Part([x0, y0, layer, across, down, from_x, from_y]): Part,
        from: Id,
        step: Id,
    ) -> Result<(), String> {
        let [w, h] = self.block_size();
        let texels = self.m.emit(op::I_MUL, &u32_type(), &[across, down]);

        // for (i = from; i < texels; i += step)
        let u = u32_type();
        let b = Type::Bool;
        let counter = self.m.variable(num::SC_PRIVATE, &u);
        self.m.emit_void(op::STORE, &[counter, from]);
        let header = self.m.id();
        let check = self.m.id();
        let body = self.m.id();
        let latch = self.m.id();
        let merge = self.m.id();
        self.m.emit_void(op::BRANCH, &[header]);
        self.m.label(header);
        self.m.emit_void(op::LOOP_MERGE, &[merge, latch, 0]);
        self.m.emit_void(op::BRANCH, &[check]);
        self.m.label(check);
        let i = self.m.emit(op::LOAD, &u, &[counter]);
        let more = self.m.emit(op::U_LESS_THAN, &b, &[i, texels]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[more, body, merge]);
        self.m.label(body);
        // A store by address keeps the page of the texel before it (#1882).
        self.loops += 1;
        let dy = self.m.emit(op::U_DIV, &u, &[i, across]);
        let row = self.m.emit(op::I_MUL, &u, &[dy, across]);
        let dx = self.m.emit(op::I_SUB, &u, &[i, row]);
        let wc = self.m.constant_u32(w);
        let hc = self.m.constant_u32(h);
        let bx = self.m.emit(op::I_ADD, &u, &[from_x, dx]);
        let by = self.m.emit(op::I_ADD, &u, &[from_y, dy]);
        let row = self.m.emit(op::I_MUL, &u, &[by, wc]);
        let at = self.m.emit(op::I_ADD, &u, &[row, bx]);
        let x = self.m.emit(op::I_ADD, &u, &[x0, dx]);
        let y = self.m.emit(op::I_ADD, &u, &[y0, dy]);
        let [wi, hi] = match &write.target {
            Target::Address(img) => self.image_extent(img, write.extent),
            Target::Storage(..) => write.extent.map(|n| self.m.constant_u32(n)),
        };
        let in_x = self.m.emit(op::U_LESS_THAN, &b, &[x, wi]);
        let in_y = self.m.emit(op::U_LESS_THAN, &b, &[y, hi]);
        let inside = self.m.emit(op::LOGICAL_AND, &b, &[in_x, in_y]);
        // No texel is read past the block.
        let in_x = self.m.emit(op::U_LESS_THAN, &b, &[bx, wc]);
        let in_y = self.m.emit(op::U_LESS_THAN, &b, &[by, hc]);
        let held = self.m.emit(op::LOGICAL_AND, &b, &[in_x, in_y]);
        let inside = self.m.emit(op::LOGICAL_AND, &b, &[inside, held]);
        let writes = self.m.id();
        let after = self.m.id();
        self.m.emit_void(op::SELECTION_MERGE, &[after, 0]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[inside, writes, after]);
        self.m.label(writes);
        let t = vec4(write.class);
        let ptr = self.m.emit(
            op::ACCESS_CHAIN,
            &Type::Pointer(SC_WORKGROUP, Box::new(t.clone())),
            &[write.var, at],
        );
        let mut texel = self.m.emit(op::LOAD, &t, &[ptr]);
        let mut tile_class = write.class;
        if let Some(half) = write.raw {
            texel = self.raw_floats(texel, tile_class, half);
            tile_class = Class::Float;
        }
        match &write.target {
            Target::Storage(image_var, image_type) => {
                let texel = if write.image == tile_class {
                    texel
                } else {
                    self.m.emit(op::BITCAST, &vec4(write.image), &[texel])
                };
                let image = self.m.emit(op::LOAD, image_type, &[*image_var]);
                let layer = write.arrayed.then_some(layer);
                self.image_write(write.slot, image, (x, y, layer), texel);
            }
            Target::Address(img) => {
                // The bits of each component, a float as its pattern, as
                // an `imgw` by address hands them to the format.
                let comp_type = super::class_type(tile_class);
                let mut comps = [texel; 4];
                for (c, comp) in comps.iter_mut().enumerate() {
                    let v = self
                        .m
                        .emit(op::COMPOSITE_EXTRACT, &comp_type, &[texel, c as u32]);
                    *comp = if tile_class == Class::Uint {
                        v
                    } else {
                        self.m.emit(op::BITCAST, &u, &[v])
                    };
                }
                let (va, inside) = self.texel_place_of(img, x, y, layer)?;
                self.store_texel(img, comps, va, inside);
            }
        }
        self.m.emit_void(op::BRANCH, &[after]);
        self.m.label(after);
        self.loops -= 1;
        self.m.emit_void(op::BRANCH, &[latch]);
        self.m.label(latch);
        let next = self.m.emit(op::I_ADD, &u, &[i, step]);
        self.m.emit_void(op::STORE, &[counter, next]);
        self.m.emit_void(op::BRANCH, &[header]);
        self.m.label(merge);
        Ok(())
    }
}

/// Where an `imgwblk` writes its block: a storage image of the host, or
/// the image's bytes in guest memory (GZ28n).
enum Target {
    Storage(Id, Type),
    Address(super::texel::AddressImage),
}

#[cfg(test)]
#[path = "block_tests.rs"]
mod tests;
