//! The triangles of a draw that may be drawn at the same time (G2654, card
//! #3682).
//!
//! A fragment shader that reads its own pixel of the tile must see what the
//! triangles before it wrote there. The host orders no such read inside a
//! draw, so each triangle was a draw of its own with a barrier before it. Only
//! triangles that share a pixel need that order. So the renderer first has the
//! host's vertex stage write the positions of the vertices
//! (`Gpu::measure`), and this module finds from them, for each triangle, a box
//! of pixels that holds all that it writes and reads. Triangles whose boxes do
//! not touch go into one group, with no barrier between them.
//!
//! Why no overlap is missed:
//!
//! - The positions are those of the draw, to the last bit: `Position` is
//!   `Invariant` in every vertex module, which gives equal results in all
//!   pipelines with that module.
//! - With each `w` above zero the triangle lies inside the box of its corners
//!   on the screen, and what the host clips away only makes it smaller.
//! - The host moves a corner by at most 1/16 of a pixel (the least
//!   `subPixelPrecisionBits` is 4), and the place of a sample is inside its
//!   pixel. The sums in floats are off by less than 1/64 for a place of at most
//!   [`FARTHEST`]. The box is wider by [`MARGIN`], one whole pixel.
//! - The host also runs the shader for helper pixels, which complete a quad of
//!   2 by 2 pixels and read the tile at their own place. They are one pixel
//!   from a covered one at most, so the box is wider by one more, whatever the
//!   place of the quads. The two triangles of a seam therefore touch.
//! - What is not known has the box [`PixelBox::ALL`], which touches each other
//!   one.
//! - Two triangles whose boxes touch are never in one group, and the one that
//!   the guest drew first is in an earlier group, so a barrier is between them.

use super::draw::{self, Draw, Plan, Shader};
use super::vdm::Topology;

/// The farthest place of a corner, in pixels from the origin, whose box is
/// taken as known.
const FARTHEST: f64 = 16384.0;
/// What the host's rounding can move a corner by, and more, in pixels.
const MARGIN: f64 = 1.0;
/// The most triangles of a draw that are compared, each with each other. A
/// draw of more keeps a barrier before each.
const MAX_TRIANGLES: u32 = 1024;
/// The most triangles that are remembered since the last barrier.
const MAX_DRAWN: usize = 1024;
/// A render that has no more triangles than this in draws that read the tile is
/// not measured: the submission would take longer than the barriers.
pub(super) const FEW_TRIANGLES: u32 = 8;
/// The bytes of a triangle's positions: three times four floats.
const TRIANGLE_BYTES: usize = 48;

/// The pixels from `x0` to `x1` and from `y0` to `y1`, without the ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PixelBox {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl PixelBox {
    /// Every pixel: a triangle whose place is not known.
    pub const ALL: PixelBox = PixelBox {
        x0: i32::MIN,
        y0: i32::MIN,
        x1: i32::MAX,
        y1: i32::MAX,
    };
    /// No pixel: a triangle outside the scissor.
    const NONE: PixelBox = PixelBox {
        x0: 0,
        y0: 0,
        x1: 0,
        y1: 0,
    };

    /// Whether the two have a pixel in common.
    pub fn touches(self, other: PixelBox) -> bool {
        self.x0.max(other.x0) < self.x1.min(other.x1)
            && self.y0.max(other.y0) < self.y1.min(other.y1)
    }
}

