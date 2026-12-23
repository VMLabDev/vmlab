//! The seal writer (card MC12d, #2787) against the reader and the checker,
//! which are written apart from it (AW12): a made-up sealed volume is
//! accepted and reads back, its hashes are the ones this test computes
//! from the data by itself, and each broken copy is refused by the name of
//! the rule it breaks. Every container is made up here (C2).

use sha2::Digest;

use super::super::btree::{
    self as rbtree, BTNODE_HASHED, BTNODE_NOHEADER, BTREE_HASHED, BTREE_NOHEADER, Node,
};
use super::super::check::{self, Report, Rule, rules};
use super::super::container::{Container, OMAP_VAL_NOHEADER};
use super::super::object::Storage;
use super::super::testing;
use super::super::volume::{
    self as rvolume, APFS_TYPE_FILE_EXTENT, APFS_TYPE_FILE_INFO, APFS_VOL_ROLE_DATA,
    APFS_VOL_ROLE_SYSTEM, HashType, S_IFREG, Volume,
};
use super::btree::{self, Hashed, TreeSpec};
use super::files::{FileSpec, XattrSpec};
use super::volume::{
    HASH_CHUNK_BLOCKS, INTEGRITY_META_VERSION, ROOT_HASH_AT, Seal, VolumeSpec, file_info,
};
use super::{ContainerSpec, Image, XID, write};

const BS: u32 = 4096;
const BLOCKS: u64 = (1 << 30) / BS as u64;
const TIME: u64 = 1_700_000_000_000_000_000;
/// A made-up name of the form the guide's snapshot has (page 101).
const NAME: &str = "com.apple.os.update-0123456789ABCDEF";
const HELLO: &[u8] = b"hello from a made-up sealed volume\n";

fn spec(volumes: Vec<VolumeSpec>) -> ContainerSpec {
    ContainerSpec {
        block_size: BS,
        block_count: BLOCKS,
        uuid: *b"made-up-by-tests",
        volumes,
        time: TIME,
        crypto_sw: false,
    }
}

/// Eighteen blocks and a few bytes: five hashes, of 4 blocks and 3, the last
/// past 64 KiB, where the order of the keys as bytes and as numbers
/// differs (card MC12d, on the real image).
fn big() -> Vec<u8> {
    (0..18 * BS + 5).map(|i| (i * 7 + 3) as u8).collect()
}

/// An attribute too large to embed: a stream of two blocks.
fn attr() -> Vec<u8> {
    (0..5000u32).map(|i| (i * 3) as u8).collect()
}

/// A tree of several levels: 300 small files beside the three that the
/// tests read.
fn files() -> Vec<FileSpec> {
    let mut f = vec![
        FileSpec::dir("d"),
        FileSpec::with_data("d/one.txt", HELLO),
        FileSpec {
            extent_blocks: Some(3),
            xattrs: vec![XattrSpec::new("made.up", &attr())],
            ..FileSpec::with_data("d/big.bin", &big())
        },
        FileSpec::link("d/link", "d/one.txt"),
        FileSpec::file("d/empty"),
    ];
    for i in 0..300 {
        f.push(FileSpec::with_data(
            &format!("d/file-number-{i:04}-with-a-long-made-up-name.txt"),
            format!("made-up content {i}\n").as_bytes(),
        ));
    }
    f
}

/// A sealed system volume with a snapshot, in a group with a data volume.
fn group() -> Vec<VolumeSpec> {
    let g = Some(*b"group-of-system!");
    vec![
        VolumeSpec {
            group: g,
            case_insensitive: true,
            normalization_insensitive: false,
            files: files(),
            snapshot: Some(NAME.into()),
            seal: Some(Seal::sha256()),
            ..VolumeSpec::new("Macintosh HD", APFS_VOL_ROLE_SYSTEM, [1; 16])
        },
        VolumeSpec {
            group: g,
            ..VolumeSpec::new("Macintosh HD - Data", APFS_VOL_ROLE_DATA, [2; 16])
        },
    ]
}

fn accepted(img: &Image) -> Report {
    let r = check::check(img);
    assert!(r.accepted(), "{r}");
    assert!(
        !r.notes.iter().any(|n| n.contains("not judged")),
        "every block in use is reached: {r}"
    );
    r
}

