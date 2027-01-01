//! The renderer's half of the textures at a computed offset (card GZ24b,
//! rungs 2 and 3 of GD18): the probe's set read back (`probe_set.rs`) and
//! its fuzz body, the class of a draw's table and the blank image of an
//! empty one, and the probe's plan with the push constants of its draws
//! (`draw.rs`, `sampling.rs`).

use ash::vk;
use vmlab_hv_agx::translate::{
    COMPUTED_PUSH_BYTES, Class, EMPTY_KEY, Image, MAX_TABLE_IMAGES, MEMORY_SLOT, PROBE_BYTES,
    PROBE_LOST, PROBE_SLOTS, PROBE_SLOTS_AT, PUSH_BYTES, PUSH_DRAW_BUDGET, PUSH_LOOKUP, PUSH_PROBE,
    STEPS_PUSH_BYTES, Stage, TABLE_BINDING, probe_slot,
};

use super::background::TileKind;
use super::draw::{self, Cull, Draw, Plan, Shader, Topology, Viewport};
use super::probe_set::{read_set, table_keys, take_misses};
use super::probe_set_fuzzing;
use super::sampling::{self, BLANK_TEXEL, Chan};
use super::texture::TEXTURE_SIZE;
use super::zs;

/// A probe's buffer with `keys` in their first slots, as the probe puts
/// them (each from `probe_slot`, the next free one after), and `lost`.
fn buffer(keys: &[u64], lost: u32) -> Vec<u8> {
    let mut b = vec![0u8; PROBE_BYTES as usize];
    b[PROBE_LOST as usize..PROBE_LOST as usize + 4].copy_from_slice(&lost.to_le_bytes());
    let mut used = vec![false; PROBE_SLOTS as usize];
    for k in keys {
        let mut s = probe_slot(*k) as usize;
        while used[s] {
            s = (s + 1) % PROBE_SLOTS as usize;
        }
        used[s] = true;
        let at = PROBE_SLOTS_AT as usize + 8 * s;
        b[at..at + 8].copy_from_slice(&k.to_le_bytes());
    }
    b
}

#[test]
fn the_set_reads_back_as_its_keys_sorted_once_and_its_lost_count() {
    let keys = [0x1_0000_1040, 0x1_0000_1000, 0x1_0000_10c0, 0x1_0000_1080];
    let (got, lost) = read_set(&buffer(&keys, 3)).unwrap();
    assert_eq!(
        got,
        vec![0x1_0000_1000, 0x1_0000_1040, 0x1_0000_1080, 0x1_0000_10c0]
    );
    assert_eq!(lost, 3);
    // An empty set is no key; a slot of the padding key is none either.
    assert_eq!(read_set(&buffer(&[], 0)).unwrap(), (Vec::new(), 0));
    assert_eq!(
        read_set(&buffer(&[EMPTY_KEY, 0x40], 0)).unwrap(),
        (vec![0x40], 0)
    );
    // The guest wrote a key twice (a slot it should not reach): once.
    assert_eq!(table_keys(&[8, 0, 8, 16]).unwrap(), vec![8, 16]);
}

#[test]
fn a_set_of_the_wrong_size_or_past_the_table_is_refused_by_name() {
    let e = read_set(&[0u8; 16]).unwrap_err();
    assert!(e.contains("a probe's buffer of 16 bytes"), "{e}");
    let many: Vec<u64> = (1..=u64::from(MAX_TABLE_IMAGES) + 1)
        .map(|k| 64 * k)
        .collect();
    let e = read_set(&buffer(&many, 0)).unwrap_err();
    assert!(e.contains("past the 4096 one table holds"), "{e}");
    let most = &many[..MAX_TABLE_IMAGES as usize];
    assert_eq!(table_keys(most).unwrap().len(), MAX_TABLE_IMAGES as usize);
}

/// The body of the fuzz target over a seeded mutator of a set of 48 keys:
/// bit flips, bytes set and bytes cleared anywhere in the buffer, with no
/// wall-clock limit.
#[test]
fn the_reader_of_the_set_takes_mutated_buffers_without_a_panic() {
    let keys: Vec<u64> = (0..48).map(|i| 0x2_0000_0000 + 64 * i).collect();
    let image = buffer(&keys, 0);
    assert_eq!(probe_set_fuzzing::one(&image), Some(keys));
    let mut state = 0x24b0u64;
    let mut step = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut accepted = 0;
    for _ in 0..2000 {
        let mut input = image.clone();
        for _ in 0..(step() % 8) + 1 {
            let pick = step();
            let at = ((pick >> 8) % image.len() as u64) as usize;
            match step() % 3 {
                0 => input[at] ^= 1 << (pick % 8),
                1 => input[at] = (pick >> 32) as u8,
                _ => input[at] = 0,
            }
        }
        if probe_set_fuzzing::one(&input).is_some() {
            accepted += 1;
        }
        probe_set_fuzzing::one(&input[..(step() as usize) % input.len()]);
    }
    assert!(accepted > 0);
    // Every slot a distinct key: more than a table holds, refused.
    let all: Vec<u8> = (1..=PROBE_BYTES / 8)
        .flat_map(|k| (k * 64).to_le_bytes())
        .collect();
    assert_eq!(probe_set_fuzzing::one(&all), None);
}

