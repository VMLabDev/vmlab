//! The guard of layout 3 (`Interchange`) as a layout of the model's own
//! (card #2892, GPU YC6, stop G22, the operator's Q3 = O1, mark TR).
//!
//! `miptree::tiling_of` lays out an image of layout 3 as the GPU-tiled
//! layout, its metadata marked uncompressed, and `miptree::interchange` as
//! rows where the page tiles reach past the texels. No public source gives the
//! memory layout of `Interchange`, so that holds only while nothing but
//! the GPU model and the display model reads those bytes. The guest CPU's
//! reads are not seen by the model. What the model sees is another
//! descriptor, linear or twiddled, whose first layer lies in a surface of
//! layout 3 it has seen: a reader that expects Apple's bytes there. Each
//! such reader is counted and logged at the first and at every power of
//! ten after, so a broken assumption shows in the log with its count. So are
//! two views of the model's own that do not agree (card #2998, notes N1 and
//! N2 of the review of #2989): a GPU-tiled descriptor in a surface that is
//! kept as rows, and two of layout 3 of the same address and sides of which
//! one is rows and the other GPU-tiled. Their pictures are wrong.
//!
//! A render target or a written image of another layout in a surface is no
//! reader: the guest gave the memory to another surface, and what the GPU
//! writes there replaces the bytes of the first ([`writer`], G447, card
//! #3028). The surface is forgotten, so what reads the memory after that is
//! no reader of it either. A pass that first loads such a surface into the
//! tile is taken for reuse too, and the count of these says so in the log.
//! A reader can be such reuse too, when the write was not seen: in c3028g1
//! the icons of the Dock lay in the memory of an older image of 1024 by 768.
//!
//! The spans are VAs of GPU contexts, kept without their context (the
//! decoders do not know it): a reader of another context at the same VA
//! is counted too, which errs toward showing.

use std::collections::VecDeque;
use std::sync::Mutex;

/// The surfaces of layout 3 that are remembered, the newest.
pub const KEPT: usize = 64;

struct State {
    counts: Counts,
    surfaces: VecDeque<Surface>,
}

static STATE: Mutex<State> = Mutex::new(State {
    counts: Counts {
        surfaces: 0,
        rows: 0,
        readers: 0,
        split: 0,
        reused: 0,
    },
    surfaces: VecDeque::new(),
});

/// A surface of layout 3 as one descriptor has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Surface {
    pub address: u64,
    /// Its image's span, 0 when not known.
    pub bytes: u64,
    /// The width and the height of its level 0.
    pub sides: (u32, u32),
    /// Kept as rows (`miptree::interchange`, the planes of G162), not in the
    /// GPU-tiled layout.
    pub rows: bool,
}

impl Surface {
    fn holds(&self, address: u64) -> bool {
        let end = self.address.saturating_add(self.bytes.max(1));
        (self.address..end).contains(&address)
    }
}

/// The counts so far: the descriptors of layout 3 decoded, those of them
/// kept as rows, the readers of another layout in one of their spans, the
/// descriptors of layout 3 that do not agree with an earlier one, and the
/// writers of another layout that took the memory of one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub surfaces: u64,
    pub rows: u64,
    pub readers: u64,
    pub split: u64,
    pub reused: u64,
}

fn logged(n: u64) -> bool {
    n > 0 && 10u64.pow(n.ilog10()) == n
}

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The name of the layout that a surface is kept in.
fn form(rows: bool) -> &'static str {
    if rows {
        "rows (G240)"
    } else {
        "the GPU-tiled layout"
    }
}

/// A descriptor of layout 3 that has `new`, as `what` names it: whether an
/// earlier one of the same address and sides has it in the other form,
/// counted and logged when it does.
pub fn surface(new: Surface, what: &str) -> bool {
    let mut s = state();
    s.counts.surfaces += 1;
    s.counts.rows += u64::from(new.rows);
    let n = if new.rows {
        s.counts.rows
    } else {
        s.counts.surfaces - s.counts.rows
    };
    let mut split = false;
    if !s.surfaces.contains(&new) {
        // The newest form of a surface is the one its next reader meets.
        s.surfaces.retain(|old| {
            let other = old.address == new.address && old.sides == new.sides;
            let differs = other && old.rows != new.rows;
            split |= differs;
            !differs
        });
        if s.surfaces.len() == KEPT {
            s.surfaces.pop_front();
        }
        s.surfaces.push_back(new);
    }
    s.counts.split += u64::from(split);
    let splits = s.counts.split;
    drop(s);
    if logged(n) {
        log::info!(
            "agx: {what} of layout 3 (Interchange) kept as {} (TR, G22): {n} so far",
            form(new.rows)
        );
    }
    if split && logged(splits) {
        log::warn!(
            "agx: {what} of layout 3 at {:#x} takes the surface as {}, an earlier descriptor of the same sides as {}: one of the two pictures is wrong (N1 of #2989): {splits} so far",
            new.address,
            form(new.rows),
            form(!new.rows)
        );
    }
    split
}

/// A descriptor of `layout`, not 3, whose first layer is at `address`, as
/// `what` names it: whether it lies in a surface of layout 3 whose bytes it
/// does not read as the model keeps them, counted and logged when it does. A
/// GPU-tiled descriptor reads the model's own layout, but for a surface that
/// is kept as rows.
pub fn reader(address: u64, layout: u64, what: &str) -> bool {
    let mut s = state();
    // The newest surface at the address: an older one can be gone.
    let Some(rows) = s
        .surfaces
        .iter()
        .rev()
        .find(|k| k.holds(address))
        .map(|k| k.rows)
    else {
        return false;
    };
    if layout > 1 && !rows {
        return false;
    }
    s.counts.readers += 1;
    let n = s.counts.readers;
    drop(s);
    if logged(n) {
        log::warn!(
            "agx: {what} of layout {layout} at {address:#x} lies in a surface of layout 3 that the model keeps as {}: its picture is wrong if the memory still holds that surface, and right if the guest gave it to another image since (TR, G22, G447): {n} so far",
            form(rows)
        );
    }
    true
}

/// A descriptor of `layout`, not 3, that the GPU writes through, whose
/// first layer is at `address`, as `what` names it: the surfaces of layout 3
/// that hold the address are forgotten, as their memory has another use now
/// (G447). Whether one was forgotten.
pub fn writer(address: u64, layout: u64, what: &str) -> bool {
    let mut s = state();
    let before = s.surfaces.len();
    s.surfaces.retain(|k| !k.holds(address));
    if s.surfaces.len() == before {
        return false;
    }
    s.counts.reused += 1;
    let n = s.counts.reused;
    drop(s);
    if logged(n) {
        log::info!(
            "agx: {what} of layout {layout} at {address:#x} takes the memory of a surface of layout 3, which the model forgets (G447): {n} so far"
        );
    }
    true
}

/// The counts so far.
pub fn counts() -> Counts {
    state().counts
}
