//! The list of pipelines on disk (card #3698), with programs of our own.

use std::os::unix::fs::PermissionsExt;

use vmlab_hv_agx::program::Program;

use super::super::shader_cache::{Ahead, MAX_AHEAD_BYTES, ShaderCache, Shared};
use super::*;

/// `ldimm r0l, value; stop`.
fn code(value: u8) -> Code {
    Code {
        main: vec![0x62, 0x00, value, 0, 0x88, 0],
        preamble: None,
        functions: Vec::new(),
    }
}

fn recipe(value: u8) -> Recipe {
    let code = code(value);
    let program: Program = background::decode(&code, 0x100, &[], background::MAX_CODE).unwrap();
    let origin = Origin {
        code: Arc::new(code),
        shader: 0x100,
        chosen: Vec::new(),
        taker: None,
        reached: None,
    };
    Recipe {
        program: Arc::new(Prepared::decoded(program, origin)),
        stage: Stage::Kernel,
        bindings: Bindings {
            samples: 1,
            local_size: [8, 8, 1],
            ..Bindings::default()
        },
    }
}

fn entry(value: u8) -> Entry {
    Entry::Kernel(Guest::of(&recipe(value), Slots::default()).unwrap())
}

fn list() -> (tempfile::TempDir, List) {
    let dir = tempfile::tempdir().unwrap();
    let list = List::open(&dir.path().join("a/list")).unwrap();
    (dir, list)
}

/// An entry comes back as it was, and gives the module that its program gave.
/// Only the owner reads it.
#[test]
fn an_entry_gives_its_module_again() {
    let (dir, list) = list();
    let path = list.write(&entry(1)).unwrap();
    assert_eq!(list.paths(), std::slice::from_ref(&path));
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        (mode(&path), mode(&dir.path().join("a/list"))),
        (0o600, 0o700)
    );
    let read = list.read(&path).unwrap();
    assert_eq!(read, entry(1));
    let Entry::Kernel(guest) = read else {
        panic!("a kernel")
    };
    let Recipe {
        program,
        stage,
        bindings,
    } = &recipe(1);
    let again = guest.translate(HostHalves::default()).unwrap();
    let first = translate::translate(program, *stage, bindings).unwrap();
    assert!(again.spirv == first.spirv && again.interface == first.interface);
}

/// Card #3729: a job takes the translation that was made ahead only for its own
/// program, stage and bindings, one time, and it is the one that it would make.
#[test]
fn a_job_takes_a_translation_made_ahead_of_its_own_program_alone() {
    let mut cache = ShaderCache::default();
    cache.ahead = Arc::new(Ahead::of_words(0));
    let put = |ahead: &Ahead, value: u8| {
        let Entry::Kernel(guest) = entry(value) else {
            panic!("a kernel")
        };
        let (program, bindings, made) = guest.translate_program(HostHalves::default()).unwrap();
        let made = Shared {
            spirv: Arc::new(made.spirv),
            interface: Arc::new(made.interface),
            recipe: None,
        };
        ahead.put(&program, guest.stage(), &bindings, &made);
        made
    };
    let made = put(&cache.ahead, 1);
    put(&cache.ahead, 1);
    assert_eq!(cache.ahead.len(), (1, 4 * made.spirv.len()), "kept once");

    let own = |recipe: &Recipe| {
        let made = translate::translate(&recipe.program, recipe.stage, &recipe.bindings);
        made.unwrap().spirv
    };
    let mut other = recipe(1);
    other.bindings.local_size = [8, 4, 1];
    for (recipe, ahead) in [(recipe(2), 0), (other, 0), (recipe(1), 1), (recipe(1), 1)] {
        let got = cache.translate(&recipe.program, recipe.stage, &recipe.bindings);
        let got = got.unwrap();
        assert!(*got.spirv == own(&recipe));
        assert_eq!(cache.counts().ahead, ahead);
        assert!(got.recipe.is_some(), "the job's own, for the list");
        assert_eq!(Arc::ptr_eq(&got.spirv, &made.spirv), ahead == 1);
    }
    assert_eq!(cache.ahead.len(), (0, 0));

    // A short one is not worth its place.
    let ahead = Ahead::default();
    put(&ahead, 1);
    assert_eq!(ahead.len(), (0, 0));

    // The bytes that a program was decoded from count in the limit too.
    let ahead = Ahead::of_words(0);
    let made = Shared {
        spirv: made.spirv,
        interface: made.interface,
        recipe: None,
    };
    for (bytes, kept) in [(MAX_AHEAD_BYTES, 0), (6, 1)] {
        let Recipe {
            program,
            stage,
            bindings,
        } = recipe(1);
        let mut origin = program.origin().unwrap().clone();
        origin.code = Arc::new(Code {
            main: vec![0; bytes],
            ..Code::default()
        });
        let program = Prepared::decoded(Program::clone(&program), origin);
        ahead.put(&Arc::new(program), stage, &bindings, &made);
        assert_eq!(ahead.len().0, kept, "{bytes} bytes");
    }
}

