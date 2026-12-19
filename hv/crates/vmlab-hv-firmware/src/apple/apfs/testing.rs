//! Made-up containers for the tests, written by hand from the layouts of
//! the reference: no tool of Apple's and no other implementation made
//! them (C2). This is not the writer of MC12b: it writes one fixed
//! container, block by block, and the tests break it one rule at a time.
//!
//! The container (blocks of 4 KiB, 512 MiB and one block, so that
//! `nx_max_file_systems` is 2; past the blocks below it reads as zeros):
//!
//! | Block | What |
//! |---|---|
//! | 0 | the copy of the superblock |
//! | 1 to 8 | the checkpoint descriptor area: 1 the mapping block, 2 the superblock |
//! | 9 to 16 | the checkpoint data area: 9 the space manager, 10 the reaper, 11 and 12 the free queues of the internal pool and of the main device |
//! | 20, 21 | the container's object map and its tree |
//! | 30 to 38 | the sealed system volume: superblock, object map and tree, the file-system tree (a root and two leaves, hashed, without headers), the integrity metadata, the file extent tree, a file's data |
//! | 50 to 55 | the Preboot volume: superblock, object map and tree, the file-system tree (one leaf), the root hash file's data, the extent-reference tree |
//! | 56 to 71 | the ring of the internal pool's bitmaps (one block, 16 copies) |
//! | 72 to 89 | the internal pool: the bitmap of chunk 0, the chunk-info block, free blocks |
//!
//! The space manager is the writer's ([`super::write::spaceman`]), made for
//! the blocks above; the reaper is empty.

use super::Source;
use super::btree::{
    BTNODE_FIXED_KV_SIZE, BTNODE_HASHED, BTNODE_LEAF, BTNODE_NOHEADER, BTNODE_ROOT, BTREE_HASHED,
    BTREE_NOHEADER, BTREE_PHYSICAL, DATA_START, INFO_LEN,
};
use super::object::{
    self, OBJ_EPHEMERAL, OBJ_PHYSICAL, OBJECT_TYPE_BTREE, OBJECT_TYPE_CHECKPOINT_MAP,
    OBJECT_TYPE_FEXT_TREE, OBJECT_TYPE_FS, OBJECT_TYPE_FSTREE, OBJECT_TYPE_INTEGRITY_META,
    OBJECT_TYPE_NX_REAPER, OBJECT_TYPE_NX_SUPERBLOCK, OBJECT_TYPE_OMAP, OBJECT_TYPE_SPACEMAN,
};
use super::volume::{self, HashType};

pub const BS: usize = 4096;
pub const BLOCK_COUNT: u64 = (512 << 20) / BS as u64 + 1;
pub const XID: u64 = 5;
pub const NEXT_XID: u64 = 6;
pub const NEXT_OID: u64 = 2000;

pub const DESC_BASE: u64 = 1;
pub const DATA_BASE: u64 = 9;
pub const MAP_BLOCK: u64 = 1;
pub const SB_BLOCK: u64 = 2;
pub const SPACEMAN_BLOCK: u64 = 9;
pub const REAPER_BLOCK: u64 = 10;
pub const IP_FQ_BLOCK: u64 = 11;
pub const MAIN_FQ_BLOCK: u64 = 12;
pub const IP_BM_BASE: u64 = 56;
/// The blocks up to the last one the made-up container writes: the
/// internal pool's chunk bitmap and chunk-info block at 72 and 73.
pub const SEED_BLOCKS: u64 = 74;
pub const NX_OMAP: u64 = 20;
pub const NX_OMAP_TREE: u64 = 21;

pub const SYS_SB: u64 = 30;
pub const SYS_OMAP: u64 = 31;
pub const SYS_OMAP_TREE: u64 = 32;
pub const SYS_ROOT: u64 = 33;
pub const SYS_LEAF_A: u64 = 34;
pub const SYS_LEAF_B: u64 = 35;
pub const SYS_INTEGRITY: u64 = 36;
pub const SYS_FEXT: u64 = 37;
pub const SYS_DATA: u64 = 38;

pub const PRE_SB: u64 = 50;
pub const PRE_OMAP: u64 = 51;
pub const PRE_OMAP_TREE: u64 = 52;
pub const PRE_ROOT: u64 = 53;
pub const PRE_DATA: u64 = 54;
pub const PRE_EXTREF: u64 = 55;

