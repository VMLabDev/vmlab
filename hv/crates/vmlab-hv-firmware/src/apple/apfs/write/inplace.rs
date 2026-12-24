//! The sealed system volume in place (AW7's writer part; card MC12c-w4).
//!
//! The reader walks the user's container to find every block of its system
//! volume ([`find`]); the writer puts those blocks at the same block
//! addresses in the new container, byte for byte, and builds its own space
//! manager and object map around them ([`compose`]). Nothing of the kept
//! volume is changed: not its superblock, not its object map, not a node of
//! its trees, not its file data. Whether the seal depends on where the
//! blocks of a volume lie is MU19 of the design, and this plan does not
//! depend on the answer. What the seal itself asks (the integrity tree of
//! a sealed volume, pages 150 to 158) the writer neither reads nor writes:
//! it copies the blocks.
//!
//! What the new container does around them:
//!
//! - **The blocks.** Every block the checker counts as the volume's
//!   ([`check::volume_blocks`], S8 and O35): its superblock, its object map
//!   and every block its entries name that is not deleted (each version of
//!   a node, its integrity metadata), its physical trees, its file data
//!   from the file-system tree and the file extent tree, its snapshots. A
//!   volume of which the walk does not reach every block, or which breaks a
//!   rule of the checker, is refused: the copy would be partial or refused.
//! - **The places.** Block zero is the copy of the superblock ([`super`]);
//!   a kept block there is refused by name, [`IN_PLACE`]. The two checkpoint
//!   areas follow it, then the ring of the internal pool's bitmaps with the
//!   internal pool, each past the kept blocks that lie there ([`place`]). A
//!   caller's file extent over a kept block is refused by the same name.
//! - **The space manager** marks every kept block in use, as it marks a
//!   caller's file extents.
//! - **The container's object map** names the kept volume by its own
//!   identifier at its own block, at the transaction of the source's entry,
//!   and the volume keeps its index in `nx_fs_oid`, which its superblock
//!   names (`apfs_fs_index`, page 53).
//! - **Identifiers and transactions.** The writer's identifiers start at
//!   the source's `nx_next_oid`, so that none is the kept volume's. The
//!   checkpoint is of the source checkpoint's transaction, since the reader
//!   looks up a volume's virtual objects as of the checkpoint's (page 44);
//!   the writer's other objects stay at [`super::XID`] (O52).
//! - **The volume group.** A data volume joins the kept volume's group
//!   only by the group the kept superblock names; with none, it is in no
//!   group (O53).
//!
//! [`Composed`] is the result: the writer's blocks and the kept blocks of
//! the source, read as one container and written to a file without holding
//! the kept blocks in memory.

use super::super::Source;
use super::super::check::{self, Rule, fail, rules};
use super::super::container::Container;
use super::super::spaceman::Blocks;
use super::super::volume::Volume;
use super::spaceman::Plan;
use super::{ContainerSpec, Image, write_around};

/// The writer's refusal of a kept block that one of its own structures
/// would take. It is not a rule of the reference, which says nothing of a
/// volume kept in place: the name only marks the refusal.
pub const IN_PLACE: Rule = Rule {
    name: "in-place",
    page: 0,
    text: "a block of the volume kept in place lies inside the new container and outside block zero, the space manager's ring and internal pool and every caller's file extent",
};

/// A volume of a source container, as the writer keeps it in place.
#[derive(Clone, Debug)]
pub struct InPlace {
    /// `apfs_volname`, for the messages.
    pub name: String,
    /// Its index in `nx_fs_oid`, which `apfs_fs_index` names.
    pub index: usize,
    /// Its virtual identifier, and the block of its superblock.
    pub oid: u64,
    pub addr: u64,
    /// The transaction of the source container's object map entry.
    pub omap_xid: u64,
    /// `apfs_role` and `apfs_volume_group_id`, `None` for a zero group.
    pub role: u16,
    pub group: Option<[u8; 16]>,
    pub block_size: u32,
    /// The source checkpoint's transaction and `nx_next_oid`.
    pub xid: u64,
    pub next_oid: u64,
    /// Every block of the volume.
    pub blocks: Blocks,
}

/// Find every block of `v`, a volume of `c` (AW7's reader).
pub fn find(c: &Container<'_>, v: &Volume) -> Result<InPlace, String> {
    let name = &v.sb.volname;
    let walk = check::volume_blocks(c, v);
    if let Some(p) = walk.partial.first() {
        return Err(fail(
            &IN_PLACE,
            format!("volume {name}: the reader does not reach every block of it: {p}"),
        ));
    }
    if let Some(bad) = walk.report.violations.first() {
        return Err(fail(
            &IN_PLACE,
            format!(
                "volume {name} breaks {} of the checker and is not copied: {}",
                bad.rule, bad.detail
            ),
        ));
    }
    let nx_omap = c.omap(c.sb.omap_oid)?;
    let entry = c
        .omap_lookup(&nx_omap, v.oid, c.sb.header.xid)?
        .ok_or_else(|| format!("volume {name} is not in the container's object map"))?;
    Ok(InPlace {
        name: name.clone(),
        index: v.index,
        oid: v.oid,
        addr: v.addr,
        omap_xid: entry.xid,
        role: v.sb.role,
        group: (v.sb.volume_group_id != [0; 16]).then_some(v.sb.volume_group_id),
        block_size: c.block_size,
        xid: c.sb.header.xid,
        next_oid: c.sb.next_oid,
        blocks: walk.used,
    })
}