/// A texture descriptor of `kind` (bits 13 to 15, the class's).
fn descriptor(kind: u8) -> [u8; TEXTURE_SIZE] {
    let mut d = [0u8; TEXTURE_SIZE];
    d[1] = kind << 5;
    d
}

#[test]
fn a_table_takes_a_class_per_tag_and_refuses_one_tag_of_two() {
    // The samplers' class: the textures' one class, else Float (GZ31z).
    assert_eq!(draw::table_class(&[]), Class::Float);
    assert_eq!(
        draw::table_class(&[descriptor(2), descriptor(2)]),
        Class::Uint
    );
    assert_eq!(draw::table_class(&[descriptor(0)]), Class::Float);
    assert_eq!(
        draw::table_class(&[descriptor(0), descriptor(3)]),
        Class::Float
    );
    // GZ31z: two samples, one of float and one of sint textures, take a
    // class each (U2 of GZ31t).
    let table = draw::Table {
        textures: vec![descriptor(0), descriptor(3), descriptor(0)],
        tags: vec![4, 9, 4],
        keys: Vec::new(),
        samplers: Vec::new(),
        pbes: Vec::new(),
    };
    assert_eq!(
        draw::table_classes(&table).unwrap(),
        vec![(4, Class::Float), (9, Class::Sint)]
    );
    // One sample that reads both is still refused by name.
    let table = draw::Table {
        tags: vec![4, 4, 4],
        ..table
    };
    let e = draw::table_classes(&table).unwrap_err();
    assert!(e.contains("two classes, Float and Sint"), "{e}");
}

fn table_image(dim: u32, arrayed: bool, class: Class) -> Image {
    Image {
        slot: MEMORY_SLOT,
        binding: TABLE_BINDING,
        class,
        ms: false,
        dim,
        arrayed,
        depth: false,
    }
}

#[test]
fn the_blank_image_of_an_empty_table_is_one_zero_texel_of_the_tables_type() {
    let b = sampling::blank_image(&table_image(1, false, Class::Float)).unwrap();
    assert_eq!(b.format.format, vk::Format::R8G8B8A8_UNORM);
    assert_eq!(b.format.class(), Class::Float);
    assert_eq!(
        (b.view_type, b.extent, b.layers),
        (vk::ImageViewType::TYPE_2D, (1, 1, 1), 1)
    );
    let (bytes, copies) = sampling::blank_upload(&b);
    assert_eq!(bytes, vec![0u8; BLANK_TEXEL as usize]);
    assert_eq!(copies.len(), 1);
    let cube = sampling::blank_image(&table_image(3, true, Class::Uint)).unwrap();
    assert_eq!(cube.format.chans[0], Chan::Uint(8));
    assert_eq!(
        (cube.view_type, cube.layers),
        (vk::ImageViewType::CUBE_ARRAY, 6)
    );
    assert!(cube.flags.contains(vk::ImageCreateFlags::CUBE_COMPATIBLE));
    assert_eq!(
        sampling::blank_upload(&cube).0.len(),
        6 * BLANK_TEXEL as usize
    );
    let three = sampling::blank_image(&table_image(2, false, Class::Sint)).unwrap();
    assert_eq!(three.image_type, vk::ImageType::TYPE_3D);
    let ms = Image {
        ms: true,
        ..table_image(1, false, Class::Float)
    };
    assert!(
        sampling::blank_image(&ms)
            .unwrap_err()
            .contains("multisampled")
    );
}

pub(super) fn shader(push: bool, computed: bool) -> Shader {
    Shader {
        recipe: None,
        planes: None,
        spirv: vec![u32::from(computed)].into(),
        uniforms: Vec::new(),
        textures: Vec::new(),
        samplers: Vec::new(),
        heap: Vec::new(),
        push,
        attachments: Vec::new(),
        tile_copies: Vec::new(),
        writes: Vec::new(),
        unstored: Vec::new(),
        accesses: Vec::new(),
        varyings: Vec::new(),
        flat: Vec::new(),
        flat_last: false,
        computed_push: computed,
        steps: false,
        point_check: false,
        texture_check: false,
        calls: None,
        call_check: false,
        stores: false,
        writes_memory: false,
        written: Vec::new(),
        probe: None,
        general: None,
        paired: None,
        probe_word: None,
        dependence: vmlab_hv_agx::translate::Dependence::default(),
        table: Vec::new(),
        cubic_words: Vec::new(),
        table_blank: None,
        table_samplers: Vec::new(),
        layer: false,
        layer_varying: None,
        clip_distances: 0,
        sample_offsets: false,
        sampler_per_thread: false,
        quad_swaps: false,
        primitive_id: false,
        stencil_ref: false,
        depth_input: false,
        stencil_input: false,
        position: true,
    }
}

