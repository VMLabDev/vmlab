//! Functions of a shader as the device reads them (card #3483), with
//! programs of our own: what is read, what is kept, and what a job gives on
//! a host device. The placing itself is tested in `vmlab-hv-agx`'s
//! `calls_tests.rs`, against the executor.

use super::cdm_tests::Stream;
use super::compute::CallSearch;
use super::fuzzing::{self, Scene};
use super::queue::Renderer as _;
use super::register_texture_tests::scaled;
use super::render_tests::{CS_USC, UNWRITTEN, put_stream};
use super::render_tests::{compute_code_into, compute_job, memfd_memory, node, open, out_words};
use super::shader_cache::ShaderCache;
use super::target::UscList;
use super::uat::UserVm;
use super::vulkan::VulkanRenderer;
use super::{background, write_back_tests};
use vmlab_hv_agx::isa::Op;

/// `ldimm r<d>, <bits>`.
fn ldimm(d: u8, bits: u32) -> Vec<u8> {
    let mut code = vec![0x62, 1 | (4 * d)];
    code.extend(bits.to_le_bytes());
    code
}

/// `mov r<d>, r<s>`.
fn mov(d: u8, s: u8) -> Vec<u8> {
    vec![0x7e, 1 | (4 * d), 0x40 | (2 * s), 0x0a, 0x80, 0]
}

/// `call` to a place `by` bytes on.
fn call(by: i32) -> Vec<u8> {
    let mut code = vec![0x10, 0xc0];
    code.extend(by.to_le_bytes());
    code
}

/// `iadd r4, r4.sx, r5.sx`.
const ADD: [u8; 8] = [0x8e, 0x11, 0xc8, 0xa6, 0x6c, 0, 0, 0];
const RET: [u8; 2] = [0x14, 0x02];
const STOP: [u8; 2] = [0x88, 0];
/// `mov r0, thread_in_grid_x`.
const THREAD: [u8; 4] = [0xf2, 0x01, 0x10, 0x04];
/// `store r1, dr2, r0.sx, i32, x`.
const STORE: [u8; 8] = [0x45, 0x09, 0x04, 0x04, 0x00, 0xc0, 0x12, 0x00];

/// `f(r4) = r4 + n`.
fn plus(n: u32) -> Vec<u8> {
    [ldimm(5, n), ADD.to_vec(), RET.to_vec()].concat()
}

/// The code before the calls: `r10` and `r4` are the thread, and the counter
/// of the pops in `r0l` is 0. And the code after them: `OUT[r10] = r4`.
fn around() -> (Vec<u8>, Vec<u8>) {
    let before = [THREAD.to_vec(), mov(10, 0), mov(4, 0), ldimm(0, 0)].concat();
    let after = [
        mov(0, 10),
        mov(1, 4),
        ldimm(2, 0),
        ldimm(3, 16),
        STORE.to_vec(),
        STOP.to_vec(),
    ];
    (before, after.concat())
}

/// `f`, then a main part that calls it twice, and where that starts.
fn twice(n: u32) -> (Vec<u8>, u64) {
    let f = plus(n);
    let (before, after) = around();
    let first = -((f.len() + before.len()) as i32);
    let main = [before, call(first), call(first - 6), after].concat();
    let at = f.len() as u64;
    ([f, main].concat(), at)
}

/// A job of 16 threads of the kernel `code`, whose main part is at `main`.
fn launch(scene: &Scene, code: Vec<u8>, main: u64) {
    let lists = compute_code_into(scene, &[("calls".to_string(), code, main)]);
    let mut s = Stream::new();
    s.first_barrier();
    let a = s.words.len();
    s.direct([16, 1, 1], [8, 1, 1]).barrier().terminate();
    put_stream(scene, s.words.clone(), &[(a, lists[0])]);
}

/// Two jobs of one kernel at one address. Between them the guest changes the
/// function that it calls, and no byte of its main part.
#[test]
fn a_kernel_calls_the_function_that_is_in_memory_at_its_launch() {
    let scene = Scene::with_memory(memfd_memory());
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    for n in [100, 7] {
        let (code, main) = twice(n);
        launch(&scene, code, main);
        let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
        users.bind(fuzzing::VM_SLOT).unwrap();
        renderer.run(&compute_job(), &mut users).unwrap();
        for (i, got) in out_words(&scene, 32).into_iter().enumerate() {
            let want = if i < 16 { i as u32 + 2 * n } else { UNWRITTEN };
            assert_eq!(got, want, "OUT[{i}] with {n}");
        }
    }
}

