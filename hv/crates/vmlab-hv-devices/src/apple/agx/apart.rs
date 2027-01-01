//! The triangles of a draw that may be drawn at the same time (G2654, card
//! #3682).
//!
//! A fragment shader that reads its own pixel of the tile must see what the
//! triangles before it wrote there. The host orders no such read inside a
//! draw, so each triangle was a draw of its own with a barrier before it. Only
//! triangles that share a pixel need that order. So the renderer first has the
//! host's vertex stage write the positions of the vertices
//! (`Gpu::capture`), in the submission of the job's probe where there is one,
//! and this module finds from them, for each triangle, a box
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

use std::sync::Arc;

use vmlab_hv_agx::translate::general::{General, forms};

use super::draw::{self, Draw, Plan, Shader, Topology};

/// The farthest place of a corner, in pixels from the origin, whose box is
/// taken as known.
const FARTHEST: f64 = 16384.0;
/// What the host's rounding can move a corner by, and more, in pixels.
const MARGIN: f64 = 1.0;
/// The most triangles of a draw that are compared, each with each other. A
/// draw of more keeps a barrier before each.
const MAX_TRIANGLES: u32 = 1024;
/// The most triangles of a render that are measured, which bounds the memory
/// and the time for them. The draws after them keep a barrier before each.
const MAX_MEASURED: u32 = 16 * MAX_TRIANGLES;
/// The most triangles that are remembered since the last barrier.
const MAX_DRAWN: usize = 1024;
/// A render that has no more triangles than this is not measured in a submission
/// of its own, which would take longer than the barriers. A probe measures in
/// its submission, whatever the count.
pub(super) const FEW_TRIANGLES: u32 = 8;
/// The bytes of a vertex's position: four floats.
const POSITION_BYTES: usize = 16;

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
            if at.is_nan() || at.abs() > FARTHEST {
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
/// the positions alone. What samples a texture is left out, because the job's
/// textures are filled later, and what stores, because it would do so two
/// times. The steps of a loop are counted apart (`Gpu::capture`).
pub(super) fn has_places(vs: &Shader, topology: Topology) -> bool {
    matches!(topology, Topology::Triangles | Topology::Rectangles)
        && vs.position
        && !vs.layer
        && !vs.stores
        && !vs.writes_memory
        && vs.probe.is_none()
        && !vs.computed_push
        && !vs.texture_check
        && !vs.call_check
        && vs.textures.is_empty()
        && vs.table.is_empty()
}

/// Whether the fragment shader `fs` reads the tile, and needs only an order in
/// each pixel.
pub(super) fn reads_own_pixel(fs: &Shader) -> bool {
    !fs.attachments.is_empty() && !fs.writes_memory && !fs.depth_input && !fs.stencil_input
}

/// Whether the vertex shaders of `plan` read what no draw of the render
/// writes. Else the positions could change between the draws, and the render
/// keeps the order of the guest. A fragment shader with a memory barrier alone
/// writes nothing.
fn still(plan: &Plan) -> bool {
    !plan.writes_memory() && !plan.draws.iter().any(|d| plan.shaders[d.vs].stores)
}

/// A draw whose positions are captured, and where.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Capture {
    pub draw: usize,
    pub at: u64,
    pub bytes: u64,
    /// The bytes of a vertex, whose first are the position.
    pub vertex: usize,
}

/// The draws of a render whose positions are captured.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Captures {
    pub draws: Vec<Capture>,
    pub bytes: u64,
}

/// The triangles of a draw in groups, and what gave them their places.
#[derive(Debug)]
pub(super) struct Measured {
    pub groups: Vec<Vec<(u32, PixelBox)>>,
    spirv: Arc<Vec<u32>>,
    uniforms: Vec<u8>,
    general: Option<Arc<General>>,
    draw: Draw,
    /// Card #3851: the vertices of the triangles, all that the general vertex
    /// shader gave out; none for a translated one.
    pub vertices: Vec<u8>,
}