pub const SPACEMAN_OID: u64 = 1024;
pub const REAPER_OID: u64 = 1025;
pub const IP_FQ_OID: u64 = 1050;
pub const MAIN_FQ_OID: u64 = 1051;
pub const SYS_OID: u64 = 1026;
pub const PRE_OID: u64 = 1027;
pub const SYS_ROOT_OID: u64 = 1030;
pub const SYS_LEAF_A_OID: u64 = 1031;
pub const SYS_LEAF_B_OID: u64 = 1032;
pub const SYS_INTEGRITY_OID: u64 = 1033;
pub const PRE_ROOT_OID: u64 = 1040;

/// The path of the root hash file on the made-up Preboot volume.
pub const ROOT_HASH_FILE: &str = "boot/root_hash.img4";
pub const HELLO: &[u8] = b"hello from a made-up sealed volume\n";

/// A source of `size` bytes whose first blocks are `data` and the rest
/// zeros: a container of 512 MiB that the test holds in 256 KiB.
pub struct Sparse {
    pub data: Vec<u8>,
    pub size: u64,
}

impl Source for Sparse {
    fn size(&self) -> u64 {
        self.size
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
        let end = offset
            .checked_add(buf.len() as u64)
            .filter(|end| *end <= self.size)
            .ok_or_else(|| format!("a read past the end at {offset}"))?;
        let _ = end;
        for (i, b) in buf.iter_mut().enumerate() {
            *b = usize::try_from(offset + i as u64)
                .ok()
                .and_then(|at| self.data.get(at))
                .copied()
                .unwrap_or(0);
        }
        Ok(())
    }
}

impl Sparse {
    pub fn block_mut(&mut self, n: u64) -> &mut [u8] {
        let at = n as usize * BS;
        &mut self.data[at..at + BS]
    }

    pub fn block(&self, n: u64) -> &[u8] {
        let at = n as usize * BS;
        &self.data[at..at + BS]
    }

    /// Change a block and write its checksum again, so that only the
    /// change breaks a rule.
    pub fn edit(&mut self, n: u64, f: impl FnOnce(&mut [u8])) {
        let block = self.block_mut(n);
        f(block);
        object::seal_checksum(block);
    }

    /// Change a block and leave its checksum as it was.
    pub fn poke(&mut self, n: u64, f: impl FnOnce(&mut [u8])) {
        f(self.block_mut(n));
    }
}

pub fn put16(b: &mut [u8], at: usize, v: u16) {
    b[at..at + 2].copy_from_slice(&v.to_le_bytes());
}

pub fn put32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

pub fn put64(b: &mut [u8], at: usize, v: u64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

fn header(b: &mut [u8], oid: u64, xid: u64, kind: u32, subtype: u32) {
    put64(b, 8, oid);
    put64(b, 16, xid);
    put32(b, 24, kind);
    put32(b, 28, subtype);
}

/// The header of a node: `None` for a node without one.
pub struct NodeHeader {
    pub oid: u64,
    pub kind: u32,
    pub subtype: u32,
}

/// What a node is.
pub struct NodeSpec<'a> {
    pub header: Option<NodeHeader>,
    pub flags: u16,
    pub level: u16,
    /// The key and value sizes of a node with BTNODE_FIXED_KV_SIZE.
    pub fixed: bool,
    /// The tree's information, for a root node: (flags, key size, value
    /// size, key count, node count, longest key, longest value).
    pub info: Option<(u32, u32, u32, u64, u64, u32, u32)>,
    pub entries: &'a [(Vec<u8>, Vec<u8>)],
}

