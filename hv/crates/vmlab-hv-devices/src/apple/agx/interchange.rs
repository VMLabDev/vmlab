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
//! ten after, so a broken assumption shows in the log with its count.
//!
//! The spans are VAs of GPU contexts, kept without their context (the
//! decoders do not know it): a reader of another context at the same VA
//! is counted too, which errs toward showing.

use std::collections::VecDeque;
use std::sync::Mutex;

/// The surfaces of layout 3 that are remembered, the newest.
pub const KEPT: usize = 64;

struct State {
    surfaces: u64,
    readers: u64,
    spans: VecDeque<(u64, u64)>,
}

static STATE: Mutex<State> = Mutex::new(State {
    surfaces: 0,
    readers: 0,
    spans: VecDeque::new(),
});

/// The counts so far: the descriptors of layout 3 decoded, and the readers
/// of another layout in one of their spans.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub surfaces: u64,
    pub readers: u64,
}

fn logged(n: u64) -> bool {
    n > 0 && 10u64.pow(n.ilog10()) == n
}

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// A descriptor of layout 3 at `address`, `bytes` long (its image's span,
/// 0 when not known), as `what` names it.
pub fn surface(address: u64, bytes: u64, what: &str) {
    let mut s = state();
    s.surfaces += 1;
    let n = s.surfaces;
    let end = address.saturating_add(bytes.max(1));
    if !s.spans.iter().any(|&(a, e)| a == address && e == end) {
        if s.spans.len() == KEPT {
            s.spans.pop_front();
        }
        s.spans.push_back((address, end));
    }
    drop(s);
    if logged(n) {
        log::info!(
            "agx: {what} of layout 3 (Interchange) taken as the GPU-tiled layout (TR, G22): {n} so far"
        );
    }
}

/// A descriptor of `layout` whose first layer is at `address`, as `what`
/// names it: whether it is linear or twiddled and lies in a surface of
/// layout 3, counted and logged when it does. A GPU-tiled descriptor reads
/// the model's own layout and is not counted.
pub fn reader(address: u64, layout: u64, what: &str) -> bool {
    if layout > 1 {
        return false;
    }
    let mut s = state();
    if !s.spans.iter().any(|&(a, e)| (a..e).contains(&address)) {
        return false;
    }
    s.readers += 1;
    let n = s.readers;
    drop(s);
    if logged(n) {
        log::warn!(
            "agx: {what} of layout {layout} at {address:#x} reads a surface the model laid out as layout 3 in its own layout (TR, G22): {n} so far"
        );
    }
    true
}

/// The counts so far.
pub fn counts() -> Counts {
    let s = state();
    Counts {
        surfaces: s.surfaces,
        readers: s.readers,
    }
}
