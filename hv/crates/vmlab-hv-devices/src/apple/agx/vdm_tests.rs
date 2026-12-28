//! The walk of the VDM stream (card GZ7, GP-b step 3): streams written
//! here in the form of Mesa's GL driver (`agx_batch_init_state`,
//! `agx_encode_state`, `agx_upload_viewport_scissor`, `agx_vdm_draw`, read
//! for facts under D3), walked to their draws, and the refusals of GD8.

use super::cmdbuf::by_name;
use super::draw::{IndexData, MAX_SPLIT_PRIMITIVES, Topology, as_list, index_data};
use super::vdm::{self, Part, block};

/// The context's memory of a test: bytes from `BASE` on.
const BASE: u64 = 0x1_0000_0000;
/// Where the PPP records are, after the stream.
const RECORDS: u64 = BASE + 0x1000;

struct Memory {
    bytes: Vec<u8>,
    /// The next free byte of the records.
    records: u64,
}

impl Memory {
    fn new() -> Self {
        Self::of(0x4000)
    }

    fn of(size: usize) -> Self {
        Self {
            bytes: vec![0; size],
            records: RECORDS,
        }
    }

    fn at(&mut self, va: u64, bytes: &[u8]) {
        let at = (va - BASE) as usize;
        self.bytes[at..at + bytes.len()].copy_from_slice(bytes);
    }

    /// A PPP record of `parts`, 4-aligned; its address and size in words.
    fn record(&mut self, parts: &[Vec<u8>]) -> (u64, u64) {
        let bytes = parts.concat();
        let va = self.records;
        self.at(va, &bytes);
        self.records += (bytes.len() as u64).next_multiple_of(16);
        (va, bytes.len() as u64 / 4)
    }

    fn walk(&self, va: u64) -> Result<Vec<vdm::Draw>, String> {
        let mut read = |at: u64, buf: &mut [u8]| -> Result<(), String> {
            let from = at
                .checked_sub(BASE)
                .filter(|o| (*o as usize) + buf.len() <= self.bytes.len())
                .ok_or_else(|| "not mapped".to_string())? as usize;
            buf.copy_from_slice(&self.bytes[from..from + buf.len()]);
            Ok(())
        };
        vdm::walk(&mut read, va)
    }
}

pub(super) fn pack(name: &str, values: &[(&str, u64)]) -> Vec<u8> {
    by_name(name).pack(values)
}

/// A stream being written: blocks one after the other.
pub(super) struct Stream {
    pub(super) words: Vec<u8>,
}

impl Stream {
    pub(super) fn new() -> Self {
        Self { words: Vec::new() }
    }

    pub(super) fn push(&mut self, bytes: &[u8]) -> &mut Self {
        self.words.extend_from_slice(bytes);
        self
    }

    pub(super) fn ppp(&mut self, (va, words): (u64, u64)) -> &mut Self {
        let b = pack(
            "PPP State",
            &[
                ("Pointer (hi)", va >> 32),
                ("Pointer (lo)", va & 0xffff_ffff),
                ("Size (words)", words),
            ],
        );
        self.push(&b)
    }

    pub(super) fn barrier(&mut self, returns: bool) -> &mut Self {
        let b = pack(
            "VDM Barrier",
            &[("USC cache inval", 1), ("Returns", u64::from(returns))],
        );
        self.push(&b)
    }

    /// The vertex shader's state as `agx_encode_state` writes it, padded.
    pub(super) fn vertex_shader(&mut self, pipeline: u64, outputs: u64) -> &mut Self {
        let parts = [
            pack(
                "VDM State",
                &[
                    ("Vertex shader word 0 present", 1),
                    ("Vertex shader word 1 present", 1),
                    ("Vertex outputs present", 1),
                    ("Vertex unknown present", 1),
                ],
            ),
            pack(
                "VDM State Vertex Shader Word 0",
                &[
                    ("Uniform register count", 64),
                    ("Texture state register count", 8),
                    ("Preshader register count", 16),
                ],
            ),
            pack("VDM State Vertex Shader Word 1", &[("Pipeline", pipeline)]),
            pack(
                "VDM State Vertex Outputs",
                &[("Output count 1", outputs), ("Output count 2", outputs)],
            ),
            pack("VDM State Vertex Unknown", &[("Flat shading control", 2)]),
            vec![0; 4],
        ];
        self.push(&parts.concat())
    }

    pub(super) fn draw(&mut self, primitive: u64, count: u64, start: u64) -> &mut Self {
        self.draw_instances(primitive, count, start, 1)
    }

    pub(super) fn draw_instances(
        &mut self,
        primitive: u64,
        count: u64,
        start: u64,
        instances: u64,
    ) -> &mut Self {
        let parts = [
            pack(
                "Index List",
                &[
                    ("Primitive", primitive),
                    ("Index count present", 1),
                    ("Instance count present", 1),
                    ("Start present", 1),
                ],
            ),
            pack("Index List: Count", &[("Count", count)]),
            pack("Index List: Instances", &[("Count", instances)]),
            pack("Index List: Start", &[("Start", start)]),
        ];
        self.push(&parts.concat())
    }

    pub(super) fn link(&mut self, target: u64, with_return: bool) -> &mut Self {
        let b = pack(
            "VDM Stream Link",
            &[
                ("Target hi", target >> 32),
                ("Target lo", target & 0xffff_ffff),
                ("With return", u64::from(with_return)),
            ],
        );
        self.push(&b)
    }

    pub(super) fn terminate(&mut self) -> &mut Self {
        let mut b = vec![0u8; 32];
        b[3] = (block::STREAM_TERMINATE as u8) << 5;
        self.push(&b)
    }
}

