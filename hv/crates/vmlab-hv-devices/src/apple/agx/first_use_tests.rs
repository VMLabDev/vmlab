//! What a job spends on a shader before Vulkan sees it (card #2998), on a
//! background program of the length of the generic one that Apple's driver
//! gives the first pass of a process: 48,778 instructions, the count that
//! `dispatch_tests` names. The program is our own dispatch of
//! `dispatch_tests`, with enough cases for that length.

use std::sync::Arc;
use std::time::Instant;

use vm_memory::{Bytes, GuestAddress};
use vmlab_hv_agx::program::{Program, decode_run};
use vmlab_hv_agx::translate::{Bindings, Stage, TilePlace, ZsTests, translate};

use super::background;
use super::dispatch_tests::{REACHED, dispatch_of};
use super::eot::{self, Loads};
use super::prepared::Prepared;
use super::queue::Fragment;
use super::shader_cache::{Counts, MAX_KEPT, MAX_KEPT_STORES, ShaderCache};
use super::target::{self, Format, Layout, Target, Tilebuffer, usc};
use super::uat::UserVm;
use super::write_back_tests::{SLOT, TTBS, VA, guest, write};
use crate::GuestMemory;

/// 19 instructions a case with [`BODIES`] bodies: 48,774 with the `stop`.
const CASES: u32 = 2567;
const BODIES: usize = 3;
const UNIFORM: u64 = VA + 0x100;
const CODE: u64 = VA + 0x4000;

/// A job whose background program is the dispatch of `cases` cases at
/// [`CODE`], its case 1,250 asked for.
fn job(cases: u32) -> (GuestMemory, UserVm, Fragment, Vec<Target>, Tilebuffer) {
    let (memory, mut users) = guest();
    let mut bytes = target::encode_uniform_word(4, 2, UNIFORM).to_vec();
    bytes.extend([usc::SHADER, 0]);
    bytes.extend(((CODE - VA) as u32).to_le_bytes());
    bytes.extend([usc::REGISTERS, 0x01, 0, 0, usc::NO_PRESHADER, 0]);
    bytes.resize((UNIFORM - VA) as usize, 0);
    bytes.extend(REACHED.to_le_bytes());
    bytes.resize((CODE - VA) as usize, 0);
    bytes.extend(dispatch_of(cases, BODIES));
    write(&memory, &bytes);
    users.begin_job(SLOT).unwrap();
    let fragment = Fragment {
        width: 8,
        height: 8,
        usc_base: VA,
        eot_usc: 0,
        bg_usc: 4,
        zs: Default::default(),
        sampler_heap: 0,
        sampler_count: 0,
        multisamplectl: 0,
        oclqry_base: 0,
        tile_size: None,
        samples: 1,
    };
    let at = VA + (16 << 20);
    let target = Target::plain(0, Format::Rgba8Unorm, Layout::GpuTiled, 8, 8, at);
    let tile = Tilebuffer {
        offsets: vec![(0, 0)],
        samples: 1,
        layered: false,
        dropped: Vec::new(),
    };
    (memory, users, fragment, vec![target], tile)
}

/// What the parts of a first use take. Run by hand, with
/// `--release -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement, not a check"]
fn time_of_the_first_use_of_a_long_program() {
    let (_, mut users, fragment, targets, tile) = job(CASES);
    let mut cache = ShaderCache::default();
    for n in 0..3 {
        let started = Instant::now();
        background::background(&mut users, SLOT, &fragment, &targets, &tile, &mut cache).unwrap();
        eprintln!("background program, use {n}: {:?}", started.elapsed());
    }
    let code = dispatch_of(CASES, BODIES);
    let started = Instant::now();
    let main = decode_run(&code, "main").unwrap();
    eprintln!(
        "decode of {} instructions once: {:?}",
        main.len(),
        started.elapsed()
    );
    let program = vmlab_hv_agx::program::Program {
        preamble: None,
        main,
    };
    let uniforms = [(4, REACHED as u16), (5, 0)].into();
    let started = Instant::now();
    let (case, _) = eot::dispatch(&program, &uniforms, Loads::Values, &mut |_, _| {
        Err("no memory".into())
    })
    .unwrap();
    eprintln!("run as a dispatch: {:?}", started.elapsed());
    let bindings = Bindings {
        tile: vec![(0, 0)],
        samples: 1,
        ..Bindings::default()
    };
    let started = Instant::now();
    let t = translate(&case, Stage::Fragment, &bindings).unwrap();
    eprintln!(
        "translation of the case of {} instructions to {} words: {:?}",
        case.main.len(),
        t.spirv.len(),
        started.elapsed()
    );
}

