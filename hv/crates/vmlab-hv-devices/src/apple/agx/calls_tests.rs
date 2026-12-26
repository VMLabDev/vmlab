//! Functions of a shader as the device reads them (card #3483), with
//! programs of our own: what is read, what is kept, and what a job gives on
//! a host device. The placing itself is tested in `vmlab-hv-agx`'s
//! `calls_tests.rs`, against the executor.

use super::cdm_tests::Stream;
use super::fuzzing::{self, Scene};
use super::queue::Renderer as _;
use super::render_tests::{UNWRITTEN, put_stream};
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