pub(super) fn a_draw(vs: usize, fs: usize) -> Draw {
    Draw {
        vs,
        fs,
        topology: Topology::Triangles,
        cull: Cull {
            front: false,
            back: false,
            front_ccw: false,
        },
        count: 3,
        instances: 1,
        start: 0,
        indices: None,
        viewports: vec![Viewport {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
            min_depth: 0.0,
            max_depth: 1.0,
        }],
        scissors: vec![(0, 0, 1, 1)],
        zs: zs::State {
            depth_compare: zs::Compare::Always,
            depth_write: false,
            stencil: None,
            scissor: false,
            depth_bias: false,
        },
        depth_bias: None,
        provoking_last: false,
        raster: draw::Raster::default(),
        keys: Vec::new(),
        occlusion: None,
    }
}

/// #1889 (F1 of its review): a draw whose shader samples a texture at a
/// computed offset and also loops takes the 48 bytes of a draw that counts
/// its steps, and is still a draw with a computed texture: the probe's
/// buffer and the table's keys are made for it, it is in the probe's plan,
/// and a host without the computed features refuses it. Its computed
/// words stay at `PUSH_LOOKUP` and `PUSH_PROBE`, below the budget.
#[test]
fn a_draw_with_a_computed_texture_and_a_loop_is_still_a_computed_draw() {
    let mut looped = shader(true, true);
    looped.steps = true;
    let mut steps_only = shader(true, false);
    steps_only.steps = true;
    let mut plan = Plan {
        shaders: vec![shader(true, false), looped, steps_only],
        draws: vec![a_draw(0, 1), a_draw(0, 2)],
        zs: None,
        occlusion_base: 0,
        places: Vec::new(),
    };
    let (both, steps) = (&plan.draws[0], &plan.draws[1]);
    assert_eq!(plan.push_bytes(both), STEPS_PUSH_BYTES);
    assert!(plan.computed(both) && plan.counts_steps(both));
    assert_eq!(plan.push_bytes(steps), STEPS_PUSH_BYTES);
    assert!(!plan.computed(steps) && plan.counts_steps(steps));
    const { assert!(PUSH_PROBE + 8 <= PUSH_DRAW_BUDGET && PUSH_LOOKUP + 8 <= PUSH_DRAW_BUDGET) };
    plan.shaders[1].probe = Some(draw::Source::fragment(0x100));
    let (probe, at) = plan.probe_plan(0).expect("a probe");
    assert_eq!(at, vec![0]);
    assert_eq!(probe.draws.len(), 1);
}

#[test]
fn the_probes_plan_holds_the_draws_with_a_computed_texture_and_their_push_constants() {
    let mut plan = Plan {
        shaders: vec![
            shader(false, false),
            shader(true, false),
            shader(true, true),
        ],
        draws: vec![a_draw(0, 0), a_draw(0, 2), a_draw(1, 1), a_draw(1, 2)],
        zs: None,
        occlusion_base: 0,
        places: Vec::new(),
    };
    assert_eq!(
        plan.draws
            .iter()
            .map(|d| plan.push_bytes(d))
            .collect::<Vec<_>>(),
        vec![0, COMPUTED_PUSH_BYTES, PUSH_BYTES, COMPUTED_PUSH_BYTES]
    );
    // No shader in the probe form: no probe.
    assert!(plan.probe_plan(0).is_none());
    // The probe form, as `build` gives a program with a computed sample.
    plan.shaders[2].probe = Some(draw::Source::fragment(0x100));
    assert_eq!(plan.shaders[2].probe.unwrap().stage(), Stage::Fragment);
    let (probe, at) = plan.probe_plan(0).expect("a probe");
    assert_eq!(at, vec![1, 3]);
    assert_eq!(probe.draws.len(), 2);
    assert_eq!((probe.draws[0].vs, probe.draws[0].fs), (0, 2));
    assert_eq!(probe.shaders.len(), plan.shaders.len());
    assert_eq!(plan.shaders[2].table_images(), 0);
    plan.shaders[2].table_blank = Some((
        sampling::blank_image(&table_image(1, false, Class::Float)).unwrap(),
        1,
    ));
    assert_eq!(plan.shaders[2].table_images(), 1);
}

/// GZ25d: a draw with no fragment shader takes [`Shader::none`], which
/// pushes nothing, reads no tile, counts no steps and probes nothing; and
/// the render targets the draws read that the job does not store are each
/// listed once, with the layout of the first shader that reads it.
#[test]
fn the_shader_of_no_program_and_the_unstored_reads_of_a_plan() {
    let none = Shader::none();
    assert!(none.is_none() && !shader(false, false).is_none());
    assert!(!none.uniforms.is_empty());
    let mut blends = shader(false, false);
    blends.attachments = vec![0, 2];
    blends.unstored = vec![(2, TileKind::Half)];
    let mut again = blends.clone();
    again.unstored = vec![(2, TileKind::Integer(0)), (1, TileKind::Integer(0))];
    let plan = Plan {
        shaders: vec![shader(true, false), none, blends, again],
        draws: vec![a_draw(0, 1), a_draw(0, 2), a_draw(0, 3)],
        zs: None,
        occlusion_base: 0,
        places: Vec::new(),
    };
    let d = &plan.draws[0];
    assert_eq!(plan.push_bytes(d), PUSH_BYTES);
    assert!(!plan.reads_tile(d) && !plan.counts_steps(d) && !plan.probes(d));
    assert_eq!(
        plan.unstored_reads(),
        vec![(1, TileKind::Integer(0)), (2, TileKind::Half)]
    );
}

