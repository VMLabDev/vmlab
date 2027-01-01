use super::super::lines::tests::spirv_valid;
use super::*;

/// G1180 (card #3183): the geometry shader of the planes is valid SPIR-V,
/// with all that it can pass through and without 64-bit floats, and gives
/// out one triangle for one.
#[test]
fn the_geometry_shader_of_planes_gives_out_one_triangle() {
    let planes = Planes {
        base: 4,
        of: vec![(1, 0), (2, 3), (3, 3)],
    };
    let bare = PlaneStage {
        varyings: &[(1, 0), (1, 1), (2, 3)],
        planes: &planes,
        clip_distances: 0,
        primitive_id: false,
        layer: None,
        every_place: false,
        by_draw: false,
        wide: true,
    };
    let full = PlaneStage {
        clip_distances: 2,
        primitive_id: true,
        layer: Some((3, 1)),
        ..bare
    };
    let narrow = PlaneStage {
        wide: false,
        ..bare
    };
    // The planes of the general shader come after all of its places.
    let after = Planes {
        base: super::forms::PLANES_BASE,
        ..planes.clone()
    };
    let every = PlaneStage {
        planes: &after,
        every_place: true,
        ..bare
    };
    let by_draw = PlaneStage {
        by_draw: true,
        ..every
    };
    for (stage, name) in [
        (bare, "bare"),
        (full, "full"),
        (narrow, "narrow"),
        (every, "every"),
        (by_draw, "by-draw"),
    ] {
        let words = flat_triangles(&stage);
        spirv_valid(&words, &format!("planes-{name}"));
        let code = crate::spirv::instructions(&words).unwrap();
        let count = |wanted: u16| {
            code.iter()
                .filter(|i| (i[0] & 0xffff) as u16 == wanted)
                .count()
        };
        assert_eq!((count(OP_EMIT_VERTEX), count(OP_END_PRIMITIVE)), (3, 1));
        let wide = code
            .iter()
            .any(|i| (i[0] & 0xffff) as u16 == op::CAPABILITY && i[1] == CAP_FLOAT64);
        assert_eq!(wide, stage.wide, "{name}");
    }
}
