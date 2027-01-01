use super::*;

/// GZ34a: the parts of a line wider than the host's widest. 16 pixels on
/// RADV's 8 is two lines 8 wide, 4 pixels to either side; 10 is two of 5;
/// 11, a prime past 8, is 11 lines one pixel wide; a line the host draws
/// whole has no parts.
#[test]
fn a_line_wider_than_the_host_is_cut_into_the_fewest_parts_that_divide_it() {
    let parts = |w: f32, most: f32| LineParts::of(w, most, &[(64.0, -32.0)]);
    let p = parts(16.0, 8.0).unwrap();
    assert_eq!((p.width, p.part, p.count()), (16, 8, 2));
    assert_eq!((p.offset(0), p.offset(1)), (-4.0, 4.0));
    assert_eq!(p.scales[0], [32.0f32.to_bits(), 16.0f32.to_bits()]);
    assert_eq!((p.views, p.scales[1]), (1, [0, 0]));
    // GZ34d: an even width takes even parts, which move by whole pixels:
    // 10 is five of 2, not two of 5 at -2.5 and 2.5; 14 seven of 2; 12
    // two of 6; an odd width odd parts, 15 three of 5 at -5, 0 and 5.
    let p = parts(10.0, 8.0).unwrap();
    assert_eq!(
        (p.part, p.count(), p.offset(0), p.offset(4)),
        (2, 5, -4.0, 4.0)
    );
    assert_eq!(parts(14.0, 8.0).unwrap().part, 2);
    assert_eq!(parts(12.0, 8.0).unwrap().part, 6);
    assert_eq!(parts(6.0, 4.0).unwrap().part, 2);
    let p = parts(15.0, 8.0).unwrap();
    assert_eq!(
        (p.part, p.offset(0), p.offset(1), p.offset(2)),
        (5, -5.0, 0.0, 5.0)
    );
    for w in 2..=16u32 {
        for most in 1..w {
            let p = parts(w as f32, most as f32).unwrap();
            let whole = (0..p.count()).all(|k| p.offset(k).fract() == 0.0);
            let even_fits = !w.is_multiple_of(2)
                || (2..=most).any(|q| q.is_multiple_of(2) && w.is_multiple_of(q));
            assert_eq!(whole, even_fits, "{w} on {most}");
        }
    }
    let p = parts(11.0, 8.0).unwrap();
    assert_eq!(
        (p.part, p.count(), p.offset(0), p.offset(10)),
        (1, 11, -5.0, 5.0)
    );
    // Four viewports for two parts: along x, then along y.
    let p = parts(16.0, 8.0).unwrap();
    assert_eq!(p.viewports(), 4);
    let moves: Vec<(u32, (f32, f32))> = (0..4).map(|at| p.viewport(at)).collect();
    assert_eq!(
        moves,
        [
            (0, (-4.0, 0.0)),
            (0, (4.0, 0.0)),
            (0, (0.0, -4.0)),
            (0, (0.0, 4.0))
        ]
    );
    // GZ34d: in three viewports, four moves of each, in the order of the
    // draw's viewports.
    let p = LineParts::of(16.0, 8.0, &[(64.0, 64.0), (32.0, 16.0), (8.0, 8.0)]).unwrap();
    assert_eq!((p.views, p.viewports()), (3, 12));
    assert_eq!(p.scales[1], [16.0f32.to_bits(), 8.0f32.to_bits()]);
    assert_eq!(p.viewport(5), (1, (4.0, 0.0)));
    assert_eq!(p.viewport(11), (2, (0.0, 4.0)));
    // Mesa's width word steps by a sixteenth: 15.9375 is a line 16 wide.
    assert_eq!(parts(15.9375, 8.0).unwrap().width, 16);
    assert_eq!(parts(8.0, 8.0), None);
    assert_eq!(parts(5.0, 8.0), None);
    assert_eq!(parts(16.0, 255.0), None);
}

/// The pixels of a Bresenham line `width` pixels wide from `a` to `b` in
/// window coordinates, by the rule of Vulkan and GL: the segment moved by
/// `-(width - 1) / 2` across its minor axis and drawn one pixel wide (the
/// pixel of each column whose square the line crosses at the column's
/// centre, the columns of centres in `[a, b)` on the major axis), with a
/// run of `width` pixels across the minor axis from each.
fn bresenham(a: (f32, f32), b: (f32, f32), width: u32, shift: f32) -> Vec<(i32, i32)> {
    let x_major = (b.0 - a.0).abs() >= (b.1 - a.1).abs();
    // Swap to an x-major line, and back at the end.
    let (a, b) = if x_major {
        (a, b)
    } else {
        ((a.1, a.0), (b.1, b.0))
    };
    let (a, b) = if a.0 <= b.0 { (a, b) } else { (b, a) };
    let lift = shift - (width as f32 - 1.0) / 2.0;
    let mut out = Vec::new();
    let first = (a.0 - 0.5).ceil() as i32;
    let mut x = first;
    while (x as f32 + 0.5) < b.0 {
        let c = x as f32 + 0.5;
        let y = a.1 + (b.1 - a.1) * (c - a.0) / (b.0 - a.0) + lift;
        let row = y.floor() as i32;
        for r in row..row + width as i32 {
            out.push(if x_major { (x, r) } else { (r, x) });
        }
        x += 1;
    }
    out.sort();
    out
}