/// N1 of #2006: the miss count of a real launch's buffer is taken at each
/// submission: read and set back to 0, so the next submission of a launch
/// run in parts gives its own misses and none is counted twice or lost.
#[test]
fn the_misses_of_a_launch_are_taken_at_each_submission() {
    let mut buffer = vec![0u8; PROBE_SLOTS_AT as usize];
    let at = vmlab_hv_agx::translate::PROBE_MISSES as usize;
    assert_eq!(take_misses(&mut buffer), 0, "no miss yet");
    // The first part's submission missed three times.
    buffer[at..at + 4].copy_from_slice(&3u32.to_le_bytes());
    assert_eq!(take_misses(&mut buffer), 3);
    assert_eq!(take_misses(&mut buffer), 0, "taken once");
    // The second part's submission adds two to the word set back to 0.
    buffer[at..at + 4].copy_from_slice(&2u32.to_le_bytes());
    assert_eq!(take_misses(&mut buffer), 2);
    assert!(buffer.iter().all(|&b| b == 0), "only the count is set back");
    assert_eq!(take_misses(&mut [0u8; 2]), 0, "a buffer too short");
}

/// GZ31z: a texture descriptor of `dimension` and `kind` at `address`,
/// of 8 by 8 texels of four bytes, two layers for an array.
fn table_texture(
    dimension: super::texture::Dimension,
    kind: u64,
    address: u64,
) -> [u8; TEXTURE_SIZE] {
    use super::miptree::{Element, Shape, Tiling};
    let shape = Shape {
        tiling: Tiling::Gpu,
        element: Element::pixel(4),
        width: 8,
        height: 8,
        layers: if dimension == super::texture::Dimension::D2Array {
            2
        } else {
            1
        },
        mipmapped: false,
        mipmapped_z: false,
        min_levels: 0,
        stride_levels: 0,
        linear_stride: 0,
        linear_layer_stride: 0,
        page_aligned_layers: false,
        compressed: false,
        samples: 1,
    };
    super::texture::encode_texture(&super::texture::Texture {
        dimension,
        channels: 0x28,
        kind,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        first_level: 0,
        last_level: 0,
        address,
        acceleration: None,
        sparse: false,
        shape,
    })[..]
        .try_into()
        .unwrap()
}

/// U2 of GZ31t, N2 of GZ31s: the table of one draw holds a float 2D
/// texture for one sample and a sint 2D array for another, each element a
/// view of the image type of its key's tag.
#[test]
fn each_element_of_a_table_is_a_view_of_the_type_of_its_tag() {
    use super::texture::Dimension;
    let table = draw::Table {
        textures: vec![
            table_texture(Dimension::D2, 0, 0x15_0000_0000),
            table_texture(Dimension::D2Array, 3, 0x16_0000_0000),
        ],
        tags: vec![3, 9],
        keys: Vec::new(),
        samplers: Vec::new(),
        pbes: Vec::new(),
    };
    assert_eq!(
        draw::table_classes(&table).unwrap(),
        vec![(3, Class::Float), (9, Class::Sint)]
    );
    let tag = |tag, class, arrayed, load| vmlab_hv_agx::translate::TableTag {
        tag,
        image: Image {
            arrayed,
            ..table_image(1, false, class)
        },
        load,
    };
    let i = vmlab_hv_agx::translate::Interface {
        table_images: 2,
        table_image: Some(table_image(1, false, Class::Float)),
        table_tags: vec![
            tag(3, Class::Float, false, false),
            tag(9, Class::Sint, true, false),
        ],
        ..Default::default()
    };
    let parts = draw::table_parts(&i, &table, &[], &[], "the draw").unwrap();
    let got: Vec<(u32, vk::ImageViewType, u32)> = parts
        .textures
        .iter()
        .map(|t| (t.binding, t.image.view_type, t.image.layers))
        .collect();
    assert_eq!(
        got,
        vec![
            (TABLE_BINDING, vk::ImageViewType::TYPE_2D, 1),
            (TABLE_BINDING + 1, vk::ImageViewType::TYPE_2D_ARRAY, 2),
        ]
    );
    assert!(parts.blank.is_none());
    // G1613: the elements past the last key are blank, and the others stay.
    let long = vmlab_hv_agx::translate::Interface {
        table_images: 128,
        ..i.clone()
    };
    let padded = draw::table_parts(&long, &table, &[], &[], "the draw").unwrap();
    assert_eq!(padded.textures, parts.textures);
    // Of an image of its own: macOS has nothing at Mesa's zero page.
    assert_eq!(padded.blank.map(|(_, n)| n), Some(126));
    let none = draw::table_parts(&long, &Default::default(), &[], &[], "the draw").unwrap();
    assert!(none.textures.is_empty());
    assert_eq!(none.blank.map(|(_, n)| n), Some(128));
    // Before GZ31z the one type of the table refused the second texture.
    let one = vmlab_hv_agx::translate::Interface {
        table_tags: Vec::new(),
        ..i.clone()
    };
    assert!(draw::table_parts(&one, &table, &[], &[], "the draw").is_err());
    // A key whose tag no sample of the program has is refused by name.
    let other = draw::Table {
        tags: vec![3, 11],
        ..table.clone()
    };
    let e = draw::table_parts(&i, &other, &[], &[], "the draw").unwrap_err();
    assert!(e.contains("which no sample of the program has"), "{e}");
}

