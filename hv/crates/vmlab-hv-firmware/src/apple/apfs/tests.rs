//! The checker on made-up containers (card MC12a, AW12): the container of
//! [`testing`] is accepted and read, and each broken copy of it is refused
//! by the name of the rule it breaks.

use super::btree;
use super::check::{self, Report, Rule, rules};
use super::container::{self, Container};
use super::object;
use super::seal::{self, Inputs, Outcome};
use super::testing::{self, BS, Sparse, edit_superblock, put16, put32, put64};
use super::volume::{self, HashType};
use super::{OPEN, Source, Window};

fn report(img: &Sparse) -> Report {
    check::check(img)
}

/// The container breaks `rule` and no other.
fn refused_by(img: &Sparse, rule: &Rule) {
    let r = report(img);
    assert_eq!(r.names(), vec![rule.name], "{r}");
}

/// The container breaks `rule`, among others that follow from it.
fn refused_among(img: &Sparse, rule: &Rule) {
    let r = report(img);
    assert!(r.refuses(rule), "{} is not refused:\n{r}", rule.name);
}

fn inputs() -> Inputs<'static> {
    Inputs {
        root_hash_file: testing::ROOT_HASH_FILE,
        system_volume: None,
    }
}

#[test]
fn the_made_up_container_is_accepted() {
    let r = report(&testing::container());
    assert!(r.accepted(), "{r}");
    assert!(
        r.notes
            .iter()
            .any(|n| n.contains("the root hash is the hash of the root node")),
        "{r}"
    );
}

#[test]
fn the_reader_finds_the_volumes_and_reads_files() {
    let img = testing::container();
    let c = Container::open(&img).unwrap();
    assert_eq!(c.sb.header.xid, testing::XID);
    assert_eq!(c.sb_index, 1);
    let volumes: Vec<_> = volume::volumes(&c)
        .unwrap()
        .into_iter()
        .map(Result::unwrap)
        .collect();
    assert_eq!(volumes.len(), 2);
    assert_eq!(volumes[0].sb.volname, "System");
    assert!(volumes[0].sb.sealed());
    assert_eq!(volumes[1].sb.volname, "Preboot");

    // A sealed volume's file through the file extent tree (O18).
    let hello = volumes[0].lookup(&c, "hello.txt").unwrap();
    assert_eq!(hello, 16);
    assert_eq!(volumes[0].read_file(&c, hello).unwrap(), testing::HELLO);
    assert_eq!(volumes[0].lookup(&c, "/private-dir").unwrap(), 3);
    assert!(volumes[0].lookup(&c, "nothing").is_err());
    assert!(
        volumes[0].read_file(&c, 17).is_err(),
        "a symbolic link is not read as a file"
    );

    // A Preboot file through its j_file_extent record.
    let id = volumes[1].lookup(&c, testing::ROOT_HASH_FILE).unwrap();
    let file = volumes[1].read_file(&c, id).unwrap();
    assert_eq!(
        super::im4p_payload(&file).unwrap(),
        testing::root_hash(&img)
    );

    let integrity = volumes[0].integrity(&c).unwrap();
    assert_eq!(integrity.version, 2);
    assert_eq!(integrity.root_hash.unwrap(), testing::root_hash(&img));
}

#[test]
fn a_container_inside_a_disk_is_read_through_a_window() {
    let img = testing::container();
    let mut disk = vec![0u8; 8 * BS];
    disk.extend_from_slice(&img.data);
    let window = Window {
        inner: disk.as_slice(),
        offset: 8 * BS as u64,
        len: img.data.len() as u64,
    };
    assert_eq!(window.size(), img.data.len() as u64);
    let c = Container::open(&window).unwrap();
    assert_eq!(c.block_size as usize, BS);
}

