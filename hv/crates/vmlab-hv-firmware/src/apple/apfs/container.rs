//! The container: its superblock, the newest valid checkpoint and its
//! ephemeral objects, the object maps, and the reads of physical, virtual
//! and ephemeral objects (the reference, pages 26 to 50).
//!
//! The mount steps of page 26: block zero gives the checkpoint descriptor
//! area; the superblock in that area with the largest transaction
//! identifier that is not malformed, with its checkpoint-mapping blocks, is
//! the newest valid checkpoint; a checkpoint whose mapping blocks or
//! ephemeral objects are malformed is passed over for the next older one.

use std::cmp::Ordering;

use super::btree::{self, Loader};
use super::check::{fail, rules};
use super::object::{
    self, Header, OBJ_EPHEMERAL, OBJECT_TYPE_CHECKPOINT_MAP, OBJECT_TYPE_NX_SUPERBLOCK,
    OBJECT_TYPE_OMAP, Storage,
};
use super::{Source, u32_at, u64_at};

/// `NX_MAGIC`, the characters `NXSB` (page 35).
pub const NX_MAGIC: u32 = u32::from_le_bytes(*b"NXSB");
pub const NX_MAX_FILE_SYSTEMS: usize = 100;
pub const NX_MINIMUM_BLOCK_SIZE: u32 = 4096;
pub const NX_MAXIMUM_BLOCK_SIZE: u32 = 65536;
pub const NX_MINIMUM_CONTAINER_SIZE: u64 = 1 << 20;

pub const NX_INCOMPAT_VERSION1: u64 = 0x1;
pub const NX_INCOMPAT_VERSION2: u64 = 0x2;
pub const NX_INCOMPAT_FUSION: u64 = 0x100;
pub const NX_SUPPORTED_INCOMPAT_MASK: u64 = NX_INCOMPAT_VERSION2 | NX_INCOMPAT_FUSION;
pub const NX_CRYPTO_SW: u64 = 0x4;
/// Where `nx_flags` is in the container superblock (page 27).
pub const NX_FLAGS_AT: usize = 1264;

/// `CHECKPOINT_MAP_LAST` (page 42).
pub const CHECKPOINT_MAP_LAST: u32 = 1;
/// The size of `checkpoint_mapping_t` and where the array starts in its
/// block (pages 40 and 41).
pub const MAPPING_LEN: usize = 40;
pub const MAPPINGS_AT: usize = 40;

pub const OMAP_MANUALLY_MANAGED: u32 = 0x1;
pub const OMAP_VALID_FLAGS: u32 = 0x1f;
pub const OMAP_VAL_DELETED: u32 = 0x1;
pub const OMAP_VAL_NOHEADER: u32 = 0x8;
pub const OMAP_VAL_DEFINED: u32 = 0x1f;

/// The largest object the reader reads in one piece: a limit of the
/// reader, not a rule of the reference.
pub const MAX_OBJECT: u64 = 1 << 24;

/// `nx_superblock_t` (pages 27 and 28), the fields at their offsets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Superblock {
    pub header: Header,
    pub magic: u32,
    pub block_size: u32,
    pub block_count: u64,
    pub features: u64,
    pub readonly_compatible_features: u64,
    pub incompatible_features: u64,
    pub uuid: [u8; 16],
    pub next_oid: u64,
    pub next_xid: u64,
    pub xp_desc_blocks: u32,
    pub xp_data_blocks: u32,
    pub xp_desc_base: u64,
    pub xp_data_base: u64,
    pub xp_desc_next: u32,
    pub xp_data_next: u32,
    pub xp_desc_index: u32,
    pub xp_desc_len: u32,
    pub xp_data_index: u32,
    pub xp_data_len: u32,
    pub spaceman_oid: u64,
    pub omap_oid: u64,
    pub reaper_oid: u64,
    pub test_type: u32,
    pub max_file_systems: u32,
    pub fs_oid: Vec<u64>,
    pub flags: u64,
    pub efi_jumpstart: u64,
    pub ephemeral_info: [u64; 4],
    pub test_oid: u64,
}

/// The size of `nx_superblock_t` up to its last field.
pub const SUPERBLOCK_LEN: usize = 1408;