/// A program that was not decoded from bytes alone has no entry.
#[test]
fn a_program_without_its_bytes_is_not_listed() {
    let recipe = recipe(1);
    let program = Program::clone(&recipe.program);
    let recipe = Recipe {
        program: Arc::new(Prepared::from(program)),
        ..recipe
    };
    assert!(Guest::of(&recipe, Slots::default()).is_none());
}

/// What a translation keeps of the guest beside its program is counted: the code,
/// and for a case of a long program what the run read.
#[test]
fn the_bytes_of_the_guest_are_counted() {
    let recipe = recipe(1);
    let mut origin = recipe.program.origin().unwrap().clone();
    let code = origin.host_bytes();
    assert_eq!(code, origin.code.main.len());
    origin.reached = Some(Arc::new(Reached {
        uniforms: [(1, 2)].into(),
        loads: Loads::Values,
        reads: vec![(0, vec![0; 100])],
    }));
    assert!(origin.host_bytes() >= code + 104);
}

/// Programs that differ in one byte, and one program with two states, are
/// entries of their own. The same one is written once.
#[test]
fn a_byte_or_the_state_makes_another_entry() {
    let (_dir, list) = list();
    let (one, two) = (entry(1), entry(2));
    let mut other = recipe(1);
    other.bindings.local_size = [8, 4, 1];
    let other = Entry::Kernel(Guest::of(&other, Slots::default()).unwrap());
    let slots = Slots {
        heap: 1,
        ..Slots::default()
    };
    let slotted = Entry::Kernel(Guest::of(&recipe(1), slots).unwrap());
    let all = [one, two, other, slotted];
    let mut paths: Vec<_> = all.iter().map(|e| list.write(e).unwrap()).collect();
    assert_eq!(list.write(&all[0]).unwrap(), paths[0]);
    for (path, entry) in paths.iter().zip(&all) {
        assert_eq!(list.read(path).as_ref(), Some(entry));
    }
    paths.sort();
    paths.dedup();
    assert_eq!((paths.len(), list.paths().len()), (4, 4));
}

/// A file that was cut, one with a changed byte, one with bytes behind it, one
/// that is too large and one that is no entry although it has its name are thrown
/// away. The whole one stays.
#[test]
fn a_damaged_file_is_thrown_away() {
    let (_dir, list) = list();
    let whole = list.write(&entry(0)).unwrap();
    let bytes = std::fs::read(&whole).unwrap();
    let mut n = 0;
    let mut damaged = |make: &dyn Fn(Vec<u8>) -> Vec<u8>| {
        n += 1;
        let path = list.write(&entry(n)).unwrap();
        std::fs::write(&path, make(std::fs::read(&path).unwrap())).unwrap();
        assert_eq!(list.read(&path), None, "{n}");
        assert!(!path.exists(), "{n}");
    };
    damaged(&|b| b[..b.len() - 1].to_vec());
    damaged(&|_| Vec::new());
    damaged(&|mut b| {
        b[40] ^= 1;
        b
    });
    damaged(&|b| [b, vec![b' ']].concat());
    damaged(&|b| [b, vec![b' '; MAX_ENTRY_BYTES as usize]].concat());
    // Bytes that have their own name: another form, another stage, not hex.
    let text = String::from_utf8(bytes).unwrap();
    for wrong in [
        text.replace("pipeline 1", "pipeline 0"),
        text.replace("\"Kernel\"", "\"Vertex\""),
        text.replacen("\"stage\":\"Kernel\"", "\"stage\":\"Vertex\"", 1),
        text.replace("6200", "62zz"),
        text.replace("\"local_size\"", "\"another\""),
    ] {
        assert_ne!(wrong, text);
        let path = whole.with_file_name(name_of(wrong.as_bytes()));
        std::fs::write(&path, &wrong).unwrap();
        assert_eq!(list.read(&path), None);
        assert!(!path.exists());
    }
    assert_eq!(list.paths(), std::slice::from_ref(&whole));
    assert_eq!(list.read(&whole), Some(entry(0)));
}