#[test]
fn the_checksum_is_a_check_value() {
    let mut block = vec![0u8; BS];
    block[100] = 7;
    object::seal_checksum(&mut block);
    assert!(object::checksum_ok(&block));
    // The words after the checksum, then the checksum: both sums zero.
    let m = 0xffff_ffffu64;
    let (mut s1, mut s2) = (0u64, 0u64);
    for word in block[8..]
        .as_chunks::<4>()
        .0
        .iter()
        .chain(block[..8].as_chunks::<4>().0)
    {
        s1 = (s1 + u64::from(u32::from_le_bytes(*word))) % m;
        s2 = (s2 + s1) % m;
    }
    assert_eq!((s1, s2), (0, 0));
    block[200] = 1;
    assert!(!object::checksum_ok(&block));
    assert_eq!(object::fletcher64(&block[..BS - 1]), None);
}

#[test]
fn the_name_hash_follows_page_79() {
    // CRC-32C of "123456789" is the published check value e3069283.
    assert_eq!(volume::crc32c(b"123456789"), 0xe306_9283);
    // apfsprogs' hash of the name (U4), measured on helios.
    assert_eq!(volume::name_hash(b"hello.txt\0", false), Some(0x3896e4));
    // NFD (page 79) and, on a case-insensitive volume, folding (U1).
    let composed = volume::name_hash("caf\u{e9}\0".as_bytes(), false);
    assert_eq!(
        composed,
        volume::name_hash("cafe\u{301}\0".as_bytes(), false)
    );
    assert_ne!(composed, volume::name_hash("CAF\u{c9}\0".as_bytes(), false));
    assert_eq!(composed, volume::name_hash("CAF\u{c9}\0".as_bytes(), true));
    assert_eq!(volume::name_hash(b"no-null", false), None);
    assert_eq!(volume::name_hash(b"\xff\0", false), None);
}

#[test]
fn the_open_register_names_each_gap_once() {
    assert!(OPEN.len() >= 20);
    for (i, line) in OPEN.iter().enumerate() {
        assert!(line.starts_with(&format!("O{} ", i + 1)), "{line}");
    }
    assert_eq!(check::rules::ALL.len(), {
        let mut names: Vec<_> = check::rules::ALL.iter().map(|r| r.name).collect();
        names.sort();
        names.dedup();
        names.len()
    });
}

// The comparison of BD4.