/// The box of what a triangle with the clip positions `corners` writes and
/// reads, in `viewport` and cut to `scissor`. `rectangle`: its geometry shader
/// adds the fourth corner ([`vmlab_hv_agx::translate::rectangles`]).
pub(super) fn box_of(
    corners: [[f32; 4]; 3],
    rectangle: bool,
    viewport: &draw::Viewport,
    scissor: draw::Rect,
) -> PixelBox {
    let mut all: Vec<[f64; 3]> = corners
        .iter()
        .map(|c| [f64::from(c[0]), f64::from(c[1]), f64::from(c[3])])
        .collect();
    if corners.iter().any(|c| !c[3].is_normal() || c[3] <= 0.0) {
        return PixelBox::ALL;
    }
    if rectangle {
        // The sum has the error of the largest term, which only an equal `w`
        // makes small on the screen.
        if corners.iter().any(|c| c[3] != corners[0][3]) {
            return PixelBox::ALL;
        }
        let joint = vmlab_hv_agx::translate::JOINT as usize;
        let sum = |at: usize| all[0][at] + all[1][at] + all[2][at] - 2.0 * all[joint][at];
        all.push([sum(0), sum(1), all[0][2]]);
    }
    let (mut low, mut high) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    let axes = [(viewport.x, viewport.width), (viewport.y, viewport.height)];
    for corner in &all {
        for (axis, (start, size)) in axes.into_iter().enumerate() {
            let half = f64::from(size) / 2.0;
            let at = f64::from(start) + half + corner[axis] / corner[2] * half;
            // Also false for a NaN.
            if !(at.abs() <= FARTHEST) {
                return PixelBox::ALL;
            }
            low[axis] = low[axis].min(at);
            high[axis] = high[axis].max(at);
        }
    }
    let (sx, sy, width, height) = scissor;
    let cut = |axis: usize, start: u32, size: u32| {
        let start = i64::from(start);
        let from = ((low[axis] - MARGIN).floor() as i64).max(start);
        let to = ((high[axis] + MARGIN).ceil() as i64).min(start + i64::from(size));
        // The helper pixels, which can lie outside the scissor.
        (from < to).then_some((from as i32 - 1, to as i32 + 1))
    };
    match (cut(0, sx, width), cut(1, sy, height)) {
        (Some((x0, x1)), Some((y0, y1))) => PixelBox { x0, y0, x1, y1 },
        _ => PixelBox::NONE,
    }
}

/// The triangles `boxes` in groups, each triangle by its number. A triangle is
/// in the group after the last one that holds an earlier triangle which it
/// touches.
pub(super) fn groups(boxes: &[PixelBox]) -> Vec<Vec<(u32, PixelBox)>> {
    let mut out: Vec<Vec<(u32, PixelBox)>> = Vec::new();
    for (n, b) in (0u32..).zip(boxes) {
        let touched = out
            .iter()
            .rposition(|group| group.iter().any(|(_, other)| other.touches(*b)));
        let at = touched.map_or(0, |g| g + 1);
        if at == out.len() {
            out.push(Vec::new());
        }
        out[at].push((n, *b));
    }
    out
}

/// What was drawn since the last barrier.
#[derive(Debug)]
pub(super) struct Drawn(Vec<PixelBox>);

impl Default for Drawn {
    /// Something that is not known.
    fn default() -> Self {
        Self(vec![PixelBox::ALL])
    }
}

impl Drawn {
    /// Whether the triangles `group`, which are drawn next, need a barrier
    /// before them.
    pub fn next(&mut self, group: impl Iterator<Item = PixelBox> + Clone) -> bool {
        let touches = group.clone().any(|b| self.0.iter().any(|d| d.touches(b)));
        if touches {
            self.0.clear();
        }
        self.0.extend(group);
        if self.0.len() > MAX_DRAWN {
            self.unknown();
        }
        touches
    }

    /// Something is drawn whose place is not known.
    pub fn unknown(&mut self) {
        self.0 = vec![PixelBox::ALL];
    }
}

