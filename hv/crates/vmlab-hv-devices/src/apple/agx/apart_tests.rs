use super::*;

const VIEW: draw::Viewport = draw::Viewport {
    x: 0.0,
    y: 0.0,
    width: 256.0,
    height: 256.0,
    min_depth: 0.0,
    max_depth: 1.0,
};
const WHOLE: draw::Rect = (0, 0, 256, 256);

/// A corner at `x` and `y` in pixels.
fn at(x: f32, y: f32) -> [f32; 4] {
    [x / 128.0 - 1.0, y / 128.0 - 1.0, 0.0, 1.0]
}

fn triangle(corners: [(f32, f32); 3]) -> PixelBox {
    box_of(corners.map(|(x, y)| at(x, y)), false, &VIEW, WHOLE)
}

/// The two triangles of a quad from `x`, `y`, 20 pixels a side.
fn quad(x: f32, y: f32) -> [PixelBox; 2] {
    let (a, b, c, d) = ((x, y), (x + 20.0, y), (x, y + 20.0), (x + 20.0, y + 20.0));
    [triangle([a, b, c]), triangle([b, d, c])]
}

fn numbers(boxes: &[PixelBox]) -> Vec<Vec<u32>> {
    let named = |g: Vec<(u32, PixelBox)>| g.into_iter().map(|(n, _)| n).collect();
    groups(boxes).into_iter().map(named).collect()
}

#[test]
fn a_box_holds_the_rounding_and_the_helper_pixels() {
    let b = triangle([(100.0, 60.0), (120.0, 60.0), (100.0, 80.0)]);
    // One pixel for the rounding and one for a helper pixel.
    let wide = PixelBox {
        x0: 98,
        y0: 58,
        x1: 122,
        y1: 82,
    };
    assert_eq!(b, wide);
}

#[test]
fn triangles_that_share_an_edge_or_a_corner_touch() {
    let [a, b] = quad(40.0, 40.0);
    assert!(a.touches(b) && b.touches(a));
    let corner = triangle([(60.0, 60.0), (80.0, 60.0), (60.0, 80.0)]);
    assert!(b.touches(corner));
    assert!(!a.touches(quad(100.0, 40.0)[0]));
}

/// The seam of two quads side by side: the helper pixels of the one lie in the
/// other. Three pixels between them are not enough, four are.
#[test]
fn quads_that_nearly_meet_touch() {
    let left = quad(40.0, 40.0)[0];
    for (gap, touches) in [(0.0, true), (1.0, true), (3.0, true), (4.0, false)] {
        assert_eq!(left.touches(quad(60.0 + gap, 40.0)[0]), touches, "{gap}");
    }
}

#[test]
fn a_place_that_is_not_known_touches_everything() {
    let good = [at(1.0, 1.0), at(9.0, 1.0), at(1.0, 9.0)];
    let with = |c: [f32; 4]| box_of([good[0], good[1], c], false, &VIEW, WHOLE);
    for bad in [
        [0.0, 0.0, 0.0, -1.0],
        [0.0, 0.0, 0.0, 0.0],
        [0.0, 0.0, 0.0, f32::NAN],
        [0.0, 0.0, 0.0, f32::INFINITY],
        [0.0, 0.0, 0.0, 1e-40],
        [f32::NAN, 0.0, 0.0, 1.0],
        [f32::INFINITY, 0.0, 0.0, 1.0],
        [1000.0, 0.0, 0.0, 1.0],
        [0.0, -1000.0, 0.0, 1.0],
    ] {
        assert_eq!(with(bad), PixelBox::ALL, "{bad:?}");
    }
    assert!(PixelBox::ALL.touches(triangle([(200.0, 200.0), (210.0, 200.0), (200.0, 210.0)])));
    assert!(PixelBox::ALL.touches(PixelBox::ALL));
}

#[test]
fn the_scissor_cuts_a_box_and_a_helper_pixel_can_lie_outside_it() {
    let corners = [at(10.0, 10.0), at(200.0, 10.0), at(10.0, 200.0)];
    let b = box_of(corners, false, &VIEW, (50, 60, 10, 20));
    let cut = PixelBox {
        x0: 49,
        y0: 59,
        x1: 61,
        y1: 81,
    };
    assert_eq!(b, cut);
    let outside = box_of(corners, false, &VIEW, (230, 230, 10, 10));
    assert!(!outside.touches(PixelBox::ALL));
}

#[test]
fn a_viewport_that_counts_up_gives_the_same_box() {
    let up = draw::Viewport {
        y: 256.0,
        height: -256.0,
        ..VIEW
    };
    let corners = [at(100.0, 60.0), at(120.0, 60.0), at(100.0, 80.0)];
    let turned = corners.map(|[x, y, z, w]| [x, -y, z, w]);
    let box_up = box_of(turned, false, &up, WHOLE);
    assert_eq!(box_up, box_of(corners, false, &VIEW, WHOLE));
}