/// GZ34a: a line 16 pixels wide drawn as its parts gives the pixels of
/// the line drawn whole, each pixel once, for horizontal, vertical,
/// shallow and steep diagonal lines in both directions, and their ends,
/// on hosts whose widest is 8 (two parts), 5 (sixteen of one, no wider
/// divisor) and 4.
#[test]
fn a_wide_bresenham_line_drawn_in_parts_gives_the_pixels_of_the_whole_line() {
    let lines = [
        ((3.25, 20.5), (60.75, 20.5)),  // horizontal
        ((30.5, 2.25), (30.5, 61.0)),   // vertical
        ((2.3, 10.7), (61.1, 29.4)),    // shallow
        ((61.1, 29.4), (2.3, 10.7)),    // shallow, the other way
        ((12.6, 3.1), (29.9, 60.2)),    // steep
        ((40.2, 59.8), (21.4, 1.9)),    // steep, the other way
        ((4.5, 4.5), (50.5, 50.5)),     // the diagonal, x-major
        ((10.0, 50.25), (50.0, 12.75)), // shallow downward
    ];
    for most in [8.0, 5.0, 4.0] {
        let parts = LineParts::of(16.0, most, &[(64.0, 64.0)]).unwrap();
        for (a, b) in lines {
            let whole = bresenham(a, b, 16, 0.0);
            let mut drawn: Vec<(i32, i32)> = (0..parts.count())
                .flat_map(|k| bresenham(a, b, parts.part, parts.offset(k)))
                .collect();
            drawn.sort();
            assert_eq!(drawn, whole, "{a:?} to {b:?} on a widest of {most}");
        }
    }
}

/// GZ34d (N2 of #2268): by the rule of Vulkan and GL, a line whose parts
/// are an odd number of pixels wide, so each part of an even width moves
/// a whole and a half pixels (10 as two parts of 5 at -2.5 and 2.5, 14 two
/// of 7, 6 two of 3; 15 three of 5 and 9 three of 3 move by whole pixels),
/// gives the pixels of the line drawn whole, each pixel once, as the even
/// parts of the test above do; and so do the ends on a pixel's centre or
/// edge. The rule moves the line by `-(w - 1) / 2` before it takes the
/// ends, so a part's ends fall on the same fraction as the whole line's.
/// Lavapipe takes the ends on the unmoved line instead, so on it the
/// half-pixel parts differ at the ends, and `LineParts::of` chooses parts
/// that move by whole pixels (render test of GZ34d).
#[test]
fn a_wide_line_in_parts_of_an_odd_width_gives_the_pixels_of_the_whole_line() {
    let lines = [
        ((3.25, 20.5), (60.75, 20.5)),
        ((30.5, 2.25), (30.5, 61.0)),
        ((2.3, 10.7), (61.1, 29.4)),
        ((61.1, 29.4), (2.3, 10.7)),
        ((12.6, 3.1), (29.9, 60.2)),
        ((40.2, 59.8), (21.4, 1.9)),
        ((4.5, 4.5), (50.5, 50.5)),
        ((10.0, 50.25), (50.0, 12.75)),
        // Ends on a pixel's centre and on its edge, both axes.
        ((20.5, 3.5), (30.5, 60.0)),
        ((7.0, 40.0), (58.5, 22.5)),
    ];
    for (width, part) in [(10, 5), (14, 7), (15, 5), (6, 3), (9, 3)] {
        // The parts as such, not as `LineParts::of` now chooses them.
        let parts = LineParts {
            width,
            part,
            ..LineParts::of(16.0, 8.0, &[(64.0, 64.0)]).unwrap()
        };
        let most = part;
        for (a, b) in lines {
            let whole = bresenham(a, b, width, 0.0);
            let mut drawn: Vec<(i32, i32)> = (0..parts.count())
                .flat_map(|k| bresenham(a, b, parts.part, parts.offset(k)))
                .collect();
            drawn.sort();
            assert_eq!(drawn, whole, "{a:?} to {b:?} on a widest of {most}");
        }
    }
}