/// A B-tree node of one block (pages 122 to 129): the table of contents
/// at the start of the storage area, keys after it, eight-byte aligned,
/// values from the end of the value area back, then the information.
pub fn node(spec: &NodeSpec<'_>) -> Vec<u8> {
    let mut b = vec![0u8; BS];
    let esize = if spec.fixed { 4 } else { 8 };
    let toc_len = spec.entries.len() * esize;
    let key_start = DATA_START + toc_len;
    let value_end = if spec.flags & BTNODE_ROOT != 0 {
        BS - INFO_LEN
    } else {
        BS
    };
    let mut kcur = 0usize;
    let mut vcur = value_end;
    for (i, (k, v)) in spec.entries.iter().enumerate() {
        let koff = kcur;
        b[key_start + koff..key_start + koff + k.len()].copy_from_slice(k);
        kcur += k.len().next_multiple_of(8);
        vcur -= v.len().next_multiple_of(8);
        b[vcur..vcur + v.len()].copy_from_slice(v);
        let voff = value_end - vcur;
        let at = DATA_START + i * esize;
        if spec.fixed {
            put16(&mut b, at, koff as u16);
            put16(&mut b, at + 2, voff as u16);
        } else {
            put16(&mut b, at, koff as u16);
            put16(&mut b, at + 2, k.len() as u16);
            put16(&mut b, at + 4, voff as u16);
            put16(&mut b, at + 6, v.len() as u16);
        }
    }
    put16(&mut b, 32, spec.flags);
    put16(&mut b, 34, spec.level);
    put32(&mut b, 36, spec.entries.len() as u32);
    put16(&mut b, 40, 0);
    put16(&mut b, 42, toc_len as u16);
    put16(&mut b, 44, kcur as u16);
    put16(&mut b, 46, (vcur - key_start - kcur) as u16);
    put16(&mut b, 48, 0xffff);
    put16(&mut b, 50, 0);
    put16(&mut b, 52, 0xffff);
    put16(&mut b, 54, 0);
    if let Some((flags, ks, vs, kc, nc, lk, lv)) = spec.info {
        let at = BS - INFO_LEN;
        put32(&mut b, at, flags);
        put32(&mut b, at + 4, BS as u32);
        put32(&mut b, at + 8, ks);
        put32(&mut b, at + 12, vs);
        put32(&mut b, at + 16, lk);
        put32(&mut b, at + 20, lv);
        put64(&mut b, at + 24, kc);
        put64(&mut b, at + 32, nc);
    }
    if let Some(h) = &spec.header {
        header(&mut b, h.oid, XID, h.kind, h.subtype);
        object::seal_checksum(&mut b);
    }
    b
}

fn longest(entries: &[(Vec<u8>, Vec<u8>)]) -> (u32, u32) {
    (
        entries.iter().map(|e| e.0.len()).max().unwrap_or(0) as u32,
        entries.iter().map(|e| e.1.len()).max().unwrap_or(0) as u32,
    )
}

/// An object map's tree of one leaf: (oid, paddr) at transaction XID.
fn omap_tree(block: u64, maps: &[(u64, u64)]) -> Vec<u8> {
    let mut maps = maps.to_vec();
    maps.sort();
    let entries: Vec<(Vec<u8>, Vec<u8>)> = maps
        .iter()
        .map(|(oid, paddr)| {
            let mut k = vec![0; 16];
            put64(&mut k, 0, *oid);
            put64(&mut k, 8, XID);
            let mut v = vec![0; 16];
            put32(&mut v, 4, BS as u32);
            put64(&mut v, 8, *paddr);
            (k, v)
        })
        .collect();
    node(&NodeSpec {
        header: Some(NodeHeader {
            oid: block,
            kind: OBJ_PHYSICAL | OBJECT_TYPE_BTREE,
            subtype: OBJECT_TYPE_OMAP,
        }),
        flags: BTNODE_ROOT | BTNODE_LEAF | BTNODE_FIXED_KV_SIZE,
        level: 0,
        fixed: true,
        info: Some((BTREE_PHYSICAL, 16, 16, entries.len() as u64, 1, 16, 16)),
        entries: &entries,
    })
}

fn omap(block: u64, tree: u64, flags: u32) -> Vec<u8> {
    let mut b = vec![0u8; BS];
    header(&mut b, block, XID, OBJ_PHYSICAL | OBJECT_TYPE_OMAP, 0);
    put32(&mut b, 32, flags);
    put32(&mut b, 40, OBJ_PHYSICAL | OBJECT_TYPE_BTREE);
    put32(&mut b, 44, OBJ_PHYSICAL | OBJECT_TYPE_BTREE);
    put64(&mut b, 48, tree);
    object::seal_checksum(&mut b);
    b
}

/// The key of a record: `obj_id_and_type` (page 72).
pub fn jkey(id: u64, kind: u8) -> Vec<u8> {
    (id | (u64::from(kind) << 60)).to_le_bytes().to_vec()
}