impl Measured {
    /// Whether draw `d` of `plan` has the same triangles in the same places:
    /// the draws of a probe and those after it do.
    fn is_of(&self, plan: &Plan, d: &Draw) -> bool {
        let (vs, of) = (&plan.shaders[d.vs], &self.draw);
        vs.spirv == self.spirv
            && vs.uniforms == self.uniforms
            && records(&vs.general) == records(&self.general)
            && d.topology == of.topology
            && (d.count, d.instances, d.start) == (of.count, of.instances, of.start)
            && d.indices == of.indices
            && d.viewports == of.viewports
            && d.scissors == of.scissors
    }
}

fn records(general: &Option<Arc<General>>) -> Option<&[u32]> {
    general.as_ref().map(|g| &g.records[..])
}

/// The measured draws of a job, by their number.
pub(super) type Places = Vec<Option<Arc<Measured>>>;

/// What of `places` holds for the draws of `plan`: those that read their pixel
/// and are drawn in groups.
pub(super) fn in_groups(plan: &Plan, places: &Places) -> Places {
    let still = still(plan);
    let of = |(n, d): (usize, &Draw)| {
        let known = places.get(n)?.as_ref()?;
        let fits = still && reads_own_pixel(&plan.shaders[d.fs]) && known.is_of(plan, d);
        fits.then(|| known.clone())
    };
    plan.draws.iter().enumerate().map(of).collect()
}

/// The draws of `plan` to measure: of a `probe` each that has places, because
/// which of them read the tile is known after it, and else those that read it.
/// `None` where that is no more than `few` triangles, or where the render
/// writes guest memory. `ready` says whether the host has the pipeline for a
/// draw.
pub(super) fn captures(
    plan: &Plan,
    probe: bool,
    few: u32,
    ready: impl Fn(usize) -> bool,
) -> Option<Captures> {
    if !still(plan) {
        return None;
    }
    let mut out = Captures {
        draws: Vec::new(),
        bytes: 0,
    };
    let mut triangles = 0u32;
    for (n, d) in plan.draws.iter().enumerate() {
        let many = triangles_of(d);
        let known = has_places(&plan.shaders[d.vs], d.topology)
            && (probe || reads_own_pixel(&plan.shaders[d.fs]))
            && d.viewports.len() == 1
            && d.scissors.len() == 1
            && !d.indices.as_ref().is_some_and(|i| i.restart);
        if !known || many == 0 || many > MAX_TRIANGLES.min(MAX_MEASURED - triangles) || !ready(n) {
            continue;
        }
        let vertex = match plan.shaders[d.vs].general {
            Some(_) => 4 * forms::VERTEX_FLOATS as usize,
            None => POSITION_BYTES,
        };
        let bytes = u64::from(many) * 3 * vertex as u64;
        out.draws.push(Capture {
            draw: n,
            at: out.bytes,
            bytes,
            vertex,
        });
        out.bytes += bytes;
        triangles += many;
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
    pub fn measure(&self, plan: &Plan, positions: &[u8]) -> Places {
        let mut out: Places = plan.draws.iter().map(|_| None).collect();
        for c in &self.draws {
            let d = &plan.draws[c.draw];
            let bytes = &positions[c.at as usize..(c.at + c.bytes) as usize];
            let boxes: Vec<PixelBox> = bytes
                .chunks_exact(3 * c.vertex)
                .map(|t| {
                    let float =
                        |at: usize| f32::from_le_bytes([t[at], t[at + 1], t[at + 2], t[at + 3]]);
                    let corners =
                        [0, 1, 2].map(|v| [0, 1, 2, 3].map(|n| float(c.vertex * v + 4 * n)));
                    let rectangle = d.topology == Topology::Rectangles;
                    box_of(corners, rectangle, &d.viewports[0], d.scissors[0])
                })
                .collect();
            out[c.draw] = Some(Arc::new(Measured {
                groups: groups(&boxes),
                spirv: plan.shaders[d.vs].spirv.clone(),
                uniforms: plan.shaders[d.vs].uniforms.clone(),
                general: plan.shaders[d.vs].general.clone(),
                draw: d.clone(),
                vertices: match plan.shaders[d.vs].general {
                    Some(_) => bytes.to_vec(),
                    None => Vec::new(),
                },
            }));
        }
        out
    }
}

#[cfg(test)]
#[path = "apart_tests.rs"]
mod tests;
