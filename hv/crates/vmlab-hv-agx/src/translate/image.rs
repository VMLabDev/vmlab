//! Images in a kernel (GS2 GP-g, card GZ16 of
//! `hv/docs/plans/phase-asahi/GS1-GPU.md`): `imgw`, the store of a texel
//! through the PBE descriptor a texture state slot names, and the load of
//! an image that the same kernel writes (GD14), both through one storage
//! image of the host.
//!
//! The operands, as Mesa's AGX compiler at the pin of GW2 writes them for
//! the GL driver (`agx_emit_image_store` of `agx_compile.c`,
//! `agx_nir_lower_texture.c`, and the driver's binding of images in
//! `agx_nir_lower_bindings.c` and `agx_state.c`, read for facts under D3):
//!
//! - The value is four registers of 32 or 16 bits: the texel's components
//!   as the shader holds them, floats for a float or normalised format and
//!   integers for an integer one. The PBE descriptor's format converts them
//!   to memory, as the host's storage image does. A format with fewer than
//!   four components ignores the rest.
//! - The coordinate is a register vector of 32-bit integers: x and y for
//!   `2d`, then the layer for `2d_array`, or z for `3d`. Mesa writes a 1D
//!   image as `2d` with y zero and a cube and a cube array as `2d_array`
//!   with the face in the layer, so `1d`, `1d_array`, `cube` and
//!   `cube_array` are refused, and a multisampled image goes by address.
//! - The level is the immediate 0: the level of the image is the PBE
//!   descriptor's, and the host binds a view of that one level.
//! - Image `n` of the GL driver is the pair of state slots after the
//!   kernel's textures, its texture descriptor for loads and its PBE
//!   descriptor for stores. Which load slot belongs to which written image
//!   is the device's to say (`Bindings::image_loads`), from the two
//!   descriptors.
//!
//! The storage image of a PBE slot is at the binding of that slot
//! (`TEXTURE_BINDING + ts`), of the class `Bindings::images` gives, with
//! no format in the shader (GH10). Refused (GD8): a descriptor from a
//! register, a level other than 0, and a load whose dimension
//! differs from the store's.
//!
//! GZ16b: an image atomic is no image instruction. Mesa writes it as a load
//! of the PBE descriptor from the texture table, the address arithmetic of
//! `libagx_image_texel_address` and a global `atomic`, then
//! `flush_memory_to_texture` (GF25), all of which translate as memory and
//! arithmetic do. In such a kernel a store or a load through a state slot
//! is refused by name: its storage image would be a host copy, which the
//! atomics in guest memory do not see (GD14).
//!
//! GZ16c: a slot the device names in `Bindings::address_images` is loaded
//! and stored by address instead (`texel.rs`), which is how such a kernel's
//! images and an image of a format with no host storage image are reached.
//! In a kernel with an image atomic, any other slot is still refused.
//!
//! GZ16e: a multisampled store is an `imgw` whose PBE descriptor is from
//! the heap: Mesa's GL driver binds the image for it as a linear 2D image
//! 16,384 texels wide (`agx_batch_upload_pbe`), and the kernel computes the
//! texel's index from the descriptor's sideband
//! (`agx_nir_lower_multisampled_image_store`), a load and arithmetic that
//! translate as memory does. The `imgw` stores by address into the image
//! the device names at the slot `bindless::heap_images` gives the
//! descriptor; one without it is refused by name.
//!
//! GZ26b3: a render target that does not fit the tilebuffer is spilled,
//! and the fragment program of a draw and the background program write it
//! as an image (`agx_nir_lower_tilebuffer.c`, `store_memory`): an `imgw`
//! of dimension `2d_array` (or `2d_ms_array`) at the pixel and the layer,
//! whose PBE descriptor is from the heap at `2 * rt + 1` descriptors past
//! the base of the uniform pair the word list fills, the table of
//! `hk_usc_upload_spilled_rt_descs`. It is stored by address as GZ16e's
//! is. GZ28e: so is a storage image that a fragment program writes through
//! a state slot, which the draw names by address. In a fragment program
//! every other `imgw` is refused by name.

use super::computed::KeyFrom;
use super::sample::{Shape, shape};
use super::texel::{AddressImage, TexelFormat};
use super::{Class, Image, TEXTURE_BINDING, Tx, class_type, descriptor_set, vec4};
use crate::isa::{Instr, Kind, Operand};
use crate::spirv::{Id, Type, num, op, u32_type};