pub fn inode(
    id: u64,
    parent: u64,
    mode: u16,
    count: i32,
    dstream: Option<(u64, u64)>,
) -> (Vec<u8>, Vec<u8>) {
    let mut v = vec![0u8; volume::INODE_VAL_LEN];
    put64(&mut v, 0, parent);
    put64(&mut v, 8, id);
    put32(&mut v, 56, count as u32);
    put16(&mut v, 80, mode);
    if let Some((size, alloced)) = dstream {
        // One extended field, INO_EXT_TYPE_DSTREAM (O7: the data after
        // the array of x_field_t, and xf_used_data counts the data alone).
        let mut blob = vec![0u8; 4 + 4 + 40];
        put16(&mut blob, 0, 1);
        put16(&mut blob, 2, 40);
        blob[4] = volume::INO_EXT_TYPE_DSTREAM;
        blob[5] = 0x20;
        put16(&mut blob, 6, 40);
        put64(&mut blob, 8, size);
        put64(&mut blob, 16, alloced);
        v.extend(blob);
    }
    (jkey(id, volume::APFS_TYPE_INODE), v)
}

pub fn drec(parent: u64, name: &str, file_id: u64, mode: u16, hashed: bool) -> (Vec<u8>, Vec<u8>) {
    let mut n = name.as_bytes().to_vec();
    n.push(0);
    let mut k = jkey(parent, volume::APFS_TYPE_DIR_REC);
    if hashed {
        let hash = volume::name_hash(&n, false).expect("a UTF-8 name");
        k.extend((n.len() as u32 | (hash << 10)).to_le_bytes());
    } else {
        k.extend((n.len() as u16).to_le_bytes());
    }
    k.extend(n);
    let mut v = vec![0u8; volume::DREC_VAL_LEN];
    put64(&mut v, 0, file_id);
    put16(&mut v, 16, mode >> 12);
    (k, v)
}

pub fn xattr(id: u64, name: &str, data: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let mut n = name.as_bytes().to_vec();
    n.push(0);
    let mut k = jkey(id, volume::APFS_TYPE_XATTR);
    k.extend((n.len() as u16).to_le_bytes());
    k.extend(n);
    let mut v = Vec::new();
    v.extend((volume::XATTR_DATA_EMBEDDED | 0x4).to_le_bytes());
    v.extend((data.len() as u16).to_le_bytes());
    v.extend(data);
    (k, v)
}

/// A dstream-id record of `refcnt` (page 105).
pub fn dstream_id(private_id: u64, refcnt: u32) -> (Vec<u8>, Vec<u8>) {
    (
        jkey(private_id, volume::APFS_TYPE_DSTREAM_ID),
        refcnt.to_le_bytes().to_vec(),
    )
}

/// A physical extent of kind APFS_KIND_NEW (page 103).
pub fn phys_extent(addr: u64, blocks: u64, owner: u64, refcnt: u32) -> (Vec<u8>, Vec<u8>) {
    let mut v = vec![0u8; volume::PHYS_EXT_VAL_LEN];
    put64(&mut v, 0, blocks | (1 << 60));
    put64(&mut v, 8, owner);
    put32(&mut v, 16, refcnt);
    (jkey(addr, volume::APFS_TYPE_EXTENT), v)
}

pub fn file_extent(private_id: u64, logical: u64, len: u64, phys: u64) -> (Vec<u8>, Vec<u8>) {
    let mut k = jkey(private_id, volume::APFS_TYPE_FILE_EXTENT);
    k.extend(logical.to_le_bytes());
    let mut v = vec![0u8; 24];
    put64(&mut v, 0, len);
    put64(&mut v, 8, phys);
    (k, v)
}

/// Sort the records of a volume whose directory entry keys are `hashed`
/// or plain.
pub fn sort(records: &mut [(Vec<u8>, Vec<u8>)], hashed: bool) {
    let order = volume::fs_key_order(hashed);
    records.sort_by(|a, b| order(&a.0, &b.0).then_with(|| a.0.cmp(&b.0)));
}