/// Whether the vertex shader `vs` can run one more time, ahead of the draw, for
/// the positions alone, and the fragment shader `fs` needs only an order in
/// each pixel. What samples a texture is left out, because the job's
/// textures are filled later, and what stores or counts, because it would do so
/// two times.
pub(super) fn measured(vs: &Shader, fs: &Shader, topology: Topology) -> bool {
    let list = matches!(topology, Topology::Triangles | Topology::Rectangles);
    let alone = !vs.stores
        && !vs.writes_memory
        && vs.probe.is_none()
        && !vs.computed_push
        && !vs.steps
        && !vs.texture_check
        && !vs.call_check
        && vs.textures.is_empty()
        && vs.table.is_empty();
    let own_pixel = !fs.attachments.is_empty()
        && !fs.writes_memory
        && !fs.depth_input
        && !fs.stencil_input;
    list && alone && own_pixel && vs.position && !vs.layer
}

/// A draw whose positions are captured, and where.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Capture {
    pub draw: usize,
    pub at: u64,
    pub bytes: u64,
}

/// The draws of a render whose positions are captured.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Captures {
    pub draws: Vec<Capture>,
    pub bytes: u64,
}

/// The triangles of a draw in groups.
pub(super) struct Measured {
    pub groups: Vec<Vec<(u32, PixelBox)>>,
}

/// The draws of `plan` to measure. `None` keeps the order of the guest in the
/// whole render: for a probe, which needs no order, for a render that writes
/// guest memory, which a vertex shader could read, and for one of no more than
/// `few` triangles. `ready` says whether the host has the pipeline for a draw.
pub(super) fn captures(
    plan: &Plan,
    probe: bool,
    few: u32,
    ready: impl Fn(usize) -> bool,
) -> Option<Captures> {
    // A fragment shader may have a memory barrier alone, which stores nothing.
    let stores = plan.draws.iter().any(|d| plan.shaders[d.vs].stores);
    if probe || stores || plan.writes_memory() {
        return None;
    }
    let mut out = Captures {
        draws: Vec::new(),
        bytes: 0,
    };
    let mut triangles = 0u32;
    for (n, d) in plan.draws.iter().enumerate() {
        let many = triangles_of(d);
        let known = measured(&plan.shaders[d.vs], &plan.shaders[d.fs], d.topology)
            && d.viewports.len() == 1
            && d.scissors.len() == 1
            && !d.indices.as_ref().is_some_and(|i| i.restart);
        if !known || many == 0 || many > MAX_TRIANGLES || !ready(n) {
            continue;
        }
        let bytes = u64::from(many) * TRIANGLE_BYTES as u64;
        out.draws.push(Capture {
            draw: n,
            at: out.bytes,
            bytes,
        });
        out.bytes += bytes;
        triangles = triangles.saturating_add(many);
    }
    (triangles > few).then_some(out)
}

/// The triangles of `d`, a list, over all its instances.
fn triangles_of(d: &Draw) -> u32 {
    (d.count / 3).saturating_mul(d.instances)
}

impl Captures {
    /// The groups of each draw of `plan` from the captured `positions`, `None`
    /// for one that was not measured.
    pub fn measure(&self, plan: &Plan, positions: &[u8]) -> Vec<Option<Measured>> {
        let mut out: Vec<Option<Measured>> = plan.draws.iter().map(|_| None).collect();
        for c in &self.draws {
            let d = &plan.draws[c.draw];
            let bytes = &positions[c.at as usize..(c.at + c.bytes) as usize];
            let (triangles, _) = bytes.as_chunks::<TRIANGLE_BYTES>();
            let boxes: Vec<PixelBox> = triangles
                .iter()
                .map(|t| {
                    let float = |at: usize| {
                        f32::from_le_bytes([t[at], t[at + 1], t[at + 2], t[at + 3]])
                    };
                    let corners = [0, 1, 2].map(|v| [0, 1, 2, 3].map(|c| float(16 * v + 4 * c)));
                    let rectangle = d.topology == Topology::Rectangles;
                    box_of(corners, rectangle, &d.viewports[0], d.scissors[0])
                })
                .collect();
            out[c.draw] = Some(Measured {
                groups: groups(&boxes),
            });
        }
        out
    }
}

#[cfg(test)]
#[path = "apart_tests.rs"]
mod tests;