/// The fourth corner of a rectangle whose sides are not along the axes, and
/// one with two values of `w`.
#[test]
fn a_rectangle_has_its_fourth_corner() {
    let corners = [at(100.0, 100.0), at(140.0, 120.0), at(120.0, 140.0)];
    let b = box_of(corners, true, &VIEW, WHOLE);
    assert_eq!((b.x1, b.y1), (162, 162));
    let mut other = corners;
    other[1] = other[1].map(|v| v * 2.0);
    assert_eq!(box_of(other, true, &VIEW, WHOLE), PixelBox::ALL);
    assert_ne!(box_of(other, false, &VIEW, WHOLE), PixelBox::ALL);
}

#[test]
fn apart_quads_need_one_barrier_between_their_halves() {
    let boxes: Vec<PixelBox> = [(10.0, 10.0), (60.0, 10.0), (110.0, 10.0)]
        .into_iter()
        .flat_map(|(x, y)| quad(x, y))
        .collect();
    assert_eq!(numbers(&boxes), [[0, 2, 4], [1, 3, 5]]);
}

#[test]
fn a_strip_over_itself_keeps_its_order() {
    let boxes = [quad(10.0, 10.0)[0]; 5];
    assert_eq!(numbers(&boxes), [[0], [1], [2], [3], [4]]);
}

#[test]
fn a_triangle_that_is_not_known_stands_alone() {
    let mut boxes = vec![quad(10.0, 10.0)[0], quad(60.0, 10.0)[0]];
    boxes.push(PixelBox::ALL);
    boxes.extend([quad(110.0, 10.0)[0], quad(160.0, 10.0)[0]]);
    assert_eq!(numbers(&boxes), [vec![0, 1], vec![2], vec![3, 4]]);
}

/// Of many boxes made by a counter: each pair that touches is in two groups in
/// the order of the guest, and each triangle is there one time.
#[test]
fn a_pair_that_touches_is_never_in_one_group() {
    let mut state = 1u32;
    let mut random = |below: u32| {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (state >> 16) % below
    };
    for _ in 0..50 {
        let boxes: Vec<PixelBox> = (0..60)
            .map(|_| {
                let (x, y) = (random(240) as i32, random(240) as i32);
                PixelBox {
                    x0: x,
                    y0: y,
                    x1: x + 1 + random(40) as i32,
                    y1: y + 1 + random(40) as i32,
                }
            })
            .collect();
        let mut group_of = [None; 60];
        for (g, group) in groups(&boxes).iter().enumerate() {
            for (n, _) in group {
                assert_eq!(group_of[*n as usize].replace(g), None);
            }
        }
        for later in 0..60 {
            for before in 0..later {
                if boxes[before].touches(boxes[later]) {
                    assert!(group_of[before].unwrap() < group_of[later].unwrap());
                }
            }
        }
    }
}

#[test]
fn a_barrier_stands_only_before_a_group_that_touches_one_drawn_since_the_last() {
    let mut drawn = Drawn::default();
    let next = |drawn: &mut Drawn, b: &[PixelBox]| drawn.next(b.iter().copied());
    let (left, right) = (quad(10.0, 10.0), quad(60.0, 10.0));
    // What was drawn first is not known.
    assert!(next(&mut drawn, &left[..1]));
    assert!(!next(&mut drawn, &right[..1]));
    assert!(next(&mut drawn, &left[1..]));
    // The barrier covers the right one too.
    assert!(!next(&mut drawn, &right[1..]));
    drawn.unknown();
    assert!(next(&mut drawn, &quad(160.0, 160.0)[..1]));
    // Past the most that is remembered, nothing is known.
    let far = [quad(200.0, 200.0)[0]; MAX_DRAWN];
    assert!(!next(&mut drawn, &far));
    assert!(next(&mut drawn, &right[..1]));
}

/// A plan of one draw of 12 triangles that is measured, after `change`.
fn plan_with(change: impl FnOnce(&mut Shader, &mut Shader, &mut Draw)) -> Plan {
    let mut vs = Shader {
        position: true,
        ..Shader::none()
    };
    let mut fs = Shader {
        attachments: vec![0],
        ..Shader::none()
    };
    let mut d = super::super::probe_set_tests::a_draw(0, 1);
    d.count = 36;
    change(&mut vs, &mut fs, &mut d);
    Plan {
        shaders: vec![vs, fs],
        draws: vec![d],
        ..Plan::default()
    }
}

fn is_measured(plan: &Plan) -> bool {
    captures(plan, false, FEW_TRIANGLES, |_| true).is_some()
}