/// The records of the system volume: the root directory, the private
/// directory, `hello.txt` and the symbolic link `link`.
pub fn system_records() -> Vec<(Vec<u8>, Vec<u8>)> {
    let size = HELLO.len() as u64;
    let mut r = vec![
        inode(2, 1, volume::S_IFDIR | 0o755, 3, None),
        inode(3, 2, volume::S_IFDIR | 0o700, 0, None),
        inode(16, 2, volume::S_IFREG | 0o644, 1, Some((size, BS as u64))),
        inode(17, 2, volume::S_IFLNK | 0o755, 1, None),
        drec(2, "hello.txt", 16, volume::S_IFREG, true),
        drec(2, "link", 17, volume::S_IFLNK, true),
        drec(2, "private-dir", 3, volume::S_IFDIR, true),
        xattr(17, "com.apple.fs.symlink", b"hello.txt\0"),
        file_data_hash(16, 0, HELLO),
    ];
    sort(&mut r, true);
    r
}

/// The file data hash of one block of the stream `id` at the logical
/// byte offset `logical` (pages 156, 157; O9): SHA-256 over the whole
/// block that holds `data` and zeros.
pub fn file_data_hash(id: u64, logical: u64, data: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let mut block = vec![0u8; BS];
    block[..data.len()].copy_from_slice(data);
    let mut k = jkey(id, volume::APFS_TYPE_FILE_INFO);
    k.extend(((1u64 << 56) | logical).to_le_bytes());
    let mut v = 1u16.to_le_bytes().to_vec();
    v.push(32);
    v.extend(HashType::Sha256.digest(&block));
    (k, v)
}

/// The records of the Preboot volume: the root, the private directory,
/// `boot` and `boot/root_hash.img4`.
pub fn preboot_records(file_len: u64) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut r = vec![
        inode(2, 1, volume::S_IFDIR | 0o755, 2, None),
        inode(3, 2, volume::S_IFDIR | 0o700, 0, None),
        inode(16, 2, volume::S_IFDIR | 0o755, 1, None),
        inode(
            17,
            16,
            volume::S_IFREG | 0o644,
            1,
            Some((file_len, BS as u64)),
        ),
        drec(2, "boot", 16, volume::S_IFDIR, false),
        drec(2, "private-dir", 3, volume::S_IFDIR, false),
        drec(16, "root_hash.img4", 17, volume::S_IFREG, false),
        dstream_id(17, 1),
        file_extent(17, 0, BS as u64, PRE_DATA),
    ];
    sort(&mut r, false);
    r
}

#[allow(clippy::too_many_arguments)]
fn volume_sb(
    block_oid: u64,
    index: u32,
    name: &str,
    role: u16,
    omap_block: u64,
    root_oid: u64,
    extentref: u64,
    sealed: Option<(u64, u64)>,
) -> Vec<u8> {
    let mut b = vec![0u8; BS];
    header(&mut b, block_oid, XID, OBJECT_TYPE_FS, 0);
    put32(&mut b, 32, volume::APFS_MAGIC);
    put32(&mut b, 36, index);
    put32(&mut b, 116, OBJECT_TYPE_BTREE);
    put32(&mut b, 120, OBJ_PHYSICAL | OBJECT_TYPE_BTREE);
    put32(&mut b, 124, OBJ_PHYSICAL | OBJECT_TYPE_BTREE);
    put64(&mut b, 128, omap_block);
    put64(&mut b, 136, root_oid);
    put64(&mut b, 144, extentref);
    put64(&mut b, 176, 18);
    put64(&mut b, 264, 1); // APFS_FS_UNENCRYPTED
    b[704..704 + name.len()].copy_from_slice(name.as_bytes());
    put16(&mut b, 964, role);
    if let Some((integrity, fext)) = sealed {
        // Normalization-insensitive: its directory entry keys are hashed
        // (O4).
        put64(
            &mut b,
            56,
            volume::APFS_INCOMPAT_SEALED_VOLUME | volume::APFS_INCOMPAT_NORMALIZATION_INSENSITIVE,
        );
        put64(&mut b, 1024, integrity);
        put64(&mut b, 1032, fext);
        put32(&mut b, 1040, OBJ_PHYSICAL | OBJECT_TYPE_BTREE);
    }
    object::seal_checksum(&mut b);
    b
}