/// `call r<r>`, and the `jmp_incomplete` back to it.
fn call_register(r: u8) -> Vec<u8> {
    vec![0x04, 2 * r, 0, 0, 0xfe, 0]
}

/// `load r12, dr2, r0.sx, i32, x`.
const LOAD: [u8; 8] = [0x05, 0x61, 0x04, 0x04, 0x00, 0xc0, 0x12, 0x00];

/// The offset from the USC base of the code that [`launch`] puts in memory.
const CODE: u32 = (CS_USC + 0x40 - fuzzing::UVA) as u32;

/// 16 threads of a kernel that goes through a list of three steps in memory
/// and calls the function that each names. The functions are `f(r4) = r4 + n`
/// of each `n` of `adds`, and then one that calls itself through a register.
/// `list`: the places of the functions in the code. Gives what the threads
/// wrote, or the refusal of the job.
fn steps(
    scene: &Scene,
    renderer: &mut VulkanRenderer,
    adds: &[u32],
    list: [u32; 3],
) -> Result<Vec<u32>, String> {
    let mut code: Vec<u8> = adds.iter().flat_map(|n| plus(*n)).collect();
    let own = CODE + code.len() as u32;
    code.extend(
        [
            mov(11, 1),
            ldimm(12, own),
            call_register(12),
            vec![0x14, 22],
        ]
        .concat(),
    );
    let main = code.len();
    let (before, after) = around();
    let step = |at: u64| {
        let (low, high) = (ldimm(2, at as u32), ldimm(3, (at >> 32) as u32));
        [low, high, LOAD.to_vec(), call_register(12)].concat()
    };
    // The list is after the code, which is as long wherever the list is.
    let end = main + before.len() + 3 * step(0).len() + after.len();
    let data = end.next_multiple_of(4);
    code.extend(before);
    for k in 0..3 {
        code.extend(step(CS_USC + 0x40 + data as u64 + 4 * k));
    }
    code.extend(after);
    assert_eq!(code.len(), end);
    code.resize(data, 0);
    code.extend(list.iter().flat_map(|at| (CODE + at).to_le_bytes()));
    launch(scene, code, main as u64);
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    let ran = renderer.run(&compute_job(), &mut users);
    ran.map_err(|e| format!("{e:?}"))?;
    Ok(out_words(scene, 32))
}

/// The functions of a kernel's list are found at each launch: the guest
/// changes the list, or a function on it, and no byte of the kernel.
#[test]
fn a_kernel_calls_the_functions_of_its_list_as_it_is_at_the_launch() {
    let scene = Scene::with_memory(memfd_memory());
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let size = plus(0).len() as u32;
    let [f, g, h] = [0, size, 2 * size];
    for (adds, list, sum) in [
        ([1, 20, 300], [f, g, f], 22),
        ([1, 20, 300], [f, g, f], 22),
        ([1, 20, 300], [h, g, g], 340),
        ([1, 20, 300], [g, g, g], 60),
        ([1, 50, 300], [g, g, g], 150),
        ([1, 50, 300], [f, g, h], 351),
    ] {
        let got = steps(&scene, &mut renderer, &adds, list).unwrap();
        for (i, got) in got.into_iter().enumerate() {
            let want = if i < 16 { i as u32 + sum } else { UNWRITTEN };
            assert_eq!(got, want, "OUT[{i}] of {adds:?} by {list:?}");
        }
    }
    // An address on no page of the guest, and a function that calls itself.
    let e = steps(&scene, &mut renderer, &[1, 50, 300], [f, 0x7000_0000, f]).unwrap_err();
    assert!(e.contains("a function"), "{e}");
    let e = steps(&scene, &mut renderer, &[1, 50, 300], [f, 3 * size, f]).unwrap_err();
    assert!(e.contains("calls itself, through a register"), "{e}");
    // And the kernel runs again after them.
    let got = steps(&scene, &mut renderer, &[1, 50, 300], [f, f, f]).unwrap();
    assert_eq!(got[15], 18);
}