/// GZ33b (Q3 of GZ32t): the table of a draw is one for both programs, so
/// a fragment program finds the vertex program's key in it and a vertex
/// program the fragment program's (tag `0x4338` of the
/// `shader_access.*.bind2...vertex_fragment` cases): the element is bound
/// blank, the null texture at the zero page in the shape of the first
/// array, and the program's own elements keep their place. A key of the
/// program's own stage that no sample has is still refused.
#[test]
fn an_element_of_the_other_program_of_the_draw_is_bound_blank() {
    use super::texture::Dimension;
    use vmlab_hv_agx::translate::{TableTag, Tag};
    const VERTEX: Tag = 1 << 17;
    const PREAMBLE: Tag = 1 << 16;
    let fragment_tag = PREAMBLE | 0x338;
    let vertex_tag = VERTEX | 3;
    let table = draw::Table {
        textures: vec![
            table_texture(Dimension::D2, 2, 0x15_0000_0000),
            table_texture(Dimension::D2, 2, 0x16_0000_0000),
        ],
        tags: vec![vertex_tag, fragment_tag],
        keys: Vec::new(),
        samplers: Vec::new(),
        pbes: Vec::new(),
    };
    let program = |tag: Tag, class| vmlab_hv_agx::translate::Interface {
        table_images: 2,
        table_image: Some(table_image(1, false, class)),
        table_tags: vec![TableTag {
            tag,
            image: table_image(1, false, class),
            load: false,
        }],
        ..Default::default()
    };
    let zero = [vk::ComponentSwizzle::ZERO; 4];
    // The vertex program samples element 0 and leaves element 1 blank.
    let vertex = program(vertex_tag, Class::Uint);
    let parts = draw::table_parts(&vertex, &table, &[], &[], "the vertex shader").unwrap();
    assert_eq!(parts.textures.len(), 2);
    assert_eq!(parts.textures[0].binding, TABLE_BINDING);
    assert_eq!(parts.textures[0].texture.address, 0x15_0000_0000);
    let blank = &parts.textures[1];
    assert_eq!(blank.binding, TABLE_BINDING + 1);
    assert_eq!(blank.texture.address, super::sampling::ZERO_PAGE);
    assert_eq!(blank.image.view_type, vk::ImageViewType::TYPE_2D);
    assert_eq!(blank.image.components, zero);
    // The fragment program the other way round.
    let fragment = program(fragment_tag, Class::Uint);
    let parts = draw::table_parts(&fragment, &table, &[], &[], "the fragment shader").unwrap();
    assert_eq!(
        parts.textures[0].texture.address,
        super::sampling::ZERO_PAGE
    );
    assert_eq!(parts.textures[0].image.components, zero);
    assert_eq!(parts.textures[1].texture.address, 0x16_0000_0000);
    // A key of the vertex program's own stage that no sample of it has.
    let own = draw::Table {
        tags: vec![vertex_tag, VERTEX | 5],
        ..table.clone()
    };
    let e = draw::table_parts(&vertex, &own, &[], &[], "the vertex shader").unwrap_err();
    assert!(e.contains("which no sample of the program has"), "{e}");
}

/// N1 of GZ31t: a load at a computed offset reads the table's copy from
/// before the draw, so a load of an image the program also writes is
/// refused by name; a sample of it, or a load of another image, is not.
#[test]
// Each `written` is a slice of one address range, not of the range's values.
#[allow(clippy::single_range_in_vec_init)]
fn a_computed_load_of_an_image_the_program_writes_is_refused() {
    use super::texture::Dimension;
    let at = 0x15_0000_0000;
    let table = draw::Table {
        textures: vec![table_texture(Dimension::D2, 2, at)],
        tags: vec![3],
        keys: Vec::new(),
        samplers: Vec::new(),
        pbes: Vec::new(),
    };
    let interface = |load| vmlab_hv_agx::translate::Interface {
        table_images: 1,
        table_image: Some(table_image(1, false, Class::Uint)),
        table_tags: vec![vmlab_hv_agx::translate::TableTag {
            tag: 3,
            image: table_image(1, false, Class::Uint),
            load,
        }],
        ..Default::default()
    };
    let e =
        draw::table_parts(&interface(true), &table, &[at..at + 4], &[], "the draw").unwrap_err();
    assert!(e.contains("which the program also writes"), "{e}");
    assert!(e.contains("computed texture 0"), "{e}");
    // Inside the image's span.
    let e = draw::table_parts(
        &interface(true),
        &table,
        &[at + 64..at + 68],
        &[],
        "the draw",
    )
    .unwrap_err();
    assert!(e.contains("also writes"), "{e}");
    draw::table_parts(&interface(false), &table, &[at..at + 4], &[], "the draw").unwrap();
    draw::table_parts(
        &interface(true),
        &table,
        &[0x40_0000_0000..0x40_0000_0004],
        &[],
        "the draw",
    )
    .unwrap();
    // GZ32e (N3 of #2136): a written image that starts before the texture
    // and reaches into it overlaps it; one that ends at its base does not.
    let e = draw::table_parts(
        &interface(true),
        &table,
        &[at - 0x100..at + 4],
        &[],
        "the draw",
    )
    .unwrap_err();
    assert!(e.contains("also writes"), "{e}");
    draw::table_parts(&interface(true), &table, &[at - 0x100..at], &[], "the draw").unwrap();
}