/// An entry that names more descriptors than a program has, or one two times, is
/// refused before anything is made of it.
#[test]
fn an_entry_with_too_many_descriptors_is_refused() {
    for slots in [
        Slots {
            table_images: u32::MAX,
            ..Slots::default()
        },
        Slots {
            textures: vec![3, 3],
            ..Slots::default()
        },
        Slots {
            images: vec![3],
            textures: vec![3],
            ..Slots::default()
        },
        Slots {
            textures: vec![130],
            samplers: vec![130],
            ..Slots::default()
        },
        Slots {
            textures: vec![UNIFORM_BINDING],
            ..Slots::default()
        },
        Slots {
            samplers: vec![HEAP_BINDING],
            heap: 2,
            ..Slots::default()
        },
    ] {
        let guest = Guest::of(&recipe(1), slots).unwrap();
        assert!(guest.translate(HostHalves::default()).is_err());
    }
}

/// Another file of the folder, and a link with the name of an entry, are not
/// read and not removed.
#[test]
fn only_files_with_the_name_of_an_entry_are_read() {
    let (dir, list) = list();
    let at = dir.path().join("a/list");
    let outside = dir.path().join("outside");
    std::fs::write(&outside, "text").unwrap();
    std::fs::write(at.join("notes"), "text").unwrap();
    std::os::unix::fs::symlink(&outside, at.join("0".repeat(64))).unwrap();
    std::fs::create_dir(at.join("1".repeat(64))).unwrap();
    assert!(list.paths().is_empty());
    list.make_room(0, 0);
    assert!(outside.exists() && at.join("notes").exists());
}

/// Two VMs write at the same time: the same entries and others. Every one is
/// whole, and no half of one is left.
#[test]
fn two_writers_leave_whole_entries() {
    let (dir, list) = list();
    std::thread::scope(|s| {
        for from in [0, 20] {
            let list = List::open(&dir.path().join("a/list")).unwrap();
            s.spawn(move || {
                for n in from..from + 40 {
                    list.write(&entry(n)).unwrap();
                }
            });
        }
        for _ in 0..50 {
            for path in list.paths() {
                assert!(list.read(&path).is_some());
            }
        }
    });
    let paths = list.paths();
    assert_eq!(paths.len(), 60);
    assert!(paths.iter().all(|p| list.read(p).is_some()));
    let files = std::fs::read_dir(dir.path().join("a/list")).unwrap();
    assert_eq!(files.count(), 60);
}

/// Past the limits the entries go that no guest needed for the longest time.
#[test]
fn the_list_is_bounded() {
    let (_dir, list) = list();
    let paths: Vec<_> = (0..4).map(|n| list.write(&entry(n)).unwrap()).collect();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(1000);
    for (n, path) in (0..).zip(&paths) {
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(old + std::time::Duration::from_secs(n))
            .unwrap();
    }
    list.used(&paths[0]);
    assert_eq!(list.paths()[0], paths[0]);
    list.make_room(3, u64::MAX);
    let left = |of: &[usize]| assert!((0..4).all(|n| paths[n].exists() == of.contains(&n)));
    left(&[0, 2, 3]);
    let one = std::fs::metadata(&paths[0]).unwrap().len();
    list.make_room(9, 2 * one);
    left(&[0, 3]);
    list.make_room(9, one - 1);
    left(&[]);
}