/// The first kept block in `count` blocks from `first`.
fn overlap(kept: &mut Blocks, first: u64, count: u64) -> Option<u64> {
    let end = first.saturating_add(count);
    let ranges = kept.ranges();
    let at = ranges.partition_point(|(s, n)| s + n <= first);
    ranges
        .get(at)
        .filter(|(s, _)| *s < end)
        .map(|(s, _)| (*s).max(first))
}

impl InPlace {
    /// The kept volume fits a container of `block_count` blocks of
    /// `block_size` that names `max_fs` volumes.
    pub(crate) fn fits(
        &self,
        block_size: u32,
        block_count: u64,
        max_fs: u32,
    ) -> Result<(), String> {
        if block_size != self.block_size {
            return Err(fail(
                &rules::BLOCK_SIZE,
                format!(
                    "volume {} is of blocks of {} bytes, the new container of {block_size}",
                    self.name, self.block_size
                ),
            ));
        }
        if self.index >= max_fs as usize {
            return Err(fail(
                &rules::NX_MAX_FILE_SYSTEMS,
                format!(
                    "volume {} is volume {} of its container, and the new container names {max_fs}",
                    self.name, self.index
                ),
            ));
        }
        let mut blocks = self.blocks.clone();
        if let Some(&(s, n)) = blocks.ranges().last()
            && s + n > block_count
        {
            return Err(fail(
                &IN_PLACE,
                format!(
                    "block {} of volume {} lies past the new container's {block_count} blocks",
                    s + n - 1,
                    self.name
                ),
            ));
        }
        Ok(())
    }

    /// No kept block is block zero, the copy of the container superblock.
    pub(crate) fn outside_zero(&self) -> Result<(), String> {
        match overlap(&mut self.blocks.clone(), 0, 1) {
            None => Ok(()),
            Some(b) => Err(fail(
                &IN_PLACE,
                format!(
                    "block {b} of volume {} lies in the new container's block zero, the copy of the container superblock",
                    self.name
                ),
            )),
        }
    }

    /// No kept block is in the `count` blocks from `first` that a file
    /// extent of the volume `volume` names.
    pub(crate) fn outside_extent(
        &self,
        kept: &mut Blocks,
        volume: &str,
        first: u64,
        count: u64,
    ) -> Result<(), String> {
        match overlap(kept, first, count) {
            None => Ok(()),
            Some(b) => Err(fail(
                &IN_PLACE,
                format!(
                    "block {b} of volume {} lies in a file extent of volume {volume}, {count} blocks at block {first}",
                    self.name
                ),
            )),
        }
    }
}

/// The space manager's ring and internal pool from `start`, or past the
/// kept blocks that they would lie on.
pub(crate) fn place_plan(
    block_size: u32,
    block_count: u64,
    mut start: u64,
    kept: &mut Blocks,
) -> Result<Plan, String> {
    loop {
        let plan = Plan::new(block_size, block_count, start)?;
        let Some(b) = overlap(kept, plan.ip_bm_base, plan.end() - plan.ip_bm_base) else {
            return Ok(plan);
        };
        start = range_end(kept, b);
    }
}

/// The first block after the range of `kept` that holds block `b`.
fn range_end(kept: &mut Blocks, b: u64) -> u64 {
    let ranges = kept.ranges();
    let at = ranges.partition_point(|(s, n)| s + n <= b);
    ranges[at].0 + ranges[at].1
}

/// The first place from `start` on where `count` blocks lie past every
/// kept block. The caller checks the container's end ([`Plan::new`]).
pub(crate) fn place(kept: &mut Blocks, mut start: u64, count: u64) -> u64 {
    while let Some(b) = overlap(kept, start, count) {
        start = range_end(kept, b);
    }
    start
}

/// A container the writer composed around a kept volume: its own blocks,
/// and the kept blocks read from the source.
pub struct Composed<'s> {
    pub image: Image,
    pub source: &'s dyn Source,
    /// The kept blocks: (first block, count), sorted.
    pub kept: Vec<(u64, u64)>,
    pub block_size: u32,
    /// File data made when it is read ([`Made`]), none for a container
    /// that only keeps. No two share a block.
    pub made: Vec<Box<dyn Made + 's>>,
}