/// The value a hashed parent holds for a child: the child's identifier
/// less the root's (O21), then the digest and zeros to 64 bytes (page 127).
fn index_value(oid: u64, child: &[u8]) -> Vec<u8> {
    let mut v = (oid - SYS_ROOT_OID).to_le_bytes().to_vec();
    let mut hash = HashType::Sha256.digest(child);
    hash.resize(64, 0);
    v.extend(hash);
    v
}

/// The root hash of the made-up system volume: the hash of its root node,
/// as Apple's sealed volumes hold (O8).
pub fn root_hash(image: &Sparse) -> Vec<u8> {
    HashType::Sha256.digest(image.block(SYS_ROOT))
}

/// The made-up container.
pub fn container() -> Sparse {
    container_with(|_| {})
}

/// The made-up container, with the records of the Preboot volume changed
/// by `edit` before they are written.
pub fn container_with(edit: impl FnOnce(&mut Vec<(Vec<u8>, Vec<u8>)>)) -> Sparse {
    let mut img = Sparse {
        data: vec![0; 96 * BS],
        size: BLOCK_COUNT * BS as u64,
    };

    // The sealed system volume's file-system tree: two leaves under a
    // root, hashed, without headers.
    let records = system_records();
    let (a, b) = records.split_at(4);
    let leaf = |entries: &[(Vec<u8>, Vec<u8>)]| {
        node(&NodeSpec {
            header: None,
            flags: BTNODE_LEAF | BTNODE_NOHEADER,
            level: 0,
            fixed: false,
            info: None,
            entries,
        })
    };
    let leaf_a = leaf(a);
    let leaf_b = leaf(b);
    let root_entries = vec![
        (a[0].0.clone(), index_value(SYS_LEAF_A_OID, &leaf_a)),
        (b[0].0.clone(), index_value(SYS_LEAF_B_OID, &leaf_b)),
    ];
    let (lk, lv) = longest(&records);
    let root = node(&NodeSpec {
        header: None,
        flags: BTNODE_ROOT | BTNODE_HASHED | BTNODE_NOHEADER,
        level: 1,
        fixed: false,
        info: Some((
            BTREE_HASHED | BTREE_NOHEADER,
            0,
            0,
            records.len() as u64,
            3,
            lk,
            lv,
        )),
        entries: &root_entries,
    });
    img.block_mut(SYS_LEAF_A).copy_from_slice(&leaf_a);
    img.block_mut(SYS_LEAF_B).copy_from_slice(&leaf_b);
    img.block_mut(SYS_ROOT).copy_from_slice(&root);

    // Its integrity metadata, version 2, SHA-256, the root hash after the
    // reserved words.
    let hash = root_hash(&img);
    img.edit(SYS_INTEGRITY, |b| {
        header(b, SYS_INTEGRITY_OID, XID, OBJECT_TYPE_INTEGRITY_META, 0);
        put32(b, 32, 2);
        put32(b, 40, 1);
        put32(b, 44, 128);
        b[128..160].copy_from_slice(&hash);
    });

    // Its file extent tree: hello.txt's one block.
    let mut fk = vec![0; 16];
    put64(&mut fk, 0, 16);
    let mut fv = vec![0; 16];
    put64(&mut fv, 0, BS as u64);
    put64(&mut fv, 8, SYS_DATA);
    let fext = node(&NodeSpec {
        header: Some(NodeHeader {
            oid: SYS_FEXT,
            kind: OBJ_PHYSICAL | OBJECT_TYPE_BTREE,
            subtype: OBJECT_TYPE_FEXT_TREE,
        }),
        flags: BTNODE_ROOT | BTNODE_LEAF | BTNODE_FIXED_KV_SIZE,
        level: 0,
        fixed: true,
        info: Some((BTREE_PHYSICAL, 16, 16, 1, 1, 16, 16)),
        entries: &[(fk, fv)],
    });
    img.block_mut(SYS_FEXT).copy_from_slice(&fext);
    img.block_mut(SYS_DATA)[..HELLO.len()].copy_from_slice(HELLO);

    let sys_omap = omap_tree(
        SYS_OMAP_TREE,
        &[
            (SYS_ROOT_OID, SYS_ROOT),
            (SYS_LEAF_A_OID, SYS_LEAF_A),
            (SYS_LEAF_B_OID, SYS_LEAF_B),
            (SYS_INTEGRITY_OID, SYS_INTEGRITY),
        ],
    );
    img.block_mut(SYS_OMAP_TREE).copy_from_slice(&sys_omap);
    img.block_mut(SYS_OMAP)
        .copy_from_slice(&omap(SYS_OMAP, SYS_OMAP_TREE, 0));
    let sys_sb = volume_sb(
        SYS_OID,
        0,
        "System",
        volume::APFS_VOL_ROLE_SYSTEM,
        SYS_OMAP,
        SYS_ROOT_OID,
        0,
        Some((SYS_INTEGRITY_OID, SYS_FEXT)),
    );
    img.block_mut(SYS_SB).copy_from_slice(&sys_sb);

    // The Preboot volume, with the root hash file.
    let file = super::super::testing::im4p("rosi", &hash, None);
    img.block_mut(PRE_DATA)[..file.len()].copy_from_slice(&file);
    let mut records = preboot_records(file.len() as u64);
    edit(&mut records);
    sort(&mut records, false);
    let (lk, lv) = longest(&records);
    let pre_root = node(&NodeSpec {
        header: Some(NodeHeader {
            oid: PRE_ROOT_OID,
            kind: OBJECT_TYPE_BTREE,
            subtype: OBJECT_TYPE_FSTREE,
        }),
        flags: BTNODE_ROOT | BTNODE_LEAF,
        level: 0,
        fixed: false,
        info: Some((0, 0, 0, records.len() as u64, 1, lk, lv)),
        entries: &records,
    });
    img.block_mut(PRE_ROOT).copy_from_slice(&pre_root);
    let pre_omap = omap_tree(PRE_OMAP_TREE, &[(PRE_ROOT_OID, PRE_ROOT)]);
    img.block_mut(PRE_OMAP_TREE).copy_from_slice(&pre_omap);
    img.block_mut(PRE_OMAP)
        .copy_from_slice(&omap(PRE_OMAP, PRE_OMAP_TREE, 0));
    // Its extent-reference tree: the root hash file's one block.
    let refs = [phys_extent(PRE_DATA, 1, 17, 1)];
    let (lk, lv) = longest(&refs);
    let extref = node(&NodeSpec {
        header: Some(NodeHeader {
            oid: PRE_EXTREF,
            kind: OBJ_PHYSICAL | OBJECT_TYPE_BTREE,
            subtype: object::OBJECT_TYPE_BLOCKREFTREE,
        }),
        flags: BTNODE_ROOT | BTNODE_LEAF,
        level: 0,
        fixed: false,
        info: Some((BTREE_PHYSICAL, 0, 0, 1, 1, lk, lv)),
        entries: &refs,
    });
    img.block_mut(PRE_EXTREF).copy_from_slice(&extref);
    let pre_sb = volume_sb(
        PRE_OID,
        1,
        "Preboot",
        volume::APFS_VOL_ROLE_PREBOOT,
        PRE_OMAP,
        PRE_ROOT_OID,
        PRE_EXTREF,
        None,
    );
    img.block_mut(PRE_SB).copy_from_slice(&pre_sb);

    // The container's object map: the two volumes.
    let nx_tree = omap_tree(NX_OMAP_TREE, &[(SYS_OID, SYS_SB), (PRE_OID, PRE_SB)]);
    img.block_mut(NX_OMAP_TREE).copy_from_slice(&nx_tree);
    img.block_mut(NX_OMAP).copy_from_slice(&omap(
        NX_OMAP,
        NX_OMAP_TREE,
        super::container::OMAP_MANUALLY_MANAGED,
    ));

    // The checkpoint: its ephemeral objects, its mapping block, its
    // superblock, and block zero.
    let plan = super::write::spaceman::Plan::new(BS as u32, BLOCK_COUNT, IP_BM_BASE)
        .expect("the made-up container's space manager");
    let mut used = super::spaceman::Blocks::new();
    used.add(0, 17);
    for block in [NX_OMAP, NX_OMAP_TREE] {
        used.add(block, 1);
    }
    used.add(SYS_SB, SYS_DATA - SYS_SB + 1);
    used.add(PRE_SB, PRE_EXTREF - PRE_SB + 1);
    let sm = super::write::spaceman::write(
        &plan,
        &mut used,
        &super::write::spaceman::Objects {
            spaceman: SPACEMAN_OID,
            ip_free_queue: IP_FQ_OID,
            main_free_queue: MAIN_FQ_OID,
            xid: XID,
        },
    )
    .expect("the made-up container's space manager");
    for (addr, bytes) in sm.blocks {
        img.block_mut(addr).copy_from_slice(&bytes);
    }
    img.block_mut(SPACEMAN_BLOCK).copy_from_slice(&sm.spaceman);
    img.block_mut(IP_FQ_BLOCK)
        .copy_from_slice(&sm.ip_free_queue);
    img.block_mut(MAIN_FQ_BLOCK)
        .copy_from_slice(&sm.main_free_queue);
    img.block_mut(REAPER_BLOCK)
        .copy_from_slice(&super::write::spaceman::reaper(BS as u32, REAPER_OID, XID));
    img.edit(MAP_BLOCK, |b| {
        header(
            b,
            MAP_BLOCK,
            XID,
            OBJ_PHYSICAL | OBJECT_TYPE_CHECKPOINT_MAP,
            0,
        );
        put32(b, 32, super::container::CHECKPOINT_MAP_LAST);
        put32(b, 36, 4);
        let fq = super::spaceman::OBJECT_TYPE_SPACEMAN_FREE_QUEUE;
        for (i, (kind, subtype, oid, paddr)) in [
            (OBJECT_TYPE_SPACEMAN, 0, SPACEMAN_OID, SPACEMAN_BLOCK),
            (OBJECT_TYPE_NX_REAPER, 0, REAPER_OID, REAPER_BLOCK),
            (OBJECT_TYPE_BTREE, fq, IP_FQ_OID, IP_FQ_BLOCK),
            (OBJECT_TYPE_BTREE, fq, MAIN_FQ_OID, MAIN_FQ_BLOCK),
        ]
        .into_iter()
        .enumerate()
        {
            let at = 40 + 40 * i;
            put32(b, at, OBJ_EPHEMERAL | kind);
            put32(b, at + 4, subtype);
            put32(b, at + 8, BS as u32);
            put64(b, at + 24, oid);
            put64(b, at + 32, paddr);
        }
    });
    let sb = superblock();
    img.block_mut(SB_BLOCK).copy_from_slice(&sb);
    img.block_mut(0).copy_from_slice(&sb);
    img
}

