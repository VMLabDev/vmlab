//! The file records of AW6 part 1 (card MC12c-w1) against the reader and
//! the checker: a tree of directories and empty files, written on a volume
//! with plain keys, one with hashed keys and one that folds case, is
//! accepted and reads back as written, and each broken form is refused by
//! the name of its rule. Every name and volume is made up here (C2).

use std::cmp::Ordering;

use super::super::check::{self, Report, Rule, rules};
use super::super::container::Container;
use super::super::object;
use super::super::volume::{
    self as rvolume, APFS_INCOMPAT_NORMALIZATION_INSENSITIVE, APFS_TYPE_DIR_REC,
    APFS_TYPE_DIR_STATS, APFS_TYPE_INODE, APFS_TYPE_SIBLING_LINK, APFS_TYPE_SIBLING_MAP,
    APFS_VOL_ROLE_DATA, INODE_MAINTAIN_DIR_STATS, INODE_VAL_LEN, S_IFDIR,
};
use super::super::{u16_at, u32_at, u64_at};
use super::files::{self, FileSpec, Naming, drec_key};
use super::volume::{VolumeSpec, dir_inode, jkey, record_order};
use super::{ContainerSpec, Image, put32, put64, write};

const BS: u32 = 4096;
const BLOCKS: u64 = (1 << 30) / BS as u64;
const TIME: u64 = 1_700_000_000_000_000_000;

type Records = Vec<(Vec<u8>, Vec<u8>)>;

/// The three kinds of volume: plain keys, hashed keys, and hashed keys
/// with case folding.
const PLAIN: Naming = Naming {
    case_insensitive: false,
    hashed: false,
};
const HASHED: Naming = Naming {
    case_insensitive: false,
    hashed: true,
};
const FOLDED: Naming = Naming {
    case_insensitive: true,
    hashed: true,
};

fn volume(naming: Naming) -> VolumeSpec {
    VolumeSpec {
        case_insensitive: naming.case_insensitive,
        normalization_insensitive: naming.hashed && !naming.case_insensitive,
        ..VolumeSpec::new("Data", APFS_VOL_ROLE_DATA, [5; 16])
    }
}

fn spec(v: VolumeSpec) -> ContainerSpec {
    ContainerSpec {
        block_size: BS,
        block_count: BLOCKS,
        uuid: *b"made-up-by-tests",
        volumes: vec![v],
        time: TIME,
        crypto_sw: false,
    }
}

fn long_ascii() -> String {
    "n".repeat(rvolume::NAME_MAX)
}

/// 254 bytes of `é`, two each, composed.
fn long_marks() -> String {
    "\u{e9}".repeat(127)
}

/// The tree every kind of volume takes: combining marks, long names, a
/// hard link of three names, and directory stats over three directories.
fn tree() -> Vec<FileSpec> {
    let mut users = FileSpec::dir("Users");
    users.dir_stats = true;
    let mut owned = FileSpec::file("Users/one/notes");
    owned.owner = 501;
    owned.group = 20;
    owned.mode = 0o600;
    vec![
        FileSpec::dir("Library"),
        FileSpec::dir("Library/Caches"),
        FileSpec::file("Library/Caches/caf\u{e9}"),
        FileSpec::file("Library/Caches/A\u{301}\u{323}ngstr\u{f6}m"),
        FileSpec::dir("Library/\u{d55c}\u{ae00}"),
        FileSpec::file(&format!("Library/{}", long_ascii())),
        FileSpec::file(&format!("Library/{}", long_marks())),
        users,
        FileSpec::dir("Users/one"),
        FileSpec::dir("Users/two"),
        owned,
        FileSpec::file("Users/two/data"),
        FileSpec::link("Users/one/data-link", "Users/two/data"),
        FileSpec::link("data", "Users/two/data"),
        FileSpec::file("empty"),
    ]
}

/// The tree with case variants and two spellings of one name, which only
/// a volume with plain keys takes as different names.
fn plain_tree() -> Vec<FileSpec> {
    let mut t = tree();
    t.extend([
        FileSpec::file("Readme"),
        FileSpec::file("README"),
        FileSpec::file("Library/Caches/cafe\u{301}"),
    ]);
    t
}

fn accepted(img: &Image) -> Report {
    let r = check::check(img);
    assert!(r.accepted(), "{r}");
    r
}

fn refuses(img: &Image, rule: &Rule) {
    let r = check::check(img);
    assert!(r.refuses(rule), "{} is not refused:\n{r}", rule.name);
}

fn refused_by(img: &Image, rule: &Rule) {
    let r = check::check(img);
    assert_eq!(r.names(), vec![rule.name], "{r}");
}