fn refused_by(img: &Image, rule: &Rule) {
    let r = check::check(img);
    assert_eq!(r.names(), vec![rule.name], "{r}");
}

fn system(c: &Container<'_>) -> Volume {
    rvolume::volumes(c)
        .unwrap()
        .into_iter()
        .map(Result::unwrap)
        .find(|v| v.sb.role == APFS_VOL_ROLE_SYSTEM)
        .unwrap()
}

/// SHA-256 of `data` as whole blocks, zeros after it: what a file data
/// hash covers (O9), computed here and not by the writer.
fn digest_of_blocks(data: &[u8]) -> Vec<u8> {
    let mut whole = data.to_vec();
    whole.resize(data.len().div_ceil(BS as usize) * BS as usize, 0);
    sha2::Sha256::digest(&whole).to_vec()
}

/// The file extent tree that the superblock of `v` names: the blocks of
/// its nodes, and the records of its leaves in order.
#[allow(clippy::type_complexity)]
fn fext_tree(c: &Container<'_>, v: &Volume) -> (Vec<u64>, Vec<(Vec<u8>, Vec<u8>)>) {
    let (addr, root) = c
        .tree_root(v.sb.fext_tree_oid, Storage::Physical, None)
        .unwrap();
    let load = c.loader(Storage::Physical, None, Container::node_size(&root));
    let (mut nodes, mut records) = (Vec::new(), Vec::new());
    rbtree::walk(addr, root, &*load, &mut |visit| {
        nodes.push(visit.addr);
        if visit.node.level == 0 {
            for e in visit.entries {
                records.push((e.key.clone(), e.value.clone().unwrap()));
            }
        }
        Ok(())
    })
    .unwrap();
    (nodes, records)
}

/// The file data hashes of stream `id` as the reader finds them: (logical
/// byte offset, blocks, hash).
fn hashes(c: &Container<'_>, v: &Volume, id: u64) -> Vec<(u64, u64, Vec<u8>)> {
    v.records_of(c, id, APFS_TYPE_FILE_INFO)
        .unwrap()
        .iter()
        .map(|r| {
            let val = r.value.as_ref().unwrap();
            assert_eq!(
                u64::from_le_bytes(r.key[8..16].try_into().unwrap()) >> 56,
                1
            );
            assert_eq!(val[2], 32, "the size of SHA-256");
            (
                u64::from_le_bytes(r.key[8..16].try_into().unwrap()) & 0x00ff_ffff_ffff_ffff,
                u64::from(u16::from_le_bytes([val[0], val[1]])),
                val[3..35].to_vec(),
            )
        })
        .collect()
}

