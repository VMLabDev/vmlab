//! The rows that a kernel writes of its storage images (card #3010).
//!
//! A storage image of a kernel is a copy on the host, and what the kernel
//! wrote has to go back to guest memory. The host cannot tell which texels
//! that is, so without a record it copies the whole image back and compares
//! all of it. So the kernel says it: each store sets a flag for the group of
//! rows that its texel is in.
//!
//! - [`PUSH_WRITTEN`] holds the device address of a table with one entry of
//!   [`WRITTEN_ENTRY_BYTES`] for each image the kernel stores into, in the
//!   order of [`Interface::recorded`](super::Interface). 0: nothing is
//!   recorded.
//! - An entry is the device address of the image's flags, 32-bit words, and
//!   four 32-bit words: the height and the layers of the image, or its slices,
//!   the power of two of the rows of a flag, and the flags of a layer. A height
//!   of 0 records nothing for the image.
//! - The flag of row `y` of layer `z` is word `z * flags + (y >> rows)`. A
//!   store sets it to 1 where the texel is inside the image; the host drops a
//!   store outside it. A thread that stores again into the group of rows of
//!   its store before sets nothing.
//!
//! [`Tx::image_write`] is the one place of the translator that writes a
//! storage image in a kernel, so no form of store goes without the record. An
//! image that is not in [`Interface::recorded`](super::Interface) has no
//! record, and the renderer copies all of it. A store by address writes guest
//! memory itself, and has nothing to copy.

use super::Tx;
use super::alu::u64_type;
use super::kernel::MEMORY_ACCESS_VOLATILE_ALIGNED;
use crate::spirv::{Id, Type, num, op, u32_type};

/// The push constant with the address of the table of the record, after the
/// first group of a part.
pub const PUSH_WRITTEN: u32 = 112;
/// The bytes of an entry of that table, and the places of its words.
pub const WRITTEN_ENTRY_BYTES: u64 = 24;
pub const WRITTEN_HEIGHT: u64 = 8;
pub const WRITTEN_LAYERS: u64 = 12;
pub const WRITTEN_SHIFT: u64 = 16;
pub const WRITTEN_FLAGS: u64 = 20;

const SC_PHYSICAL_STORAGE_BUFFER: u32 = 5349;
const OP_CONVERT_U_TO_PTR: u16 = 120;

impl Tx<'_> {
    /// Write `texel` into `image`, the storage image of PBE slot `slot`, at
    /// `x`, `y` and its layer or slice, and record the row.
    pub(super) fn image_write(
        &mut self,
        slot: u32,
        image: Id,
        (x, y, layer): (Id, Id, Option<Id>),
        texel: Id,
    ) {
        let u = u32_type();
        let mut parts = vec![x, y];
        parts.extend(layer);
        let t = Type::Vector(Box::new(u), parts.len() as u32);
        let at = self.m.emit(op::COMPOSITE_CONSTRUCT, &t, &parts);
        let texel = self.nearest(slot, texel);
        self.m.emit_void(op::IMAGE_WRITE, &[image, at, texel]);
        self.record_row(slot, y, layer);
    }

    /// Run `body` where `condition` holds.
    fn only_if(&mut self, condition: Id, body: impl FnOnce(&mut Self)) {
        let then = self.m.id();
        let merge = self.m.id();
        self.m.emit_void(op::SELECTION_MERGE, &[merge, 0]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[condition, then, merge]);
        self.m.label(then);
        body(self);
        self.m.emit_void(op::BRANCH, &[merge]);
        self.m.label(merge);
    }

    /// Set the flag of row `y` of `layer` of the image of `slot`.
    fn record_row(&mut self, slot: u32, y: Id, layer: Option<Id>) {
        let index = match self.iface.recorded.iter().position(|s| *s == slot) {
            Some(index) => index,
            None => {
                self.iface.recorded.push(slot);
                let none = self.m.constant_u32(u32::MAX);
                let last = self.m.variable_init(num::SC_PRIVATE, &u32_type(), none);
                self.ks.last_flag.push(last);
                self.iface.recorded.len() - 1
            }
        };
        let last = self.ks.last_flag[index];
        let layer = layer.unwrap_or_else(|| self.m.constant_u32(0));
        let (u, w, b) = (u32_type(), u64_type(), Type::Bool);
        let table = self.push_word(PUSH_WRITTEN);
        let none = self.m.constant_u64(0);
        let recorded = self.m.emit(op::I_NOT_EQUAL, &b, &[table, none]);
        self.only_if(recorded, |t| {
            let field = |t: &mut Self, at: u64, ty: &Type, align: u32| {
                let at = t.m.constant_u64(index as u64 * WRITTEN_ENTRY_BYTES + at);
                let at = t.m.emit(op::I_ADD, &w, &[table, at]);
                t.device_load(at, ty, align)
            };
            let height = field(t, WRITTEN_HEIGHT, &u, 4);
            let layers = field(t, WRITTEN_LAYERS, &u, 4);
            let in_y = t.m.emit(op::U_LESS_THAN, &b, &[y, height]);
            let in_z = t.m.emit(op::U_LESS_THAN, &b, &[layer, layers]);
            let inside = t.m.emit(op::LOGICAL_AND, &b, &[in_y, in_z]);
            t.only_if(inside, |t| {
                let shift = field(t, WRITTEN_SHIFT, &u, 4);
                let flags = field(t, WRITTEN_FLAGS, &u, 4);
                let group = t.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[y, shift]);
                let first = t.m.emit(op::I_MUL, &u, &[layer, flags]);
                let flag = t.m.emit(op::I_ADD, &u, &[first, group]);
                let before = t.m.emit(op::LOAD, &u, &[last]);
                let other = t.m.emit(op::I_NOT_EQUAL, &b, &[flag, before]);
                t.only_if(other, |t| {
                    t.m.emit_void(op::STORE, &[last, flag]);
                    let base = field(t, 0, &w, 8);
                    let flag = t.m.emit(op::U_CONVERT, &w, &[flag]);
                    let four = t.m.constant_u64(4);
                    let at = t.m.emit(op::I_MUL, &w, &[flag, four]);
                    let at = t.m.emit(op::I_ADD, &w, &[base, at]);
                    let ty = Type::Pointer(SC_PHYSICAL_STORAGE_BUFFER, Box::new(u.clone()));
                    let word = t.m.emit(OP_CONVERT_U_TO_PTR, &ty, &[at]);
                    let one = t.m.constant_u32(1);
                    // Every thread that sets the word sets it to 1.
                    t.m.emit_void(op::STORE, &[word, one, MEMORY_ACCESS_VOLATILE_ALIGNED, 4]);
                });
            });
        });
    }
}
