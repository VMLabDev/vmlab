//! #1958 (GZ28i, F8 of GZ28b): a draw's module reads only the descriptors
//! its pipeline layout gives its stage.

use super::draw::{check_layout, module_bindings};
use vmlab_hv_agx::spirv::{num, op};
use vmlab_hv_agx::translate::{SAMPLER_BINDING, TEXTURE_BINDING, UNIFORM_BINDING, VERTEX_SET};

/// A module of the header and one `OpDecorate <id> DescriptorSet` and
/// `OpDecorate <id> Binding` pair for each `(set, binding)`, ids from 10.
fn module(descriptors: &[(u32, u32)]) -> Vec<u32> {
    let decorate = (4 << 16) | u32::from(op::DECORATE);
    let mut words = vec![0x0723_0203, 0x0001_0000, 0, 100, 0];
    for (n, (set, binding)) in descriptors.iter().enumerate() {
        let id = 10 + n as u32;
        words.extend([decorate, id, num::DEC_DESCRIPTOR_SET, *set]);
        words.extend([decorate, id, num::DEC_BINDING, *binding]);
    }
    words
}

/// The layout of the vertex set of a draw whose vertex shader samples
/// texture slot 0 with sampler 0, as `draw_pipeline` builds it.
fn vertex_layout() -> Vec<u32> {
    vec![UNIFORM_BINDING, TEXTURE_BINDING, SAMPLER_BINDING]
}

#[test]
fn the_bindings_of_a_module_are_read_from_its_decorations() {
    let words = module(&[
        (1, SAMPLER_BINDING),
        (1, UNIFORM_BINDING),
        (0, TEXTURE_BINDING),
    ]);
    assert_eq!(
        module_bindings(&words).unwrap(),
        vec![
            (0, TEXTURE_BINDING),
            (1, UNIFORM_BINDING),
            (1, SAMPLER_BINDING)
        ]
    );
    // A draw with no fragment shader has an empty module.
    assert_eq!(module_bindings(&[]).unwrap(), vec![]);
}

/// F8 of GZ28b: before #1941 the vertex shader of
/// `texturegrad.sampler2d_float_vertex` declared its texture and sampler
/// in set 0, the fragment shader's, whose layout has only its uniform
/// buffer there. On RADV the vertex job then ran 122 s on the host and
/// the device was lost. Such a module is now refused by name before the
/// host compiles it, and the module of #1941, all in the vertex set, is
/// taken.
#[test]
fn a_vertex_module_that_samples_from_the_fragment_set_is_refused_by_name() {
    let before = module(&[
        (VERTEX_SET, UNIFORM_BINDING),
        (0, TEXTURE_BINDING),
        (0, SAMPLER_BINDING),
    ]);
    let e = check_layout(&before, "vertex", VERTEX_SET, &vertex_layout()).unwrap_err();
    assert!(
        e.contains(&format!("set 0 binding {TEXTURE_BINDING}"))
            && e.contains(&format!("set 0 binding {SAMPLER_BINDING}"))
            && e.contains("#1958"),
        "{e}"
    );
    let after = module(&[
        (VERTEX_SET, UNIFORM_BINDING),
        (VERTEX_SET, TEXTURE_BINDING),
        (VERTEX_SET, SAMPLER_BINDING),
    ]);
    check_layout(&after, "vertex", VERTEX_SET, &vertex_layout()).unwrap();
}

/// A binding of the module's own set that the layout does not hold (a
/// texture slot the draw's interface does not name) is refused too.
#[test]
fn a_binding_the_layout_does_not_hold_is_refused() {
    let words = module(&[(0, UNIFORM_BINDING), (0, TEXTURE_BINDING + 3)]);
    let e = check_layout(&words, "fragment", 0, &[UNIFORM_BINDING, TEXTURE_BINDING]).unwrap_err();
    assert!(
        e.contains(&format!("set 0 binding {}", TEXTURE_BINDING + 3)),
        "{e}"
    );
    check_layout(
        &words,
        "fragment",
        0,
        &[UNIFORM_BINDING, TEXTURE_BINDING + 3],
    )
    .unwrap();
}

#[test]
fn a_module_that_is_not_instructions_is_refused() {
    let mut words = module(&[(0, UNIFORM_BINDING)]);
    words.push(9 << 16);
    assert!(
        module_bindings(&words)
            .unwrap_err()
            .contains("no instruction")
    );
    words.pop();
    words.push(0);
    assert!(
        module_bindings(&words)
            .unwrap_err()
            .contains("no instruction")
    );
}