#[test]
fn a_sealed_volume_with_a_snapshot_is_accepted_and_reads_back() {
    let img = write(&spec(group())).unwrap();
    let report = accepted(&img);
    assert!(
        report
            .notes
            .iter()
            .any(|n| n.contains("the root hash is the hash of the root node")),
        "{report}"
    );
    let c = Container::open(&img).unwrap();
    let v = system(&c);
    let bs = u64::from(BS);

    // The superblock's fields (pages 59, 69) and the integrity metadata
    // (pages 150, 151).
    assert!(v.sb.sealed());
    assert_ne!(v.sb.integrity_meta_oid, 0);
    assert_ne!(v.sb.fext_tree_oid, 0);
    assert_eq!(Storage::of(v.sb.fext_tree_type), Some(Storage::Physical));
    let integrity = v.integrity(&c).unwrap();
    assert_eq!(integrity.version, INTEGRITY_META_VERSION);
    assert_eq!(integrity.flags, 0);
    assert_eq!(HashType::of(integrity.hash_type), Some(HashType::Sha256));
    assert_eq!(integrity.root_hash_offset as usize, ROOT_HASH_AT);

    // The root hash is the hash of the root node (O8), which has no
    // header; the tree is hashed, of more than one level, and every node
    // is mapped as one without a header.
    let (_, root) = v.fs_root(&c).unwrap();
    assert_eq!(
        integrity.root_hash.unwrap(),
        sha2::Sha256::digest(&root).to_vec()
    );
    assert!(root[..32].iter().all(|b| *b == 0));
    let node = Node::parse(root.clone()).unwrap();
    let info = rbtree::root_info(&node).unwrap();
    assert_eq!(
        info.flags & (BTREE_HASHED | BTREE_NOHEADER),
        BTREE_HASHED | BTREE_NOHEADER
    );
    assert!(node.level >= 1, "a tree of several levels");
    let load = v.fs_loader(&c, &root);
    let (addr, _) = v.fs_root(&c).unwrap();
    let mut nodes = 0u64;
    let mut extents_in_tree = 0u64;
    let mut hashes_in_tree = 0u64;
    rbtree::walk(addr, root, &*load, &mut |visit| {
        nodes += 1;
        assert!(visit.node.header.is_none());
        assert_eq!(
            visit.node.flags & (BTNODE_HASHED | BTNODE_NOHEADER),
            BTNODE_HASHED | BTNODE_NOHEADER
        );
        // A parent names a child by its distance from the root (O21) and
        // holds the hash of the whole child (page 127).
        if visit.node.level > 0 {
            for e in visit.entries {
                let val = e.value.as_ref().unwrap();
                assert_eq!(val.len(), 8 + 32);
                let offset = u64::from_le_bytes(val[..8].try_into().unwrap());
                let entry = c
                    .omap_lookup(&v.omap, v.sb.root_tree_oid + offset, v.xid)
                    .unwrap()
                    .unwrap();
                assert_eq!(entry.flags, OMAP_VAL_NOHEADER);
                let child = c.block(entry.paddr).unwrap();
                assert_eq!(val[8..], sha2::Sha256::digest(&child)[..]);
            }
        } else {
            extents_in_tree += visit
                .entries
                .iter()
                .filter(|e| rvolume::key_id(&e.key).1 == APFS_TYPE_FILE_EXTENT)
                .count() as u64;
            hashes_in_tree += visit
                .entries
                .iter()
                .filter(|e| rvolume::key_id(&e.key).1 == APFS_TYPE_FILE_INFO)
                .count() as u64;
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(nodes, info.node_count);
    assert_eq!(extents_in_tree, 0, "the file extents are in their own tree");
    let root_entry = c
        .omap_lookup(&v.omap, v.sb.root_tree_oid, v.xid)
        .unwrap()
        .unwrap();
    assert_eq!(root_entry.flags, OMAP_VAL_NOHEADER);

    // The files read back, now and through the snapshot, which is sealed
    // too.
    let s = v.snapshot_named(&c, NAME).unwrap();
    let at = v.at_snapshot(&c, &s).unwrap();
    assert!(at.sb.sealed());
    assert_eq!(at.sb.integrity_meta_oid, v.sb.integrity_meta_oid);
    // Each names a file extent tree of its own, of the same records, and
    // no block is in both (O54).
    let (live, kept) = (fext_tree(&c, &v), fext_tree(&c, &at));
    assert!(live.0.len() > 1, "a tree of several nodes");
    assert_eq!(live.0.len(), kept.0.len());
    assert!(live.0.iter().all(|addr| !kept.0.contains(addr)));
    assert!(!live.1.is_empty());
    assert_eq!(live.1, kept.1);
    for vv in [&v, &at] {
        for (path, want) in [("d/one.txt", HELLO), ("d/big.bin", &big()[..])] {
            let id = vv.lookup(&c, path).unwrap();
            assert_eq!(vv.read_file(&c, id).unwrap(), want, "{path}");
        }
        let id = vv.lookup(&c, "d/big.bin").unwrap();
        let x = vv.xattrs(&c, id).unwrap();
        assert_eq!(x, vec![(b"made.up".to_vec(), attr())]);
    }

    // The file data hashes (O9): of the big file three, of 4, 4 and 2
    // blocks at the byte offsets 0, 4 and 8 blocks, each the hash of those
    // whole blocks; its extents are of 3 blocks, so a hash lies over two.
    let big_id = v
        .inode(&c, v.lookup(&c, "d/big.bin").unwrap())
        .unwrap()
        .private_id;
    let chunk = (HASH_CHUNK_BLOCKS * bs) as usize;
    let data = big();
    let want: Vec<(u64, u64, Vec<u8>)> = data
        .chunks(chunk)
        .enumerate()
        .map(|(i, piece)| {
            (
                (i * chunk) as u64,
                piece.len().div_ceil(BS as usize) as u64,
                digest_of_blocks(piece),
            )
        })
        .collect();
    assert_eq!(
        want.iter().map(|w| w.1).collect::<Vec<_>>(),
        [4, 4, 4, 4, 3]
    );
    assert_eq!(hashes(&c, &v, big_id), want);
    assert!(v.extents(&c, big_id).unwrap().len() >= 3);
    // A small file has one, and a file of no data none.
    let one = v
        .inode(&c, v.lookup(&c, "d/one.txt").unwrap())
        .unwrap()
        .private_id;
    assert_eq!(hashes(&c, &v, one), vec![(0, 1, digest_of_blocks(HELLO))]);
    let empty = v.lookup(&c, "d/empty").unwrap();
    assert!(hashes(&c, &v, empty).is_empty());
    // The attribute's stream has its hash too, as every stream of the file
    // extent tree has: five of the big file, one of each other file with
    // data, one of the attribute's two blocks.
    assert_eq!(hashes_in_tree, 5 + 1 + 300 + 1);
}

#[test]
fn an_unsealed_volume_of_the_same_files_is_unchanged() {
    let mut vols = group();
    vols[0].seal = None;
    let img = write(&spec(vols)).unwrap();
    accepted(&img);
    let c = Container::open(&img).unwrap();
    let v = system(&c);
    assert!(!v.sb.sealed());
    assert_eq!((v.sb.integrity_meta_oid, v.sb.fext_tree_oid), (0, 0));
    let one = v
        .inode(&c, v.lookup(&c, "d/one.txt").unwrap())
        .unwrap()
        .private_id;
    assert!(hashes(&c, &v, one).is_empty());
    assert_eq!(
        v.records_of(&c, one, APFS_TYPE_FILE_EXTENT).unwrap().len(),
        1
    );
}

/// The block of the first file extent of `path`.
fn data_block(img: &Image, path: &str) -> u64 {
    let c = Container::open(img).unwrap();
    let v = system(&c);
    let id = v.inode(&c, v.lookup(&c, path).unwrap()).unwrap().private_id;
    v.extents(&c, id).unwrap()[0].2
}

#[test]
fn a_changed_byte_of_a_sealed_volume_is_refused_by_name() {
    let good = write(&spec(group())).unwrap();
    let bs = u64::from(BS);

    // A byte of a file's data: its hash no longer holds.
    let mut img = good.clone();
    let b = data_block(&img, "d/big.bin");
    img.piece_mut(b * bs).expect("a written block")[7] ^= 1;
    refused_by(&img, &rules::FILE_DATA_HASH);

    // A byte past the file's size in its last block is hashed too.
    let mut img = good.clone();
    let b = data_block(&img, "d/one.txt");
    let mut block = vec![0u8; BS as usize];
    block[..HELLO.len()].copy_from_slice(HELLO);
    block[BS as usize - 1] = 1;
    img.put(b * bs, block);
    refused_by(&img, &rules::FILE_DATA_HASH);

    // A byte of a leaf of the tree: its parent's hash no longer holds.
    let mut img = good.clone();
    let leaf = {
        let c = Container::open(&img).unwrap();
        let v = system(&c);
        c.omap_lookup(&v.omap, v.sb.root_tree_oid + 1, v.xid)
            .unwrap()
            .unwrap()
            .paddr
    };
    // The last byte of the first key's area that the node does not use is
    // still a byte of the node.
    let piece = img.piece_mut(leaf * bs).expect("a written block");
    let free = u16::from_le_bytes([piece[44], piece[45]]) as usize;
    let toc = u16::from_le_bytes([piece[42], piece[43]]) as usize;
    piece[56 + toc + free] ^= 1;
    refused_by(&img, &rules::NODE_HASH);
}

/// The composer's way (MC12d): the caller gives the records, its file
/// extents name blocks it fills, and it gives the file data hashes.
fn caller_records(block: u64, hash: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut r = super::tests::bare(true, 1);
    r.push(testing::inode(
        16,
        2,
        S_IFREG | 0o644,
        1,
        Some((HELLO.len() as u64, u64::from(BS))),
    ));
    r.push(testing::drec(2, "hello.txt", 16, S_IFREG, true));
    r.push(testing::dstream_id(16, 1));
    r.push(testing::file_extent(16, 0, u64::from(BS), block));
    r.push(file_info(16, 0, 1, hash));
    r
}

fn caller_image(block: u64, hash: &[u8]) -> Image {
    let vol = VolumeSpec {
        case_insensitive: true,
        normalization_insensitive: false,
        records: Some(caller_records(block, hash)),
        snapshot: Some(NAME.into()),
        seal: Some(Seal::sha256()),
        ..VolumeSpec::new("Macintosh HD", APFS_VOL_ROLE_SYSTEM, [1; 16])
    };
    let mut img = write(&spec(vec![vol])).unwrap();
    let mut data = vec![0u8; BS as usize];
    data[..HELLO.len()].copy_from_slice(HELLO);
    img.put(block * u64::from(BS), data);
    img
}

#[test]
fn a_sealed_volume_of_the_callers_records_and_blocks_is_accepted() {
    // Far from the writer's objects, right after the checkpoint areas,
    // where the space manager's ring would lie, and where the descriptor
    // area would lie: what would cover the block moves past it.
    let after_checkpoint = {
        let c_img = write(&spec(vec![VolumeSpec::new("probe", 0, [3; 16])])).unwrap();
        let c = Container::open(&c_img).unwrap();
        c.sb.xp_data_base + u64::from(c.sb.data_count())
    };
    for block in [BLOCKS - 16, after_checkpoint, 3] {
        let img = caller_image(block, &digest_of_blocks(HELLO));
        accepted(&img);
        let c = Container::open(&img).unwrap();
        let v = system(&c);
        assert!(v.sb.sealed());
        let id = v.lookup(&c, "hello.txt").unwrap();
        assert_eq!(v.read_file(&c, id).unwrap(), HELLO);
        assert_eq!(v.extents(&c, 16).unwrap(), vec![(0, u64::from(BS), block)]);
        assert_eq!(hashes(&c, &v, 16), vec![(0, 1, digest_of_blocks(HELLO))]);
    }
    // A hash the data does not have is the caller's fault, and the checker
    // names it.
    let img = caller_image(BLOCKS - 16, &[7; 32]);
    refused_by(&img, &rules::FILE_DATA_HASH);
    // An extent past the container is refused by the writer.
    let vol = VolumeSpec {
        records: Some(caller_records(BLOCKS, &[0; 32])),
        seal: Some(Seal::sha256()),
        ..VolumeSpec::new("Macintosh HD", APFS_VOL_ROLE_SYSTEM, [1; 16])
    };
    let e = write(&spec(vec![vol])).unwrap_err();
    assert!(e.starts_with("[file-extent]"), "{e}");
}

/// Card MC12m: a compressed file kept compressed on a sealed volume. Its
/// resource fork's stream is hashed as the 13.5 kernel verifies it, after
/// decmpfs decodes it (open XNU `decmpfs.c`, `VNOP_VERIFY` at the decoded
/// offset; run n1 of MC12m ended in the driver's hash mismatch with the
/// hashes of the stored bytes). Inode 16 has the attribute
/// `com.apple.decmpfs` of kind 8 (FB14) and its fork in stream 17, two
/// blocks at `block`: the checker accepts the hashes of the decoded data
/// and refuses the hashes of the stored bytes by name.
fn compressed_image(block: u64, hashed: &[u8]) -> Image {
    let plain = &big()[..6000];
    // The fork: the table of offsets, one stored LZVN chunk (FB14).
    let mut fork = 8u32.to_le_bytes().to_vec();
    fork.extend((8 + 1 + plain.len() as u32).to_le_bytes());
    fork.push(0x06);
    fork.extend(plain);
    let mut header = b"fpmc".to_vec();
    header.extend(8u32.to_le_bytes());
    header.extend((plain.len() as u64).to_le_bytes());
    let mut r = super::tests::bare(true, 1);
    r.push(testing::inode(16, 2, S_IFREG | 0o644, 1, None));
    r.push(testing::drec(2, "packed.bin", 16, S_IFREG, true));
    r.push(testing::xattr(16, "com.apple.decmpfs", &header));
    // j_xattr_val_t with XATTR_DATA_STREAM (page 82): the stream's
    // identifier and its j_dstream_t (size, alloced, crypto, written,
    // read).
    let mut name = b"com.apple.ResourceFork\0".to_vec();
    let mut k = testing::jkey(16, rvolume::APFS_TYPE_XATTR);
    k.extend((name.len() as u16).to_le_bytes());
    k.append(&mut name);
    let mut v = (rvolume::XATTR_DATA_STREAM | 0x4).to_le_bytes().to_vec();
    v.extend(48u16.to_le_bytes());
    v.extend(17u64.to_le_bytes());
    v.extend((fork.len() as u64).to_le_bytes());
    v.extend((2 * u64::from(BS)).to_le_bytes());
    v.extend([0u8; 24]);
    r.push((k, v));
    r.push(testing::dstream_id(17, 1));
    r.push(testing::file_extent(17, 0, 2 * u64::from(BS), block));
    r.push(file_info(17, 0, 2, hashed));
    let vol = VolumeSpec {
        case_insensitive: true,
        normalization_insensitive: false,
        records: Some(r),
        snapshot: Some(NAME.into()),
        seal: Some(Seal::sha256()),
        ..VolumeSpec::new("Macintosh HD", APFS_VOL_ROLE_SYSTEM, [1; 16])
    };
    let mut img = write(&spec(vec![vol])).unwrap();
    let mut data = fork.clone();
    data.resize(2 * BS as usize, 0);
    img.put(block * u64::from(BS), data);
    img
}

#[test]
fn a_compressed_files_fork_is_sealed_by_its_decoded_data() {
    let block = BLOCKS - 16;
    let plain = &big()[..6000];
    let img = compressed_image(block, &digest_of_blocks(plain));
    accepted(&img);
    // The hashes of the stored bytes, as a plain stream's would be.
    let stored = {
        let c = Container::open(&img).unwrap();
        c.bytes(block, 2 * u64::from(BS)).unwrap()
    };
    let img = compressed_image(block, &sha2::Sha256::digest(&stored));
    refused_by(&img, &rules::FILE_DATA_HASH);
}

#[test]
fn a_hashed_tree_names_a_child_by_its_distance_from_the_root() {
    let spec = TreeSpec {
        node_size: BS as usize,
        storage: Storage::Virtual,
        subtype: super::super::object::OBJECT_TYPE_FSTREE,
        fixed: None,
        xid: XID,
        hashed: Some(Hashed {
            root_oid: 2000,
            hash: HashType::Sha256,
        }),
    };
    // Enough records for two leaves.
    let records: Vec<(Vec<u8>, Vec<u8>)> = (0..200u64)
        .map(|i| (i.to_be_bytes().to_vec(), vec![i as u8; 40]))
        .collect();
    let mut next = 2000u64;
    let tree = btree::write(&spec, &records, &mut || {
        next += 1;
        Ok((next, next))
    })
    .unwrap();
    assert_eq!(tree.root_oid, 2000, "the root has the identifier given");
    assert!(tree.nodes.len() >= 3);
    let root = Node::parse(tree.nodes.last().unwrap().bytes.clone()).unwrap();
    let info = rbtree::root_info(&root).unwrap();
    for (e, child) in root.entries(&info).unwrap().iter().zip(&tree.nodes) {
        let val = e.value.as_ref().unwrap();
        assert_eq!(
            u64::from_le_bytes(val[..8].try_into().unwrap()),
            child.oid - 2000
        );
        assert_eq!(val[8..], sha2::Sha256::digest(&child.bytes)[..]);
        assert!(child.bytes[..32].iter().all(|b| *b == 0), "no header");
    }
    // A node at or below the root's identifier cannot be named.
    let mut low = 1000u64;
    let e = btree::write(&spec, &records, &mut || {
        low += 1;
        Ok((low, low))
    })
    .unwrap_err();
    assert!(e.contains("does not lie above its root"), "{e}");
}