pub(super) fn header(values: &[(&str, u64)]) -> Vec<u8> {
    pack("PPP Header", values)
}

/// The record of state Mesa never changes (`agx_batch_init_state`).
fn init_record(m: &mut Memory) -> (u64, u64) {
    m.record(&[
        header(&[
            ("W clamp", 1),
            ("Occlusion query 2", 1),
            ("Output unknown", 1),
            ("Varying word 2", 1),
            ("Viewport count", 1),
        ]),
        1e-10f32.to_le_bytes().to_vec(),
        pack("Fragment occlusion query 2", &[]),
        pack("Output Unknown", &[]),
        pack("Varying 2", &[]),
    ])
}

/// The record of `agx_upload_viewport_scissor` for a framebuffer of
/// `width` by `height`, scissor `index`.
fn viewport_record(m: &mut Memory, width: f32, height: f32, index: u64) -> (u64, u64) {
    let mut viewport = Vec::new();
    for v in [
        width / 2.0,
        width / 2.0,
        height / 2.0,
        height / 2.0,
        0.5,
        0.5,
    ] {
        viewport.extend_from_slice(&v.to_le_bytes());
    }
    m.record(&[
        header(&[
            ("Depth bias/scissor", 1),
            ("Region clip", 1),
            ("Viewport", 1),
            ("Viewport count", 1),
        ]),
        pack("Depth bias/Scissor", &[("Scissor", index)]),
        pack(
            "Region clip",
            &[
                ("Enable", 1),
                ("Max X", (width as u64).div_ceil(32)),
                ("Max Y", (height as u64).div_ceil(32)),
            ],
        ),
        pack("Viewport control", &[]),
        viewport,
    ])
}

/// The record of the fragment shader and the rasteriser state.
fn fragment_record(m: &mut Memory, pipeline: u64) -> (u64, u64) {
    m.record(&[
        header(&[
            ("Fragment control", 1),
            ("Fragment front face", 1),
            ("Fragment back face", 1),
            ("Output select", 1),
            ("Varying counts 32", 1),
            ("Varying counts 16", 1),
            ("Cull", 1),
            ("Cull 2", 1),
            ("Fragment shader", 1),
            ("Output size", 1),
            ("Viewport count", 1),
        ]),
        pack("Fragment control", &[("Unk 1", 1), ("Scissor enable", 1)]),
        pack(
            "Fragment face",
            &[("Depth function", 7), ("Disable depth write", 1)],
        ),
        pack(
            "Fragment face",
            &[("Depth function", 7), ("Disable depth write", 1)],
        ),
        pack("Output Select", &[("Varyings", 1)]),
        pack("Varying Counts", &[("Smooth", 4)]),
        pack("Varying Counts", &[]),
        pack(
            "Cull",
            &[
                ("Front face CCW", 1),
                ("Depth clip", 1),
                ("Flat shading vertex", 3),
            ],
        ),
        pack("Cull 2", &[]),
        pack(
            "Fragment Shader Word 0",
            &[("Uniform register count", 64), ("CF binding count", 1)],
        ),
        pack("Fragment Shader Word 1", &[("Pipeline", pipeline)]),
        pack("Fragment Shader Word 2", &[("CF bindings", 0x80)]),
        pack("Fragment Shader Word 3", &[]),
        pack("Output Size", &[("Count", 8)]),
    ])
}

/// One triangle as Mesa's GL driver emits it: the batch's barrier and
/// fixed state, the vertex shader, the viewport and scissor, the fragment
/// shader, one direct draw of three vertices, the terminate.
fn triangle(m: &mut Memory) -> Stream {
    let init = init_record(m);
    let viewport = viewport_record(m, 100.0, 70.0, 0);
    let fragment = fragment_record(m, 0x2_0040);
    let mut s = Stream::new();
    s.barrier(false)
        .ppp(init)
        .vertex_shader(0x1_0000, 8)
        .ppp(viewport)
        .ppp(fragment)
        .draw(6, 3, 0)
        .terminate();
    s
}

/// G2055 (card #3484), mark TR: bits 4 and 5 of the vertex state word are a
/// rasterizer discard, and bit 2 is taken unread beside them only.
#[test]
fn bit_2_of_the_vertex_state_word_comes_only_with_a_rasterizer_discard() {
    for (bits, discard) in [
        (0x00, Some(false)),
        (0x10, Some(false)),
        (0x30, Some(true)),
        (0x34, Some(true)),
        (0x04, None),
        (0x14, None),
        (0x24, None),
    ] {
        let mut m = Memory::new();
        let mut s = triangle(&mut m);
        // The word `Flat shading control` 2 with no other bit, once.
        let word = pack("VDM State Vertex Unknown", &[("Flat shading control", 2)]);
        let at = (0..s.words.len())
            .step_by(4)
            .rfind(|&i| s.words[i..i + 4] == word[..])
            .unwrap();
        s.words[at] |= bits;
        m.at(BASE, &s.words);
        match discard {
            Some(want) => assert_eq!(m.walk(BASE).unwrap()[0].vertex.discard, want, "{bits:#x}"),
            None => {
                let e = m.walk(BASE).unwrap_err().to_string();
                assert!(e.contains("bit 2"), "{bits:#x}: {e}");
            }
        }
    }
}

