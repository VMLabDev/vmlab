//! The file records of AW6 part 2 (card MC12c-w2) against the reader and
//! the checker: files of no data, of one block, of many extents, with
//! extended attributes embedded and in streams, written on each kind of
//! volume, are accepted and read back byte for byte; each broken form of a
//! data stream, a file extent or the extent-reference tree is refused by
//! the name of its rule. Every name, byte and volume is made up here (C2).

use std::cmp::Ordering;

use super::super::check::{self, Report, Rule, rules};
use super::super::container::Container;
use super::super::volume::{
    self as rvolume, APFS_TYPE_DSTREAM_ID, APFS_TYPE_EXTENT, APFS_TYPE_FILE_EXTENT,
    APFS_TYPE_INODE, APFS_TYPE_XATTR, APFS_VOL_ROLE_DATA, INODE_VAL_LEN, PhysExtent,
};
use super::super::{u16_at, u64_at};
use super::files::{FileSpec, Naming, XattrSpec};
use super::volume::{VolumeSpec, extent_refs, jkey};
use super::{ContainerSpec, Image, put16, put32, put64, write};

const BS: u32 = 4096;
const BLOCKS: u64 = (1 << 30) / BS as u64;
const TIME: u64 = 1_700_000_000_000_000_000;

type Records = Vec<(Vec<u8>, Vec<u8>)>;

const NAMINGS: [Naming; 3] = [
    Naming {
        case_insensitive: false,
        hashed: false,
    },
    Naming {
        case_insensitive: false,
        hashed: true,
    },
    Naming {
        case_insensitive: true,
        hashed: true,
    },
];

fn volume(naming: Naming) -> VolumeSpec {
    VolumeSpec {
        case_insensitive: naming.case_insensitive,
        normalization_insensitive: naming.hashed && !naming.case_insensitive,
        ..VolumeSpec::new("Data", APFS_VOL_ROLE_DATA, [6; 16])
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

/// Made-up bytes that differ from block to block.
fn bytes(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u32).wrapping_mul(2_654_435_761).to_le_bytes()[2] ^ seed)
        .collect()
}

const MANY: usize = 10 * BS as usize + 7;
const ATTR_STREAM: usize = 5000;