impl Tx<'_> {
    /// The class of the image whose PBE descriptor is at `slot`.
    pub(super) fn image_class(&self, slot: u32) -> Result<Class, String> {
        self.bindings
            .images
            .iter()
            .find(|(ts, _)| *ts == slot)
            .map(|(_, c)| *c)
            .ok_or_else(|| format!("no image binding for ts{slot}"))
    }

    /// The dimension of an `imgw` or of the load of a written image: what
    /// a storage image of the host takes.
    pub(super) fn storage_shape(dim: u32) -> Result<Shape, String> {
        let s = Self::address_shape(dim)?;
        if s.ms {
            return Err("a multisampled image, which Mesa writes by address".into());
        }
        Ok(s)
    }

    /// The dimension of an `imgw` or of the load of a written image that
    /// is reached by address: a multisampled one too (GZ26b2e), whose
    /// samples [`Self::texel_place`] checks against the image's.
    pub(super) fn address_shape(dim: u32) -> Result<Shape, String> {
        let s = shape(dim)?;
        if s.dim == num::DIM_CUBE {
            return Err("a cube, which Mesa writes as a 2D array".into());
        }
        Ok(s)
    }

    /// The storage image of the PBE slot `slot`, of `class` and shape `s`.
    pub(super) fn storage_image(
        &mut self,
        slot: u32,
        class: Class,
        s: Shape,
    ) -> Result<(Id, Type), String> {
        let t = Type::Image {
            sampled_type: Box::new(class_type(class)),
            dim: s.dim,
            depth: false,
            arrayed: s.arrayed,
            ms: false,
            storage: true,
        };
        if let Some((id, known)) = self.storage.get(&slot) {
            if *known != t {
                return Err(format!("the image of ts{slot} used as two kinds of image"));
            }
            return Ok((*id, t));
        }
        self.m
            .capability(num::CAP_STORAGE_IMAGE_READ_WITHOUT_FORMAT);
        self.m
            .capability(num::CAP_STORAGE_IMAGE_WRITE_WITHOUT_FORMAT);
        let var = self.m.variable(num::SC_UNIFORM_CONSTANT, &t);
        let binding = TEXTURE_BINDING + slot;
        self.m
            .decorate(var, num::DEC_DESCRIPTOR_SET, &[descriptor_set(self.stage)]);
        self.m.decorate(var, num::DEC_BINDING, &[binding]);
        self.storage.insert(slot, (var, t.clone()));
        self.iface.images.push(Image {
            slot,
            binding,
            class,
            ms: false,
            dim: s.dim,
            arrayed: s.arrayed,
            depth: false,
        });
        Ok((var, t))
    }

    /// The integer coordinate of shape `s` in `coord`: its components, and
    /// the layer from the low 16 bits of the element after them.
    fn image_place(&mut self, coord: &Operand, s: Shape) -> Result<Vec<Id>, String> {
        if coord.kind != Kind::Reg || coord.size != 32 {
            return Err("coordinates not in 32-bit registers".into());
        }
        let mut parts = Vec::new();
        for i in 0..s.comps {
            parts.push(self.read(coord, i, false).ok_or("coordinate")?);
        }
        if s.arrayed {
            let w = self.read(coord, s.comps, false).ok_or("layer")?;
            let mask16 = self.m.constant_u32(0xffff);
            parts.push(self.m.emit(op::BITWISE_AND, &u32_type(), &[w, mask16]));
        }
        Ok(parts)
    }

    /// [`Self::image_place`] as one vector.
    fn image_coord(&mut self, coord: &Operand, s: Shape) -> Result<Id, String> {
        let parts = self.image_place(coord, s)?;
        let t = Type::Vector(Box::new(u32_type()), parts.len() as u32);
        Ok(self.m.emit(op::COMPOSITE_CONSTRUCT, &t, &parts))
    }

    /// The refusal of a storage image in a kernel whose images are guest
    /// memory (GD14): a host copy would not see the kernel's atomics, and
    /// the atomics would not see the copy.
    pub(super) fn copy_in_by_address(&self) -> Result<(), String> {
        if self.by_address {
            return Err(
                "an image load or store in a kernel with an image atomic, of a slot with no image by address (GD14, GZ16c)"
                    .into(),
            );
        }
        Ok(())
    }

    /// `imgw`: the store of a texel into the image of a PBE slot.
    pub(super) fn imgw(&mut self, ins: &Instr) -> Result<(), String> {
        let (value, heap, texture, coord, lod) = (
            ins.srcs[0],
            ins.srcs[1],
            ins.srcs[2],
            ins.srcs[3],
            ins.srcs[4],
        );
        // GZ26b3: a fragment program writes a spilled render target as an
        // image whose PBE descriptor is from the heap, the table that
        // `hk_usc_upload_spilled_rt_descs` binds; any other `imgw` is a
        // kernel's.
        // GZ31z (U3 of GZ31t): a PBE descriptor at an offset the program
        // computes; GZ32b: or through a state slot that a state store
        // filled at an offset the preamble computes. Both take the probe
        // and the images by address of their keys.
        // GZ32h (N1 of #2143): an `imgw` of the preamble through such a
        // slot is refused by name, as a sample in the same position is
        // (`sample.rs`): the key of the slot is the main program's.
        let computed = if heap.kind != Kind::None {
            self.found
                .computed_pbes
                .get(&(self.in_preamble, ins.offset))
                .map(|&base| KeyFrom::Memory(base))
        } else if texture.kind == Kind::Ts && self.found.computed_slot(false, texture.value as u32)
        {
            if self.in_preamble {
                return Err("an imgw in the preamble of a slot filled at a computed offset".into());
            }
            Some(KeyFrom::Slot(texture.value as u32))
        } else {
            None
        };
        match self.stage {
            super::Stage::Kernel => {}
            super::Stage::Fragment if heap.kind != Kind::None || computed.is_some() => {}
            // GZ28e: a storage image the draw names by address.
            super::Stage::Fragment
                if texture.kind == Kind::Ts
                    && self.address_image(texture.value as u32).is_some() => {}
            super::Stage::Fragment => {
                return Err(
                    "imgw in a fragment program through a state slot: only a spilled render target's, from the heap (GZ26b3), or a storage image by address (GZ28e)"
                        .into(),
                );
            }
            _ => return Err("imgw outside a kernel or a fragment program".into()),
        }
        if heap.kind == Kind::None && texture.kind != Kind::Ts {
            return Err("only a texture state slot".into());
        }
        if lod.kind != Kind::Imm || lod.value != 0 {
            return Err("a level other than the immediate 0".into());
        }
        let toward_zero = ins.modifier("rtz") == Some(1);
        if toward_zero && computed.is_some() {
            return Err("rtz through a descriptor at a computed offset (G101)".into());
        }
        let rounded = |img: AddressImage| -> Result<AddressImage, String> {
            if !toward_zero {
                return Ok(img);
            }
            img.format.check_toward_zero()?;
            let format = TexelFormat {
                toward_zero,
                ..img.format
            };
            Ok(AddressImage { format, ..img })
        };
        if value.kind != Kind::Reg || value.count != 4 {
            return Err("a value not in four registers".into());
        }
        let dim = ins.modifier("dim").unwrap_or(u32::MAX);
        let s = Self::address_shape(dim)?;
        if let Some(from) = computed {
            return self.imgw_computed(from, &texture, |t, img| {
                t.imgw_by_address(img, &value, &coord, s)
            });
        }
        if heap.kind != Kind::None {
            // GZ16e: the image of a PBE descriptor from the heap is reached
            // by address only.
            let img = self
                .found
                .heap_slots
                .get(&(self.in_preamble, ins.offset))
                .and_then(|slot| self.address_image(*slot))
                .ok_or(
                    "a PBE descriptor from the heap with no image by address (a multisampled store, GZ16e, or a spilled render target, GZ26b3)",
                )?;
            return self.imgw_by_address(&rounded(img)?, &value, &coord, s);
        }
        let slot = texture.value as u32;
        // GZ16c: the texel in guest memory, converted in the shader.
        if let Some(img) = self.address_image(slot) {
            return self.imgw_by_address(&rounded(img)?, &value, &coord, s);
        }
        if toward_zero {
            return Err("rtz into a storage image, whose conversion is the host's (G101)".into());
        }
        let s = Self::storage_shape(dim)?;
        self.copy_in_by_address()?;
        let class = self.image_class(slot)?;
        let (var, t) = self.storage_image(slot, class, s)?;
        let place = self.image_place(&coord, s)?;
        let &[x, y, ..] = &place[..] else {
            return Err("an image of one coordinate".into());
        };
        let layer = place.get(2).copied();
        let mut comps = Vec::new();
        for i in 0..4 {
            let bits = self.read(&value, i, class == Class::Sint).ok_or("value")?;
            comps.push(match class {
                Class::Uint => bits,
                Class::Sint => self.m.emit(op::BITCAST, &class_type(class), &[bits]),
                Class::Float if value.size == 16 => {
                    let glsl = self.m.glsl();
                    let v2 = Type::Vector(Box::new(Type::Float), 2);
                    let pair =
                        self.m
                            .emit(op::EXT_INST, &v2, &[glsl, num::GLSL_UNPACK_HALF_2X16, bits]);
                    self.m.emit(op::COMPOSITE_EXTRACT, &Type::Float, &[pair, 0])
                }
                Class::Float => self.m.emit(op::BITCAST, &Type::Float, &[bits]),
            });
        }
        let texel = self.m.emit(op::COMPOSITE_CONSTRUCT, &vec4(class), &comps);
        let image = self.m.emit(op::LOAD, &t, &[var]);
        self.image_write(slot, image, (x, y, layer), texel);
        Ok(())
    }

    /// The `smpi` load (`rw`) of a texture slot that reads the written
    /// image of PBE slot `image` (GD14).
    pub(super) fn image_read(&mut self, ins: &Instr, image: u32) -> Result<(), String> {
        self.copy_in_by_address()?;
        let s = self.image_load_shape(ins)?;
        if s.ms {
            return Err("a load of a multisampled image, which Mesa reads by address".into());
        }
        let class = self.image_class(image)?;
        let (var, t) = self.storage_image(image, class, s)?;
        let xy = self.image_coord(&ins.srcs[3], s)?;
        let img = self.m.emit(op::LOAD, &t, &[var]);
        let texel = self.m.emit(op::IMAGE_READ, &vec4(class), &[img, xy]);
        self.put_loaded(ins, class, texel)
    }

    /// The texel of an image load into its destination, and with the
    /// sparse form the residency code after the four components (GZ33f,
    /// C2 of GZ33d): 0, resident. The chip writes a code from a page table
    /// only for a texture descriptor in sparse mode, which the device
    /// reads as a sampled texture's fetch (`sample.rs`, #1890). A load
    /// that reaches this point is of a descriptor that names its image,
    /// which Mesa's Vulkan driver writes for a level in the mip tail
    /// (`hk_image_view.c`: "the mip tail is always resident"), and every
    /// page of it the model reads is bound.
    pub(super) fn put_loaded(
        &mut self,
        ins: &Instr,
        class: Class,
        texel: Id,
    ) -> Result<(), String> {
        let mask = ins.modifier("mask").unwrap_or(0);
        let sparse = ins.modifier("sparse") == Some(1);
        if sparse && mask != 0xf {
            return Err("the sparse form of a load with a mask other than xyzw".into());
        }
        self.put_texel(&ins.dests[0], mask, class, texel)?;
        if sparse {
            let resident = self.m.constant_u32(0);
            self.write(&ins.dests[0], 4, resident).ok_or("dest")?;
        }
        Ok(())
    }

    /// The `smpi` load (`rw`) of the image by address of texture slot
    /// `slot` (GZ16c): the texel in guest memory, converted in the shader.
    pub(super) fn image_read_address(&mut self, ins: &Instr, slot: u32) -> Result<(), String> {
        let img = self
            .address_image(slot)
            .ok_or_else(|| format!("no image by address for ts{slot}"))?;
        let s = self.image_load_shape(ins)?;
        self.image_read_by_address(ins, &img, &ins.srcs[3], s)
    }

    /// The shape of an image load, and the refusal of what a load of an
    /// image does not take.
    pub(super) fn image_load_shape(&mut self, ins: &Instr) -> Result<Shape, String> {
        let (lod, zs) = (ins.srcs[4], ins.srcs[5]);
        if zs.kind != Kind::None {
            return Err("a load of a written image with an offset".into());
        }
        for flag in ["query_lod", "kill", "shadow"] {
            if ins.modifier(flag) != Some(0) {
                return Err(format!("{flag} on a load of a written image"));
            }
        }
        // GZ33f: the sparse form, whose code [`Self::put_loaded`] writes.
        if !matches!(ins.modifier("sparse"), Some(0 | 1)) {
            return Err("sparse".into());
        }
        // The level: 0, as an immediate or a register the translation
        // knows, which is how Mesa writes an image load's. Mesa's compiler
        // also puts that 0 in a uniform half the word list fills and no
        // instruction writes (#1890: dEQP's sparse image kernel on the
        // Vulkan driver): the renderer reads it before the module runs and
        // refuses any other value ([`Interface::zero_levels`]).
        let lod_type =
            crate::isa::enum_name(crate::isa::LOD_TYPE, ins.modifier("lod_type").unwrap_or(0));
        let zero = match (lod_type, lod.kind) {
            (Some("auto_lod"), Kind::Imm) => lod.value == 0,
            (Some("lod_min"), Kind::Reg) if lod.count == 1 => {
                self.known.get(&(lod.value as u16)) == Some(&0)
                    || self.found.levels.get(&(self.in_preamble, ins.offset)) == Some(&0)
            }
            (Some("lod_min"), Kind::Uniform)
                if lod.count == 1
                    && lod.size == 16
                    && !self.written_uniforms.contains(&(lod.value as u16)) =>
            {
                let half = lod.value as u16;
                if !self.iface.zero_levels.contains(&half) {
                    self.iface.zero_levels.push(half);
                }
                true
            }
            _ => false,
        };
        if !zero {
            return Err("a load of a written image at a level not known to be 0".into());
        }
        Self::address_shape(ins.modifier("dim").unwrap_or(u32::MAX))
    }
}