impl Superblock {
    pub fn read(block: &[u8]) -> Result<Superblock, String> {
        if block.len() < SUPERBLOCK_LEN {
            return Err("a block too short for a container superblock".into());
        }
        let mut uuid = [0; 16];
        uuid.copy_from_slice(&block[72..88]);
        Ok(Superblock {
            header: Header::read(block)?,
            magic: u32_at(block, 32),
            block_size: u32_at(block, 36),
            block_count: u64_at(block, 40),
            features: u64_at(block, 48),
            readonly_compatible_features: u64_at(block, 56),
            incompatible_features: u64_at(block, 64),
            uuid,
            next_oid: u64_at(block, 88),
            next_xid: u64_at(block, 96),
            xp_desc_blocks: u32_at(block, 104),
            xp_data_blocks: u32_at(block, 108),
            xp_desc_base: u64_at(block, 112),
            xp_data_base: u64_at(block, 120),
            xp_desc_next: u32_at(block, 128),
            xp_data_next: u32_at(block, 132),
            xp_desc_index: u32_at(block, 136),
            xp_desc_len: u32_at(block, 140),
            xp_data_index: u32_at(block, 144),
            xp_data_len: u32_at(block, 148),
            spaceman_oid: u64_at(block, 152),
            omap_oid: u64_at(block, 160),
            reaper_oid: u64_at(block, 168),
            test_type: u32_at(block, 176),
            max_file_systems: u32_at(block, 180),
            fs_oid: (0..NX_MAX_FILE_SYSTEMS)
                .map(|i| u64_at(block, 184 + 8 * i))
                .collect(),
            flags: u64_at(block, NX_FLAGS_AT),
            efi_jumpstart: u64_at(block, 1272),
            ephemeral_info: [
                u64_at(block, 1312),
                u64_at(block, 1320),
                u64_at(block, 1328),
                u64_at(block, 1336),
            ],
            test_oid: u64_at(block, 1344),
        })
    }

    /// The count of blocks of the descriptor area, without its flag bit
    /// (page 30).
    pub fn desc_count(&self) -> u32 {
        self.xp_desc_blocks & 0x7fff_ffff
    }

    pub fn data_count(&self) -> u32 {
        self.xp_data_blocks & 0x7fff_ffff
    }

    /// A valid magic and checksum: what page 26 asks of a candidate.
    fn well_formed(&self, block: &[u8]) -> bool {
        self.magic == NX_MAGIC && object::checksum_ok(block)
    }
}

/// `checkpoint_mapping_t` (page 40).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mapping {
    pub type_and_flags: u32,
    pub subtype: u32,
    pub size: u32,
    pub pad: u32,
    pub fs_oid: u64,
    pub oid: u64,
    pub paddr: u64,
}

/// One checkpoint-mapping block of the checkpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MapBlock {
    pub addr: u64,
    pub header: Header,
    pub flags: u32,
    pub mappings: Vec<Mapping>,
}

/// `omap_phys_t` (page 44).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Omap {
    pub addr: u64,
    pub header: Header,
    pub flags: u32,
    pub snap_count: u32,
    pub tree_type: u32,
    pub snapshot_tree_type: u32,
    pub tree_oid: u64,
    pub snapshot_tree_oid: u64,
    pub most_recent_snap: u64,
}

/// `omap_val_t` with the transaction of its key (page 46).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OmapVal {
    pub xid: u64,
    pub flags: u32,
    pub size: u32,
    pub paddr: u64,
}

/// A container opened at its newest valid checkpoint.
pub struct Container<'s> {
    src: &'s dyn Source,
    pub block_size: u32,
    /// Block zero's copy of the superblock.
    pub zero: Superblock,
    /// The checkpoint's superblock, its index in the descriptor area.
    pub sb: Superblock,
    pub sb_index: u32,
    pub maps: Vec<MapBlock>,
    /// Newer checkpoints that were malformed, and why (page 26).
    pub passed_over: Vec<String>,
}

