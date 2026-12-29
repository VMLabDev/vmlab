//! The list of pipelines on disk (card #3698), with programs of our own.

use std::os::unix::fs::PermissionsExt;

use vmlab_hv_agx::program::Program;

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