#[test]
fn a_draw_that_reads_its_pixel_is_measured() {
    let plan = plan_with(|_, _, d| d.instances = 2);
    let captured = captures(&plan, false, FEW_TRIANGLES, |_| true).unwrap();
    let whole = Capture {
        draw: 0,
        at: 0,
        bytes: 24 * 48,
        vertex: 16,
    };
    assert_eq!(captured.draws, [whole]);
    // A memory barrier alone changes no memory (G2650).
    assert!(is_measured(&plan_with(|_, fs, _| fs.stores = true)));
}

/// Each case whose triangles have no known place, or that needs more than the
/// order of a pixel, keeps the order of the guest.
#[test]
fn a_draw_that_is_not_clear_keeps_its_order() {
    type Change = fn(&mut Shader, &mut Shader, &mut Draw);
    let kept: [(&str, Change); 17] = [
        ("the tile is not read", |_, fs, _| fs.attachments.clear()),
        ("a store", |_, fs, _| fs.writes_memory = true),
        ("depth is read", |_, fs, _| fs.depth_input = true),
        ("stencil is read", |_, fs, _| fs.stencil_input = true),
        ("a vertex shader stores", |vs, _, _| vs.stores = true),
        ("a vertex shader writes", |vs, _, _| vs.writes_memory = true),
        ("no position", |vs, _, _| vs.position = false),
        ("a layer", |vs, _, _| vs.layer = true),
        ("a computed texture", |vs, _, _| vs.computed_push = true),
        ("points", |_, _, d| d.topology = Topology::Points),
        ("lines", |_, _, d| d.topology = Topology::Lines),
        ("a strip", |_, _, d| d.topology = Topology::TriangleStrip),
        ("two viewports", |_, _, d| {
            d.viewports.push(d.viewports[0]);
            d.scissors.push(d.scissors[0]);
        }),
        ("a restart", |_, _, d| {
            d.indices = Some(draw::IndexData {
                bytes: vec![0; 72],
                wide: false,
                restart: true,
            });
        }),
        ("too many triangles", |_, _, d| d.instances = 86),
        ("an overflow", |_, _, d| d.instances = u32::MAX),
        ("few triangles", |_, _, d| d.count = 24),
    ];
    for (what, change) in kept {
        assert!(!is_measured(&plan_with(change)), "{what}");
    }
    let plan = plan_with(|_, _, _| {});
    assert!(captures(&plan, false, FEW_TRIANGLES, |_| false).is_none());
}

/// The renders of many triangles are measured up to a bound, and the draws
/// after it keep their order.
#[test]
fn a_render_is_measured_up_to_a_bound() {
    let mut plan = plan_with(|_, _, d| d.instances = 85);
    plan.draws = vec![plan.draws[0].clone(); 20];
    let captured = captures(&plan, true, 0, |_| true).unwrap();
    // 1020 triangles in each draw.
    assert_eq!(captured.draws.len(), 16);
    assert_eq!(captured.bytes, 16 * 1020 * 48);
}

/// What a probe measures holds for the same draw after it, and for no other.
#[test]
fn the_places_of_a_probe_are_those_of_its_draws() {
    let probe = plan_with(|vs, fs, _| {
        vs.steps = true;
        // Whether the draw reads the tile is not known yet.
        fs.attachments.clear();
    });
    let captured = captures(&probe, true, 0, |_| true).unwrap();
    let places = captured.measure(&probe, &vec![0; captured.bytes as usize]);
    let used = |change: fn(&mut Shader, &mut Shader, &mut Draw)| {
        let plan = plan_with(|vs, fs, d| {
            vs.steps = true;
            change(vs, fs, d);
        });
        in_groups(&plan, &places)[0].is_some()
    };
    assert!(used(|_, _, _| {}));
    assert!(!used(|_, fs, _| fs.attachments.clear()));
    assert!(!used(|_, fs, _| fs.writes_memory = true));
    assert!(!used(|vs, _, _| vs.uniforms[3] = 1));
    assert!(!used(|vs, _, _| vs.spirv = Arc::new(vec![1])));
    assert!(!used(|_, _, d| d.start = 1));
    assert!(!used(|_, _, d| d.instances = 2));
    assert!(!used(|_, _, d| d.scissors[0].0 = 1));
}

/// A position that the host did not write is not known.
#[test]
fn an_unwritten_position_touches_everything() {
    let plan = plan_with(|_, _, _| {});
    let captured = captures(&plan, false, FEW_TRIANGLES, |_| true).unwrap();
    let measured = captured.measure(&plan, &vec![0; captured.bytes as usize]);
    let groups = &measured[0].as_ref().unwrap().groups;
    assert_eq!(groups.len(), 12);
    assert!(groups.iter().all(|g| g[0].1 == PixelBox::ALL));
}