/// GZ28m (F16): a draw whose second Fragment Control word sets `Tag write
/// disable` runs no fragment shader, whatever the Fragment Shader words of
/// the state name. Mesa's Vulkan driver writes no such words for a no-op
/// fragment program (the depth-only clear of `vk_meta`), so the state
/// still names the previous draw's program, whose varyings the no-op
/// draw's vertex shader does not write. The first Fragment Control word
/// changes nothing.
#[test]
fn a_draw_with_tag_writes_disabled_runs_no_fragment_shader() {
    use super::cmdbuf::by_name;
    use super::draw::drawn_fragment_shader;
    use super::vdm::{FragmentShader, Part, PppState, ShaderCounts};
    let previous = FragmentShader {
        counts: ShaderCounts {
            uniforms: 0,
            textures: 0,
            samplers: 0,
            preshader: 0,
        },
        cf_binding_count: 2,
        pipeline: 0x380,
        cf_bindings: 0x400,
        word3: 0,
    };
    let control = |tag: u64| by_name("Fragment control").pack(&[("Tag write disable", tag)]);
    let mut ppp = PppState {
        fragment_shader: Some(previous),
        ..PppState::default()
    };
    assert_eq!(drawn_fragment_shader(&ppp), Some(previous));
    ppp.parts.insert(Part::FragmentControl2, control(0));
    assert_eq!(drawn_fragment_shader(&ppp), Some(previous));
    ppp.parts.insert(Part::FragmentControl, control(1));
    assert_eq!(drawn_fragment_shader(&ppp), Some(previous));
    ppp.parts.insert(Part::FragmentControl2, control(1));
    assert_eq!(drawn_fragment_shader(&ppp), None);
    ppp.fragment_shader = None;
    ppp.parts.clear();
    assert_eq!(drawn_fragment_shader(&ppp), None);
}

/// GZ30b (F4 of GZ30): coefficient source 2 is the point coordinate, a
/// binding of `SLOT_POINT_COORD` beside the W and the user varyings, as
/// Mesa's GL driver links `gl_PointCoord` (`agx_link_varyings_vs_fs`).
/// Sources 3 and up are still refused by name.
#[test]
fn coefficient_source_2_binds_the_point_coordinate() {
    use super::cmdbuf::by_name;
    use super::draw::cf_bindings_of;
    use vmlab_hv_agx::translate::{SLOT_POINT_COORD, SLOT_POS};
    let entry = |source: u64, base: u64, cf: u64, components: u64, shade: u64| {
        by_name("CF binding").pack(&[
            ("Components", components),
            ("Shade model", shade),
            ("Source", source),
            ("Base slot", base),
            ("Base coefficient register", cf),
        ])
    };
    let mut raw = vec![0u8; 4];
    raw.extend(entry(0, 0, 0, 1, 0x3));
    raw.extend(entry(2, 0, 1, 2, 0x3));
    raw.extend(entry(0, 1, 3, 4, 0x7));
    let (bindings, last) = cf_bindings_of(&raw).unwrap();
    assert!(!last);
    let slots: Vec<(u32, u32, u32, u32)> = bindings
        .iter()
        .map(|b| (b.cf_base, b.slot, b.offset, b.count))
        .collect();
    assert_eq!(
        slots,
        vec![
            (0, SLOT_POS, 3, 1),
            (1, SLOT_POINT_COORD, 0, 2),
            (3, 4, 0, 4)
        ]
    );
    let mut raw = vec![0u8; 4];
    raw.extend(entry(3, 0, 0, 1, 0x3));
    let e = cf_bindings_of(&raw).unwrap_err();
    assert!(e.contains("coefficient source 3"), "{e}");
}

/// GZ30b: the object type `Point sprite UV=10` puts the point coordinate's
/// origin at the lower left; `UV=01` and no word at the upper left.
#[test]
fn the_object_type_names_the_origin_of_the_point_coordinate() {
    use super::cmdbuf::by_name;
    use super::draw::point_coord_lower_left;
    use super::vdm::{Part, PppState};
    let face = |object: u64| by_name("Fragment face 2").pack(&[("Object type", object)]);
    let mut ppp = PppState::default();
    assert!(!point_coord_lower_left(&ppp));
    ppp.parts.insert(Part::FrontFace2, face(0x4));
    assert!(!point_coord_lower_left(&ppp));
    ppp.parts.insert(Part::FrontFace2, face(0x2));
    assert!(point_coord_lower_left(&ppp));
}