/// `spirv-val` on a module for Vulkan 1.2, where the tool is installed.
pub(in crate::translate) fn spirv_valid(words: &[u32], name: &str) {
    if std::process::Command::new("spirv-val")
        .arg("--version")
        .output()
        .is_err()
    {
        return;
    }
    let path =
        std::env::temp_dir().join(format!("vmlab-agx-lines-{}-{name}.spv", std::process::id()));
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    std::fs::write(&path, bytes).unwrap();
    let out = std::process::Command::new("spirv-val")
        .args(["--target-env", "vulkan1.2"])
        .arg(&path)
        .output()
        .unwrap();
    let _ = std::fs::remove_file(&path);
    assert!(
        out.status.success(),
        "{name}: {}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// GZ34a: the geometry shader of the parts is valid SPIR-V, with nothing
/// to pass through and with varyings, clip distances and the primitive
/// ID, and runs one invocation a part on lines into line strips of two.
#[test]
fn the_geometry_shader_of_the_parts_is_one_invocation_a_part() {
    let parts = LineParts::of(16.0, 8.0, &[(64.0, 64.0)]).unwrap();
    let bare = wide_lines(&LineStage::default(), &parts);
    spirv_valid(&bare, "bare");
    let varyings = [(1, 0), (1, 1), (2, 3)];
    let full = wide_lines(
        &LineStage {
            varyings: &varyings,
            clip_distances: 2,
            primitive_id: true,
            layer: None,
        },
        &parts,
    );
    spirv_valid(&full, "full");
    let modes: Vec<Vec<u32>> = crate::spirv::instructions(&full)
        .unwrap()
        .into_iter()
        .filter(|i| (i[0] & 0xffff) as u16 == op::EXECUTION_MODE)
        .map(|i| i[2..].to_vec())
        .collect();
    assert_eq!(
        modes,
        [
            vec![MODE_INVOCATIONS, 2],
            vec![MODE_INPUT_LINES],
            vec![MODE_OUTPUT_VERTICES, 2],
            vec![MODE_OUTPUT_LINE_STRIP],
        ]
    );
}

/// GZ34d: the geometry shader of a draw whose vertex shader picks the
/// layer and the viewport, among three viewports: valid SPIR-V, reading the
/// float of the two at its place and writing `Layer` (built-in 9).
#[test]
fn the_geometry_shader_of_the_parts_carries_the_layer_and_the_viewport() {
    let parts = LineParts::of(16.0, 8.0, &[(64.0, 64.0), (32.0, 32.0), (16.0, 64.0)]).unwrap();
    let varyings = [(1, 0), (1, 2)];
    let words = wide_lines(
        &LineStage {
            varyings: &varyings,
            clip_distances: 0,
            primitive_id: false,
            layer: Some((1, 1)),
        },
        &parts,
    );
    spirv_valid(&words, "layer");
    let decorations: Vec<Vec<u32>> = crate::spirv::instructions(&words)
        .unwrap()
        .into_iter()
        .filter(|i| (i[0] & 0xffff) as u16 == op::DECORATE)
        .map(|i| i[2..].to_vec())
        .collect();
    assert!(decorations.contains(&vec![num::DEC_BUILTIN, BUILTIN_LAYER]));
    assert!(decorations.contains(&vec![num::DEC_COMPONENT, 1]));
    // One viewport and no layer: no `Layer`.
    let bare = wide_lines(&LineStage::default(), &parts);
    spirv_valid(&bare, "views");
    assert!(
        !crate::spirv::instructions(&bare)
            .unwrap()
            .iter()
            .any(|i| (i[0] & 0xffff) as u16 == op::DECORATE
                && i[2..] == [num::DEC_BUILTIN, BUILTIN_LAYER])
    );
}

/// Card #3864: the geometry shader of lines with the general shader is valid, gives
/// out one line, and writes every input of the fragment module: the varyings of the
/// vertex shader from it, the others and every plane as 0.
#[test]
fn a_line_with_the_general_shader_has_every_input_of_its_module() {
    let places = [(0, 0), (1, 1), (7, 3)];
    for varyings in [&[][..], &places] {
        let words = general_lines(varyings);
        spirv_valid(&words, &format!("lines-general-{}", varyings.len()));
        let all = crate::spirv::instructions(&words).unwrap();
        let count = |wanted: u16| {
            let is = |i: &&&[u32]| (i[0] & 0xffff) as u16 == wanted;
            all.iter().filter(is).count()
        };
        assert_eq!((count(OP_EMIT_VERTEX), count(OP_END_PRIMITIVE)), (2, 1));
        // For each end: the position, every place, the corner and every plane.
        let outputs = 1 + forms::INPUTS + 1 + forms::PLANES;
        assert_eq!(count(op::STORE), 2 * outputs as usize);
        // The ends of the position and of what the vertex shader writes.
        assert_eq!(count(op::LOAD), 2 * (1 + varyings.len()));
    }
}