/// Card #2998: the second job with the same shader takes its program and its
/// translation from the cache, and gets what the first got. The uniforms are
/// read at each job: another case is run and translated, and the program
/// stays. A program that the guest changed in place is decoded again.
#[test]
fn a_shader_is_decoded_and_translated_once() {
    let (memory, mut users, fragment, targets, tile) = job(CASES);
    let mut cache = ShaderCache::default();
    let run = |users: &mut UserVm, cache: &mut ShaderCache| {
        let b = background::background(users, SLOT, &fragment, &targets, &tile, cache).unwrap();
        (b.spirv, cache.counts())
    };
    let (first, counts) = run(&mut users, &mut cache);
    let once = Counts {
        decoded: 1,
        translated: 1,
        ..Counts::default()
    };
    assert_eq!(counts, once);
    let (second, counts) = run(&mut users, &mut cache);
    let twice = Counts {
        programs: 1,
        translations: 1,
        ..once
    };
    assert_eq!(counts, twice);
    assert!(Arc::ptr_eq(&second, &first));

    // The case after it.
    let put = |va: u64, bytes: &[u8]| {
        let pa = users_address(&memory, va);
        memory.write_slice(bytes, pa).unwrap();
    };
    put(UNIFORM, &(REACHED + 1).to_le_bytes());
    let (other, counts) = run(&mut users, &mut cache);
    assert_eq!((counts.decoded, counts.translated), (1, 2));
    assert!(other != first);
    let fresh = run(&mut users, &mut ShaderCache::default()).0;
    assert!(other == fresh);

    // One byte of the program: the case that the first `ldimm` names.
    put(CODE + 2, &[1]);
    let (changed, counts) = run(&mut users, &mut cache);
    assert_eq!((counts.decoded, counts.translated), (2, 3));
    let fresh = run(&mut users, &mut ShaderCache::default()).0;
    assert!(changed == fresh);

    // A reset keeps nothing.
    cache.clear();
    let (again, counts) = run(&mut users, &mut cache);
    assert_eq!((counts.decoded, counts.translated), (3, 4));
    assert!(again == changed);
}

/// Card #3215: the end-of-tile program is translated once for the values of its
/// uniforms, and a refusal is kept as one: here that of the dispatch, which is
/// no end-of-tile program. Those kept are bounded, apart from the others.
#[test]
fn an_end_of_tile_program_is_translated_once_also_when_it_is_refused() {
    let (memory, mut users, fragment, targets, tile) = job(4);
    let fragment = Fragment {
        eot_usc: fragment.bg_usc,
        ..fragment
    };
    let run = |users: &mut UserVm, cache: &mut ShaderCache| {
        let why = background::end_of_tile(users, SLOT, &fragment, &targets, &tile, cache);
        let counts = cache.counts();
        (why.unwrap_err(), counts.stores_made, counts.stores)
    };
    let mut cache = ShaderCache::default();
    let (first, ..) = run(&mut users, &mut cache);
    assert_eq!(run(&mut users, &mut cache), (first.clone(), 1, 1));
    for value in 0..MAX_KEPT_STORES as u32 + 1 {
        let at = users_address(&memory, UNIFORM);
        memory.write_obj(REACHED + 1 + value, at).unwrap();
        let (why, made, _) = run(&mut users, &mut cache);
        assert_eq!(made, 2 + u64::from(value));
        assert_eq!(why, run(&mut users, &mut ShaderCache::default()).0);
    }
    // The first went, and the last stays.
    let (_, made, kept) = run(&mut users, &mut cache);
    memory
        .write_obj(REACHED, users_address(&memory, UNIFORM))
        .unwrap();
    assert_eq!(run(&mut users, &mut cache), (first, made + 1, kept));
}

fn users_address(memory: &GuestMemory, va: u64) -> GuestAddress {
    let mut users = UserVm::new(memory.clone(), TTBS);
    GuestAddress(users.translate(SLOT, va).unwrap())
}

/// G2674 (card #3645): a pass of another size, or a draw with other tests of
/// depth, takes the translation that is kept when the program reads neither.
/// One that asks for its place in the tile is translated for each size of it.
#[test]
fn a_binding_that_the_program_does_not_read_translates_nothing_again() {
    let place = |width| {
        Some(TilePlace {
            tile: (32, 32),
            target: (width, 64),
        })
    };
    let tests = |compare| {
        Some(ZsTests {
            depth: Some(compare),
            ..ZsTests::default()
        })
    };
    let all = [
        (place(64), None),
        (place(128), None),
        (None, tests(1)),
        (place(64), tests(2)),
        (None, None),
    ];
    // `mfsr r0l, thread_in_threadgroup_x; stop`, and `stop` alone.
    let reads = [0x72, 0x00, 0x30, 0x00, 0x88, 0];
    for (code, sizes) in [(&reads[4..], 1), (&reads[..], 2)] {
        let main = decode_run(code, "main").unwrap();
        let program = Program {
            preamble: None,
            main,
        };
        let program = Arc::new(Prepared::from(program));
        let mut cache = ShaderCache::default();
        for (n, (tile_place, zs_tests)) in all.into_iter().enumerate() {
            let bindings = Bindings {
                samples: 1,
                tile_place,
                zs_tests,
                ..Bindings::default()
            };
            let fresh = translate(&program, Stage::Fragment, &bindings);
            let kept = cache.translate(&program, Stage::Fragment, &bindings);
            match (fresh, kept) {
                (Ok(fresh), Ok(kept)) => assert!(fresh.spirv == *kept.spirv, "{n}"),
                (Err(_), Err(_)) => assert_eq!((tile_place, sizes), (None, 2)),
                (fresh, _) => panic!("{n}: {:?}", fresh.err()),
            }
        }
        assert_eq!(cache.counts().translated, sizes);
    }
}

/// The cache holds a bounded number of programs and of bytes (GR8), and the
/// one used last stays.
#[test]
fn the_shader_cache_is_bounded() {
    let (_, mut users, fragment, targets, tile) = job(4);
    let mut cache = ShaderCache::default();
    for rt in 0..MAX_KEPT as u32 + 9 {
        // Another binding: another translation of the same program.
        let tile = Tilebuffer {
            samples: 1 + rt % 2 * 3,
            offsets: vec![(0, 0), (64 + rt, 1)],
            ..tile.clone()
        };
        background::background(&mut users, SLOT, &fragment, &targets, &tile, &mut cache).unwrap();
        assert!(cache.len().1 <= MAX_KEPT);
    }
    assert_eq!(cache.len(), (1, MAX_KEPT));
}