fn written(v: VolumeSpec) -> Image {
    write(&spec(v)).unwrap()
}

/// Write `records` on a volume of `naming`.
fn with_records(naming: Naming, records: Records) -> Image {
    let mut v = volume(naming);
    v.records = Some(records);
    written(v)
}

fn records_of(files: &[FileSpec], naming: Naming) -> Records {
    files::records(files, naming, TIME).unwrap()
}

/// The index of the record with key `(id, kind)` whose key ends with
/// `tail`.
fn at(r: &Records, id: u64, kind: u8, tail: &[u8]) -> usize {
    r.iter()
        .position(|(k, _)| rvolume::key_id(k) == (id, kind) && k.ends_with(tail))
        .unwrap_or_else(|| panic!("no record ({id}, {kind}) ending {tail:?}"))
}

/// The inode at `path` in the tree of `files`, as the writer numbers them.
fn ino(r: &Records, dir: u64, name: &str) -> u64 {
    let mut tail = name.as_bytes().to_vec();
    tail.push(0);
    u64_at(&r[at(r, dir, APFS_TYPE_DIR_REC, &tail)].1, 0)
}

fn round_trip(naming: Naming, files: &[FileSpec]) {
    let mut v = volume(naming);
    v.files = files.to_vec();
    let img = written(v);
    accepted(&img);
    let c = Container::open(&img).unwrap();
    let vol = rvolume::volumes(&c).unwrap().remove(0).unwrap();
    assert_eq!(vol.sb.hashed_names(), naming.hashed);
    assert_eq!(vol.sb.case_insensitive(), naming.case_insensitive);
    let read: Records = vol
        .records(&c, &|_| Ordering::Equal)
        .unwrap()
        .into_iter()
        .map(|r| (r.key, r.value.unwrap()))
        .collect();
    let mut want = records_of(files, naming);
    want.sort_by(|a, b| record_order(naming.hashed, &a.0, &b.0));
    assert_eq!(read, want);
    // Every path reads back to its inode, and is the kind written.
    for f in files {
        let id = vol.lookup(&c, &f.path).unwrap();
        let inode = vol.inode(&c, id).unwrap();
        assert_eq!(inode.is_dir(), f.kind == files::FileKind::Dir, "{}", f.path);
    }
    // The three names of the hard link are one inode of three links.
    let data = vol.lookup(&c, "data").unwrap();
    assert_eq!(vol.lookup(&c, "Users/one/data-link").unwrap(), data);
    assert_eq!(vol.lookup(&c, "Users/two/data").unwrap(), data);
    let inode = vol.inode(&c, data).unwrap();
    assert_eq!(inode.nchildren_or_nlink, 3);
    // Its primary link is its first name.
    assert_eq!(inode.name.as_deref(), Some(&b"data\0"[..]));
    assert_eq!(inode.parent_id, vol.lookup(&c, "Users/two").unwrap());
    assert_eq!(
        vol.records_of(&c, data, APFS_TYPE_SIBLING_LINK)
            .unwrap()
            .len(),
        3
    );
    // The stats of Users count the entries of the three directories.
    let users = vol.lookup(&c, "Users").unwrap();
    let stats = vol.records_of(&c, users, APFS_TYPE_DIR_STATS).unwrap();
    assert_eq!(u64_at(stats[0].value.as_ref().unwrap(), 0), 2 + 2 + 1);
    // A name with marks in another order, or composed, is the same name
    // on a volume with hashed keys; on one that folds, so is its case.
    let marks = "Library/Caches/A\u{323}\u{301}ngstro\u{308}m";
    assert_eq!(vol.lookup(&c, marks).is_ok(), naming.hashed);
    assert_eq!(
        vol.lookup(&c, "LIBRARY/caches").is_ok(),
        naming.case_insensitive
    );
}

#[test]
fn a_tree_on_a_volume_with_plain_keys_reads_back() {
    round_trip(PLAIN, &plain_tree());
    // Case variants and two spellings are three names there.
    let mut v = volume(PLAIN);
    v.files = plain_tree();
    let img = written(v);
    let c = Container::open(&img).unwrap();
    let vol = rvolume::volumes(&c).unwrap().remove(0).unwrap();
    assert_ne!(
        vol.lookup(&c, "Readme").unwrap(),
        vol.lookup(&c, "README").unwrap()
    );
    assert_ne!(
        vol.lookup(&c, "Library/Caches/caf\u{e9}").unwrap(),
        vol.lookup(&c, "Library/Caches/cafe\u{301}").unwrap()
    );
}

