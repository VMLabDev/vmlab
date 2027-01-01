use super::super::lines::tests::spirv_valid;
use super::*;

/// G61 (card #2943): the geometry shader of rectangles is valid SPIR-V,
/// bare and with varyings, a flat one, the primitive ID and the layer, and
/// gives out one strip of four vertices.
#[test]
fn the_geometry_shader_of_rectangles_gives_out_four_corners() {
    let bare = rectangles(&RectStage::default());
    spirv_valid(&bare, "rects-bare");
    let full = rectangles(&RectStage {
        varyings: &[(1, 0), (1, 1), (2, 3)],
        flat: &[(1, 1)],
        provoking_last: true,
        primitive_id: true,
        layer: Some((3, 1)),
        every_place: false,
    });
    spirv_valid(&full, "rects-full");
    let every = rectangles(&RectStage {
        varyings: &[(1, 0)],
        every_place: true,
        ..RectStage::default()
    });
    spirv_valid(&every, "rects-every");
    let count = |words: &[u32], wanted: u16| {
        crate::spirv::instructions(words)
            .unwrap()
            .into_iter()
            .filter(|i| (i[0] & 0xffff) as u16 == wanted)
            .count()
    };
    for words in [&bare, &full, &every] {
        assert_eq!(count(words, OP_EMIT_VERTEX), 4);
        assert_eq!(count(words, OP_END_PRIMITIVE), 1);
    }
    // One sum and one difference each for the position and the two varyings
    // that are not flat.
    assert_eq!((count(&bare, op::F_ADD), count(&bare, op::F_SUB)), (1, 1));
    assert_eq!((count(&full, op::F_ADD), count(&full, op::F_SUB)), (3, 3));
}