#[test]
fn a_triangle_as_mesa_emits_it_is_one_draw_with_its_state() {
    let mut m = Memory::new();
    let s = triangle(&mut m);
    m.at(BASE, &s.words);
    let draws = m.walk(BASE).unwrap();
    assert_eq!(draws.len(), 1);
    let d = &draws[0];
    assert_eq!((d.primitive, d.count, d.instances, d.start), (6, 3, 1, 0));
    assert_eq!(d.indices, None);
    assert_eq!(d.vertex.pipeline, Some(0x1_0000));
    assert_eq!(d.vertex.outputs, Some((8, 8)));
    assert_eq!(d.vertex.flat_vertex, Some(2));
    let counts = d.vertex.counts.unwrap();
    assert_eq!(
        (counts.uniforms, counts.textures, counts.preshader),
        (64, 8, 16)
    );
    assert_eq!(d.ppp.viewports.len(), 1);
    assert_eq!(d.ppp.viewports[0].translate, [50.0, 35.0, 0.5]);
    assert_eq!(d.ppp.viewports[0].scale, [50.0, 35.0, 0.5]);
    assert_eq!(d.ppp.region_clips[0].max_x, 4);
    assert_eq!(d.ppp.region_clips[0].max_y, 3);
    assert_eq!(d.ppp.scissor(), Some(0));
    assert_eq!(d.ppp.depth_bias(), Some(0));
    let fs = d.ppp.fragment_shader.unwrap();
    assert_eq!(fs.pipeline, 0x2_0040);
    assert_eq!(fs.cf_bindings, 0x80);
    assert_eq!(fs.cf_binding_count, 1);
    assert_eq!(fs.counts.uniforms, 64);
    let cull = d.ppp.part(Part::Cull).unwrap();
    assert!(cull.flag("Front face CCW"));
    assert!(!cull.flag("Cull back"));
    assert!(
        d.ppp
            .part(Part::FragmentControl)
            .unwrap()
            .flag("Scissor enable")
    );
    assert_eq!(d.ppp.part(Part::WClamp).unwrap().float("W Clamp"), 1e-10);
    assert_eq!(d.ppp.part(Part::VaryingCounts32).unwrap().get("Smooth"), 4);
    assert!(d.ppp.part(Part::BackStencil).is_none());
}

/// A second draw keeps the state the first had and sees what changed
/// between them: a PPP update replaces only the parts it carries.
#[test]
fn state_carries_from_draw_to_draw() {
    let mut m = Memory::new();
    let mut s = triangle(&mut m);
    s.words.truncate(s.words.len() - 32);
    let small = viewport_record(&mut m, 32.0, 32.0, 1);
    s.ppp(small).draw(9, 4, 3).terminate();
    m.at(BASE, &s.words);
    let draws = m.walk(BASE).unwrap();
    assert_eq!(draws.len(), 2);
    assert_eq!(draws[0].ppp.viewports[0].translate[0], 50.0);
    assert_eq!(draws[1].ppp.viewports[0].translate[0], 16.0);
    assert_eq!(draws[1].ppp.scissor(), Some(1));
    assert_eq!(draws[1].ppp.fragment_shader, draws[0].ppp.fragment_shader);
    assert_eq!(draws[1].vertex, draws[0].vertex);
    assert_eq!(
        (draws[1].primitive, draws[1].count, draws[1].start),
        (9, 4, 3)
    );
}

/// An indexed draw with primitive restart (`agx_draw_vbo`, `agx_vdm_draw`):
/// the restart index in a VDM state update, the index buffer's address in
/// two parts, its size in bytes.
#[test]
fn an_indexed_draw_reads_its_index_buffer() {
    let mut m = Memory::new();
    let mut s = Stream::new();
    s.push(
        &[
            pack("VDM State", &[("Restart index present", 1)]),
            pack("VDM State Restart Index", &[("Value", 0xffff)]),
        ]
        .concat(),
    );
    s.push(
        &[
            pack(
                "Index List",
                &[
                    ("Index buffer hi", 0x12),
                    ("Primitive", 9),
                    ("Restart enable", 1),
                    ("Index size", 1),
                    ("Index buffer size present", 1),
                    ("Index buffer present", 1),
                    ("Index count present", 1),
                    ("Instance count present", 1),
                    ("Start present", 1),
                ],
            ),
            pack("Index List: Buffer lo", &[("Buffer lo", 0x3456_0000)]),
            pack("Index List: Count", &[("Count", 5)]),
            pack("Index List: Instances", &[("Count", 2)]),
            pack("Index List: Start", &[("Start", 7)]),
            pack("Index List: Buffer size", &[("Size", 12)]),
        ]
        .concat(),
    );
    s.terminate();
    m.at(BASE, &s.words);
    let draws = m.walk(BASE).unwrap();
    let d = &draws[0];
    assert_eq!(d.vertex.restart_index, Some(0xffff));
    let i = d.indices.unwrap();
    assert_eq!(
        (i.va, i.bytes, i.size, i.restart),
        (0x12_3456_0000, 12, 2, true)
    );
    assert_eq!((d.count, d.instances, d.start), (5, 2, 7));
}

/// Card #2867, GPU YC5, stop G19: a direct draw (no index buffer) whose
/// header carries the restart flag, an index size and the high bits of an
/// index buffer's address, as Apple's driver of 13.5 writes them, reads no
/// index: it is the draw of its count and start, with no indices.
#[test]
fn a_direct_draw_with_index_fields_set_reads_no_index() {
    let mut m = Memory::new();
    let mut s = Stream::new();
    s.push(
        &[
            pack(
                "Index List",
                &[
                    ("Index buffer hi", 0x12),
                    ("Primitive", 9),
                    ("Restart enable", 1),
                    ("Index size", 2),
                    ("Index count present", 1),
                    ("Instance count present", 1),
                    ("Start present", 1),
                ],
            ),
            pack("Index List: Count", &[("Count", 3)]),
            pack("Index List: Instances", &[("Count", 1)]),
            pack("Index List: Start", &[("Start", 0)]),
        ]
        .concat(),
    );
    s.terminate();
    m.at(BASE, &s.words);
    let draws = m.walk(BASE).unwrap();
    let d = &draws[0];
    assert!(d.indices.is_none());
    assert_eq!((d.primitive, d.count, d.instances, d.start), (9, 3, 1, 0));
}