/// GZ32g (N1 of GZ31t): a texture of the table whose image the program
/// writes is an image by address at a slot from `COMPUTED_LOAD_SLOT`, with
/// its key, and a load of that key is no longer refused; a texture whose
/// image the program does not write has none, and a load of a written
/// image whose key has none stays refused by name.
#[test]
#[allow(clippy::single_range_in_vec_init)]
fn a_computed_load_of_an_image_the_program_writes_reads_it_by_address() {
    use super::texture::Dimension;
    use vmlab_hv_agx::translate::{COMPUTED_LOAD_SLOT, MAX_COMPUTED_LOADS};
    let (at, other) = (0x15_0000_0000, 0x16_0000_0000);
    let key = |a: u64| a | 3 << 40;
    let table = draw::Table {
        textures: vec![
            table_texture(Dimension::D2, 2, at),
            table_texture(Dimension::D2, 2, other),
        ],
        tags: vec![3, 3],
        keys: vec![key(0x40), key(0x58)],
        samplers: Vec::new(),
        pbes: Vec::new(),
    };
    let loads = draw::computed_loads(&table, &[at + 64..at + 68]);
    assert_eq!(loads.len(), 1);
    let (k, slot, image) = loads[0];
    assert_eq!((k, slot), (key(0x40), COMPUTED_LOAD_SLOT));
    assert_eq!((image.slot, image.layout.base), (COMPUTED_LOAD_SLOT, at));
    assert!(draw::computed_loads(&table, &[0x40_0000_0000..0x40_0000_0004]).is_empty());

    let tag = vmlab_hv_agx::translate::TableTag {
        tag: 3,
        image: table_image(1, false, Class::Uint),
        load: true,
    };
    let i = vmlab_hv_agx::translate::Interface {
        table_images: 2,
        table_image: Some(table_image(1, false, Class::Uint)),
        table_tags: vec![tag],
        ..Default::default()
    };
    let by_address: Vec<(u64, u32)> = loads.iter().map(|(k, s, _)| (*k, *s)).collect();
    let parts =
        draw::table_parts(&i, &table, &[at + 64..at + 68], &by_address, "the draw").unwrap();
    assert_eq!(parts.textures.len(), 2, "the table keeps its elements");
    let e = draw::table_parts(&i, &table, &[at + 64..at + 68], &[], "the draw").unwrap_err();
    assert!(e.contains("which the program also writes"), "{e}");
    // The other image, written too, past the most a draw names by address.
    let many = draw::Table {
        textures: vec![table.textures[0]; MAX_COMPUTED_LOADS as usize + 1],
        tags: vec![3; MAX_COMPUTED_LOADS as usize + 1],
        keys: (0..=u64::from(MAX_COMPUTED_LOADS))
            .map(|n| key(8 * n))
            .collect(),
        ..table.clone()
    };
    assert_eq!(
        draw::computed_loads(&many, &[at..at + 4]).len(),
        MAX_COMPUTED_LOADS as usize
    );
}

/// GZ32e (N3 of #2136): the range of a written image by address runs
/// from its base to the end of its last layer, a tiled level's last row of
/// tiles included, so a write that starts before a loaded texture is seen
/// to reach into it.
#[test]
fn the_span_of_a_written_image_covers_its_last_row_and_layer() {
    use vmlab_hv_agx::translate::{TexelLayout, TexelTiling};
    let linear = TexelLayout {
        base: 0x1000,
        layer_stride: 0x400,
        bytes: 4,
        width: 4,
        height: 3,
        layers: 2,
        tiling: TexelTiling::Linear { stride: 32 },
        samples: 1,
    };
    // One layer stride, two rows of 32 bytes and the four texels of the
    // last row.
    assert_eq!(
        draw::written_span(&linear),
        0x1000..0x1000 + 0x400 + 64 + 16
    );
    let tiled = TexelLayout {
        tiling: TexelTiling::Tiled {
            tile: (4, 4),
            across: 2,
        },
        width: 8,
        height: 5,
        layers: 1,
        samples: 2,
        ..linear
    };
    // Two rows of two tiles of 16 pixels of two 4-byte samples.
    assert_eq!(draw::written_span(&tiled), 0x1000..0x1000 + 2 * 2 * 16 * 8);
}