/// G2673 (card #3645): the same kernel with the same functions at other
/// addresses has the same pipelines: the addresses are in its uniform buffer.
/// G2678: also when the functions change their places with each other.
#[test]
fn a_kernel_whose_functions_move_has_the_same_pipelines() {
    let scene = Scene::with_memory(memfd_memory());
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let size = plus(0).len() as u32;
    let [f, g, h] = [0, size, 2 * size];
    let first = steps(&scene, &mut renderer, &[1, 20, 7], [f, g, f]).unwrap();
    assert_eq!(first[0], 22);
    let pipelines = renderer.cached_kernels().unwrap();
    let moved = steps(&scene, &mut renderer, &[7, 1, 20], [g, h, g]).unwrap();
    assert_eq!(moved, first);
    assert_eq!(renderer.cached_kernels(), Some(pipelines));
    let swapped = steps(&scene, &mut renderer, &[20, 1, 7], [g, f, g]).unwrap();
    assert_eq!(swapped, first);
    assert_eq!(renderer.cached_kernels(), Some(pipelines));
}

/// N1 of card #3598: a function of a kernel that samples at the offset in `r13`
/// is called for a texture of floats and for one of integers. The probe runs
/// again with a name for the sample of each call.
#[test]
fn two_calls_of_a_kernel_sample_textures_of_two_classes() {
    use super::cmdbuf::by_name;
    use super::miptree::{Element, Shape, Tiling};
    use super::target::{encode_texture_word, encode_uniform_word, usc};
    use super::texture::{Dimension, TEXTURE_SIZE, Texture, encode_texture};
    use vm_memory::{Bytes, GuestAddress};
    let scene = Scene::with_memory(memfd_memory());
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    // `smpf r4_r5_r6_r7, du2, r13, ss0, r14, 0, 2d, xyzw, auto_lod`.
    let smpf = [
        0x31, 0x91, 0x1c, 0x00, 0xda, 0x62, 0x0f, 0x4a, 0x01, 0x00, 0x00, 0x00,
    ];
    let mut code = [&smpf[..], &RET].concat();
    let main = code.len();
    let (before, after) = around();
    code.extend(
        [
            before,
            ldimm(14, 0.5f32.to_bits()),
            ldimm(15, 0.5f32.to_bits()),
        ]
        .concat(),
    );
    for (offset, then) in [(0, mov(16, 4)), (TEXTURE_SIZE, mov(5, 16))] {
        // The offset plus 0 times the thread, which the translator does not
        // know.
        code.extend([ldimm(8, 0), ldimm(9, offset as u32), scaled(13, 10)].concat());
        code.extend(call(-(code.len() as i32)));
        code.extend(then);
    }
    code.extend([ADD.to_vec(), after].concat());
    let length = code.len();
    launch(&scene, code, main as u64);

    let write = |va: u64, bytes: &[u8]| {
        let at = GuestAddress(fuzzing::user_phys(va));
        scene.memory.write_slice(bytes, at).unwrap();
    };
    let [uniforms, set, heap, texels] = [0x2000, 0x2100, 0x2200, 0x2400].map(|at| CS_USC + at);
    assert!(length < 0x1f00);
    for (n, (kind, value)) in [(0, 255), (3, 7)].into_iter().enumerate() {
        let address = texels + 0x400 * n as u64;
        let t = Texture {
            dimension: Dimension::D2,
            channels: 0x28,
            kind,
            swizzle: [0, 1, 2, 3],
            srgb: false,
            first_level: 0,
            last_level: 0,
            address,
            acceleration: None,
            sparse: false,
            shape: Shape {
                tiling: Tiling::Gpu,
                element: Element::pixel(4),
                width: 16,
                height: 16,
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
        write(address, &[value; 0x400]);
        write(set + (n * TEXTURE_SIZE) as u64, &encode_texture(&t));
    }
    write(heap, &by_name("Sampler").pack(&[]));
    write(uniforms + 8, &set.to_le_bytes());
    let mut sampler = encode_texture_word(0, 1, heap);
    sampler[0] = usc::SAMPLER;
    let mut list = [encode_uniform_word(0, 8, uniforms), sampler].concat();
    list.extend([usc::SHADER, 0]);
    list.extend((CODE + main as u32).to_le_bytes());
    list.extend([usc::REGISTERS, 0x01, 0, 0, usc::NO_PRESHADER, 0]);
    write(CS_USC, &list);

    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    renderer.run(&compute_job(), &mut users).unwrap();
    let want = 1.0f32.to_bits() + 7;
    assert_eq!(out_words(&scene, 16), [want; 16]);
}

/// The first passes of the search run one thread group. A function that only
/// a thread of the second group calls is found by the pass over the whole
/// launch.
#[test]
fn a_function_that_only_the_second_group_calls_is_found() {
    let scene = Scene::with_memory(memfd_memory());
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    // `load r12, dr2, r10.sx, i32, x`: the thread's own step.
    let own = [0x05, 0x61, 0x44, 0x04, 0x01, 0xc0, 0x12, 0x00];
    let line = vmlab_hv_agx::isa::decode_one(&own, 0).unwrap().disasm(0);
    assert!(line.contains("r10.sx"), "{line}");
    let mut code = [plus(1), plus(20)].concat();
    let main = code.len();
    let (before, after) = around();
    let calls = [own.to_vec(), call_register(12)].concat();
    let end = main + before.len() + 12 + calls.len() + after.len();
    let data = end.next_multiple_of(4);
    let at = CS_USC + 0x40 + data as u64;
    let (low, high) = (ldimm(2, at as u32), ldimm(3, (at >> 32) as u32));
    code.extend([before, low, high, calls, after].concat());
    code.resize(data, 0);
    let second = CODE + plus(1).len() as u32;
    code.extend((0..16).flat_map(|i| if i < 8 { CODE } else { second }.to_le_bytes()));
    launch(&scene, code, main as u64);
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    renderer.run(&compute_job(), &mut users).unwrap();
    for (i, got) in out_words(&scene, 16).into_iter().enumerate() {
        let want = i as u32 + if i < 8 { 1 } else { 20 };
        assert_eq!(got, want, "OUT[{i}]");
    }
}

/// The search ends: a set that lost a key, and one that names another
/// function in every pass, are refused. A key of a descriptor is left alone.
#[test]
fn the_search_for_functions_has_an_end() {
    use vmlab_hv_agx::calls::MAX_FUNCTIONS;
    use vmlab_hv_agx::translate::{BELOW_ZERO_KEY, CALL_KEY, CALL_MISSED, SAMPLER_KEY};
    let descriptors = [
        0x1000,
        SAMPLER_KEY | CALL_KEY | 1,
        BELOW_ZERO_KEY | CALL_KEY | 2,
    ];
    let mut search = CallSearch::new(vec![0x40]);
    let mut keys = descriptors.to_vec();
    keys.extend([
        CALL_KEY | 0x80,
        CALL_KEY | 0x40,
        CALL_KEY | CALL_MISSED | 0x80,
    ]);
    assert_eq!(search.named(&mut keys, 0, "a test"), Ok(vec![0x40, 0x80]));
    assert_eq!(keys, descriptors);
    let e = search.named(&mut keys, 1, "a test").unwrap_err();
    assert!(e.contains("are lost"), "{e}");

    let mut search = CallSearch::new(Vec::new());
    let mut pass = |n: usize| search.named(&mut vec![CALL_KEY | n as u64], 0, "a test");
    for n in 1..=MAX_FUNCTIONS {
        assert_eq!(pass(n), Ok(vec![n as u32]));
    }
    let e = pass(MAX_FUNCTIONS + 1).unwrap_err();
    assert!(e.contains("not all found"), "{e}");

    // One group until it names no other function, then the whole launch.
    let mut search = CallSearch::new(Vec::new());
    assert!(search.goes_on(vec![1]) && search.first_group);
    assert!(search.goes_on(vec![1]) && !search.first_group);
    assert!(search.goes_on(vec![1, 2]) && !search.first_group);
    assert!(!search.goes_on(vec![1, 2]));
    // A kernel whose functions are kept starts with the whole launch.
    assert!(!CallSearch::new(vec![1]).first_group);
}

/// G1613: a draw that names a part of the functions that its shader was made
/// with leaves the shader as it is, so the set still depends on the order of
/// the draws. G2678: one that names another takes only those that are named
/// now, and the set does not grow with each draw.
#[test]
fn the_shader_of_a_draw_keeps_the_functions_that_it_has() {
    let mut search = CallSearch::of_draws(vec![1, 2, 3]);
    assert!(!search.goes_on(vec![2]));
    assert_eq!(search.chosen(), [1, 2, 3]);
    assert!(search.goes_on(vec![0, 2]));
    assert_eq!(search.chosen(), [0, 2]);
    let many: Vec<u32> = (10..26).collect();
    assert!(search.goes_on(many.clone()));
    assert_eq!(search.chosen(), many);
    assert!(!search.goes_on(vec![10]));
    // Past a number of them only those that are named now stay.
    let mut search = CallSearch::of_draws((10..27).collect());
    assert!(search.goes_on(vec![10]));
    assert_eq!(search.chosen(), [10]);
    // A kernel has those of its last pass alone.
    let mut search = CallSearch::new(vec![1, 2]);
    assert!(search.goes_on(vec![2]));
    assert_eq!(search.chosen(), [2]);
}

/// The cache of the fragment jobs' programs: the same code at another
/// address is the same program, and one changed byte of a function is
/// another. The program holds the function twice and no call.
#[test]
fn a_program_is_kept_with_the_bytes_of_its_functions() {
    use write_back_tests::{SLOT, VA, guest};
    let (memory, mut users) = guest();
    let (code, main) = twice(3);
    let two = [code.clone(), vec![0; 0x100 - code.len()], code].concat();
    write_back_tests::write(&memory, &two);
    users.begin_job(SLOT).unwrap();
    let list = |at: u64| UscList {
        shader: Some((at + main) as u32),
        ..UscList::default()
    };
    let mut cache = ShaderCache::default();
    let mut get = |users: &mut UserVm, at: u64| {
        let p = background::cached_program(users, SLOT, VA, &list(at), "a test", &mut cache);
        let c = cache.counts();
        (p.unwrap(), (c.decoded, c.programs))
    };
    let (first, counts) = get(&mut users, 0);
    assert_eq!(counts, (1, 0));
    let count = |op: Op| first.main.iter().filter(|i| i.op == op).count();
    assert_eq!(
        (count(Op::Iadd), count(Op::Call), count(Op::Ret)),
        (2, 0, 0)
    );
    assert_eq!(get(&mut users, 0x100).1, (1, 1));

    // The value that the function of the second copy adds.
    let mut changed = two;
    changed[0x102] = 4;
    write_back_tests::write(&memory, &changed);
    let (other, counts) = get(&mut users, 0x100);
    assert_eq!(counts, (2, 1));
    assert_ne!(other.main, first.main);
    assert_eq!(get(&mut users, 0).1, (2, 2));
}

/// Hostile code is refused by name: a function that calls itself, one that
/// is on no page of the guest, and a chain of more functions than are read.
#[test]
fn functions_that_cannot_be_placed_are_refused_by_name() {
    use write_back_tests::{SLOT, VA, guest};
    let refusal = |code: Vec<u8>, main: usize| {
        let (memory, mut users) = guest();
        write_back_tests::write(&memory, &code);
        users.begin_job(SLOT).unwrap();
        let list = UscList {
            shader: Some(main as u32),
            ..UscList::default()
        };
        background::program(&mut users, SLOT, VA, &list, "a test").unwrap_err()
    };
    let own = [call(0), RET.to_vec(), call(-8), STOP.to_vec()].concat();
    let e = refusal(own, 8);
    assert!(e.contains("calls itself"), "{e}");
    let e = refusal([call(0x7000_0000), STOP.to_vec()].concat(), 0);
    assert!(e.contains("a function at"), "{e}");
    let mut chain = call(6).repeat(100);
    chain.extend([RET, STOP].concat());
    let e = refusal(chain, 0);
    assert!(e.contains("more than 64 functions"), "{e}");
}