/// A link jumps, a link with a return calls, and a returning barrier comes
/// back after the link.
#[test]
fn links_jump_and_call() {
    let mut m = Memory::new();
    let far = BASE + 0x800;
    let sub = BASE + 0xc00;
    let mut s = Stream::new();
    s.draw(6, 3, 0).link(far, false);
    m.at(BASE, &s.words);
    let mut s = Stream::new();
    s.link(sub, true).draw(6, 6, 3).terminate();
    m.at(far, &s.words);
    let mut s = Stream::new();
    s.draw(6, 9, 9).barrier(true);
    m.at(sub, &s.words);
    let draws = m.walk(BASE).unwrap();
    let starts: Vec<u32> = draws.iter().map(|d| d.start).collect();
    assert_eq!(starts, [0, 9, 3]);
}

fn refused(words: &[u8], what: &str) {
    let mut m = Memory::new();
    m.at(BASE, words);
    let e = m.walk(BASE).expect_err(what);
    assert!(e.contains(what), "{e}");
}

#[test]
fn what_gs1_does_not_model_is_refused_by_name() {
    // A tessellation block.
    refused(
        &[pack("VDM Tessellate", &[]), vec![0; 4]].concat(),
        "tessellation block",
    );
    // A VDM state update with tessellation words.
    refused(
        &pack("VDM State", &[("Tessellation present", 1)]),
        "with tessellation",
    );
    // An indirect draw that names its count in line as well (GZ18).
    refused(
        &pack(
            "Index List",
            &[
                ("Primitive", 6),
                ("Indirect buffer present", 1),
                ("Index count present", 1),
            ],
        ),
        "indirect index list at 0x100000000 with its Index count present",
    );
    refused(
        &pack(
            "Index List",
            &[
                ("Primitive", 6),
                ("Index count present", 1),
                ("Instance count present", 1),
                ("Start present", 1),
                ("Unk 1 present", 1),
            ],
        ),
        "unknown word 1",
    );
    // A draw without its count.
    refused(
        &pack(
            "Index List",
            &[
                ("Primitive", 6),
                ("Instance count present", 1),
                ("Start present", 1),
            ],
        ),
        "without its Index count present",
    );
    // A block type the stream has no name for.
    refused(&[0, 0, 0, 0xe0], "block of type 7");
    // A terminate with a stray bit.
    refused(&[1, 0, 0, 0xc0], "with other bits set");
    // A bit that no field covers: bit 9 of a barrier.
    refused(&[0, 2, 0, 0x20], "byte 1 set");
}