/// The container superblock of the made-up container.
pub fn superblock() -> Vec<u8> {
    let mut b = vec![0u8; BS];
    header(
        &mut b,
        object::OID_NX_SUPERBLOCK,
        XID,
        OBJ_EPHEMERAL | OBJECT_TYPE_NX_SUPERBLOCK,
        0,
    );
    put32(&mut b, 32, super::container::NX_MAGIC);
    put32(&mut b, 36, BS as u32);
    put64(&mut b, 40, BLOCK_COUNT);
    put64(&mut b, 64, super::container::NX_INCOMPAT_VERSION2);
    b[72..88].copy_from_slice(b"made-up-by-test!");
    put64(&mut b, 88, NEXT_OID);
    put64(&mut b, 96, NEXT_XID);
    put32(&mut b, 104, 8);
    put32(&mut b, 108, 8);
    put64(&mut b, 112, DESC_BASE);
    put64(&mut b, 120, DATA_BASE);
    put32(&mut b, 128, 2); // desc next
    put32(&mut b, 132, 4); // data next
    put32(&mut b, 136, 0); // desc index
    put32(&mut b, 140, 2); // desc len
    put32(&mut b, 144, 0); // data index
    put32(&mut b, 148, 4); // data len
    put64(&mut b, 152, SPACEMAN_OID);
    put64(&mut b, 160, NX_OMAP);
    put64(&mut b, 168, REAPER_OID);
    put32(&mut b, 180, 2);
    put64(&mut b, 184, SYS_OID);
    put64(&mut b, 192, PRE_OID);
    put64(&mut b, 1312, (8 << 32) | (4 << 16) | 1);
    object::seal_checksum(&mut b);
    b
}

/// Write the superblock again in both places after an edit of it.
pub fn edit_superblock(img: &mut Sparse, f: impl Fn(&mut [u8])) {
    img.edit(SB_BLOCK, &f);
    img.edit(0, &f);
}