/// GZ32e (N2 of #2136): the PBE descriptors at computed offsets of a
/// draw's table give a shader of either stage their images by address and
/// their keys, so a vertex shader's `imgw` at a computed offset writes its
/// image as a fragment shader's does.
#[test]
fn a_shader_of_either_stage_takes_the_images_of_the_computed_pbes() {
    use super::image::{PBE_SIZE, WrittenImage, encode_pbe};
    use super::miptree::{Element, Shape, Tiling};
    use super::texture::Dimension;
    use vmlab_hv_agx::translate::{Bindings, COMPUTED_PBE_SLOT};
    let at = 0x15_0000_0000;
    let image = WrittenImage {
        dimension: Dimension::D2,
        channels: 0x28,
        kind: 2,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        level: 0,
        address: at,
        shape: Shape {
            tiling: Tiling::Gpu,
            element: Element::pixel(4),
            width: 8,
            height: 8,
            layers: 1,
            mipmapped: false,
            mipmapped_z: false,
            min_levels: 0,
            stride_levels: 0,
            linear_stride: 0,
            linear_layer_stride: 0,
            page_aligned_layers: false,
            compressed: false,
            samples: 1,
        },
    };
    let bytes: [u8; PBE_SIZE] = encode_pbe(&image)[..].try_into().unwrap();
    // The key of a vertex shader's `imgw` (tag bits 14 and 12).
    let key = (0x5003u64 << 48) | 0x12_3456_0040;
    let table = draw::Table {
        textures: Vec::new(),
        tags: Vec::new(),
        keys: Vec::new(),
        pbes: vec![(key, bytes)],
        samplers: Vec::new(),
    };
    let mut b = Bindings::default();
    draw::bind_computed_pbes(&mut b, &table, "the vertex shader").unwrap();
    assert_eq!(b.computed_pbes, vec![(key, COMPUTED_PBE_SLOT)]);
    assert_eq!(b.address_images.len(), 1);
    assert_eq!(b.address_images[0].slot, COMPUTED_PBE_SLOT);
    assert_eq!(b.address_images[0].layout.base, at);
}

/// GD38 (GZ33w): a table of a dependent program with a key whose bytes do
/// not decode is refused as rung 3 and names the dependent places; the
/// same refusal of a program that is not dependent is as before. A draw's
/// dependence is its two programs'.
#[test]
fn a_table_of_a_dependent_program_that_does_not_decode_is_refused_as_rung_3() {
    use vmlab_hv_agx::translate::Dependence;
    let table = draw::Table {
        textures: vec![[0xff; TEXTURE_SIZE]],
        tags: vec![3],
        keys: vec![0x15_0000_0000],
        samplers: Vec::new(),
        pbes: Vec::new(),
    };
    let interface = vmlab_hv_agx::translate::Interface {
        table_images: 1,
        table_image: Some(table_image(1, false, Class::Float)),
        table_tags: vec![vmlab_hv_agx::translate::TableTag {
            tag: 3,
            image: table_image(1, false, Class::Float),
            load: false,
        }],
        ..Default::default()
    };
    let e = draw::table_parts(&interface, &table, &[], &[], "the fragment shader").unwrap_err();
    assert!(e.contains("computed texture 0"), "{e}");
    let mut plan = Plan::default();
    let mut vs = shader(false, true);
    vs.dependence = Dependence {
        places: 1,
        atomic: 0,
        looped: false,
    };
    let mut fs = shader(false, true);
    fs.dependence = Dependence {
        places: 1,
        atomic: 0,
        looped: false,
    };
    plan.shaders = vec![vs, fs, shader(false, false)];
    let draw = a_draw(0, 1);
    let dependence = plan.dependence(&draw);
    assert_eq!(dependence.places, 2);
    let why = draw::dependent_refusal(dependence, "draw 0", e.clone());
    assert!(
        why.starts_with("draw 0: rung 3 of GD18 (GD38: a descriptor offset computed from a texel taken at a computed offset, 2 dependent place(s)): "),
        "{why}"
    );
    assert!(why.ends_with(&e), "{why}");
    let plain = a_draw(2, 2);
    assert!(!plan.dependence(&plain).dependent());
    assert_eq!(
        draw::dependent_refusal(plan.dependence(&plain), "draw 0", e.clone()),
        format!("draw 0: {e}")
    );
    assert_eq!(draw::dependent_note(plan.dependence(&plain)), "");
    assert!(draw::dependent_note(dependence).starts_with("; rung 3 of GD18 (GD38"));
}