#[test]
fn a_tree_on_a_volume_with_hashed_keys_reads_back() {
    let mut t = tree();
    t.extend([FileSpec::file("Readme"), FileSpec::file("README")]);
    round_trip(HASHED, &t);
}

#[test]
fn a_tree_on_a_case_insensitive_volume_reads_back() {
    round_trip(FOLDED, &tree());
}

#[test]
fn an_empty_volume_names_its_root_and_private_directory() {
    for naming in [PLAIN, HASHED, FOLDED] {
        let img = written(volume(naming));
        accepted(&img);
        let c = Container::open(&img).unwrap();
        let vol = rvolume::volumes(&c).unwrap().remove(0).unwrap();
        assert_eq!(vol.child(&c, rvolume::ROOT_DIR_PARENT, "root").unwrap(), 2);
        assert_eq!(
            vol.child(&c, rvolume::ROOT_DIR_PARENT, "private-dir")
                .unwrap(),
            3
        );
        assert_eq!(
            vol.inode(&c, 2).unwrap().name.as_deref(),
            Some(&b"root\0"[..])
        );
    }
}

// What the writer refuses.

fn refused_to_write(naming: Naming, files: Vec<FileSpec>, want: &str) {
    let mut v = volume(naming);
    v.files = files;
    let err = write(&spec(v)).expect_err("refused");
    assert!(err.contains(want), "{err}");
}

#[test]
fn the_writer_refuses_what_the_volume_cannot_name() {
    let readme = || vec![FileSpec::file("Readme"), FileSpec::file("README")];
    refused_to_write(FOLDED, readme(), "[name-unique]");
    let cafe = || vec![FileSpec::file("caf\u{e9}"), FileSpec::file("cafe\u{301}")];
    refused_to_write(HASHED, cafe(), "[name-unique]");
    refused_to_write(FOLDED, cafe(), "[name-unique]");
    let long = format!("{}n", long_ascii());
    refused_to_write(PLAIN, vec![FileSpec::file(&long)], "[name-length]");
    refused_to_write(
        HASHED,
        vec![FileSpec::dir("d"), FileSpec::link("e", "d")],
        "[dir-links]",
    );
    refused_to_write(FOLDED, vec![FileSpec::file("\u{1f80}")], "U3");
    refused_to_write(PLAIN, vec![FileSpec::file("a/b")], "no directory");
    refused_to_write(PLAIN, vec![FileSpec::file("..")], "`..`");
    refused_to_write(
        PLAIN,
        vec![FileSpec::file("f"), FileSpec::link("g", "nowhere")],
        "no file",
    );
    let mut nested = FileSpec::dir("a/b");
    nested.dir_stats = true;
    let mut top = FileSpec::dir("a");
    top.dir_stats = true;
    refused_to_write(PLAIN, vec![top, nested], "O38");
    // The same U3 name is a name where nothing folds.
    let mut v = volume(HASHED);
    v.files = vec![FileSpec::file("\u{1f80}")];
    accepted(&written(v));
}

/// N4 of #2166: the order of directory entry keys is the volume's, never a
/// guess from the key.
#[test]
fn the_order_of_entries_is_the_volumes() {
    // `b` hashes below `a`: a hashed volume puts it first, a plain one
    // last.
    let (a, b) = ("a", "b");
    let ha = rvolume::name_hash(b"a\0", false).unwrap();
    let hb = rvolume::name_hash(b"b\0", false).unwrap();
    let (first, second) = if hb < ha { (b, a) } else { (a, b) };
    assert_ne!(ha, hb);
    let hashed = (drec_key(2, first, HASHED), drec_key(2, second, HASHED));
    assert_eq!(record_order(true, &hashed.0, &hashed.1), Ordering::Less);
    let plain = (drec_key(2, "a", PLAIN), drec_key(2, "b", PLAIN));
    assert_eq!(record_order(false, &plain.0, &plain.1), Ordering::Less);
    // A key whose length field would read as a plain key's (name_len_and_hash
    // of the name's length plus two, hash zero) is not sorted as one on a
    // volume with hashed keys: it is refused by the volume's form.
    let mut odd = jkey(2, APFS_TYPE_DIR_REC);
    odd.extend(6u32.to_le_bytes());
    odd.extend(b"odd\0");
    assert_eq!(u16_at(&odd, 8) as usize, odd.len() - 10);
    let mut r = records_of(&[], HASHED);
    let mut v = vec![0u8; rvolume::DREC_VAL_LEN];
    put64(&mut v, 0, 2);
    r.push((odd, v));
    let mut vol = volume(HASHED);
    vol.records = Some(r);
    let err = write(&spec(vol)).expect_err("refused");
    assert!(err.contains("[dir-entry-form]"), "{err}");
}

