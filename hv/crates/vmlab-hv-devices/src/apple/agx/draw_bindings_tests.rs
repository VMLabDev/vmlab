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

/// G2274 (card #3580): more samplers of the state slots than the host has for a
/// stage are refused by name.
#[test]
fn more_samplers_than_the_host_binds_in_a_stage_are_refused() {
    use super::draw::check_sampler_count;
    check_sampler_count("kernel", 16, 16).unwrap();
    let why = check_sampler_count("kernel", 17, 16).unwrap_err();
    assert!(why.contains("17 samplers") && why.contains("16"), "{why}");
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

/// A CF binding entry.
fn cf_entry(source: u64, base: u64, cf: u64, components: u64, shade: u64) -> Vec<u8> {
    super::cmdbuf::by_name("CF binding").pack(&[
        ("Components", components),
        ("Shade model", shade),
        ("Source", source),
        ("Base slot", base),
        ("Base coefficient register", cf),
    ])
}

/// GZ30b (F4 of GZ30): coefficient source 2 is the point coordinate, a
/// binding of `SLOT_POINT_COORD` beside the W and the user varyings, as
/// Mesa's GL driver links `gl_PointCoord` (`agx_link_varyings_vs_fs`).
/// GZ30e: source 3 is the primitive ID, source 5 (barycentrics) and the
/// sources the hardware state does not name are refused by name.
#[test]
fn coefficient_source_2_binds_the_point_coordinate() {
    use super::draw::cf_bindings_of;
    use vmlab_hv_agx::translate::{SLOT_POINT_COORD, SLOT_POS, SLOT_PRIMITIVE_ID};
    let entry = cf_entry;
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
    raw.extend(entry(3, 0, 0, 1, 0x0));
    let (bindings, _) = cf_bindings_of(&raw).unwrap();
    assert_eq!(
        (bindings[0].slot, bindings[0].offset, bindings[0].count),
        (SLOT_PRIMITIVE_ID, 0, 1)
    );
    let mut raw = vec![0u8; 4];
    raw.extend(entry(5, 0, 0, 1, 0x3));
    let e = cf_bindings_of(&raw).unwrap_err();
    assert!(e.contains("coefficient source 5 (barycentrics)"), "{e}");
    // The sources with no name in the hardware state are refused as the
    // entry is read.
    for source in [4, 6, 7] {
        let mut raw = vec![0u8; 4];
        raw.extend(entry(source, 0, 0, 1, 0x3));
        let e = cf_bindings_of(&raw).unwrap_err();
        assert!(
            e.contains(&format!("Source is {source:#x}, which has no name")),
            "{e}"
        );
    }
}

/// G464 (card #3027): the slots after the 32-bit ones are 16-bit varyings. They
/// go to the indices after the words of the UVS, and a table that disagrees
/// with the counts of the draw is refused, as is a binding of both kinds.
#[test]
fn slots_after_the_32_bit_ones_are_16_bit_varyings() {
    use super::draw::{cf_bindings_of, place_half_varyings};
    use vmlab_hv_agx::translate::Halves;
    // The position's w, two 32-bit components at slot 1 and four halves at 3.
    let mut raw = vec![0u8; 4];
    raw.extend(cf_entry(0, 0, 0, 1, 0x3));
    raw.extend(cf_entry(0, 1, 1, 2, 0x7));
    raw.extend(cf_entry(0, 3, 3, 4, 0x7));
    let place = |words, first, count| {
        let (mut bindings, _) = cf_bindings_of(&raw).unwrap();
        let halves = Halves {
            first,
            counts: [count, 0, 0],
        };
        place_half_varyings(&mut bindings, false, words, 8, halves)
            .map(|()| bindings.iter().map(|b| b.slot).collect::<Vec<_>>())
    };
    // A UVS of 8 words: the position, two floats and two words of halves.
    assert_eq!(place(3, 6, 4).unwrap(), [0, 4, 8]);
    let e = place(4, 6, 4).unwrap_err();
    assert!(e.contains("have 4 32-bit slots"), "{e}");
    let e = place(3, 6, 3).unwrap_err();
    assert!(e.contains("16-bit varyings 0 to 3, of 3"), "{e}");
    let e = place(2, 5, 6).unwrap_err();
    assert!(e.contains("across the first 16-bit varying at 5"), "{e}");
}

/// G515 of macos-m1 (card #3046), mark TR: the shade model 5, which the
/// animation of a window into the Dock has, is taken as the perspective one.
#[test]
fn the_shade_model_5_is_perspective() {
    use super::draw::cf_bindings_of;
    let of = |shade| {
        let mut raw = vec![0u8; 4];
        raw.extend(cf_entry(0, 1, 0, 2, shade));
        cf_bindings_of(&raw)
    };
    let five = of(0x5).unwrap();
    assert!(five.0[0].smooth && five.0[0].perspective && !five.1);
    assert_eq!(five, of(0x7).unwrap());
    assert_ne!(five, of(0x3).unwrap());
    assert!(of(0x4).unwrap_err().contains("which has no name"));
}

/// GZ30e (N2 of #1976): a flat point coordinate or primitive ID names no
/// provoking vertex, so it counts toward neither the first vertex nor the
/// last, and a shade model of another vertex is no refusal for it. Flat
/// varyings of both vertices are still refused.
#[test]
fn a_flat_point_coordinate_or_primitive_id_counts_toward_no_provoking_vertex() {
    use super::draw::cf_bindings_of;
    for (source, shade) in [(2, 0x2), (3, 0x2), (2, 0x6), (3, 0x6), (2, 0x0), (3, 0x0)] {
        // A varying of the first vertex beside it.
        let mut raw = vec![0u8; 4];
        raw.extend(cf_entry(0, 1, 0, 1, 0x0));
        raw.extend(cf_entry(source, 0, 1, 1, shade));
        let (_, last) = cf_bindings_of(&raw).unwrap();
        assert!(!last, "source {source}, shade {shade:#x}");
        // Of the last vertex.
        let mut raw = vec![0u8; 4];
        raw.extend(cf_entry(0, 1, 0, 1, 0x2));
        raw.extend(cf_entry(source, 0, 1, 1, shade));
        let (_, last) = cf_bindings_of(&raw).unwrap();
        assert!(last, "source {source}, shade {shade:#x}");
    }
    let mut raw = vec![0u8; 4];
    raw.extend(cf_entry(0, 1, 0, 1, 0x0));
    raw.extend(cf_entry(0, 2, 1, 1, 0x2));
    let e = cf_bindings_of(&raw).unwrap_err();
    assert!(e.contains("both the first and the last"), "{e}");
    let mut raw = vec![0u8; 4];
    raw.extend(cf_entry(0, 1, 0, 1, 0x6));
    let e = cf_bindings_of(&raw).unwrap_err();
    assert!(e.contains("shade model 0x6"), "{e}");
}

/// GZ30b: the object type `Point sprite UV=10` puts the point coordinate's
/// origin at the lower left; `UV=01` and no word at the upper left.
/// GZ30e: in a draw that is not of points there is no point coordinate.
#[test]
fn the_object_type_names_the_origin_of_the_point_coordinate() {
    use super::cmdbuf::by_name;
    use super::draw::{Topology, point_coord};
    use super::vdm::{Part, PppState};
    use vmlab_hv_agx::translate::PointCoord;
    let face = |object: u64| by_name("Fragment face 2").pack(&[("Object type", object)]);
    let mut ppp = PppState::default();
    assert_eq!(point_coord(Topology::Points, &ppp), PointCoord::UpperLeft);
    ppp.parts.insert(Part::FrontFace2, face(0x4));
    assert_eq!(point_coord(Topology::Points, &ppp), PointCoord::UpperLeft);
    ppp.parts.insert(Part::FrontFace2, face(0x2));
    assert_eq!(point_coord(Topology::Points, &ppp), PointCoord::LowerLeft);
    for topology in [
        Topology::Lines,
        Topology::LineStrip,
        Topology::Triangles,
        Topology::TriangleStrip,
        Topology::TriangleFan,
    ] {
        for object in [0x0, 0x1, 0x2, 0x4] {
            ppp.parts.insert(Part::FrontFace2, face(object));
            assert_eq!(point_coord(topology, &ppp), PointCoord::NotPoints);
        }
    }
}

/// G44, G60 and G61 (card #2943): what a draw of rectangles must be, each
/// other form refused by name; the bits of `Cull 2` whose places PowerVR
/// names are taken in a draw of rectangles and refused in another one.
#[test]
fn a_rectangles_draw_has_its_object_type_its_count_and_its_cull_2() {
    use super::cmdbuf::{RECTANGLE_CULL_2, by_name, set_bits};
    use super::draw::{PolygonMode, Raster, Topology, check_rectangles};
    use super::vdm::{Draw, Indices, Part, PppState, VertexState};
    let face = |object: u64| by_name("Fragment face 2").pack(&[("Object type", object)]);
    let draw = |primitive: u32, count: u32, objects: [u64; 2], cull: &[u32]| {
        let mut ppp = PppState::default();
        ppp.parts.insert(Part::FrontFace2, face(objects[0]));
        ppp.parts.insert(Part::BackFace2, face(objects[1]));
        let mut word = by_name("Cull 2").pack(&[]);
        for bit in cull {
            set_bits(&mut word, *bit, 1, 1);
        }
        ppp.parts.insert(Part::Cull2, word);
        Draw {
            primitive,
            indices: None,
            count,
            instances: 1,
            start: 0,
            indirect: None,
            vertex: VertexState::default(),
            ppp: ppp.into(),
        }
    };
    let check = |d: &Draw, raster: &Raster, clips| {
        let topology = match d.primitive {
            13 => Topology::Rectangles,
            _ => Topology::Triangles,
        };
        check_rectangles(topology, d, raster, clips)
    };
    let fill = Raster::default();
    let good = draw(13, 6, [7, 7], RECTANGLE_CULL_2);
    assert_eq!(check(&good, &fill, false), Ok(()));
    let lines = Raster {
        polygon: PolygonMode::Line,
        ..fill
    };
    // N2 of #2943: with an index buffer.
    let mut indexed = good.clone();
    indexed.indices = Some(Indices {
        va: 0x15_0000_0000,
        bytes: 12,
        size: 2,
        restart: false,
    });
    for (d, raster, clips, why) in [
        (indexed, fill, false, "with an index buffer (G61)"),
        (draw(13, 6, [7, 0], &[]), fill, false, "object type"),
        (draw(13, 7, [7, 7], &[]), fill, false, "of 7 vertices"),
        (good.clone(), lines, false, "not filled"),
        (good.clone(), fill, true, "clip distances"),
        (draw(6, 6, [0, 7], &[]), fill, false, "(G44)"),
    ] {
        let e = check(&d, &raster, clips).unwrap_err();
        assert!(e.contains(why), "{why}: {e}");
    }
    let other = draw(6, 6, [0, 0], &[18, 28]);
    assert_eq!(check(&other, &fill, false), Ok(()));
    for bit in RECTANGLE_CULL_2 {
        let e = check(&draw(6, 6, [0, 0], &[*bit]), &fill, false).unwrap_err();
        assert!(e.contains(&format!("bit {bit} of Cull 2")), "{e}");
    }
}

/// GZ31k: an Output Select of clip distance planes 0 to n less one is n
/// user clip distances, and of none is 0; planes that are not 0 to n less
/// one are refused by name, as where their distances sit is not known.
#[test]
fn the_clip_planes_of_an_output_select_are_0_to_a_count() {
    use super::draw::clip_planes;
    assert_eq!(clip_planes(|_| false), Ok(0));
    for count in 1..=8u32 {
        assert_eq!(clip_planes(|n| n < count), Ok(count));
    }
    let e = clip_planes(|n| n == 1).unwrap_err();
    assert!(e.contains("planes [1]"), "{e}");
    let e = clip_planes(|n| n == 0 || n == 2).unwrap_err();
    assert!(e.contains("planes [0, 2]"), "{e}");
}

/// GZ31k: the polygon mode and the line width of a draw are the front
/// `Fragment face` word's: the mode `VkPolygonMode`'s values for a draw
/// of triangles and `Fill` for a draw of points or lines, the width a 4:4
/// fixed point number less one sixteenth, and `Fill` at width 1 with no
/// word. The value 3 has no name in the table, so the PPP state never
/// holds it (`Struct::unpack`).
#[test]
fn the_fragment_face_names_the_polygon_mode_and_the_line_width() {
    use super::cmdbuf::by_name;
    use super::draw::{PolygonMode, Raster, Topology, raster};
    use super::vdm::{Part, PppState};
    let face = |mode: u64, width: u64| {
        by_name("Fragment face").pack(&[("Polygon mode", mode), ("Line width", width)])
    };
    let of = |polygon, line_width| Raster {
        polygon,
        line_width,
        ..Raster::default()
    };
    let mut ppp = PppState::default();
    assert_eq!(raster(Topology::Triangles, &ppp), Ok(Raster::default()));
    assert_eq!(Raster::default(), of(PolygonMode::Fill, 1.0));
    for (mode, want) in [
        (0, PolygonMode::Fill),
        (1, PolygonMode::Line),
        (2, PolygonMode::Point),
    ] {
        ppp.parts.insert(Part::FrontFace, face(mode, 15));
        assert_eq!(raster(Topology::Triangles, &ppp), Ok(of(want, 1.0)));
        assert_eq!(raster(Topology::TriangleStrip, &ppp), Ok(of(want, 1.0)));
        for topology in [Topology::Points, Topology::Lines, Topology::LineStrip] {
            assert_eq!(raster(topology, &ppp), Ok(of(PolygonMode::Fill, 1.0)));
        }
    }
    // Mesa's `agx_pack_line_width`: 5 pixels is 79, 16 and more 255.
    ppp.parts.insert(Part::FrontFace, face(1, 79));
    assert_eq!(
        raster(Topology::Lines, &ppp),
        Ok(of(PolygonMode::Fill, 5.0))
    );
    ppp.parts.insert(Part::FrontFace, face(1, 255));
    assert_eq!(
        raster(Topology::Triangles, &ppp),
        Ok(of(PolygonMode::Line, 16.0))
    );
}

/// GZ34a (T8 of GZ33t, K6 of GZ33n): a draw of Bresenham lines wider
/// than the host's widest is drawn in parts, where GZ33t refused it.
/// dEQP's wide Bresenham cases draw at the widest the guest's driver
/// states, 16 pixels (Mesa's `lineWidthRange` of `hk_physical_device.c`,
/// the `Line width` 255), and RADV's widest is 8
/// (`radv_physical_device.c`): two lines 8 wide, 4 pixels to either side.
/// What the parts cannot give exactly stays refused by name: lines that
/// are not Bresenham lines, a host without `geometryShader` or with too
/// few of its components or viewports, a vertex shader that writes the
/// layer at no place the geometry shader reads. GZ34d: a draw of several
/// viewports draws the parts in its first, or, where its vertex shader
/// picks the viewport and the layer, in each, as far as the host's 16
/// viewports go. A host without `wideLines` takes width 1 alone.
#[test]
fn a_bresenham_line_wider_than_the_hosts_widest_is_drawn_in_parts() {
    use super::cmdbuf::by_name;
    use super::draw::{Topology, raster};
    use super::vdm::{Part, PppState};
    use super::vulkan::{HostLines, host_lines};
    let mut ppp = PppState::default();
    ppp.parts.insert(
        Part::FrontFace,
        by_name("Fragment face").pack(&[("Polygon mode", 0), ("Line width", 255)]),
    );
    let widest = raster(Topology::Lines, &ppp).unwrap().line_width;
    assert_eq!(widest, 16.0);
    let line = |width: f32| HostLines {
        width,
        bresenham: true,
        viewports: &[(128.0, 128.0)],
        layer: None,
        components: 8,
    };
    let parts = host_lines("radv", Some(line(widest)), Some(8.0), 128, Some(16))
        .unwrap()
        .unwrap();
    assert_eq!((parts.width, parts.part, parts.count()), (16, 8, 2));
    assert_eq!((parts.offset(0), parts.offset(1)), (-4.0, 4.0));
    for w in [1.0, 5.0, 8.0] {
        assert_eq!(
            host_lines("radv", Some(line(w)), Some(8.0), 128, Some(16)),
            Ok(None)
        );
    }
    assert_eq!(
        host_lines("lavapipe", Some(line(widest)), Some(255.0), 128, Some(16)),
        Ok(None)
    );
    assert_eq!(host_lines("radv", None, Some(8.0), 128, Some(16)), Ok(None));
    let refused_on = |l: HostLines, geometry: u32, viewports: Option<u32>, why: &str| {
        let e = host_lines("radv", Some(l), Some(8.0), geometry, viewports).unwrap_err();
        assert!(
            e.contains("16 pixels wide, past the 8 of radv's lineWidthRange") && e.contains(why),
            "{e}"
        );
    };
    let refused = |l: HostLines, geometry: u32, why: &str| refused_on(l, geometry, Some(16), why);
    let l = line(widest);
    refused(
        HostLines {
            bresenham: false,
            ..l
        },
        128,
        "not Bresenham lines",
    );
    refused(l, 0, "needs geometryShader, which radv lacks");
    refused(
        HostLines {
            components: 129,
            ..l
        },
        128,
        "gives out 129 components",
    );
    refused(
        HostLines {
            layer: Some(false),
            ..l
        },
        128,
        "writes the layer and the viewport at no place",
    );
    // Two parts take four viewports.
    refused_on(l, 128, None, "needs multiViewport and 4 viewports");
    refused_on(l, 128, Some(3), "needs multiViewport and 4 viewports");
    // GZ34d: several viewports. A vertex shader that picks none draws in
    // the first; one that picks the viewport and the layer in each, four
    // host viewports a viewport, so 4 of RADV's 16 at most.
    let five = [
        (128.0, 128.0),
        (64.0, 32.0),
        (8.0, 8.0),
        (16.0, 16.0),
        (2.0, 2.0),
    ];
    let first = host_lines(
        "radv",
        Some(HostLines {
            viewports: &five,
            ..l
        }),
        Some(8.0),
        128,
        Some(16),
    )
    .unwrap()
    .unwrap();
    assert_eq!((first.views, first.viewports()), (1, 4));
    assert_eq!(first, parts);
    let layered = host_lines(
        "radv",
        Some(HostLines {
            viewports: &five[..4],
            layer: Some(true),
            ..l
        }),
        Some(8.0),
        128,
        Some(16),
    )
    .unwrap()
    .unwrap();
    assert_eq!((layered.views, layered.viewports()), (4, 16));
    assert_eq!(layered.scales[1], [32.0f32.to_bits(), 16.0f32.to_bits()]);
    refused(
        HostLines {
            viewports: &five,
            layer: Some(true),
            ..l
        },
        128,
        "needs multiViewport and 20 viewports, 4 for each of 5 of the draw's",
    );
    // The viewports of the parts: the draw's moved along x for a y-major
    // line, then along y for an x-major one, each with its scissor.
    let viewport = super::draw::Viewport {
        x: 0.0,
        y: 128.0,
        width: 128.0,
        height: -128.0,
        min_depth: 0.0,
        max_depth: 1.0,
    };
    let scissor = (0, 0, 128, 128);
    let (viewports, scissors) = super::vulkan::line_views(&parts, &(vec![viewport], vec![scissor]));
    let moved: Vec<(f32, f32)> = viewports.iter().map(|v| (v.x, v.y)).collect();
    assert_eq!(
        moved,
        [(-4.0, 128.0), (4.0, 128.0), (0.0, 124.0), (0.0, 132.0)]
    );
    // GZ34d: the views of a vertex shader that picks one: four moves of
    // each of the draw's viewports, in their order, with its scissor.
    let other = super::draw::Viewport {
        x: 64.0,
        width: 64.0,
        height: -32.0,
        ..viewport
    };
    let two = host_lines(
        "radv",
        Some(HostLines {
            viewports: &[(128.0, -128.0), (64.0, -32.0)],
            layer: Some(true),
            ..l
        }),
        Some(8.0),
        128,
        Some(16),
    )
    .unwrap()
    .unwrap();
    let (vs, ss) = super::vulkan::line_views(
        &two,
        &(vec![viewport, other], vec![scissor, (64, 0, 64, 32)]),
    );
    let moved: Vec<(f32, f32, f32)> = vs.iter().map(|v| (v.x, v.y, v.width)).collect();
    assert_eq!(
        moved,
        [
            (-4.0, 128.0, 128.0),
            (4.0, 128.0, 128.0),
            (0.0, 124.0, 128.0),
            (0.0, 132.0, 128.0),
            (60.0, 128.0, 64.0),
            (68.0, 128.0, 64.0),
            (64.0, 124.0, 64.0),
            (64.0, 132.0, 64.0),
        ]
    );
    assert_eq!(ss[..4], [scissor; 4]);
    assert_eq!(ss[4..], [(64, 0, 64, 32); 4]);
    assert!(
        viewports
            .iter()
            .all(|v| v.width == 128.0 && v.height == -128.0)
    );
    assert_eq!(scissors, [scissor; 4]);
    let e = host_lines("host", Some(line(5.0)), None, 128, Some(16)).unwrap_err();
    assert!(e.contains("which needs wideLines, which host lacks"), "{e}");
    assert_eq!(
        host_lines("host", Some(line(1.0)), None, 128, Some(16)),
        Ok(None)
    );
}

/// GZ31k: the depth clip and the depth clamp of a draw are the `Cull`
/// word's, which Mesa's drivers set one of; a word of neither clips.
#[test]
fn the_cull_word_names_the_depth_clip_and_the_depth_clamp() {
    use super::cmdbuf::by_name;
    use super::draw::{Topology, raster};
    use super::vdm::{Part, PppState};
    let mut ppp = PppState::default();
    for ((clip, clamp), want) in [
        ((1, 0), (true, false)),
        ((0, 1), (false, true)),
        ((0, 0), (true, false)),
        ((1, 1), (true, true)),
    ] {
        let cull = by_name("Cull").pack(&[
            ("Flat shading vertex", 3),
            ("Depth clip", clip),
            ("Depth clamp", clamp),
        ]);
        ppp.parts.insert(Part::Cull, cull);
        let r = raster(Topology::Triangles, &ppp).unwrap();
        assert_eq!(
            (r.depth_clip, r.depth_clamp),
            want,
            "clip {clip}, clamp {clamp}"
        );
    }
}

/// G51 (card #2938, Q17 = O1), TR: the `Cull` word's clamp of w takes the
/// `W Clamp` word's value and its screen space a square viewport of a power
/// of two past the framebuffer, with no clip in depth. A draw that
/// contradicts either is refused, and a word of neither changes nothing.
#[test]
fn the_cull_word_names_the_form_of_the_position() {
    use super::cmdbuf::by_name;
    use super::draw::{Topology, position_form, raster};
    use super::vdm::{Part, PppState};
    let state = |clamp: u64, screen: u64, least: Option<f32>| {
        let mut ppp = PppState::default();
        let cull = by_name("Cull").pack(&[
            ("Flat shading vertex", 3),
            ("Depth clip", 1),
            ("Clamp W", clamp),
            ("Pretransform", screen),
        ]);
        ppp.parts.insert(Part::Cull, cull);
        if let Some(least) = least {
            let word = by_name("W Clamp").pack(&[("W Clamp", least.to_bits().into())]);
            ppp.parts.insert(Part::WClamp, word);
        }
        ppp
    };
    let form = |clamp, screen, least, clips| {
        position_form(&state(clamp, screen, least), (1000, 600), clips)
            .map(|f| (f.w_clamp.map(f32::from_bits), f.screen))
    };
    assert_eq!(form(0, 0, Some(2.0), true), Ok((None, None)));
    assert_eq!(form(1, 0, Some(2.0), true), Ok((Some(2.0), None)));
    assert_eq!(form(0, 1, None, false), Ok((None, Some(1024))));
    assert_eq!(form(1, 1, Some(2.0), false), Ok((Some(2.0), Some(1024))));
    assert!(form(1, 0, None, false).unwrap_err().contains("no W Clamp"));
    for least in [0.0, -1.0, f32::NAN, f32::INFINITY] {
        let e = form(1, 0, Some(least), false).unwrap_err();
        assert!(e.contains("not finite and above 0"), "{least}: {e}");
    }
    assert!(
        form(0, 1, None, true)
            .unwrap_err()
            .contains("clip distances")
    );
    let clips = |screen| {
        raster(Topology::Triangles, &state(0, screen, None))
            .unwrap()
            .depth_clip
    };
    assert!(clips(0) && !clips(1));
}

/// GZ33q (N1 of GZ33o): a draw that clamps its depth to scissor entries
/// of 0 to 1, as Mesa's Vulkan driver writes a pipeline whose
/// `depthClampEnable` is off and whose depth clip is off, clamps nothing
/// on the host; one whose entries name a narrower range, the viewport's
/// of a pipeline that clamps, keeps the host's clamp, and so does a draw
/// with no entry. A draw that clips is not changed.
#[test]
fn a_clamp_to_zero_to_one_is_no_host_clamp() {
    use super::draw::Raster;
    let clamps = Raster {
        depth_clip: false,
        depth_clamp: true,
        ..Raster::default()
    };
    for (raster, ranges, want) in [
        (clamps, vec![(0.0, 1.0)], (false, false)),
        (clamps, vec![(0.0, 1.0), (0.0, 1.0)], (false, false)),
        (clamps, vec![(0.5, 1.0)], (false, true)),
        (clamps, vec![(0.0, 1.0), (0.5, 1.0)], (false, true)),
        (clamps, vec![], (false, true)),
        (Raster::default(), vec![(0.0, 1.0)], (true, false)),
        (Raster::default(), vec![(0.5, 1.0)], (true, false)),
    ] {
        let mut r = raster;
        r.clamp_range(&ranges);
        assert_eq!(
            (r.depth_clip, r.depth_clamp),
            want,
            "{raster:?} with {ranges:?}"
        );
        assert_eq!(
            Raster {
                depth_clip: raster.depth_clip,
                depth_clamp: raster.depth_clamp,
                ..r
            },
            raster,
            "only the clamp changes"
        );
    }
}

/// GZ31k: a draw of lines whose `Cull` word sets `Primitive MSAA`, as Mesa
/// writes Bresenham lines, is of Bresenham lines; the bit means nothing
/// for a draw of points or triangles.
#[test]
fn primitive_msaa_names_the_bresenham_lines_of_a_draw_of_lines() {
    use super::cmdbuf::by_name;
    use super::draw::{Topology, raster};
    use super::vdm::{Part, PppState};
    let mut ppp = PppState::default();
    for msaa in [0, 1] {
        let cull = by_name("Cull").pack(&[
            ("Flat shading vertex", 3),
            ("Depth clip", 1),
            ("Primitive MSAA", msaa),
        ]);
        ppp.parts.insert(Part::Cull, cull);
        for topology in [Topology::Lines, Topology::LineStrip] {
            assert_eq!(raster(topology, &ppp).unwrap().bresenham, msaa == 1);
        }
        for topology in [Topology::Points, Topology::Triangles] {
            assert!(!raster(topology, &ppp).unwrap().bresenham);
        }
    }
}

/// N1 of #2100 (card GZ31n): a draw of triangles in polygon mode `Line`
/// whose `Cull` word sets `Primitive MSAA` is drawn in the host's default
/// line mode, as the hardware draws the triangles of Mesa's Vulkan driver
/// there, which sets the bit for an object type of line alone
/// ([`super::draw::Raster::bresenham`]); the same word on a draw of lines
/// is of Bresenham lines.
#[test]
fn a_draw_of_triangles_in_polygon_mode_line_keeps_the_default_line_mode() {
    use super::cmdbuf::by_name;
    use super::draw::{PolygonMode, Topology, raster};
    use super::vdm::{Part, PppState};
    let mut ppp = PppState::default();
    ppp.parts.insert(
        Part::Cull,
        by_name("Cull").pack(&[
            ("Flat shading vertex", 3),
            ("Depth clip", 1),
            ("Primitive MSAA", 1),
        ]),
    );
    ppp.parts.insert(
        Part::FrontFace,
        by_name("Fragment face").pack(&[("Polygon mode", 1), ("Line width", 15)]),
    );
    for topology in [
        Topology::Triangles,
        Topology::TriangleStrip,
        Topology::TriangleFan,
    ] {
        let r = raster(topology, &ppp).unwrap();
        assert_eq!(r.polygon, PolygonMode::Line, "{topology:?}");
        assert!(!r.bresenham, "{topology:?}");
    }
    for topology in [Topology::Lines, Topology::LineStrip] {
        let r = raster(topology, &ppp).unwrap();
        assert_eq!(r.polygon, PolygonMode::Fill, "{topology:?}");
        assert!(r.bresenham, "{topology:?}");
    }
}

/// G85 (card #2957), mark TR: a vertex shader writes a point size only in a
/// draw that draws points: a draw of points, or of triangles in the polygon
/// mode `Point`. In any other draw the word is a varying, but for an index
/// past the host's locations, which no fragment shader reads.
#[test]
fn only_a_draw_of_points_has_a_point_size() {
    use super::draw::{PolygonMode, Raster, Topology, point_size_index};
    use vmlab_hv_agx::translate::UVS_LIMIT;
    let fill = Raster::default();
    let of = |polygon| Raster {
        polygon,
        ..Raster::default()
    };
    assert_eq!(point_size_index(Topology::Points, &fill, 8), Some(8));
    let points = of(PolygonMode::Point);
    assert_eq!(point_size_index(Topology::Triangles, &points, 8), Some(8));
    for topology in [
        Topology::Triangles,
        Topology::TriangleStrip,
        Topology::Lines,
        Topology::Rectangles,
    ] {
        assert_eq!(point_size_index(topology, &fill, 8), None);
        assert_eq!(
            point_size_index(topology, &fill, UVS_LIMIT),
            Some(UVS_LIMIT)
        );
    }
    let lines = of(PolygonMode::Line);
    assert_eq!(point_size_index(Topology::Triangles, &lines, 8), None);
}

/// G471 (card #3027), mark TR: the word that the size of an index list names
/// is read, and nothing past it. Without a page behind the size, which is
/// how Mesa's whole range may end, the rest is 0 as before. The indices are
/// our own: two triangles of 16 bits, 12 bytes, whose size word is 8.
#[test]
fn the_last_word_that_the_size_of_an_index_list_names_is_read() {
    use super::draw;
    use super::vdm::Indices;
    let memory: Vec<u8> = [0u16, 1, 2, 1, 3, 2, 7, 7]
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect();
    let run = |bytes: u64, need: usize, mapped: usize| {
        let i = Indices {
            va: 0x1000,
            bytes,
            size: 2,
            restart: false,
        };
        draw::read_indices(i, need, |va, out| {
            let at = (va - 0x1000) as usize;
            let from = memory[..mapped].get(at..at + out.len()).ok_or("a fault")?;
            out.copy_from_slice(from);
            Ok::<_, &str>(())
        })
    };
    assert_eq!(run(8, 12, 16).unwrap(), memory[..12]);
    let mut short = memory[..12].to_vec();
    short.extend([0; 4]);
    assert_eq!(run(8, 16, 16).unwrap(), short);
    // The size alone, a list that ends before it, and a page that ends there.
    assert_eq!(run(12, 12, 12).unwrap(), memory[..12]);
    assert_eq!(run(12, 4, 12).unwrap(), memory[..4]);
    assert_eq!(run(12, 16, 12).unwrap(), short);
    assert_eq!(run(16, 16, 12), Err("a fault"));
}

/// G448 (card #3028): the uploads that are made again before a draw are
/// those it samples whose memory an earlier draw stored to, each once for
/// a store, not the storing draw's own and not one beside the memory.
#[test]
fn a_texture_that_a_draw_stored_is_made_again_before_a_later_draw_samples_it() {
    use super::draw::Plan;
    use super::probe_set_tests::{a_draw, shader};
    let mut store = shader(false, false);
    store.written = vec![0x1000..0x1100, 0x8000..0x8100];
    let plan = Plan {
        shaders: vec![shader(false, false), store, shader(false, false)],
        draws: [2, 1, 2, 2, 1, 1, 2].map(|fs| a_draw(0, fs)).to_vec(),
        zs: None,
        occlusion_base: 0,
        places: Vec::new(),
    };
    // Upload 0 has its second plane in the memory, 1 ends before it and 2
    // starts behind it; the storing shader samples 0 itself.
    let spans = [
        vec![0x4000..0x5000, 0x10ff..0x1200],
        vec![0x0f00..0x1000, 0x7f00..0x8000],
        vec![0x1100..0x1200, 0x8100..0x8200],
    ];
    let uses = [vec![], vec![0], vec![0, 1, 2]];
    let none = Vec::<usize>::new;
    assert_eq!(
        plan.refreshes(&uses, &spans),
        [none(), none(), vec![0], none(), none(), vec![0], vec![0]]
    );
}