/// G3082 (card #3755): the list keeps an entry that this start did not need
/// yet, while a guest adds as many as the desktop of macOS 27.3.1 with the
/// Finder and System Settings needs. With 2,048 entries, 144 of the 1,751
/// of the starts before were gone after one start.
#[test]
fn a_desktop_with_its_apps_fits_into_the_list() {
    const DESKTOP: usize = 2400;
    let (_dir, list) = list();
    let first = list.write(&entry(1)).unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(1000);
    let file = std::fs::File::options().write(true).open(&first).unwrap();
    file.set_modified(old).unwrap();
    // The files of the other programs: only their names and sizes count.
    for n in 0..DESKTOP {
        std::fs::write(list.dir.join(name_of(&n.to_le_bytes())), b"").unwrap();
    }
    list.write(&entry(2)).unwrap();
    assert!(first.exists(), "an entry of the start before is gone");
    assert_eq!(list.paths().len(), DESKTOP + 2);
}

fn files(list: &List) -> Vec<String> {
    let files = std::fs::read_dir(&list.dir).unwrap();
    files
        .map(|f| f.unwrap().file_name().into_string().unwrap())
        .collect()
}

/// An entry whose mark a dead VM left is gone at the next start, and its mark
/// with it. The other entries stay, and so does one that a VM works on now.
#[test]
fn an_entry_on_which_a_vm_died_is_thrown_away() {
    let (_dir, list) = list();
    let paths = [1, 2, 3].map(|n| list.write(&entry(n)).unwrap());
    let name = |n: usize| paths[n].file_name().unwrap().to_str().unwrap();
    // As a process leaves it that was killed: the file, and no lock.
    std::fs::write(list.dir.join(format!("{MARK}{}-7", name(0))), "").unwrap();
    let held = [(); 2].map(|()| list.mark(&paths[1]).unwrap());
    assert_eq!(files(&list).len(), 6);
    assert_eq!(list.paths().len(), 3, "a mark is no entry");

    let next = List::open(&list.dir).unwrap();
    let exist = || [0, 1, 2].map(|n| paths[n].exists());
    assert_eq!(exist(), [false, true, true]);
    assert_eq!(files(&next).len(), 4, "two entries and the marks of one");

    // The work is over: no mark is left, and the entry stays.
    drop(held);
    let next = List::open(&list.dir).unwrap();
    assert_eq!(exist(), [false, true, true]);
    assert_eq!(files(&next).len(), 2);
    // The next guest that needs the first one writes it again.
    assert_eq!(next.write(&entry(1)).unwrap(), paths[0]);
}

/// The folder of the list in which [`the_process_that_dies`] marks an entry.
const DIES_IN: &str = "VMLAB_TEST_SHADER_LIST_DIES_IN";

/// Not a test of its own: the process that a test starts to kill it.
#[test]
fn the_process_that_dies() {
    if let Some(dir) = std::env::var_os(DIES_IN) {
        let none = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: none is a valid limit and lives through the call.
        assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_CORE, &none) }, 0);
        let list = List::open(Path::new(&dir)).unwrap();
        let _mark = list.mark(&list.paths()[0]).unwrap();
        std::process::abort();
    }
}

/// The same with a process that dies while it works on the entry.
#[test]
fn the_mark_of_a_process_outlives_it_without_its_lock() {
    let (_dir, list) = list();
    let path = list.write(&entry(1)).unwrap();
    let ended = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &format!("{}::the_process_that_dies", module())])
        .env(DIES_IN, &list.dir)
        .output()
        .unwrap();
    use std::os::unix::process::ExitStatusExt as _;
    assert_eq!(ended.status.signal(), Some(libc::SIGABRT));
    assert!(!ended.status.core_dumped());
    assert_eq!((files(&list).len(), path.exists()), (2, true));
    assert!(List::open(&list.dir).unwrap().paths().is_empty());
    assert!(files(&list).is_empty());
}

/// The path of this module, as the test program names its tests.
fn module() -> &'static str {
    module_path!().split_once("::").unwrap().1
}

/// Nothing is marked by a path that is not of an entry.
#[test]
fn only_an_entry_is_marked() {
    let (_dir, list) = list();
    assert!(list.mark(&list.dir.join("notes")).is_err());
    assert!(files(&list).is_empty());
}