// What the checker refuses: a written tree broken in one place.

/// A small tree on a volume of `naming`: a directory with stats and a
/// file of two links.
fn small(naming: Naming) -> Records {
    let mut d = FileSpec::dir("d");
    d.dir_stats = true;
    records_of(
        &[
            d,
            FileSpec::dir("d/e"),
            FileSpec::file("d/f"),
            FileSpec::link("g", "d/f"),
            FileSpec::file("Readme"),
        ],
        naming,
    )
}

fn broken(naming: Naming, edit: impl FnOnce(&mut Records)) -> Image {
    let mut r = small(naming);
    edit(&mut r);
    with_records(naming, r)
}

/// Raise the nchildren of directory `dir` by one.
fn one_more_child(r: &mut Records, dir: u64) {
    let i = at(r, dir, APFS_TYPE_INODE, &[]);
    let n = u32_at(&r[i].1, 56);
    put32(&mut r[i].1, 56, n + 1);
}

#[test]
fn the_small_tree_is_accepted() {
    for naming in [PLAIN, HASHED, FOLDED] {
        accepted(&with_records(naming, small(naming)));
    }
}

#[test]
fn a_wrong_name_hash_is_refused() {
    for naming in [HASHED, FOLDED] {
        let img = broken(naming, |r| {
            let i = at(r, 2, APFS_TYPE_DIR_REC, b"Readme\0");
            r[i].0[11] ^= 0x40;
        });
        refused_by(&img, &rules::NAME_HASH);
    }
    // The case-sensitive hash on a volume that folds.
    let img = broken(FOLDED, |r| {
        let i = at(r, 2, APFS_TYPE_DIR_REC, b"Readme\0");
        r[i].0 = drec_key(2, "Readme", HASHED);
    });
    refused_by(&img, &rules::NAME_HASH);
}

#[test]
fn a_key_of_the_other_form_is_refused() {
    // Hashed keys on a volume that, after the write, says it has plain
    // ones.
    let mut img = with_records(HASHED, small(HASHED));
    let c = Container::open(&img).unwrap();
    let addr = rvolume::volumes(&c).unwrap().remove(0).unwrap().addr;
    let block = img.piece_mut(addr * u64::from(BS)).unwrap();
    let flags = u64_at(block, 56) & !APFS_INCOMPAT_NORMALIZATION_INSENSITIVE;
    put64(block, 56, flags);
    object::seal_checksum(block);
    refuses(&img, &rules::DIR_ENTRY_FORM);
}

#[test]
fn two_entries_of_one_name_are_refused() {
    // `README` beside `Readme` on a volume that folds, and `cafe` with a
    // combining mark beside the composed one on one that does not.
    for (naming, first, second) in [
        (FOLDED, "Docs", "DOCS"),
        (HASHED, "caf\u{e9}", "cafe\u{301}"),
    ] {
        let img = broken(naming, |r| {
            for (id, name) in [(90, first), (91, second)] {
                r.push(dir_inode(id, 2, 0o755, 0, TIME));
                let mut v = vec![0u8; rvolume::DREC_VAL_LEN];
                put64(&mut v, 0, id);
                v[16] = (S_IFDIR >> 12) as u8;
                r.push((drec_key(2, name, naming), v));
                one_more_child(r, 2);
            }
        });
        refused_by(&img, &rules::NAME_UNIQUE);
    }
}

#[test]
fn a_name_past_name_max_is_refused() {
    let img = broken(PLAIN, |r| {
        let i = at(r, 2, APFS_TYPE_DIR_REC, b"Readme\0");
        let id = u64_at(&r[i].1, 0);
        let long = format!("{}n", long_ascii());
        r[i].0 = drec_key(2, &long, PLAIN);
        // Its inode's name follows, so that only the length is wrong.
        let j = at(r, id, APFS_TYPE_INODE, &[]);
        let mut name = long.into_bytes();
        name.push(0);
        let blob = files::xf_blob(&[(rvolume::INO_EXT_TYPE_NAME, files::XF_DO_NOT_COPY, name)]);
        r[j].1.truncate(INODE_VAL_LEN);
        r[j].1.extend(blob);
    });
    refused_by(&img, &rules::NAME_LENGTH);
}