/// File data the composer makes when it is read, and holds nowhere: the
/// plain data of the compressed files of a volume made again
/// ([`super::reseal`], card MC12d).
pub trait Made {
    /// The blocks of each piece: (first block, count), sorted, apart.
    fn ranges(&self) -> &[(u64, u64)];
    /// The bytes of piece `index`, no more than its blocks hold; the rest
    /// of its last block is zeros.
    fn bytes(&self, index: usize) -> Result<std::rc::Rc<Vec<u8>>, String>;
}

/// Write the container of `spec` around the volume `kept` of the
/// container in `source`.
pub fn compose<'s>(
    spec: &ContainerSpec,
    source: &'s dyn Source,
    kept: &InPlace,
) -> Result<Composed<'s>, String> {
    let image = write_around(spec, Some(kept))?;
    let mut blocks = kept.blocks.clone();
    let kept_ranges = blocks.ranges().to_vec();
    let bs = u64::from(spec.block_size);
    // The writer gives no kept block out, so no piece of its own lies on
    // one; this holds that it stays so.
    for (&at, bytes) in &image.pieces {
        let first = at / bs;
        let count = (bytes.len() as u64).div_ceil(bs);
        if let Some(b) = overlap(&mut blocks, first, count) {
            return Err(fail(
                &IN_PLACE,
                format!(
                    "the writer put an object on block {b} of volume {}",
                    kept.name
                ),
            ));
        }
    }
    Ok(Composed {
        image,
        source,
        kept: kept_ranges,
        block_size: spec.block_size,
        made: Vec::new(),
    })
}

impl Composed<'_> {
    /// Write the container into `file`, the kept blocks copied from the
    /// source a run at a time.
    pub fn write_to(&self, file: &std::fs::File) -> Result<(), String> {
        self.image.write_to(file)?;
        self.write_kept(file, 0)?;
        self.write_made(file, 0)
    }

    /// Write the container into `file` from `base` bytes in, as a
    /// partition of a disk ([`super::disk`]); the file is not resized.
    pub fn write_at(&self, file: &std::fs::File, base: u64) -> Result<(), String> {
        self.image.write_pieces(file, base)?;
        self.write_kept(file, base)?;
        self.write_made(file, base)
    }

    /// Write the made pieces into `file`, `base` bytes in, each made once.
    fn write_made(&self, file: &std::fs::File, base: u64) -> Result<(), String> {
        use std::os::unix::fs::FileExt;
        let bs = u64::from(self.block_size);
        for made in &self.made {
            for (i, &(first, _)) in made.ranges().iter().enumerate() {
                let data = made.bytes(i)?;
                file.write_all_at(&data, base + first * bs).map_err(|e| {
                    format!("writing {} made bytes at block {first}: {e}", data.len())
                })?;
            }
        }
        Ok(())
    }

    /// Copy the kept blocks from the source into `file`, `base` bytes in.
    fn write_kept(&self, file: &std::fs::File, base: u64) -> Result<(), String> {
        use std::os::unix::fs::FileExt;
        let bs = u64::from(self.block_size);
        let run = (8u64 << 20) / bs;
        let mut buf = Vec::new();
        for &(first, count) in &self.kept {
            let mut b = first;
            while b < first + count {
                let n = run.min(first + count - b);
                buf.resize((n * bs) as usize, 0);
                self.source.read_at(b * bs, &mut buf)?;
                file.write_all_at(&buf, base + b * bs)
                    .map_err(|e| format!("writing {n} kept blocks at block {b}: {e}"))?;
                b += n;
            }
        }
        Ok(())
    }
}

impl Source for Composed<'_> {
    fn size(&self) -> u64 {
        self.image.size
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
        self.image.read_at(offset, buf)?;
        let bs = u64::from(self.block_size);
        let end = offset + buf.len() as u64;
        let at = self.kept.partition_point(|(s, n)| (s + n) * bs <= offset);
        for &(s, n) in &self.kept[at..] {
            let (from, to) = (s * bs, (s + n) * bs);
            if from >= end {
                break;
            }
            let (a, b) = (from.max(offset), to.min(end));
            self.source
                .read_at(a, &mut buf[(a - offset) as usize..(b - offset) as usize])?;
        }
        for made in &self.made {
            let ranges = made.ranges();
            let at = ranges.partition_point(|(s, n)| (s + n) * bs <= offset);
            for (i, &(s, n)) in ranges.iter().enumerate().skip(at) {
                let (from, to) = (s * bs, (s + n) * bs);
                if from >= end {
                    break;
                }
                let data = made.bytes(i)?;
                let (a, b) = (from.max(offset), to.min(end));
                let dst = &mut buf[(a - offset) as usize..(b - offset) as usize];
                dst.fill(0);
                let lo = (a - from) as usize;
                if lo < data.len() {
                    let hi = ((b - from) as usize).min(data.len());
                    dst[..hi - lo].copy_from_slice(&data[lo..hi]);
                }
            }
        }
        Ok(())
    }
}