/// GZ28: an index list of no instances in line is a draw of nothing, as an
/// indirect one is: Mesa's Vulkan driver writes a `vkCmdDraw` of
/// `instanceCount` 0 as it is (`hk_draw`), which the renderer then skips.
#[test]
fn an_index_list_of_no_instances_in_line_is_a_draw_of_nothing() {
    let mut s = Stream::new();
    s.push(
        &[
            pack(
                "Index List",
                &[
                    ("Primitive", 6),
                    ("Index count present", 1),
                    ("Instance count present", 1),
                    ("Start present", 1),
                ],
            ),
            vec![3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        ]
        .concat(),
    );
    s.terminate();
    let mut m = Memory::new();
    m.at(BASE, &s.words);
    let draws = m.walk(BASE).unwrap();
    assert_eq!(draws.len(), 1);
    assert_eq!((draws[0].count, draws[0].instances), (3, 0));
}

#[test]
fn a_ppp_record_must_be_exactly_its_parts() {
    let mut m = Memory::new();
    // A header that marks the cull word, in a record one word too long.
    let rec = m.record(&[
        header(&[("Cull", 1), ("Viewport count", 1)]),
        pack("Cull", &[("Flat shading vertex", 3)]),
        vec![0; 4],
    ]);
    let mut s = Stream::new();
    s.ppp(rec).terminate();
    m.at(BASE, &s.words);
    let e = m.walk(BASE).unwrap_err();
    assert!(e.contains("whose parts take 8"), "{e}");
    // One word too short.
    let mut m = Memory::new();
    let rec = m.record(&[
        header(&[("Cull", 1), ("Cull 2", 1), ("Viewport count", 1)]),
        pack("Cull", &[("Flat shading vertex", 3)]),
    ]);
    let mut s = Stream::new();
    s.ppp(rec).terminate();
    m.at(BASE, &s.words);
    let e = m.walk(BASE).unwrap_err();
    assert!(e.contains("ends inside its Cull 2"), "{e}");
}

#[test]
fn the_walk_has_limits() {
    // A link to itself never ends: the block limit stops it.
    let mut m = Memory::new();
    let mut s = Stream::new();
    s.link(BASE, false);
    m.at(BASE, &s.words);
    let e = m.walk(BASE).unwrap_err();
    assert!(
        e.contains(&format!("more than {} blocks", vdm::MAX_BLOCKS)),
        "{e}"
    );
    // A call to itself: the depth limit.
    let mut m = Memory::new();
    let mut s = Stream::new();
    s.link(BASE, true);
    m.at(BASE, &s.words);
    assert!(m.walk(BASE).unwrap_err().contains("nested deeper than 8"));
    // A return with no call.
    refused(&pack("VDM Barrier", &[("Returns", 1)]), "returning barrier");
    // A stream that runs into memory the context does not map.
    let mut m = Memory::new();
    let mut s = Stream::new();
    s.link(BASE + 0x10_0000, false);
    m.at(BASE, &s.words);
    assert!(m.walk(BASE).unwrap_err().contains("not mapped"));
    // Draws past the limit: a call to a block of draws, many times.
    let mut m = Memory::of(0x2_0000);
    let mut s = Stream::new();
    for _ in 0..vdm::MAX_DRAWS / 64 + 1 {
        s.link(BASE + 0x1_0000, true);
    }
    s.terminate();
    m.at(BASE, &s.words);
    let mut sub = Stream::new();
    for _ in 0..64 {
        sub.draw(6, 3, 0);
    }
    sub.barrier(true);
    m.at(BASE + 0x1_0000, &sub.words);
    let e = m.walk(BASE).unwrap_err();
    assert!(
        e.contains(&format!("more than {} draws", vdm::MAX_DRAWS)),
        "{e}"
    );
}

/// GZ25, GP-k: the limit of draws in one stream is set by the multi-draw
/// of Mesa's Vulkan driver, which writes one indirect index list for each
/// of `maxDrawCount` possible draws of a `drawIndirectCount`, at most
/// `maxDrawIndirectCount` (65,535), each behind a VDM state of the vertex
/// shader's words, and `libagx_predicate_indirect` gives the draws past
/// the count no instances. Two such multi-draws in one stream walk, every
/// draw reading its own five words, and the PPP state is one value shared
/// by all of them.
#[test]
fn two_multi_draws_of_the_most_indirect_draws_walk() {
    const MOST: usize = 65_535;
    const COUNT: usize = 3;
    let words = BASE + 0x0100_0000;
    let buffer = BASE + 0x1000;
    let mut m = Memory::of(0x0100_0000 + 2 * MOST * 20);
    m.records = BASE + 0x00f0_0000;
    let (va, n) = m.record(&[
        header(&[("Fragment control", 1)]),
        pack("Fragment control", &[("Scissor enable", 1)]),
    ]);
    let mut s = Stream::new();
    s.barrier(false).ppp((va, n));
    for k in 0..2 * MOST {
        let at = words + 20 * k as u64;
        let instances = u32::from(k % MOST < COUNT);
        indirect_words(&mut m, at, &[3, instances, 0, 0, 0]);
        s.vertex_shader(0x40, 5);
        indexed_indirect(&mut s, buffer, 64, at, 6);
    }
    s.terminate();
    assert!(s.words.len() <= 0x00f0_0000, "{}", s.words.len());
    m.at(BASE, &s.words);
    let draws = m.walk(BASE).unwrap();
    assert_eq!(draws.len(), 2 * MOST);
    for (k, d) in draws.iter().enumerate() {
        assert_eq!(d.indirect, Some(words + 20 * k as u64), "{k}");
        assert_eq!(d.instances, u32::from(k % MOST < COUNT), "{k}");
        assert!(std::sync::Arc::ptr_eq(&d.ppp, &draws[0].ppp), "{k}");
    }
    assert_eq!(draws.iter().filter(|d| d.instances != 0).count(), 2 * COUNT);
}

/// The fuzz body takes the triangle's image whole, and the merge bar's
/// fuzzing: a fixed count of mutated images, with no wall-clock limit.
/// Each mutation writes a word over the stream or the records more often
/// than elsewhere.
#[test]
fn the_vdm_readers_take_mutated_streams_without_a_panic() {
    use super::vdm_fuzzing;
    let mut m = Memory::new();
    let s = triangle(&mut m);
    m.at(BASE, &s.words);
    let image = m.bytes[..0x1200].to_vec();
    assert_eq!(vdm_fuzzing::BASE, BASE);
    assert_eq!(vdm_fuzzing::one(&image).map(|d| d.len()), Some(1));
    let stream = s.words.len() as u64;
    let mut state = 0x1742u64;
    let mut step = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut accepted = 0;
    for _ in 0..3000 {
        let mut input = image.clone();
        for _ in 0..(step() % 4) + 1 {
            let pick = step();
            let at = match pick % 4 {
                0 | 1 => (pick >> 8) % stream,
                2 => 0x1000 + (pick >> 8) % 0x200,
                _ => (pick >> 8) % input.len() as u64,
            } as usize
                & !3;
            let value = match step() % 4 {
                0 => 0,
                1 => u32::MAX,
                2 => 1 << (step() % 32),
                _ => step() as u32,
            };
            let at = at.min(input.len() - 4);
            input[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        if vdm_fuzzing::one(&input).is_some() {
            accepted += 1;
        }
        vdm_fuzzing::one(&input[..(step() as usize) % input.len()]);
    }
    // Some mutations hit bytes the walk does not read.
    assert!(accepted > 0);
}

/// The words of an indirect draw, little-endian, at `va`.
fn indirect_words(m: &mut Memory, va: u64, words: &[u32]) {
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    m.at(va, &bytes);
}

/// The indirect index list of an indexed draw as Mesa's geometry chain
/// writes it (`agx_vdm_draw` with `agx_draw_indexed_indirect`, GF27): the
/// buffer, the address of the five words and the whole range, no count,
/// instances or start.
fn indexed_indirect(s: &mut Stream, buffer: u64, size: u64, words: u64, primitive: u64) {
    s.push(
        &[
            pack(
                "Index List",
                &[
                    ("Index buffer hi", buffer >> 32),
                    ("Primitive", primitive),
                    ("Restart enable", 1),
                    ("Index size", 2),
                    ("Index buffer size present", 1),
                    ("Index buffer present", 1),
                    ("Indirect buffer present", 1),
                ],
            ),
            pack(
                "Index List: Buffer lo",
                &[("Buffer lo", buffer & 0xffff_ffff)],
            ),
            pack(
                "Index List: Indirect buffer",
                &[
                    ("Address hi", words >> 32),
                    ("Address lo", words & 0xffff_ffff),
                ],
            ),
            pack("Index List: Buffer size", &[("Size", size)]),
        ]
        .concat(),
    );
}

/// GZ18, GD15: an indirect index list reads its draw from the words it
/// names, when the stream is walked. A direct draw's four words give the
/// count, the instances and the first vertex; an indexed draw's five give
/// the count, the instances, the first index, which moves the buffer and
/// shortens its range, and the base vertex. The first instance is left to
/// the shaders. The block after the list is read where the list ends.
#[test]
fn an_indirect_index_list_reads_its_draw_from_memory() {
    let mut m = Memory::new();
    let direct = BASE + 0x2000;
    let indexed = BASE + 0x2040;
    let buffer = BASE + 0x3000;
    indirect_words(&mut m, direct, &[36, 3, 12, 99]);
    indirect_words(&mut m, indexed, &[7, 1, 5, (-4i32) as u32, 99]);
    let mut s = Stream::new();
    s.push(
        &[
            pack(
                "Index List",
                &[("Primitive", 6), ("Indirect buffer present", 1)],
            ),
            pack(
                "Index List: Indirect buffer",
                &[
                    ("Address hi", direct >> 32),
                    ("Address lo", direct & 0xffff_ffff),
                ],
            ),
        ]
        .concat(),
    );
    s.push(
        &[
            pack("VDM State", &[("Restart index present", 1)]),
            pack("VDM State Restart Index", &[("Value", 0xffff_ffff)]),
        ]
        .concat(),
    );
    indexed_indirect(&mut s, buffer, 64, indexed, 9);
    s.draw(6, 3, 0).terminate();
    m.at(BASE, &s.words);
    let draws = m.walk(BASE).unwrap();
    assert_eq!(draws.len(), 3);
    let d = &draws[0];
    assert_eq!((d.count, d.instances, d.start), (36, 3, 12));
    assert_eq!((d.indices, d.indirect), (None, Some(direct)));
    let d = &draws[1];
    assert_eq!(d.vertex.restart_index, Some(u32::MAX));
    assert_eq!((d.count, d.instances, d.start as i32), (7, 1, -4));
    assert_eq!(d.indirect, Some(indexed));
    let i = d.indices.unwrap();
    assert_eq!(
        (i.va, i.bytes, i.size, i.restart),
        (buffer + 20, 44, 4, true)
    );
    let d = &draws[2];
    assert_eq!((d.count, d.indirect), (3, None));
}

/// An indirect draw of no instances is a draw of nothing, which a kernel
/// may well compute (a transform feedback of no primitives), as an index
/// list of no instances in line is (GZ28); a first index past the
/// buffer leaves a range of no bytes, whose indices the renderer reads as
/// 0 (GZ28); and words outside the context are refused by
/// name.
#[test]
fn an_indirect_draw_of_nothing_is_kept_and_unmapped_words_are_refused() {
    let mut m = Memory::new();
    let words = BASE + 0x2000;
    let buffer = BASE + 0x3000;
    indirect_words(&mut m, words, &[3, 0, 1000, 0, 0]);
    let mut s = Stream::new();
    indexed_indirect(&mut s, buffer, 64, words, 6);
    s.terminate();
    m.at(BASE, &s.words);
    let draws = m.walk(BASE).unwrap();
    assert_eq!((draws[0].count, draws[0].instances), (3, 0));
    let i = draws[0].indices.unwrap();
    assert_eq!((i.va, i.bytes), (buffer + 4000, 0));

    let mut m = Memory::new();
    let mut s = Stream::new();
    indexed_indirect(&mut s, buffer, 64, BASE + 0x10_0000, 6);
    s.terminate();
    m.at(BASE, &s.words);
    let e = m.walk(BASE).unwrap_err();
    assert!(
        e.contains("the words of an indirect draw at 0x100100000"),
        "{e}"
    );
}

/// The indices `values` of `size` bytes, little-endian.
fn raw_indices(size: u32, values: &[u32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|v| v.to_le_bytes()[..size as usize].to_vec())
        .collect()
}

fn host_indices(
    topology: Topology,
    size: u32,
    restart: Option<u32>,
    values: &[u32],
) -> Result<(Vec<u32>, bool, bool), String> {
    let raw = raw_indices(size, values);
    let i = vdm::Indices {
        va: 0,
        bytes: raw.len() as u64,
        size,
        restart: restart.is_some(),
    };
    let h = index_data(topology, i, restart, &raw)?;
    let each = if h.data.wide { 4 } else { 2 };
    let out: Vec<u32> = h
        .data
        .bytes
        .chunks(each)
        .map(|c| {
            if each == 4 {
                u32::from_le_bytes([c[0], c[1], c[2], c[3]])
            } else {
                u32::from(u16::from_le_bytes([c[0], c[1]]))
            }
        })
        .collect();
    assert_eq!(h.count as usize, out.len());
    Ok((out, h.data.wide, h.data.restart))
}

/// GZ18: the 32-bit indices with restart that Mesa's geometry kernels
/// write. In a list, a restart drops the vertices of the primitive it
/// interrupts, and the host gets the list without a restart: points lose
/// only the restarts, lines and triangles the part before each, and an
/// incomplete primitive at the end goes too. A strip or a fan keeps its
/// restarts for the host, 8-bit indices widened with 0xff as 0xffff, and
/// takes only the all-ones index. A restart with no index is refused.
#[test]
fn indices_with_restart_are_given_to_the_host_exactly() {
    const R: u32 = u32::MAX;
    assert_eq!(
        host_indices(Topology::Points, 4, Some(R), &[0, R, 1, 2, R, R, 3]).unwrap(),
        (vec![0, 1, 2, 3], true, false)
    );
    assert_eq!(
        host_indices(
            Topology::Triangles,
            4,
            Some(R),
            &[0, 1, 2, 3, 4, R, 5, 6, 7, R, 8]
        )
        .unwrap(),
        (vec![0, 1, 2, 5, 6, 7], true, false)
    );
    assert_eq!(
        host_indices(Topology::Lines, 4, Some(R), &[0, 1, 2, R, 3, 4, 5]).unwrap(),
        (vec![0, 1, 3, 4], true, false)
    );
    assert_eq!(
        host_indices(
            Topology::TriangleStrip,
            4,
            Some(R),
            &[0, 1, 2, 3, R, 4, 5, 6]
        )
        .unwrap(),
        (vec![0, 1, 2, 3, R, 4, 5, 6], true, true)
    );
    assert_eq!(
        host_indices(
            Topology::TriangleStrip,
            1,
            Some(0xff),
            &[0, 1, 2, 0xff, 3, 4, 5]
        )
        .unwrap(),
        (vec![0, 1, 2, 0xffff, 3, 4, 5], false, true)
    );
    assert_eq!(
        host_indices(
            Topology::Triangles,
            1,
            Some(0xff),
            &[0, 1, 2, 3, 0xff, 4, 5, 6]
        )
        .unwrap(),
        (vec![0, 1, 2, 4, 5, 6], false, false)
    );
    assert_eq!(
        host_indices(Topology::Triangles, 2, None, &[0, 1, 0xffff]).unwrap(),
        (vec![0, 1, 0xffff], false, false)
    );
    let e = host_indices(Topology::LineStrip, 4, Some(7), &[0, 7, 1]).unwrap_err();
    assert!(e.contains("restarts only on all ones"), "{e}");
    let raw = raw_indices(4, &[0, 1, 2]);
    let i = vdm::Indices {
        va: 0,
        bytes: 12,
        size: 4,
        restart: true,
    };
    let e = index_data(Topology::Triangles, i, None, &raw)
        .err()
        .unwrap();
    assert!(e.contains("no restart index"), "{e}");
}

/// The list of [`as_list`] as `(topology, indices, wide)`.
fn list(
    topology: Topology,
    count: u32,
    indices: Option<(&[u32], bool, bool)>,
    last: bool,
) -> Result<(Topology, Vec<u32>, bool), String> {
    let data = indices.map(|(v, wide, restart)| IndexData {
        bytes: raw_indices(if wide { 4 } else { 2 }, v),
        wide,
        restart,
    });
    let (t, h) = as_list(topology, count, data.as_ref(), last, MAX_SPLIT_PRIMITIVES)?;
    assert!(!h.data.restart);
    let each = if h.data.wide { 4 } else { 2 };
    let out: Vec<u32> = h
        .data
        .bytes
        .chunks(each)
        .map(|c| {
            if each == 4 {
                u32::from_le_bytes([c[0], c[1], c[2], c[3]])
            } else {
                u32::from(u16::from_le_bytes([c[0], c[1]]))
            }
        })
        .collect();
    assert_eq!(h.count as usize, out.len());
    Ok((t, out, h.data.wide))
}

/// GZ11e L9 (F12 of `GZ11-REPORT.md`): a strip or a fan whose fragment
/// shader reads the tile is drawn as the list of its primitives, each with
/// the vertices, the winding and the provoking vertex the host's strip or
/// fan gives it. An odd triangle of a strip is `(i, i + 2, i + 1)` with
/// the first vertex provoking and its rotation `(i + 1, i, i + 2)` with
/// the last; a fan's triangle is `(i + 1, i + 2, 0)` or its rotation
/// `(0, i + 1, i + 2)`. A restart starts a new strip, the parity and the
/// fan's centre with it. A direct draw's vertices are numbered from 0.
#[test]
fn a_strip_or_a_fan_that_reads_the_tile_is_drawn_as_its_list() {
    use Topology::*;
    // weston's quads: a direct strip of four vertices, GL's last vertex.
    assert_eq!(
        list(TriangleStrip, 4, None, true).unwrap(),
        (Triangles, vec![0, 1, 2, 2, 1, 3], true)
    );
    assert_eq!(
        list(TriangleStrip, 5, None, false).unwrap(),
        (Triangles, vec![0, 1, 2, 1, 3, 2, 2, 3, 4], true)
    );
    // Each odd triangle keeps the winding of the host's order.
    let winding = |t: &[u32]| {
        let p = |v: u32| [i64::from(v), i64::from(v % 2)];
        let (a, b, c) = (p(t[0]), p(t[1]), p(t[2]));
        ((b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])).signum()
    };
    for last in [false, true] {
        let (_, l, _) = list(TriangleStrip, 6, None, last).unwrap();
        for (i, t) in l.chunks(3).enumerate() {
            let i = i as u32;
            let host = if i.is_multiple_of(2) {
                [i, i + 1, i + 2]
            } else {
                [i, i + 2, i + 1]
            };
            assert_eq!(winding(t), winding(&host), "triangle {i}, last {last}");
            let provoking = if last { t[2] } else { t[0] };
            assert_eq!(provoking, if last { i + 2 } else { i }, "triangle {i}");
        }
    }
    assert_eq!(
        list(TriangleFan, 5, None, true).unwrap(),
        (Triangles, vec![0, 1, 2, 0, 2, 3, 0, 3, 4], true)
    );
    assert_eq!(
        list(TriangleFan, 4, None, false).unwrap(),
        (Triangles, vec![1, 2, 0, 2, 3, 0], true)
    );
    assert_eq!(
        list(LineStrip, 4, None, true).unwrap(),
        (Lines, vec![0, 1, 1, 2, 2, 3], true)
    );
    // Too few vertices for a primitive: an empty list.
    assert_eq!(
        list(TriangleStrip, 2, None, true).unwrap(),
        (Triangles, vec![], true)
    );
    // Indices with restart, 16 bits kept: each run is its own strip.
    let r = 0xffff;
    assert_eq!(
        list(
            TriangleStrip,
            0,
            Some((&[7, 8, 9, 10, r, 20, 21, 22], false, true)),
            true
        )
        .unwrap(),
        (Triangles, vec![7, 8, 9, 9, 8, 10, 20, 21, 22], false)
    );
    assert_eq!(
        list(
            TriangleFan,
            0,
            Some((&[5, 6, 7, 8, u32::MAX, 1, 2, u32::MAX, 3, 4, 0], true, true)),
            true
        )
        .unwrap(),
        (Triangles, vec![5, 6, 7, 5, 7, 8, 3, 4, 0], true)
    );
    // Without restart, 0xffff is an index like another.
    assert_eq!(
        list(LineStrip, 0, Some((&[1, r, 2], false, false)), true).unwrap(),
        (Lines, vec![1, r, r, 2], false)
    );
    // A list is not converted, and more primitives than a job issues one
    // at a time are refused before the list is made.
    assert!(list(Triangles, 3, None, true).is_err());
    let e = list(TriangleStrip, u32::MAX, None, true).unwrap_err();
    assert!(e.contains("primitives one job issues one at a time"), "{e}");
    let (_, h) = as_list(TriangleStrip, 12, None, true, 10).unwrap();
    assert_eq!(h.count, 30);
    assert!(as_list(TriangleStrip, 13, None, true, 10).is_err());
    let indexed = IndexData {
        bytes: raw_indices(2, &[0, 1, 2, 3, 4]),
        wide: false,
        restart: false,
    };
    assert!(as_list(TriangleStrip, 0, Some(&indexed), true, 2).is_err());
}

/// GD21, GU17: the occlusion query of each draw is the visibility mode of
/// the last `Fragment control` and the slot of the last `Fragment
/// occlusion query`, each kept in the PPP state until a record sets it
/// again; a mode with no slot is refused by name. A counting query adds
/// to its slot, wrapping, and a boolean one sets it to 1 when any sample
/// passed and leaves it otherwise (D6).
#[test]
fn the_occlusion_query_of_a_draw_is_its_mode_and_slot() {
    use super::draw::{Occlusion, occlusion};
    let mut m = Memory::new();
    let control = |mode: u64| pack("Fragment control", &[("Visibility mode", mode)]);
    let slot = |index: u64| pack("Fragment occlusion query", &[("Index", index)]);
    let both = |m: &mut Memory, mode: u64, index: u64| {
        m.record(&[
            header(&[("Fragment control", 1), ("Occlusion query", 1)]),
            control(mode),
            slot(index),
        ])
    };
    let counting = both(&mut m, 2, 7);
    let mode_only = m.record(&[header(&[("Fragment control", 1)]), control(3)]);
    let none = m.record(&[header(&[("Fragment control", 1)]), control(0)]);
    let last = both(&mut m, 3, 32767);
    let mut s = Stream::new();
    s.ppp(counting).draw(6, 3, 0);
    s.ppp(mode_only).draw(6, 3, 0);
    s.ppp(none).draw(6, 3, 0);
    s.ppp(last).draw(6, 3, 0).terminate();
    m.at(BASE, &s.words);
    let draws = m.walk(BASE).unwrap();
    let got: Vec<_> = draws.iter().map(|d| occlusion(&d.ppp).unwrap()).collect();
    assert_eq!(
        got,
        [
            Some(Occlusion {
                counting: true,
                index: 7
            }),
            Some(Occlusion {
                counting: false,
                index: 7
            }),
            None,
            Some(Occlusion {
                counting: false,
                index: 32767
            }),
        ]
    );
    // A mode with no slot word.
    let mut m = Memory::new();
    let rec = m.record(&[header(&[("Fragment control", 1)]), control(2)]);
    let mut s = Stream::new();
    s.ppp(rec).draw(6, 3, 0).terminate();
    m.at(BASE, &s.words);
    let draws = m.walk(BASE).unwrap();
    let e = occlusion(&draws[0].ppp).unwrap_err();
    assert!(e.contains("no Fragment occlusion query word"), "{e}");
    // What each mode writes.
    let c = Occlusion {
        counting: true,
        index: 0,
    };
    let b = Occlusion {
        counting: false,
        index: 0,
    };
    assert_eq!(c.apply(1000, 3500), 4500);
    assert_eq!(c.apply(5, 0), 5);
    assert_eq!(c.apply(u64::MAX, 2), 1);
    assert_eq!(b.apply(0, 3500), 1);
    assert_eq!(b.apply(9, 0), 9);
    assert_eq!(b.apply(9, 1), 1);
}