impl<'s> Container<'s> {
    /// Open the container at its newest valid checkpoint (page 26).
    pub fn open(src: &'s dyn Source) -> Result<Container<'s>, String> {
        let mut first = vec![0; NX_MINIMUM_BLOCK_SIZE as usize];
        src.read_at(0, &mut first)?;
        let block_size = u32_at(&first, 36);
        if !(NX_MINIMUM_BLOCK_SIZE..=NX_MAXIMUM_BLOCK_SIZE).contains(&block_size) {
            return Err(fail(
                &rules::BLOCK_SIZE,
                format!("block zero names a block size of {block_size}"),
            ));
        }
        let mut block = vec![0; block_size as usize];
        src.read_at(0, &mut block)?;
        let zero = Superblock::read(&block)?;
        if zero.magic != NX_MAGIC {
            return Err(fail(
                &rules::NX_MAGIC,
                "block zero is not a container superblock",
            ));
        }
        if !object::checksum_ok(&block) {
            return Err(fail(&rules::BLOCK_ZERO, "block zero's checksum is wrong"));
        }
        let mut container = Container {
            src,
            block_size,
            sb: zero.clone(),
            zero,
            sb_index: 0,
            maps: Vec::new(),
            passed_over: Vec::new(),
        };
        let zero = container.zero.clone();
        if zero.xp_desc_blocks & 0x8000_0000 != 0 || zero.xp_data_blocks & 0x8000_0000 != 0 {
            return Err(
                "the checkpoint areas are not contiguous: the reader reads contiguous areas only"
                    .into(),
            );
        }
        let count = zero.desc_count();
        let blocks_in_source = src.size() / u64::from(block_size);
        if count == 0
            || zero
                .xp_desc_base
                .checked_add(u64::from(count))
                .is_none_or(|end| end > blocks_in_source.min(zero.block_count))
        {
            return Err(fail(
                &rules::CHECKPOINT_AREA,
                format!(
                    "the descriptor area of {count} blocks at {} is not inside the container",
                    zero.xp_desc_base
                ),
            ));
        }
        let mut candidates = Vec::new();
        for i in 0..count {
            let addr = zero.xp_desc_base + u64::from(i);
            let bytes = container.block(addr)?;
            let Ok(header) = Header::read(&bytes) else {
                continue;
            };
            if header.kind() != OBJECT_TYPE_NX_SUPERBLOCK {
                continue;
            }
            let sb = Superblock::read(&bytes)?;
            if sb.well_formed(&bytes) {
                candidates.push((sb.header.xid, i, sb));
            }
        }
        candidates.sort_by_key(|a| std::cmp::Reverse(a.0));
        let mut first_error = None;
        for (_, index, sb) in candidates {
            match container.load_checkpoint(&sb, index) {
                Ok(maps) => {
                    container.sb = sb;
                    container.sb_index = index;
                    container.maps = maps;
                    return Ok(container);
                }
                Err(e) => {
                    container.passed_over.push(format!(
                        "the checkpoint of transaction {}: {e}",
                        sb.header.xid
                    ));
                    first_error.get_or_insert(e);
                }
            }
        }
        Err(first_error.unwrap_or_else(|| {
            fail(
                &rules::CHECKPOINT_MAP,
                "the descriptor area holds no well-formed container superblock",
            )
        }))
    }

    /// The source's size in blocks.
    pub fn source_blocks(&self) -> u64 {
        self.src.size() / u64::from(self.block_size)
    }

    /// The blocks of the container that the reader may read: the smaller
    /// of the superblock's count and the source.
    pub fn readable_blocks(&self) -> u64 {
        self.source_blocks().min(self.sb.block_count)
    }

    /// One block.
    pub fn block(&self, addr: u64) -> Result<Vec<u8>, String> {
        self.bytes(addr, u64::from(self.block_size))
    }

    /// `len` bytes from block `addr`.
    pub fn bytes(&self, addr: u64, len: u64) -> Result<Vec<u8>, String> {
        if len > MAX_OBJECT {
            return Err(format!(
                "an object of {len} bytes is larger than the reader reads"
            ));
        }
        let offset = addr
            .checked_mul(u64::from(self.block_size))
            .ok_or_else(|| format!("block {addr} is past any container"))?;
        let mut buf = vec![0; len as usize];
        self.src.read_at(offset, &mut buf)?;
        Ok(buf)
    }

    fn load_checkpoint(&self, sb: &Superblock, sb_index: u32) -> Result<Vec<MapBlock>, String> {
        let count = self.zero.desc_count();
        if sb.xp_desc_len == 0
            || sb.xp_desc_len > count
            || sb.xp_desc_index >= count
            || sb.xp_desc_next >= count
        {
            return Err(fail(
                &rules::CHECKPOINT_INDICES,
                format!(
                    "the descriptor index {}, length {} and next {} do not fit an area of {count} blocks",
                    sb.xp_desc_index, sb.xp_desc_len, sb.xp_desc_next
                ),
            ));
        }
        let data_count = sb.data_count();
        if sb.xp_data_index >= data_count.max(1)
            || sb.xp_data_len > data_count
            || sb.xp_data_next >= data_count.max(1)
        {
            return Err(fail(
                &rules::CHECKPOINT_INDICES,
                format!(
                    "the data index {}, length {} and next {} do not fit an area of {data_count} blocks",
                    sb.xp_data_index, sb.xp_data_len, sb.xp_data_next
                ),
            ));
        }
        if sb
            .xp_data_base
            .checked_add(u64::from(data_count))
            .is_none_or(|end| end > self.zero.block_count)
        {
            return Err(fail(
                &rules::CHECKPOINT_AREA,
                format!(
                    "the data area of {data_count} blocks at {} is not inside the container",
                    sb.xp_data_base
                ),
            ));
        }
        let mut maps = Vec::new();
        let mut found_sb = false;
        for k in 0..sb.xp_desc_len {
            let index = (sb.xp_desc_index + k) % count;
            if index == sb_index {
                found_sb = true;
                continue;
            }
            let addr = self.zero.xp_desc_base + u64::from(index);
            let bytes = self.block(addr)?;
            let header = Header::read(&bytes)?;
            if header.kind() != OBJECT_TYPE_CHECKPOINT_MAP {
                return Err(fail(
                    &rules::CHECKPOINT_MAP,
                    format!(
                        "block {addr} of the checkpoint is of type {:#x}, not a checkpoint map",
                        header.kind()
                    ),
                ));
            }
            if !object::checksum_ok(&bytes) {
                return Err(fail(
                    &rules::OBJECT_CHECKSUM,
                    format!("the checkpoint map at block {addr}"),
                ));
            }
            let flags = u32_at(&bytes, 32);
            let n = u32_at(&bytes, 36) as usize;
            if n.checked_mul(MAPPING_LEN)
                .is_none_or(|len| MAPPINGS_AT + len > bytes.len())
            {
                return Err(fail(
                    &rules::CHECKPOINT_MAP,
                    format!(
                        "the checkpoint map at block {addr} counts {n} mappings, more than fit"
                    ),
                ));
            }
            let mappings = (0..n)
                .map(|i| {
                    let at = MAPPINGS_AT + i * MAPPING_LEN;
                    Mapping {
                        type_and_flags: u32_at(&bytes, at),
                        subtype: u32_at(&bytes, at + 4),
                        size: u32_at(&bytes, at + 8),
                        pad: u32_at(&bytes, at + 12),
                        fs_oid: u64_at(&bytes, at + 16),
                        oid: u64_at(&bytes, at + 24),
                        paddr: u64_at(&bytes, at + 32),
                    }
                })
                .collect();
            maps.push(MapBlock {
                addr,
                header,
                flags,
                mappings,
            });
        }
        if !found_sb {
            return Err(fail(
                &rules::CHECKPOINT_INDICES,
                format!(
                    "the superblock at index {sb_index} is outside its own checkpoint, indices {} to {}",
                    sb.xp_desc_index,
                    sb.xp_desc_index + sb.xp_desc_len - 1
                ),
            ));
        }
        let lasts: Vec<usize> = maps
            .iter()
            .enumerate()
            .filter(|(_, m)| m.flags & CHECKPOINT_MAP_LAST != 0)
            .map(|(i, _)| i)
            .collect();
        if maps.is_empty() || lasts != [maps.len() - 1] {
            return Err(fail(
                &rules::CHECKPOINT_MAP,
                "the CHECKPOINT_MAP_LAST flag is not on the last mapping block alone",
            ));
        }
        for map in &maps {
            for m in &map.mappings {
                self.check_mapping(sb, m)?;
            }
        }
        Ok(maps)
    }

    /// The ephemeral object of a mapping is in the data area of its
    /// checkpoint and is well formed (pages 26, 40 and 41).
    fn check_mapping(&self, sb: &Superblock, m: &Mapping) -> Result<(), String> {
        let bs = u64::from(self.block_size);
        if u64::from(m.size) > MAX_OBJECT {
            return Err(fail(
                &rules::CHECKPOINT_MAPPING,
                format!("ephemeral object {} of {} bytes", m.oid, m.size),
            ));
        }
        let blocks = u64::from(m.size).div_ceil(bs);
        let data_count = u64::from(sb.data_count());
        let rel = m.paddr.checked_sub(sb.xp_data_base);
        let in_area = rel.is_some_and(|rel| rel + blocks <= data_count) && m.size > 0;
        if !in_area {
            return Err(fail(
                &rules::CHECKPOINT_MAPPING,
                format!(
                    "ephemeral object {} of {} bytes at block {} is outside the data area",
                    m.oid, m.size, m.paddr
                ),
            ));
        }
        // Each block of the object is in this checkpoint's part of the
        // ring: from xp_data_index, xp_data_len blocks (page 31).
        let rel = rel.unwrap_or(0);
        let start = u64::from(sb.xp_data_index);
        for b in rel..rel + blocks {
            let from_start = (b + data_count - start) % data_count;
            if from_start >= u64::from(sb.xp_data_len) {
                return Err(fail(
                    &rules::CHECKPOINT_MAPPING,
                    format!(
                        "ephemeral object {} is at block {} of the data area, outside its checkpoint",
                        m.oid, b
                    ),
                ));
            }
        }
        let bytes = self.bytes(m.paddr, u64::from(m.size))?;
        let header = Header::read(&bytes)?;
        if header.oid != m.oid
            || header.type_and_flags != m.type_and_flags
            || header.subtype != m.subtype
        {
            return Err(fail(
                &rules::CHECKPOINT_MAPPING,
                format!(
                    "the object at block {} is {} of type {:#x}/{:#x}; its mapping names {} of type {:#x}/{:#x}",
                    m.paddr,
                    header.oid,
                    header.type_and_flags,
                    header.subtype,
                    m.oid,
                    m.type_and_flags,
                    m.subtype
                ),
            ));
        }
        if m.type_and_flags & object::OBJ_STORAGETYPE_MASK != OBJ_EPHEMERAL {
            return Err(fail(
                &rules::OBJECT_STORAGE,
                format!("checkpoint object {} is not marked ephemeral", m.oid),
            ));
        }
        if !object::checksum_ok(&bytes) {
            return Err(fail(
                &rules::OBJECT_CHECKSUM,
                format!("ephemeral object {} at block {}", m.oid, m.paddr),
            ));
        }
        Ok(())
    }

    /// Every mapping of the checkpoint.
    pub fn mappings(&self) -> impl Iterator<Item = &Mapping> {
        self.maps.iter().flat_map(|m| m.mappings.iter())
    }

    /// The ephemeral object `oid`: its address and bytes.
    pub fn ephemeral(&self, oid: u64) -> Result<(u64, Vec<u8>), String> {
        let m = self
            .mappings()
            .find(|m| m.oid == oid)
            .ok_or_else(|| format!("no ephemeral object {oid} in the checkpoint"))?;
        Ok((m.paddr, self.bytes(m.paddr, u64::from(m.size))?))
    }

    /// Read the object map at block `addr` (page 44).
    pub fn omap(&self, addr: u64) -> Result<Omap, String> {
        let bytes = self.block(addr)?;
        let header = Header::read(&bytes)?;
        if header.kind() != OBJECT_TYPE_OMAP {
            return Err(fail(
                &rules::OMAP_OBJECT,
                format!(
                    "the object at block {addr} is of type {:#x}, not an object map",
                    header.kind()
                ),
            ));
        }
        if !object::checksum_ok(&bytes) {
            return Err(fail(
                &rules::OBJECT_CHECKSUM,
                format!("the object map at block {addr}"),
            ));
        }
        Ok(Omap {
            addr,
            header,
            flags: u32_at(&bytes, 32),
            snap_count: u32_at(&bytes, 36),
            tree_type: u32_at(&bytes, 40),
            snapshot_tree_type: u32_at(&bytes, 44),
            tree_oid: u64_at(&bytes, 48),
            snapshot_tree_oid: u64_at(&bytes, 56),
            most_recent_snap: u64_at(&bytes, 64),
        })
    }

    /// A loader for the nodes of a tree whose child links are of
    /// `storage`, read `node_size` bytes at a time.
    pub fn loader<'a>(
        &'a self,
        storage: Storage,
        omap: Option<&'a Omap>,
        node_size: u64,
    ) -> Box<Loader<'a>> {
        self.loader_at(storage, omap, node_size, self.sb.header.xid)
    }

    /// [`Container::loader`] with virtual nodes looked up as of
    /// transaction `xid`: a snapshot's (page 44).
    pub fn loader_at<'a>(
        &'a self,
        storage: Storage,
        omap: Option<&'a Omap>,
        node_size: u64,
        xid: u64,
    ) -> Box<Loader<'a>> {
        Box::new(move |oid| match storage {
            Storage::Physical => Ok((oid, self.bytes(oid, node_size)?)),
            Storage::Ephemeral => self.ephemeral(oid),
            Storage::Virtual => {
                let omap = omap.ok_or("a virtual node with no object map to find it in")?;
                let val = self
                    .omap_lookup(omap, oid, xid)?
                    .ok_or_else(|| format!("virtual object {oid} is not in the object map"))?;
                Ok((val.paddr, self.bytes(val.paddr, node_size)?))
            }
        })
    }

    /// The root node of a tree: its address and bytes, read at
    /// `storage` and then again at the node size its information names.
    pub fn tree_root(
        &self,
        oid: u64,
        storage: Storage,
        omap: Option<&Omap>,
    ) -> Result<(u64, Vec<u8>), String> {
        self.tree_root_at(oid, storage, omap, self.sb.header.xid)
    }

    /// [`Container::tree_root`] as of transaction `xid`.
    pub fn tree_root_at(
        &self,
        oid: u64,
        storage: Storage,
        omap: Option<&Omap>,
        xid: u64,
    ) -> Result<(u64, Vec<u8>), String> {
        let bs = u64::from(self.block_size);
        let (addr, bytes) = self.loader_at(storage, omap, bs, xid)(oid)?;
        let node = btree::Node::parse(bytes.clone())?;
        let info = btree::root_info(&node)?;
        if u64::from(info.node_size) == bs || storage == Storage::Ephemeral {
            return Ok((addr, bytes));
        }
        if info.node_size == 0 || u64::from(info.node_size) > MAX_OBJECT {
            return Err(fail(
                &rules::BTREE_NODE_SIZE,
                format!("a tree's node size of {}", info.node_size),
            ));
        }
        Ok((addr, self.bytes(addr, u64::from(info.node_size))?))
    }

    /// The node size of the tree whose root is `root`.
    pub fn node_size(root: &[u8]) -> u64 {
        btree::Node::parse(root.to_vec())
            .ok()
            .and_then(|n| n.info)
            .map(|i| u64::from(i.node_size))
            .unwrap_or(root.len() as u64)
    }

    /// The mapping of virtual object `oid` as of transaction `xid`: the
    /// key with that identifier and the largest transaction not above
    /// `xid` (page 44).
    pub fn omap_lookup(&self, omap: &Omap, oid: u64, xid: u64) -> Result<Option<OmapVal>, String> {
        let storage = Storage::of(omap.tree_type).unwrap_or(Storage::Physical);
        if storage == Storage::Virtual {
            return Err(fail(
                &rules::OMAP_OBJECT,
                "an object map whose tree is virtual cannot be read",
            ));
        }
        let (root_addr, root) = self.tree_root(omap.tree_oid, storage, None)?;
        let load = self.loader(storage, None, Self::node_size(&root));
        let mut best: Option<OmapVal> = None;
        btree::range(
            root_addr,
            root,
            &*load,
            &|key| u64_at(key, 0).cmp(&oid),
            &mut |entry| {
                let kx = u64_at(&entry.key, 8);
                if kx <= xid
                    && let Some(v) = &entry.value
                    && best.is_none_or(|b| kx >= b.xid)
                {
                    best = Some(OmapVal {
                        xid: kx,
                        flags: u32_at(v, 0),
                        size: u32_at(v, 4),
                        paddr: u64_at(v, 8),
                    });
                }
                Ok(true)
            },
        )?;
        Ok(best.filter(|b| b.flags & OMAP_VAL_DELETED == 0))
    }

    /// The virtual object `oid` in `omap` at the checkpoint's transaction.
    pub fn virtual_object(&self, omap: &Omap, oid: u64) -> Result<(u64, Vec<u8>), String> {
        let val = self
            .omap_lookup(omap, oid, self.sb.header.xid)?
            .ok_or_else(|| format!("virtual object {oid} is not in the object map"))?;
        Ok((val.paddr, self.bytes(val.paddr, u64::from(val.size))?))
    }
}

/// The order of object map keys: identifier, then transaction (page 123).
pub fn omap_key_order(a: &[u8], b: &[u8]) -> Ordering {
    (u64_at(a, 0), u64_at(a, 8)).cmp(&(u64_at(b, 0), u64_at(b, 8)))
}