/// The tree of every kind of volume: a file of no data, of one byte, of
/// one block, of many extents, a larger one, a hard link to a file with
/// data, directory stats over files with data, and attributes embedded,
/// empty and in streams on files and a directory.
fn tree() -> Vec<FileSpec> {
    let mut docs = FileSpec::dir("Docs");
    docs.dir_stats = true;
    docs.xattrs = vec![
        XattrSpec::new("com.example.colour", b"blue"),
        XattrSpec::new("com.example.big", &bytes(ATTR_STREAM, 3)),
    ];
    let mut many = FileSpec::with_data("Docs/many", &bytes(MANY, 1));
    many.extent_blocks = Some(3);
    many.xattrs = vec![
        XattrSpec::new("com.example.empty", b""),
        XattrSpec {
            stream: true,
            ..XattrSpec::new("com.example.small-stream", b"in a stream")
        },
        XattrSpec::new(
            "com.example.at-the-limit",
            &bytes(rvolume::XATTR_MAX_EMBEDDED_SIZE, 4),
        ),
    ];
    vec![
        FileSpec::file("empty"),
        FileSpec::with_data("one-byte", b"x"),
        FileSpec::with_data("one-block", &bytes(BS as usize, 2)),
        docs,
        many,
        FileSpec::with_data("Docs/large", &bytes(300 << 10, 5)),
        FileSpec::link("many-link", "Docs/many"),
    ]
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

fn open(img: &Image) -> (Container<'_>, rvolume::Volume) {
    let c = Container::open(img).unwrap();
    let v = rvolume::volumes(&c)
        .unwrap()
        .into_iter()
        .next()
        .unwrap()
        .unwrap();
    (c, v)
}

fn written(naming: Naming, files: Vec<FileSpec>) -> Image {
    let mut v = volume(naming);
    v.files = files;
    write(&spec(v)).unwrap()
}

#[test]
fn files_with_data_and_attributes_read_back_on_every_volume() {
    for naming in NAMINGS {
        let files = tree();
        let img = written(naming, files.clone());
        accepted(&img);
        let (c, v) = open(&img);
        for f in files
            .iter()
            .filter(|f| f.kind == super::files::FileKind::File)
        {
            let id = v.lookup(&c, &f.path).unwrap();
            assert_eq!(v.read_file(&c, id).unwrap(), f.data, "{}", f.path);
        }
        for f in &files {
            if matches!(f.kind, super::files::FileKind::Link(_)) {
                continue;
            }
            let id = v.lookup(&c, &f.path).unwrap();
            let mut got = v.xattrs(&c, id).unwrap();
            got.sort();
            let mut want: Vec<(Vec<u8>, Vec<u8>)> = f
                .xattrs
                .iter()
                .map(|x| (x.name.as_bytes().to_vec(), x.value.clone()))
                .collect();
            want.sort();
            assert_eq!(got, want, "{}", f.path);
        }
        // The hard link reads the same data.
        let link = v.lookup(&c, "many-link").unwrap();
        assert_eq!(link, v.lookup(&c, "Docs/many").unwrap());
        // A file of no data has no data stream.
        let empty = v.lookup(&c, "empty").unwrap();
        assert_eq!(v.inode(&c, empty).unwrap().dstream, None);
        assert!(v.read_file(&c, empty).unwrap().is_empty());
    }
}

#[test]
fn a_file_of_many_extents_shares_one_physical_extent() {
    let img = written(NAMINGS[1], tree());
    let (c, v) = open(&img);
    let id = v.lookup(&c, "Docs/many").unwrap();
    let ext = v.extents(&c, id).unwrap();
    let bs = u64::from(BS);
    // 11 blocks in extents of at most three, in order from zero.
    let lens: Vec<u64> = ext.iter().map(|e| e.1 / bs).collect();
    assert_eq!(lens, vec![3, 3, 3, 2]);
    let mut at = 0;
    for (logical, len, phys) in &ext {
        assert_eq!(*logical, at);
        assert_eq!(*phys, ext[0].2 + at / bs, "physically contiguous");
        at += len;
    }
    assert_eq!(
        v.inode(&c, id).unwrap().dstream,
        Some((MANY as u64, 11 * bs))
    );
    // One physical extent of the stream, owned by it and referenced once.
    let refs = v.phys_extents(&c).unwrap();
    let mine: Vec<&PhysExtent> = refs.iter().filter(|p| p.addr == ext[0].2).collect();
    assert_eq!(mine.len(), 1);
    assert_eq!(
        (mine[0].blocks, mine[0].owner, mine[0].refcnt, mine[0].kind),
        (11, id, 1, rvolume::APFS_KIND_NEW)
    );
    // Every stream has one: five files' and two attributes' streams.
    assert_eq!(refs.len(), 6, "{refs:?}");
    let total: u64 = refs.iter().map(|p| p.blocks).sum();
    assert_eq!(total, 1 + 1 + 11 + 75 + 2 + 1);
    // The volume counts the blocks of its data among its own.
    let sb = c.bytes(v.addr, bs).unwrap();
    assert!(u64_at(&sb, 88) > total);
}

#[test]
fn the_writer_refuses_what_it_cannot_write() {
    let refused = |files: Vec<FileSpec>, want: &str| {
        let mut v = volume(NAMINGS[1]);
        v.files = files;
        let e = write(&spec(v)).unwrap_err();
        assert!(e.contains(want), "{want:?} not in {e}");
    };
    let with = |x: XattrSpec| {
        let mut f = FileSpec::file("f");
        f.xattrs = vec![x];
        vec![f]
    };
    refused(with(XattrSpec::new(&"a".repeat(256), b"")), "[xattr]");
    refused(
        with(XattrSpec::new("com.apple.FinderInfo", &[0; 32])),
        "O47",
    );
    refused(
        with(XattrSpec {
            stream: false,
            ..XattrSpec::new("big", &[1; 4000])
        }),
        "[xattr]",
    );
    let mut two = FileSpec::file("f");
    two.xattrs = vec![XattrSpec::new("a", b"1"), XattrSpec::new("a", b"2")];
    refused(vec![two], "two extended attributes");
    let mut dir = FileSpec::dir("d");
    dir.data = b"x".to_vec();
    refused(vec![dir], "data in a directory");
    let mut link = FileSpec::link("l", "f");
    link.data = b"x".to_vec();
    refused(vec![FileSpec::file("f"), link], "hard link");
    let mut zero = FileSpec::with_data("f", b"x");
    zero.extent_blocks = Some(0);
    refused(vec![zero], "no block");
    // A file larger than the container.
    let mut v = volume(NAMINGS[1]);
    v.files = vec![FileSpec::with_data("f", &vec![0; 2 << 20])];
    let small = ContainerSpec {
        block_count: (1 << 20) / u64::from(BS),
        ..spec(v)
    };
    let e = write(&small).unwrap_err();
    assert!(e.contains("[container-size]"), "{e}");
    // Two streams that share a block: the writer makes no clone.
    let mut r = Vec::new();
    for id in [16u64, 17] {
        let mut k = jkey(id, APFS_TYPE_FILE_EXTENT);
        k.extend(0u64.to_le_bytes());
        let mut v = vec![0u8; 24];
        put64(&mut v, 0, u64::from(BS));
        put64(&mut v, 8, 5000);
        r.push((k, v));
    }
    let e = extent_refs(&r, BS).unwrap_err();
    assert!(e.contains("[extent-refs]"), "{e}");
}

// Broken forms: the records of a written volume, read back, edited, and
// written again as the caller's records with the caller's
// extent-reference records.

fn records_of(img: &Image) -> Records {
    let (c, v) = open(img);
    v.records(&c, &|_| Ordering::Equal)
        .unwrap()
        .into_iter()
        .map(|r| (r.key, r.value.unwrap()))
        .collect()
}

/// The tree's volume of hashed keys, its records and extent-reference
/// records edited by `edit`, written again; `None` from `edit` for the
/// extent-reference records the writer derives.
fn broken(edit: impl FnOnce(&mut Records, &mut Records) -> bool) -> Image {
    let naming = NAMINGS[1];
    let first = written(naming, tree());
    let mut records = records_of(&first);
    let mut refs = extent_refs(&records, BS).unwrap();
    let derive = !edit(&mut records, &mut refs);
    let mut v = volume(naming);
    v.records = Some(records);
    v.extentref = (!derive).then_some(refs);
    write(&spec(v)).unwrap()
}

fn ids() -> (u64, u64, u64) {
    let img = written(NAMINGS[1], tree());
    let (c, v) = open(&img);
    let many = v.lookup(&c, "Docs/many").unwrap();
    let docs = v.lookup(&c, "Docs").unwrap();
    let stream = v
        .records_of(&c, docs, APFS_TYPE_XATTR)
        .unwrap()
        .into_iter()
        .find_map(|r| match rvolume::xattr_data(r.value.as_deref().unwrap()) {
            Ok(rvolume::XattrData::Stream { id, .. }) => Some(id),
            _ => None,
        })
        .unwrap();
    (many, docs, stream)
}

fn find(r: &mut Records, id: u64, kind: u8) -> &mut (Vec<u8>, Vec<u8>) {
    r.iter_mut()
        .find(|e| rvolume::key_id(&e.0) == (id, kind))
        .unwrap()
}

/// The offset of INO_EXT_TYPE_DSTREAM's data in an inode value whose
/// fields are the name and then the data stream.
fn dstream_at(v: &[u8]) -> usize {
    let n = usize::from(u16_at(v, INODE_VAL_LEN));
    let name = usize::from(u16_at(v, INODE_VAL_LEN + 6));
    INODE_VAL_LEN + 4 + 4 * n + name.next_multiple_of(8)
}

#[test]
fn the_rewritten_volume_is_accepted() {
    accepted(&broken(|_, _| true));
    accepted(&broken(|_, _| false));
    // A physical extent split in two, each referenced once, is as good.
    let (many, _, _) = ids();
    accepted(&broken(|_, refs| {
        let at = refs
            .iter()
            .position(|e| PhysExtent::read(&e.0, &e.1).unwrap().owner == many)
            .unwrap();
        let p = PhysExtent::read(&refs[at].0, &refs[at].1).unwrap();
        put64(&mut refs[at].1, 0, 4 | (1 << 60));
        let mut v = refs[at].1.clone();
        put64(&mut v, 0, (p.blocks - 4) | (1 << 60));
        refs.push((jkey(p.addr + 4, APFS_TYPE_EXTENT), v));
        true
    }));
}

#[test]
fn broken_dstream_id_records_are_refused() {
    let (many, docs, stream) = ids();
    let img = broken(|r, _| {
        r.retain(|e| rvolume::key_id(&e.0) != (many, APFS_TYPE_DSTREAM_ID));
        true
    });
    refused_by(&img, &rules::DSTREAM_ID);
    let img = broken(|r, _| {
        put32(&mut find(r, many, APFS_TYPE_DSTREAM_ID).1, 0, 2);
        true
    });
    refused_by(&img, &rules::DSTREAM_ID);
    // An attribute's stream has none.
    let img = broken(|r, _| {
        r.push((
            jkey(stream, APFS_TYPE_DSTREAM_ID),
            1u32.to_le_bytes().to_vec(),
        ));
        true
    });
    refused_by(&img, &rules::DSTREAM_ID);
    // A record of a stream nothing uses.
    let img = broken(|r, _| {
        r.push((
            jkey(docs, APFS_TYPE_DSTREAM_ID),
            1u32.to_le_bytes().to_vec(),
        ));
        true
    });
    refused_by(&img, &rules::DSTREAM_ID);
}

#[test]
fn broken_file_extents_are_refused() {
    let (many, _, stream) = ids();
    let bs = u64::from(BS);
    // An extent moved past its place: a gap, then an overlap.
    let img = broken(|r, _| {
        let e = r
            .iter_mut()
            .find(|e| {
                rvolume::key_id(&e.0) == (many, APFS_TYPE_FILE_EXTENT) && u64_at(&e.0, 8) == 3 * bs
            })
            .unwrap();
        put64(&mut e.0, 8, 4 * bs);
        true
    });
    refused_by(&img, &rules::FILE_EXTENTS);
    // An alloced_size the extents do not add up to.
    let img = broken(|r, _| {
        let v = &mut find(r, many, APFS_TYPE_INODE).1;
        let at = dstream_at(v);
        put64(v, at + 8, 12 * bs);
        true
    });
    refused_by(&img, &rules::FILE_EXTENTS);
    // A hole in an attribute's stream.
    let img = broken(|r, refs| {
        put64(&mut find(r, stream, APFS_TYPE_FILE_EXTENT).1, 8, 0);
        refs.retain(|e| PhysExtent::read(&e.0, &e.1).unwrap().owner != stream);
        true
    });
    refused_by(&img, &rules::FILE_EXTENTS);
    // Extents of a stream nothing uses.
    let img = broken(|r, _| {
        let mut k = jkey(many + 1000, APFS_TYPE_FILE_EXTENT);
        k.extend(0u64.to_le_bytes());
        let mut v = vec![0u8; 24];
        put64(&mut v, 0, bs);
        put64(&mut v, 8, BLOCKS - 1);
        r.push((k, v));
        false
    });
    refused_by(&img, &rules::FILE_EXTENTS);
    // A data stream on a file whose mode says directory.
    let img = broken(|r, _| {
        let f = &mut find(r, many, APFS_TYPE_INODE).1;
        put16(f, 80, rvolume::S_IFDIR | 0o755);
        true
    });
    refuses(&img, &rules::DSTREAM);
}

/// The `default_crypto_id` of a data stream is zero on an unencrypted
/// volume, in an inode and in an extended attribute: both hold a
/// `j_dstream_t` (pages 106 and 107).
#[test]
fn a_crypto_state_in_a_stream_of_an_unencrypted_volume_is_refused() {
    let (many, docs, _) = ids();
    let img = broken(|r, _| {
        let v = &mut find(r, many, APFS_TYPE_INODE).1;
        let at = dstream_at(v);
        put64(v, at + 16, 4);
        true
    });
    refused_by(&img, &rules::DSTREAM);
    let img = broken(|r, _| {
        let v = r
            .iter_mut()
            .find(|e| {
                rvolume::key_id(&e.0) == (docs, APFS_TYPE_XATTR)
                    && u16_at(&e.1, 0) == rvolume::XATTR_DATA_STREAM
            })
            .map(|e| &mut e.1)
            .unwrap();
        // The flags, the length and the identifier are before the stream.
        put64(v, 4 + 8 + 16, 4);
        true
    });
    refused_by(&img, &rules::DSTREAM);
}

#[test]
fn broken_physical_extents_are_refused() {
    let (many, _, _) = ids();
    let edit_mine = |f: fn(&mut Vec<u8>)| {
        broken(move |_, refs| {
            let e = refs
                .iter_mut()
                .find(|e| PhysExtent::read(&e.0, &e.1).unwrap().owner == many)
                .unwrap();
            f(&mut e.1);
            true
        })
    };
    // A kind other than new or update.
    refuses(
        &edit_mine(|v| put64(v, 0, 11 | (3 << 60))),
        &rules::PHYS_EXTENT,
    );
    // A reserved owner.
    refuses(&edit_mine(|v| put64(v, 8, 5)), &rules::PHYS_EXTENT);
    // No reference.
    refuses(&edit_mine(|v| put32(v, 16, 0)), &rules::PHYS_EXTENT);
    // No block.
    refuses(&edit_mine(|v| put64(v, 0, 1 << 60)), &rules::PHYS_EXTENT);
    // A value of the wrong size.
    refuses(&edit_mine(|v| v.push(0)), &rules::PHYS_EXTENT);
    // Two new extents over one block.
    let img = broken(|_, refs| {
        let e = refs
            .iter()
            .find(|e| PhysExtent::read(&e.0, &e.1).unwrap().owner == many)
            .unwrap()
            .clone();
        let p = PhysExtent::read(&e.0, &e.1).unwrap();
        let mut v = e.1.clone();
        put64(&mut v, 0, 1 | (1 << 60));
        refs.push((jkey(p.addr + 2, APFS_TYPE_EXTENT), v));
        true
    });
    refuses(&img, &rules::PHYS_EXTENT);
}

#[test]
fn wrong_extent_references_are_refused() {
    let (many, _, _) = ids();
    // A reference count of two for one stream.
    let img = broken(|_, refs| {
        let e = refs
            .iter_mut()
            .find(|e| PhysExtent::read(&e.0, &e.1).unwrap().owner == many)
            .unwrap();
        put32(&mut e.1, 16, 2);
        true
    });
    refused_by(&img, &rules::EXTENT_REFS);
    // A stream's blocks in no physical extent.
    let img = broken(|_, refs| {
        refs.retain(|e| PhysExtent::read(&e.0, &e.1).unwrap().owner != many);
        true
    });
    refused_by(&img, &rules::EXTENT_REFS);
    // An empty extent-reference tree.
    let img = broken(|_, refs| {
        refs.clear();
        true
    });
    refused_by(&img, &rules::EXTENT_REFS);
}

#[test]
fn an_extent_whose_blocks_two_streams_share_out_has_one_reference() {
    // The physical extents of two streams that follow each other as one, as
    // a file and its clone leave it when each keeps other blocks.
    let joined = |refcnt: u32| {
        broken(|_, refs| {
            let read = |e: &(Vec<u8>, Vec<u8>)| PhysExtent::read(&e.0, &e.1).unwrap();
            refs.sort_by_key(|e| read(e).addr);
            let at = (1..refs.len())
                .find(|&i| {
                    let (a, b) = (read(&refs[i - 1]), read(&refs[i]));
                    a.addr + a.blocks == b.addr && a.owner != b.owner
                })
                .unwrap();
            let blocks = read(&refs[at - 1]).blocks + read(&refs.remove(at)).blocks;
            put64(&mut refs[at - 1].1, 0, blocks | (1 << 60));
            put32(&mut refs[at - 1].1, 16, refcnt);
            true
        })
    };
    accepted(&joined(1));
    refused_by(&joined(3), &rules::EXTENT_REFS);
}

#[test]
fn a_broken_attribute_stream_is_refused() {
    let (_, docs, _) = ids();
    let img = broken(|r, _| {
        let x = r
            .iter_mut()
            .find(|e| {
                rvolume::key_id(&e.0) == (docs, APFS_TYPE_XATTR)
                    && u16_at(&e.1, 0) == rvolume::XATTR_DATA_STREAM
            })
            .unwrap();
        put16(&mut x.1, 2, 40);
        true
    });
    refuses(&img, &rules::XATTR);
}

#[test]
fn directory_stats_count_the_sizes_of_files() {
    let (_, docs, _) = ids();
    let img = written(NAMINGS[1], tree());
    let (c, v) = open(&img);
    let stats = v
        .records_of(&c, docs, rvolume::APFS_TYPE_DIR_STATS)
        .unwrap();
    let value = stats[0].value.clone().unwrap();
    assert_eq!(
        (u64_at(&value, 0), u64_at(&value, 8)),
        (2, MANY as u64 + (300 << 10))
    );
    let img = broken(|r, _| {
        let v = &mut find(r, docs, rvolume::APFS_TYPE_DIR_STATS).1;
        put64(v, 8, 1);
        true
    });
    refused_by(&img, &rules::DIR_STATS);
}

/// Card MC12j (#2831, stop S23): a container of software cryptography
/// has NX_CRYPTO_SW, and one with no volume never has it. With the flag and
/// without it, every file extent and every data stream of its unencrypted
/// volume has the crypto identifier zero: `fsck_apfs` refuses another
/// default (card #3020), and so does the checker. The files read back.
#[test]
fn a_container_of_software_cryptography_names_no_crypto_state_on_an_unencrypted_volume() {
    use super::super::container::NX_CRYPTO_SW;
    for (crypto_sw, flags) in [(true, NX_CRYPTO_SW), (false, 0)] {
        let mut v = volume(NAMINGS[2]);
        v.files = tree();
        let img = write(&ContainerSpec {
            crypto_sw,
            ..spec(v)
        })
        .unwrap();
        accepted(&img);
        let (c, v) = open(&img);
        assert_eq!(c.sb.flags, flags);
        assert_eq!(c.zero.flags, flags);
        assert_eq!(v.sb.fs_flags, rvolume::APFS_FS_UNENCRYPTED);
        let mut extents = 0;
        for r in v.records(&c, &|_| Ordering::Equal).unwrap() {
            let value = r.value.as_ref().unwrap();
            match r.id().1 {
                APFS_TYPE_FILE_EXTENT => {
                    assert_eq!(u64_at(value, 16), 0);
                    extents += 1;
                }
                // An attribute in a stream: the identifier, then the
                // `j_dstream_t` (page 83).
                APFS_TYPE_XATTR if u16_at(value, 0) == rvolume::XATTR_DATA_STREAM => {
                    assert_eq!(u64_at(value, 4 + 8 + 16), 0);
                }
                _ => {}
            }
        }
        assert!(extents > 4);
        for f in tree()
            .iter()
            .filter(|f| f.kind == super::files::FileKind::File)
        {
            let at = v.lookup(&c, &f.path).unwrap();
            assert_eq!(v.read_file(&c, at).unwrap(), f.data, "{}", f.path);
            let inode = v.inode(&c, at).unwrap();
            assert_eq!(
                inode.default_crypto_id,
                inode.dstream.map(|_| 0),
                "{}",
                f.path
            );
        }
    }
    let mut empty = spec(volume(NAMINGS[0]));
    empty.volumes.clear();
    empty.crypto_sw = true;
    let img = write(&empty).unwrap();
    accepted(&img);
    assert_eq!(Container::open(&img).unwrap().sb.flags, 0);
}

/// Card MC12j (#2831, stop S25): a symbolic link is an inode of the type
/// S_IFLNK with its target in the attribute of page 84, and an inode
/// carries the file flags it is given. On each kind of volume the checker
/// accepts both, the superblock counts the link, and the writer refuses a
/// link with data or with no target.
#[test]
fn symbolic_links_and_file_flags_read_back_on_every_volume() {
    use super::files::{FileKind, SYMLINK_EA_NAME};
    for naming in NAMINGS {
        let mut flagged = FileSpec::with_data("Docs/flagged", b"made-up");
        flagged.bsd_flags = 0x8_0002;
        let mut dir = FileSpec::dir("Docs");
        dir.bsd_flags = 0x8000;
        let img = written(
            naming,
            vec![
                dir,
                flagged,
                FileSpec::symlink("Docs/link", "flagged"),
                FileSpec::symlink("far", "/a/made-up/target that is not there"),
            ],
        );
        accepted(&img);
        let (c, v) = open(&img);
        for (path, target) in [
            ("Docs/link", "flagged"),
            ("far", "/a/made-up/target that is not there"),
        ] {
            let id = v.lookup(&c, path).unwrap();
            let inode = v.inode(&c, id).unwrap();
            assert_eq!(inode.mode, rvolume::S_IFLNK | 0o755, "{path}");
            assert_eq!(inode.dstream, None);
            let mut want = target.as_bytes().to_vec();
            want.push(0);
            assert_eq!(
                v.xattrs(&c, id).unwrap(),
                vec![(SYMLINK_EA_NAME.as_bytes().to_vec(), want)]
            );
        }
        let at = |p: &str| v.inode(&c, v.lookup(&c, p).unwrap()).unwrap();
        assert_eq!(at("Docs/flagged").bsd_flags, 0x8_0002);
        assert_eq!(at("Docs").bsd_flags, 0x8000);
        assert_eq!(at("Docs/link").bsd_flags, 0);
    }
    let refused = |f: FileSpec| {
        let mut v = volume(NAMINGS[1]);
        v.files = vec![f];
        write(&spec(v)).unwrap_err()
    };
    let e = refused(FileSpec {
        data: b"x".to_vec(),
        ..FileSpec::symlink("l", "t")
    });
    assert!(e.contains("data in a symbolic link"), "{e}");
    let e = refused(FileSpec {
        kind: FileKind::Symlink(String::new()),
        ..FileSpec::file("l")
    });
    assert!(e.contains("empty"), "{e}");
}