/// N1 of #2944: an unnormalised sampler among those a program chooses from
/// as it runs, the samplers of a computed offset and the bound slots that a
/// register indexes, is refused by name when the program samples an array, a
/// cube or a 3D image through them. The job's sampler heap is not: it holds
/// the samplers of other programs too.
#[test]
fn an_unnormalised_sampler_a_program_may_choose_is_refused_on_other_views() {
    use super::cmdbuf::by_name;
    use super::fuzzing::{Scene, TTBS, VM_SLOT};
    use super::target::{TextureWord, UscList};
    use super::texture::SAMPLER_SIZE;
    use super::uat::UserVm;
    use vmlab_hv_agx::translate::Interface;
    let sampler = |pixel: u64| -> [u8; SAMPLER_SIZE] {
        let bytes = by_name("Sampler").pack(&[
            ("Maximum anisotropy", 1),
            ("Mip filter", 0),
            ("Pixel coordinates", pixel),
        ]);
        bytes[..].try_into().unwrap()
    };
    let words = UscList {
        samplers: vec![TextureWord {
            start: 0,
            count: 2,
            buffer: 0x15_0000_0000,
        }],
        ..UscList::default()
    };
    let scene = Scene::new();
    let mut users = UserVm::new(scene.memory.clone(), TTBS);
    users.bind(VM_SLOT).unwrap();
    let mut run = |pixel: u64, other_views: bool| {
        let table = draw::Table {
            samplers: vec![sampler(0), sampler(pixel)],
            ..draw::Table::default()
        };
        let i = Interface {
            table_samplers: 2,
            table_sampler_other_views: other_views,
            ..Interface::default()
        };
        let computed = draw::table_parts(&i, &table, &[], &[], "the draw").map(|_| ());
        let i = Interface {
            heap_samplers: 2,
            heap_bound: true,
            heap_other_views: other_views,
            ..Interface::default()
        };
        let found = draw::SlotDescriptors {
            samplers: [(0, sampler(0)), (1, sampler(pixel))].into(),
            ..Default::default()
        };
        let what = "the draw";
        let bound = draw::sampled(&mut users, VM_SLOT, &words, &i, &found, false, 0, what);
        [computed, bound.map(|_| ())]
    };
    for (pixel, other_views) in [(0, false), (0, true), (1, false)] {
        assert_eq!(run(pixel, other_views), [Ok(()), Ok(())]);
    }
    let [computed, bound] = run(1, true).map(Result::unwrap_err);
    for (why, which) in [(computed, "computed sampler 1"), (bound, "sampler 1")] {
        assert!(why.contains(which) && why.contains("unnormalised"), "{why}");
    }
}

/// G2210: a draw that calls functions through a register is probed without its
/// tests of depth, whose buffer the draws that are left out may change; another
/// draw keeps them.
#[test]
fn a_draw_that_searches_functions_is_probed_without_its_depth_test() {
    let mut plan = Plan {
        shaders: vec![shader(false, false), shader(true, true), shader(true, true)],
        draws: vec![a_draw(0, 1), a_draw(0, 2)],
        zs: None,
        occlusion_base: 0,
        places: Vec::new(),
    };
    for d in &mut plan.draws {
        d.zs.depth_compare = zs::Compare::Less;
        d.zs.depth_write = true;
    }
    for s in &mut plan.shaders[1..] {
        s.probe = Some(draw::Source::fragment(0x100));
    }
    plan.shaders[2].calls = Some(vec![0x40]);
    let (probe, at) = plan.probe_plan(0).expect("a probe");
    assert_eq!(at, vec![0, 1]);
    assert!(probe.draws[0].uses_depth());
    assert!(!probe.draws[1].uses_depth());
    let one = plan.probe_plan_of(&[1], 0);
    assert_eq!((one.draws.len(), one.draws[0].fs), (1, 2));
    assert!(plan.draws[1].uses_depth());
}

/// G2395 (card #3597): the keys that a real draw missed join those of its probe,
/// and a pass that names no new one is not run again.
#[test]
fn the_missed_keys_of_a_draw_join_those_of_its_probe() {
    let of = |draw, keys: &[u64]| draw::Probed {
        draw,
        keys: keys.to_vec(),
        lost: 0,
    };
    let mut probed = vec![of(1, &[8]), of(4, &[16])];
    assert!(draw::add_missed(&mut probed, &[of(4, &[16, 24])]));
    assert_eq!(probed, vec![of(1, &[8]), of(4, &[16, 24])]);
    assert!(!draw::add_missed(&mut probed, &[of(4, &[24])]));
    assert!(!draw::add_missed(&mut probed, &[of(2, &[32])]), "no probe");
}

/// G2652 (card #3641): the probe of a pass with many pixels takes blocks of quads,
/// and that of a small one single quads, so that a small draw is not between them.
#[test]
fn the_probe_of_a_large_pass_takes_blocks_of_quads() {
    use super::vulkan::few_quads;
    use vmlab_hv_agx::translate::{PROBE_BLOCKS, PROBE_QUADS};
    assert_eq!(few_quads((256, 256)), PROBE_BLOCKS);
    assert_eq!(few_quads((255, 256)), PROBE_QUADS);
    assert_eq!(few_quads((u32::MAX, u32::MAX)), PROBE_BLOCKS);
}