#[test]
fn the_root_hash_file_matches_the_sealed_volume() {
    let img = testing::container();
    match seal::compare(&img, &inputs()).unwrap() {
        Outcome::Match { hash_type, hash } => {
            assert_eq!(hash_type, HashType::Sha256);
            assert_eq!(hash, testing::root_hash(&img));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_root_hash_file_of_another_volume_differs() {
    let mut img = testing::container();
    // The payload is the last 32 bytes of the made-up Image4 file.
    let len = super::super::testing::im4p("rosi", &[0; 32], None).len();
    img.poke(testing::PRE_DATA, |b| b[len - 1] ^= 0xff);
    match seal::compare(&img, &inputs()).unwrap() {
        Outcome::Differs { volume, file, .. } => {
            assert_eq!(volume, testing::root_hash(&img));
            assert_ne!(volume, file);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_broken_seal_has_no_root_hash_to_compare() {
    let mut img = testing::container();
    img.edit(testing::SYS_INTEGRITY, |b| {
        put32(b, 36, volume::APFS_SEAL_BROKEN);
        put64(b, 48, 4);
    });
    let error = seal::compare(&img, &inputs()).unwrap_err();
    assert!(error.contains("broken at transaction 4"), "{error}");
    let r = report(&img);
    assert!(r.accepted(), "{r}");
    assert!(r.notes.iter().any(|n| n.contains("seal was broken")), "{r}");
}

#[test]
fn the_comparison_needs_a_sealed_system_volume() {
    let mut img = testing::container();
    img.edit(testing::SYS_SB, |b| put64(b, 56, 0));
    let error = seal::compare(&img, &inputs()).unwrap_err();
    assert!(error.contains("[sealed-volume]"), "{error}");
    let error = seal::compare(
        &testing::container(),
        &Inputs {
            root_hash_file: "boot/missing",
            system_volume: None,
        },
    )
    .unwrap_err();
    assert!(error.contains("no entry missing"), "{error}");
}

// The container and its checkpoint.

#[test]
fn a_wrong_checksum_is_refused() {
    let mut img = testing::container();
    img.poke(testing::PRE_OMAP_TREE, |b| b[2000] ^= 1);
    refused_by(&img, &rules::OBJECT_CHECKSUM);
}

#[test]
fn block_zero_must_be_a_superblock() {
    let mut img = testing::container();
    img.edit(0, |b| put32(b, 32, 0));
    refused_by(&img, &rules::NX_MAGIC);
    let mut img = testing::container();
    img.poke(0, |b| b[3000] ^= 1);
    refused_by(&img, &rules::BLOCK_ZERO);
}

#[test]
fn a_block_size_out_of_range_is_refused() {
    let mut img = testing::container();
    img.edit(0, |b| put32(b, 36, 2048));
    refused_by(&img, &rules::BLOCK_SIZE);
}

#[test]
fn an_unknown_incompatible_feature_is_refused() {
    let mut img = testing::container();
    edit_superblock(&mut img, |b| {
        put64(
            b,
            64,
            container::NX_INCOMPAT_VERSION1 | container::NX_INCOMPAT_VERSION2,
        )
    });
    refused_by(&img, &rules::NX_INCOMPATIBLE);
}

#[test]
fn the_test_fields_are_zero() {
    let mut img = testing::container();
    edit_superblock(&mut img, |b| put32(b, 176, 1));
    refused_by(&img, &rules::NX_TEST_FIELDS);
}

#[test]
fn the_volume_count_follows_the_size() {
    let mut img = testing::container();
    edit_superblock(&mut img, |b| put32(b, 180, 3));
    refused_by(&img, &rules::NX_MAX_FILE_SYSTEMS);
}

#[test]
fn the_ephemeral_info_records_its_inputs() {
    let mut img = testing::container();
    edit_superblock(&mut img, |b| put64(b, 1312, (7 << 32) | (4 << 16) | 1));
    refused_by(&img, &rules::NX_EPHEMERAL_INFO);
}

#[test]
fn software_crypto_names_every_extent() {
    let mut img = testing::container();
    edit_superblock(&mut img, |b| put64(b, 1264, container::NX_CRYPTO_SW));
    // On an unencrypted volume the identifier is zero (card #3020).
    let r = check::check(&img);
    assert!(r.accepted(), "{r}");
    img.edit(testing::PRE_SB, |b| put64(b, 264, 0));
    refused_by(&img, &rules::NX_CRYPTO_SW);
}

#[test]
fn a_transaction_at_or_past_the_next_is_refused() {
    let mut img = testing::container();
    edit_superblock(&mut img, |b| put64(b, 96, testing::XID));
    refused_among(&img, &rules::XID_VALID);
}

#[test]
fn an_identifier_past_the_next_is_refused() {
    let mut img = testing::container();
    edit_superblock(&mut img, |b| put64(b, 88, 1030));
    refused_among(&img, &rules::OID_RESERVED);
}

#[test]
fn the_last_mapping_block_is_marked() {
    let mut img = testing::container();
    img.edit(testing::MAP_BLOCK, |b| put32(b, 32, 0));
    refused_by(&img, &rules::CHECKPOINT_MAP);
}

#[test]
fn a_mapping_outside_the_data_area_is_refused() {
    let mut img = testing::container();
    img.edit(testing::MAP_BLOCK, |b| put64(b, 40 + 32, testing::SYS_SB));
    refused_by(&img, &rules::CHECKPOINT_MAPPING);
}

#[test]
fn a_checkpoint_longer_than_its_area_is_refused() {
    let mut img = testing::container();
    edit_superblock(&mut img, |b| put32(b, 140, 9));
    refused_by(&img, &rules::CHECKPOINT_INDICES);
}

#[test]
fn the_space_manager_and_the_reaper_are_in_the_checkpoint() {
    let mut img = testing::container();
    edit_superblock(&mut img, |b| put64(b, 152, 1999));
    refused_by(&img, &rules::SPACEMAN);
    let mut img = testing::container();
    edit_superblock(&mut img, |b| put64(b, 168, 1999));
    refused_by(&img, &rules::REAPER);
}

#[test]
fn a_jumpstart_without_its_magic_is_refused() {
    let mut img = testing::container();
    edit_superblock(&mut img, |b| put64(b, 1272, 60));
    refused_among(&img, &rules::EFI_JUMPSTART);
}

// Object maps and B-trees.

#[test]
fn the_container_object_map_is_manually_managed() {
    let mut img = testing::container();
    img.edit(testing::NX_OMAP, |b| put32(b, 32, 0));
    refused_by(&img, &rules::OMAP_OBJECT);
}

#[test]
fn an_object_map_value_with_an_undefined_flag_is_refused() {
    let mut img = testing::container();
    // The second value of the leaf: the Preboot volume's.
    img.edit(testing::NX_OMAP_TREE, |b| put32(b, BS - 40 - 32, 0x20));
    refused_by(&img, &rules::OMAP_ENTRY);
}

#[test]
fn an_object_map_entry_names_its_object() {
    let mut img = testing::container();
    img.edit(testing::PRE_SB, |b| put64(b, 8, 1500));
    refused_by(&img, &rules::OMAP_TARGET);
}

#[test]
fn a_root_of_the_node_type_is_refused() {
    let mut img = testing::container();
    img.edit(testing::PRE_ROOT, |b| {
        put32(b, 24, object::OBJECT_TYPE_BTREE_NODE)
    });
    refused_by(&img, &rules::BTREE_NODE_TYPE);
}

#[test]
fn a_child_two_levels_below_is_refused() {
    let mut img = testing::container();
    img.poke(testing::SYS_ROOT, |b| put16(b, 34, 2));
    refused_by(&img, &rules::BTREE_LEVEL);
}

#[test]
fn a_ghost_needs_allow_ghosts() {
    let mut img = testing::container();
    // The last entry of the Preboot leaf, its j_file_extent record, whose
    // loss the stream rules see too.
    img.edit(testing::PRE_ROOT, |b| put16(b, 56 + 8 * 8 + 4, 0xffff));
    refused_among(&img, &rules::BTREE_GHOST);
}

#[test]
fn keys_out_of_order_are_refused() {
    let mut img = testing::container();
    // The key of the fourth entry, inode 3, becomes inode 1.
    img.edit(testing::PRE_ROOT, |b| {
        let koff = usize::from(u16::from_le_bytes([b[56 + 24], b[56 + 25]]));
        let at = 56 + 8 * 9 + koff;
        put64(b, at, 1 | (3 << 60));
    });
    refused_among(&img, &rules::BTREE_ORDER);
}

#[test]
fn the_key_count_counts_the_keys() {
    let mut img = testing::container();
    img.edit(testing::PRE_ROOT, |b| put64(b, BS - 40 + 24, 10));
    refused_by(&img, &rules::BTREE_COUNTS);
}

#[test]
fn a_fixed_node_in_a_variable_tree_is_refused() {
    let mut img = testing::container();
    img.edit(testing::PRE_ROOT, |b| b[32] |= 0x04);
    refused_among(&img, &rules::BTREE_FIXED);
}

#[test]
fn a_node_without_a_header_in_a_tree_with_headers_is_refused() {
    let mut img = testing::container();
    img.edit(testing::PRE_ROOT, |b| b[32] |= 0x10);
    refused_by(&img, &rules::BTREE_NOHEADER);
}

#[test]
fn a_hashed_node_in_a_tree_without_hashes_is_refused() {
    let mut img = testing::container();
    img.edit(testing::PRE_ROOT, |b| b[32] |= 0x08);
    refused_by(&img, &rules::BTREE_HASHED);
}

#[test]
fn a_transient_node_is_refused() {
    let mut img = testing::container();
    img.edit(testing::PRE_ROOT, |b| b[33] |= 0x80);
    refused_by(&img, &rules::BTREE_TRANSIENT);
}

#[test]
fn a_changed_leaf_of_a_sealed_volume_breaks_its_parent_hash() {
    let mut img = testing::container();
    // The create_time of inode 3, the first value of the second leaf.
    img.poke(testing::SYS_LEAF_B, |b| b[BS - 96 + 16] ^= 1);
    refused_by(&img, &rules::NODE_HASH);
}

// Volumes.

#[test]
fn a_volume_without_its_magic_is_refused() {
    let mut img = testing::container();
    img.edit(testing::PRE_SB, |b| put32(b, 32, 0));
    refused_by(&img, &rules::APFS_MAGIC);
}

#[test]
fn the_volume_superblock_rules() {
    type Change = fn(&mut [u8]);
    let cases: [(&Rule, Change); 7] = [
        (&rules::APFS_FS_INDEX, |b| put32(b, 36, 5)),
        (&rules::APFS_ROLE, |b| put16(b, 964, 0x30)),
        (&rules::APFS_DEFRAG_PRERELEASE, |b| put64(b, 40, 1)),
        (&rules::APFS_INCOMPATIBLE, |b| put64(b, 56, 0x80)),
        (&rules::APFS_FS_FLAGS, |b| put64(b, 264, 0x201)),
        (&rules::VOLUME_GROUP, |b| b[1008] = 1),
        (&rules::SEALED_FIELDS, |b| put64(b, 1024, 5)),
    ];
    for (rule, change) in cases {
        let mut img = testing::container();
        img.edit(testing::PRE_SB, change);
        refused_by(&img, rule);
    }
}

#[test]
fn a_sealed_volume_is_a_system_volume() {
    let mut img = testing::container();
    img.edit(testing::SYS_SB, |b| {
        put16(b, 964, volume::APFS_VOL_ROLE_PREBOOT)
    });
    refused_by(&img, &rules::SEALED_VOLUME);
}

#[test]
fn the_integrity_metadata_has_a_defined_version() {
    let mut img = testing::container();
    img.edit(testing::SYS_INTEGRITY, |b| put32(b, 32, 3));
    refused_by(&img, &rules::INTEGRITY_META);
}

#[test]
fn a_file_extent_tree_extent_is_whole_blocks() {
    let mut img = testing::container();
    img.edit(testing::SYS_FEXT, |b| put64(b, BS - 40 - 16, 100));
    refused_by(&img, &rules::FEXT_TREE);
}

// Records of the file-system tree.

fn find(records: &mut [(Vec<u8>, Vec<u8>)], id: u64, kind: u8) -> &mut (Vec<u8>, Vec<u8>) {
    records
        .iter_mut()
        .find(|r| volume::key_id(&r.0) == (id, kind))
        .unwrap()
}

#[test]
fn inode_rules() {
    let img = testing::container_with(|r| put64(&mut find(r, 16, 3).1, 48, 0xc000));
    refused_by(&img, &rules::INODE);
    let img = testing::container_with(|r| {
        let v = &mut find(r, 17, 3).1;
        put64(v, volume::INODE_VAL_LEN + 16, 1);
    });
    refused_by(&img, &rules::DSTREAM);
    let img = testing::container_with(|r| put32(&mut find(r, 16, 3).1, 56, 2));
    refused_by(&img, &rules::DIR_CHILDREN);
    let img = testing::container_with(|r| put32(&mut find(r, 17, 3).1, 56, 2));
    refused_by(&img, &rules::LINK_COUNT);
    // A deleted file that is still open: nlink zero, its entry in the
    // private directory. The same count in another directory is refused.
    let unlinked = |private: bool| {
        testing::container_with(|r| {
            put32(&mut find(r, 17, 3).1, 56, 0);
            if private {
                r.retain(|e| volume::key_id(&e.0) != (16, 9));
                // The public Linux APFS driver (linux-apfs-rw, dir.c) uses this entry name format.
                r.push(testing::drec(3, "0x11-dead", 17, volume::S_IFREG, false));
                put32(&mut find(r, 16, 3).1, 56, 0);
                put32(&mut find(r, 3, 3).1, 56, 1);
            }
        })
    };
    assert_eq!(report(&unlinked(true)).violations, []);
    refused_by(&unlinked(false), &rules::LINK_COUNT);
    let img = testing::container_with(|r| put64(&mut find(r, 17, 3).1, 0, 99));
    refused_by(&img, &rules::PARENT);
    let img = testing::container_with(|r| put64(&mut find(r, 2, 3).1, 0, 5));
    refused_by(&img, &rules::ROOT_DIRECTORY);
    let img = testing::container_with(|r| put16(&mut find(r, 3, 3).1, 80, volume::S_IFREG));
    refused_among(&img, &rules::PRIVATE_DIRECTORY);
}

#[test]
fn an_extended_field_type_appears_once() {
    let img = testing::container_with(|r| {
        let v = &mut find(r, 17, 3).1;
        v.truncate(volume::INODE_VAL_LEN);
        let mut blob = vec![0u8; 4 + 8 + 40];
        put16(&mut blob, 0, 2);
        put16(&mut blob, 2, 40);
        blob[4] = volume::INO_EXT_TYPE_DSTREAM;
        put16(&mut blob, 6, 40);
        blob[8] = volume::INO_EXT_TYPE_DSTREAM;
        put16(&mut blob, 10, 0);
        put64(&mut blob, 12, 10);
        put64(&mut blob, 20, BS as u64);
        v.extend(blob);
    });
    refused_by(&img, &rules::XFIELDS);
}

#[test]
fn directory_entry_rules() {
    let img = testing::container_with(|r| {
        r.retain(|e| volume::key_id(&e.0) != (16, 9));
        r.push(testing::drec(
            16,
            "root_hash.img4",
            17,
            volume::S_IFDIR,
            false,
        ));
    });
    refused_by(&img, &rules::DIR_ENTRY);
    // A hashed key on the Preboot volume, whose keys are plain (O4).
    let img = testing::container_with(|r| {
        r.retain(|e| volume::key_id(&e.0) != (16, 9));
        r.push(testing::drec(
            16,
            "root_hash.img4",
            17,
            volume::S_IFREG,
            true,
        ));
    });
    refused_among(&img, &rules::DIR_ENTRY_FORM);
}

#[test]
fn a_symbolic_link_names_its_target() {
    let img = testing::container_with(|r| {
        r.push(testing::inode(15, 16, volume::S_IFLNK | 0o755, 1, None));
        r.push(testing::drec(16, "lnk", 15, volume::S_IFLNK, false));
        put32(&mut find(r, 16, 3).1, 56, 2);
    });
    refused_by(&img, &rules::SYMLINK);
}

#[test]
fn an_inode_past_the_next_identifier_is_refused() {
    let img = testing::container_with(|r| {
        r.push(testing::inode(18, 16, volume::S_IFREG | 0o644, 1, None));
        r.push(testing::drec(16, "late", 18, volume::S_IFREG, false));
        put32(&mut find(r, 16, 3).1, 56, 2);
    });
    refused_by(&img, &rules::NEXT_OBJECT_ID);
}

#[test]
fn an_extended_attribute_is_embedded_or_streamed() {
    let img = testing::container_with(|r| {
        let mut x = testing::xattr(17, "com.example.made-up", b"x");
        put16(
            &mut x.1,
            0,
            volume::XATTR_DATA_EMBEDDED | volume::XATTR_DATA_STREAM,
        );
        r.push(x);
    });
    refused_by(&img, &rules::XATTR);
}

#[test]
fn a_file_extent_is_whole_blocks() {
    let img = testing::container_with(|r| put64(&mut find(r, 17, 8).1, 0, 100));
    refused_by(&img, &rules::FILE_EXTENT);
}

#[test]
fn a_record_of_an_undefined_type_is_refused() {
    let img = testing::container_with(|r| r.push((testing::jkey(17, 14), vec![0; 8])));
    refused_by(&img, &rules::FS_RECORD);
}

#[test]
fn a_file_info_record_is_a_data_hash() {
    let img = testing::container_with(|r| {
        let mut k = testing::jkey(17, volume::APFS_TYPE_FILE_INFO);
        k.extend((2u64 << 56).to_le_bytes());
        r.push((k, vec![1, 0, 32]));
    });
    refused_by(&img, &rules::FILE_INFO);
}

#[test]
fn every_rule_has_a_page_and_text() {
    for rule in rules::ALL {
        assert!(!rule.text.is_empty(), "{}", rule.name);
        assert!(rule.page > 0 || rule.name == "unreadable", "{}", rule.name);
    }
}

// The rules that Apple's containers corrected (card #1755, MU20): each
// made-up case writes what Apple's code writes and is accepted, and the
// form the reference describes, where Apple's differs, is refused.

#[test]
fn xf_used_data_counts_the_data_alone() {
    // O7: one field of 40 bytes counted with its x_field_t, as page 108
    // says, runs past the value.
    let img =
        testing::container_with(|r| put16(&mut find(r, 17, 3).1, volume::INODE_VAL_LEN + 2, 44));
    refused_among(&img, &rules::XFIELDS);
    // Fewer bytes than the padded data.
    let img =
        testing::container_with(|r| put16(&mut find(r, 17, 3).1, volume::INODE_VAL_LEN + 2, 32));
    refused_among(&img, &rules::XFIELDS);
    // Two fields: the name's 15 bytes padded to 16, then 40, counted as
    // 56.
    let img = testing::container_with(|r| {
        let v = &mut find(r, 17, 3).1;
        v.truncate(volume::INODE_VAL_LEN);
        let mut blob = vec![0u8; 4 + 8 + 56];
        put16(&mut blob, 0, 2);
        put16(&mut blob, 2, 56);
        blob[4] = volume::INO_EXT_TYPE_NAME;
        put16(&mut blob, 6, 15);
        blob[8] = volume::INO_EXT_TYPE_DSTREAM;
        put16(&mut blob, 10, 40);
        blob[12..27].copy_from_slice(b"root_hash.img4\0");
        put64(&mut blob, 28, 10);
        put64(&mut blob, 36, BS as u64);
        v.extend(blob);
    });
    let r = report(&img);
    assert!(r.accepted(), "{r}");
    let x = volume::xfields(
        &[2, 0, 48, 0, 4, 0, 5, 0, 8, 0, 40, 0]
            .iter()
            .copied()
            .chain([0u8; 48])
            .collect::<Vec<_>>(),
    )
    .unwrap();
    assert_eq!((x.used, x.end, x.fields[1].2.len()), (48, 48, 40));
}

/// The made-up sealed volume's root, with each child named by `id`.
fn rename_children(img: &mut Sparse, id: impl Fn(u64) -> u64) {
    let root = btree::Node::parse(img.block(testing::SYS_ROOT).to_vec()).unwrap();
    let entries = root.entries(&root.info.unwrap()).unwrap();
    img.poke(testing::SYS_ROOT, |b| {
        for e in &entries {
            let at = e.value_at.unwrap();
            let old = u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
            put64(b, at, id(old));
        }
    });
    let hash = testing::root_hash(img);
    img.edit(testing::SYS_INTEGRITY, |b| {
        b[128..160].copy_from_slice(&hash)
    });
}

#[test]
fn a_sealed_parent_names_its_child_from_the_root() {
    // O21: binv_child_oid is the child's identifier less the root's.
    let img = testing::container();
    let root = btree::Node::parse(img.block(testing::SYS_ROOT).to_vec()).unwrap();
    let entries = root.entries(&root.info.unwrap()).unwrap();
    let ids: Vec<u64> = entries
        .iter()
        .map(|e| u64_le(e.value.as_ref().unwrap()))
        .collect();
    assert_eq!(
        ids,
        vec![
            testing::SYS_LEAF_A_OID - testing::SYS_ROOT_OID,
            testing::SYS_LEAF_B_OID - testing::SYS_ROOT_OID
        ]
    );
    let c = Container::open(&img).unwrap();
    let v = volume::volumes(&c).unwrap().remove(0).unwrap();
    assert_eq!(v.read_file(&c, 16).unwrap(), testing::HELLO);
    // The whole identifier, as page 127 reads, names no node.
    let mut img = testing::container();
    rename_children(&mut img, |offset| offset + testing::SYS_ROOT_OID);
    refused_among(&img, &rules::BTREE_ORDER);
    // An offset that names the other leaf breaks the parent's hash.
    let mut img = testing::container();
    rename_children(&mut img, |offset| 3 - offset);
    refused_among(&img, &rules::NODE_HASH);
}

fn u64_le(b: &[u8]) -> u64 {
    u64::from_le_bytes(b[..8].try_into().unwrap())
}

#[test]
fn the_group_flag_may_stand_without_a_group() {
    // O23: Apple's system volumes set the flag with a zero group.
    let mut img = testing::container();
    img.edit(testing::PRE_SB, |b| {
        put64(b, 40, volume::APFS_FEATURE_VOLGRP_SYSTEM_INO_SPACE)
    });
    let r = report(&img);
    assert!(r.accepted(), "{r}");
    // A group without the flag is still refused.
    let mut img = testing::container();
    img.edit(testing::PRE_SB, |b| b[1015] = 1);
    refused_by(&img, &rules::VOLUME_GROUP);
}

#[test]
fn a_system_volume_of_a_group_keeps_the_plain_root_number() {
    // O22: with the flag on the system volume, the root and the private
    // directory are inodes 2 and 3, as on Apple's.
    let mut img = testing::container();
    img.edit(testing::SYS_SB, |b| {
        put64(b, 40, volume::APFS_FEATURE_VOLGRP_SYSTEM_INO_SPACE)
    });
    let r = report(&img);
    assert!(r.accepted(), "{r}");
    let c = Container::open(&img).unwrap();
    let v = volume::volumes(&c).unwrap().remove(0).unwrap();
    assert_eq!(v.root_dir(&c), volume::ROOT_DIR_INO_NUM);
    assert_eq!(v.lookup(&c, "hello.txt").unwrap(), 16);
}

/// The Preboot volume's records with the root and the private directory
/// named in ROOT_DIR_PARENT, as Apple's volumes name them.
fn named_in_the_sentinel(r: &mut Vec<(Vec<u8>, Vec<u8>)>) {
    r.retain(|e| volume::key_id(&e.0) != (2, 9) || !e.0.ends_with(b"private-dir\0"));
    put64(&mut find(r, 3, 3).1, 0, volume::ROOT_DIR_PARENT);
    put32(&mut find(r, 2, 3).1, 56, 1);
    r.push(testing::drec(1, "root", 2, volume::S_IFDIR, false));
    r.push(testing::drec(1, "private-dir", 3, volume::S_IFDIR, false));
    testing::sort(r, false);
}

#[test]
fn the_root_and_the_private_directory_live_in_root_dir_parent() {
    // O22: entries in ROOT_DIR_PARENT, the private directory's parent.
    let img = testing::container_with(named_in_the_sentinel);
    let r = report(&img);
    assert!(r.accepted(), "{r}");
    // Another inode named there is refused.
    let img = testing::container_with(|r| {
        named_in_the_sentinel(r);
        r.push(testing::drec(1, "stray", 16, volume::S_IFDIR, false));
        testing::sort(r, false);
    });
    refused_among(&img, &rules::DIR_ENTRY);
    // A user inode whose parent is ROOT_DIR_PARENT is refused.
    let img = testing::container_with(|r| put64(&mut find(r, 17, 3).1, 0, volume::ROOT_DIR_PARENT));
    refused_by(&img, &rules::PARENT);
}

#[test]
fn a_sealed_volume_may_have_no_role() {
    // O24: Apple's cryptex volumes are sealed with no role.
    let mut img = testing::container();
    img.edit(testing::SYS_SB, |b| put16(b, 964, 0));
    let r = report(&img);
    assert!(r.accepted(), "{r}");
}