#[test]
fn a_directory_of_two_names_is_refused() {
    let img = broken(HASHED, |r| {
        let e = ino(r, ino(r, 2, "d"), "e");
        let mut v = vec![0u8; rvolume::DREC_VAL_LEN];
        put64(&mut v, 0, e);
        v[16] = (S_IFDIR >> 12) as u8;
        r.push((drec_key(2, "e-again", HASHED), v));
        one_more_child(r, 2);
    });
    refuses(&img, &rules::DIR_LINKS);
}

#[test]
fn broken_sibling_records_are_refused() {
    let file = |r: &Records| ino(r, 2, "g");
    // A sibling link whose name is not its entry's.
    let img = broken(HASHED, |r| {
        let f = file(r);
        let i = at(r, f, APFS_TYPE_SIBLING_LINK, &[]);
        let n = r[i].1.len();
        r[i].1[n - 2] ^= 1;
    });
    refused_by(&img, &rules::SIBLING_LINK);
    // An entry of a file of two links without its sibling identifier.
    let img = broken(HASHED, |r| {
        let i = at(r, 2, APFS_TYPE_DIR_REC, b"g\0");
        r[i].1.truncate(rvolume::DREC_VAL_LEN);
    });
    refuses(&img, &rules::SIBLING_LINK);
    // A sibling identifier with no map.
    let img = broken(HASHED, |r| {
        let first = r
            .iter()
            .filter(|(k, _)| rvolume::key_id(k).1 == APFS_TYPE_SIBLING_MAP)
            .map(|(k, _)| rvolume::key_id(k).0)
            .min()
            .unwrap();
        r.retain(|(k, _)| rvolume::key_id(k) != (first, APFS_TYPE_SIBLING_MAP));
    });
    refused_by(&img, &rules::SIBLING_MAP);
    // A map that names another file.
    let img = broken(HASHED, |r| {
        let i = r
            .iter()
            .position(|(k, _)| rvolume::key_id(k).1 == APFS_TYPE_SIBLING_MAP)
            .unwrap();
        put64(&mut r[i].1, 0, 2);
    });
    refused_by(&img, &rules::SIBLING_MAP);
}

#[test]
fn a_wrong_primary_link_is_refused() {
    // The inode names another primary link.
    let img = broken(PLAIN, |r| {
        let f = ino(r, 2, "g");
        let i = at(r, f, APFS_TYPE_INODE, &[]);
        // The name's first byte, after the blob's header and one x_field_t.
        r[i].1[INODE_VAL_LEN + 8] ^= 1;
    });
    refused_by(&img, &rules::PRIMARY_LINK);
    // A directory whose parent_id is not the directory of its entry.
    let img = broken(PLAIN, |r| {
        let d = ino(r, 2, "d");
        let e = ino(r, d, "e");
        let i = at(r, e, APFS_TYPE_INODE, &[]);
        put64(&mut r[i].1, 0, 2);
    });
    refuses(&img, &rules::PRIMARY_LINK);
}

#[test]
fn broken_directory_stats_are_refused() {
    // A count that is not the entries of the directories that keep it.
    let img = broken(PLAIN, |r| {
        let d = ino(r, 2, "d");
        let i = at(r, d, APFS_TYPE_DIR_STATS, &[]);
        put64(&mut r[i].1, 0, 7);
    });
    refused_by(&img, &rules::DIR_STATS);
    // A directory below the stats that keeps none.
    let img = broken(PLAIN, |r| {
        let d = ino(r, 2, "d");
        let e = ino(r, d, "e");
        let i = at(r, e, APFS_TYPE_INODE, &[]);
        let flags = u64_at(&r[i].1, 48) & !INODE_MAINTAIN_DIR_STATS;
        put64(&mut r[i].1, 48, flags);
        r[i].1.truncate(INODE_VAL_LEN);
        r[i].1.extend(files::xf_blob(&[(
            rvolume::INO_EXT_TYPE_NAME,
            files::XF_DO_NOT_COPY,
            b"e\0".to_vec(),
        )]));
    });
    refuses(&img, &rules::DIR_STATS);
    // No stats record.
    let img = broken(PLAIN, |r| {
        r.retain(|(k, _)| rvolume::key_id(k).1 != APFS_TYPE_DIR_STATS);
    });
    refuses(&img, &rules::DIR_STATS);
}

#[test]
fn the_records_the_writer_makes_are_its_own_order() {
    // Sorted once, sorting again changes nothing, and no two are equal.
    for naming in [PLAIN, HASHED, FOLDED] {
        let mut r = records_of(&tree(), naming);
        r.sort_by(|a, b| record_order(naming.hashed, &a.0, &b.0));
        assert!(
            r.windows(2)
                .all(|p| record_order(naming.hashed, &p[0].0, &p[1].0) == Ordering::Less)
        );
    }
}
