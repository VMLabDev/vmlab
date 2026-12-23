//! The checker's part for the snapshots of a volume (AW8; card
//! MC12c-w3): the snapshot metadata tree, each snapshot's superblock and
//! extent-reference tree, the volume's count, and the snapshot tree of the
//! volume's object map. The reference gives these as layouts (pages 117
//! to 121); the rules are the facts N1 to N8 of
//! [`super::super::snapshot::FACTS`], read in apfsprogs and linux-apfs-rw
//! (MQ13), and each rule names its facts.

use std::collections::{BTreeMap, HashSet};

use super::super::btree;
use super::super::container::{Container, Omap};
use super::super::object::{
    self, OBJ_PHYSICAL, OBJECT_TYPE_BLOCKREFTREE, OBJECT_TYPE_BTREE, OBJECT_TYPE_OMAP_SNAPSHOT,
    OBJECT_TYPE_SNAPMETATREE, Storage,
};
use super::super::snapshot::{
    self as snap, NUM_SNAPSHOTS_AT, OMAP_SNAPSHOT_FLAGS, OMAP_SNAPSHOT_KEY_LEN, OMAP_SNAPSHOT_LEN,
    SNAP_META_EXT_OID_AT, SNAP_META_FLAGS, SnapMeta, SnapRecord,
};
use super::super::volume::{self, Volume};
use super::super::{u32_at, u64_at};
use super::{Checker, TreeSpec, rules};

/// The type a physical tree's place names (N7).
const PHYSICAL_TREE: u32 = OBJ_PHYSICAL | OBJECT_TYPE_BTREE;

fn xid_order(a: &[u8], b: &[u8]) -> std::cmp::Ordering {
    u64_at(a, 0).cmp(&u64_at(b, 0))
}

impl Checker<'_, '_> {
    /// The snapshot tree of an object map (page 47, N4): the transactions
    /// of its keys, or `None` when it could not be walked.
    pub(super) fn omap_snapshots(&mut self, what: &str, omap: &Omap) -> Option<Vec<u64>> {
        let c = self.c;
        let what = format!("{what}'s snapshot tree");
        if omap.snapshot_tree_type != PHYSICAL_TREE {
            self.refuse(
                &rules::OMAP_SNAPSHOT,
                format!(
                    "{what}: om_snapshot_tree_type {:#x}",
                    omap.snapshot_tree_type
                ),
            );
        }
        let root = match c.tree_root(omap.snapshot_tree_oid, Storage::Physical, None) {
            Ok(r) => r,
            Err(e) => {
                self.error(&e);
                return None;
            }
        };
        if let Some(info) = btree::Node::parse(root.1.clone()).ok().and_then(|n| n.info)
            && (info.key_size as usize != OMAP_SNAPSHOT_KEY_LEN
                || info.val_size as usize != OMAP_SNAPSHOT_LEN)
        {
            self.refuse(
                &rules::OMAP_SNAPSHOT,
                format!(
                    "{what}: keys of {} and values of {} bytes",
                    info.key_size, info.val_size
                ),
            );
        }
        let load = c.loader(Storage::Physical, None, Container::node_size(&root.1));
        let spec = TreeSpec {
            what: what.clone(),
            subtype: Some(OBJECT_TYPE_OMAP_SNAPSHOT),
            key_size: None,
            val_size: None,
            order: Some(xid_order),
            strict: true,
            hash: None,
            load: &*load,
        };
        let leaves = self.tree(&spec, root.0, root.1)?;
        let mut xids = Vec::new();
        for e in leaves {
            let x = u64_at(&e.key, 0);
            let v = e.value.unwrap_or_default();
            if e.key.len() != OMAP_SNAPSHOT_KEY_LEN
                || v.len() != OMAP_SNAPSHOT_LEN
                || x == 0
                || x > c.sb.header.xid
                || u32_at(&v, 0) & !OMAP_SNAPSHOT_FLAGS != 0
                || u32_at(&v, 4) != 0
                || u64_at(&v, 8) != 0
            {
                self.refuse(
                    &rules::OMAP_SNAPSHOT,
                    format!(
                        "{what}: a record of {} and {} bytes for transaction {x}, flags {:#x}, the checkpoint's transaction {}",
                        e.key.len(),
                        v.len(),
                        u32_at(&v, 0),
                        c.sb.header.xid
                    ),
                );
            }
            xids.push(x);
        }
        if xids.len() != omap.snap_count as usize
            || xids.last().copied().unwrap_or(0) != omap.most_recent_snap
        {
            self.refuse(
                &rules::OMAP_SNAPSHOT,
                format!(
                    "{what}: om_snap_count {} and om_most_recent_snap {}, the tree holds {} keys up to {}",
                    omap.snap_count,
                    omap.most_recent_snap,
                    xids.len(),
                    xids.last().copied().unwrap_or(0)
                ),
            );
        }
        Some(xids)
    }

    /// The snapshots of volume `v`: its snapshot metadata tree against the
    /// transactions of its object map's snapshot tree, `omap_xids`, when
    /// that could be read.
    pub(super) fn snapshots(&mut self, v: &Volume, what: &str, omap_xids: Option<&[u64]>) {
        let c = self.c;
        let sb = &v.sb;
        if sb.extentref_tree_oid != 0 && sb.extentref_tree_type != PHYSICAL_TREE {
            self.refuse(
                &rules::SNAP_META_TREE,
                format!(
                    "{what}: apfs_extentref_tree_type {:#x}",
                    sb.extentref_tree_type
                ),
            );
        }
        let bytes = c.block(v.addr).unwrap_or_default();
        let num_snapshots = u64_at(&bytes, NUM_SNAPSHOTS_AT);
        let meta_ext = u64_at(&bytes, SNAP_META_EXT_OID_AT);
        let records = if sb.snap_meta_tree_oid == 0 {
            Vec::new()
        } else {
            match self.snap_meta_tree(v, what) {
                Some(r) => r,
                None => return,
            }
        };

        // Each snapshot: one metadata record and one name record of the
        // same name naming it (N6).
        let mut metas: BTreeMap<u64, SnapMeta> = BTreeMap::new();
        let mut names: BTreeMap<u64, Vec<String>> = BTreeMap::new();
        for r in records {
            match r {
                SnapRecord::Meta(m) => {
                    if metas.contains_key(&m.xid) {
                        self.refuse(
                            &rules::SNAP_METADATA,
                            format!("{what}: two metadata records of snapshot {}", m.xid),
                        );
                    }
                    metas.insert(m.xid, m);
                }
                SnapRecord::Name { name, xid } => names.entry(xid).or_default().push(name),
            }
        }
        for (xid, n) in &names {
            let named = metas.get(xid).map(|m| m.name.as_str());
            if n.len() != 1 || named != Some(n[0].as_str()) {
                self.refuse(
                    &rules::SNAP_NAME,
                    format!(
                        "{what}: the names {n:?} name transaction {xid}, whose metadata record is named {named:?}"
                    ),
                );
            }
        }
        for (xid, m) in &metas {
            if !names.contains_key(xid) {
                self.refuse(
                    &rules::SNAP_NAME,
                    format!("{what}: snapshot {:?} ({xid}) has no name record", m.name),
                );
            }
        }
        if num_snapshots != metas.len() as u64 {
            self.refuse(
                &rules::SNAP_COUNT,
                format!(
                    "{what}: apfs_num_snapshots {num_snapshots}, {} metadata records",
                    metas.len()
                ),
            );
        }
        if metas.is_empty() && meta_ext != 0 {
            self.refuse(
                &rules::SNAP_COUNT,
                format!("{what}: apfs_snap_meta_ext_oid {meta_ext} and no snapshot"),
            );
        }
        if let Some(xids) = omap_xids {
            let in_omap: HashSet<u64> = xids.iter().copied().collect();
            for xid in metas.keys().filter(|x| !in_omap.contains(x)) {
                self.refuse(
                    &rules::OMAP_SNAPSHOT,
                    format!("{what}: snapshot {xid} is not in the object map's snapshot tree"),
                );
            }
            for xid in xids.iter().filter(|x| !metas.contains_key(x)) {
                self.refuse(
                    &rules::OMAP_SNAPSHOT,
                    format!("{what}: the object map's snapshot {xid} has no metadata record"),
                );
            }
        }
        let mut trees = HashSet::from([sb.extentref_tree_oid]);
        for m in metas.values() {
            self.snapshot(v, what, m, &mut trees);
        }
    }

    /// Walk the snapshot metadata tree; its records, or `None` when it
    /// could not be read.
    fn snap_meta_tree(&mut self, v: &Volume, what: &str) -> Option<Vec<SnapRecord>> {
        let c = self.c;
        let sb = &v.sb;
        if sb.snap_meta_tree_type != PHYSICAL_TREE {
            self.refuse(
                &rules::SNAP_META_TREE,
                format!(
                    "{what}: apfs_snap_meta_tree_type {:#x}",
                    sb.snap_meta_tree_type
                ),
            );
        }
        let storage = Storage::of(sb.snap_meta_tree_type).unwrap_or(Storage::Physical);
        let omap = (storage == Storage::Virtual).then_some(&v.omap);
        let (addr, bytes) = match c.tree_root(sb.snap_meta_tree_oid, storage, omap) {
            Ok(r) => r,
            Err(e) => {
                self.error(&e);
                return None;
            }
        };
        if btree::Node::parse(bytes.clone())
            .is_ok_and(|n| n.flags & btree::BTNODE_FIXED_KV_SIZE != 0)
        {
            self.refuse(
                &rules::SNAP_META_TREE,
                format!("{what}: a snapshot metadata tree of fixed-size keys"),
            );
        }
        let load = c.loader(storage, omap, Container::node_size(&bytes));
        let spec = TreeSpec {
            what: format!("{what}'s snapshot metadata tree"),
            subtype: Some(OBJECT_TYPE_SNAPMETATREE),
            key_size: None,
            val_size: None,
            order: Some(volume::fs_key_order(false)),
            strict: false,
            hash: None,
            load: &*load,
        };
        let leaves = self.tree(&spec, addr, bytes)?;
        let mut out = Vec::new();
        for e in leaves {
            match snap::record(&e.key, e.value.as_deref().unwrap_or(&[])) {
                Ok(r) => out.push(r),
                Err(err) => self.error(&err),
            }
        }
        Some(out)
    }

    /// One snapshot: its record's fields, its superblock and its
    /// extent-reference tree. `trees` holds the extent-reference trees
    /// seen so far.
    fn snapshot(&mut self, v: &Volume, what: &str, m: &SnapMeta, trees: &mut HashSet<u64>) {
        let c = self.c;
        let place = format!("{what}, snapshot {:?} ({})", m.name, m.xid);
        if m.xid == 0 || m.xid > c.sb.header.xid {
            self.refuse(
                &rules::SNAP_METADATA,
                format!(
                    "{place}: transaction {}, the checkpoint's {}",
                    m.xid, c.sb.header.xid
                ),
            );
        }
        if m.flags & !SNAP_META_FLAGS != 0 {
            self.refuse(
                &rules::SNAP_METADATA,
                format!("{place}: flags {:#x}", m.flags),
            );
        }
        // inum: not zero, given out by the volume, and no inode's (N2).
        let inode = v
            .records_of(c, m.inum, volume::APFS_TYPE_INODE)
            .is_ok_and(|r| !r.is_empty());
        if m.inum == 0 || m.inum >= v.sb.next_obj_id || inode {
            self.refuse(
                &rules::SNAP_METADATA,
                format!(
                    "{place}: inum {}, apfs_next_obj_id {}{}",
                    m.inum,
                    v.sb.next_obj_id,
                    if inode { ", an inode's number" } else { "" }
                ),
            );
        }

        // The superblock (N1).
        let addr = m.sblock_oid;
        let sb_what = format!("{place}'s superblock");
        match c.block(addr) {
            Ok(bytes) => {
                self.used.add(addr, 1);
                self.object(
                    &sb_what,
                    addr,
                    &bytes,
                    object::OBJECT_TYPE_FS,
                    Storage::Physical,
                );
                let s = volume::Superblock::read(&bytes).ok();
                let bad = s.as_ref().is_none_or(|s| {
                    s.magic != volume::APFS_MAGIC
                        || s.fs_index != v.sb.fs_index
                        || s.header.xid > m.xid
                        || s.omap_oid != 0
                        || s.extentref_tree_oid != 0
                        || s.snap_meta_tree_oid != 0
                });
                if bad {
                    self.refuse(
                        &rules::SNAP_SUPERBLOCK,
                        format!(
                            "{sb_what} at block {addr}: {:?}",
                            s.map(|s| (
                                s.magic,
                                s.fs_index,
                                s.header.xid,
                                s.omap_oid,
                                s.extentref_tree_oid,
                                s.snap_meta_tree_oid
                            ))
                        ),
                    );
                } else {
                    match v.at_snapshot(c, m).and_then(|at| at.fs_root(c)) {
                        Ok((root, _)) => self.unchanged_since(v, &place, root),
                        Err(e) => self.refuse(
                            &rules::SNAP_SUPERBLOCK,
                            format!("{sb_what}: its file-system tree: {e}"),
                        ),
                    }
                    // Its file extent tree, when it is not the volume's,
                    // which is judged already (O54).
                    if let Ok(at) = v.at_snapshot(c, m)
                        && at.sb.fext_tree_oid != 0
                        && at.sb.fext_tree_oid != v.sb.fext_tree_oid
                    {
                        self.fext(&at, &place);
                    }
                }
            }
            Err(e) => self.refuse(
                &rules::SNAP_SUPERBLOCK,
                format!("{sb_what} at block {addr}: {e}"),
            ),
        }

        // The extent-reference tree (N2, N3).
        if m.extentref_tree_type != PHYSICAL_TREE {
            self.refuse(
                &rules::SNAP_META_TREE,
                format!("{place}: extentref_tree_type {:#x}", m.extentref_tree_type),
            );
        }
        if m.extentref_tree_oid == 0 || !trees.insert(m.extentref_tree_oid) {
            self.refuse(
                &rules::SNAP_EXTENTREF,
                format!(
                    "{place}: the extent-reference tree {}, the volume's or another snapshot's, or none",
                    m.extentref_tree_oid
                ),
            );
            return;
        }
        match c.tree_root(m.extentref_tree_oid, Storage::Physical, None) {
            Ok((at, bytes)) => {
                let load = c.loader(Storage::Physical, None, Container::node_size(&bytes));
                let subtype = btree::Node::parse(bytes.clone())
                    .ok()
                    .and_then(|n| n.header)
                    .map(|h| h.subtype);
                if subtype != Some(OBJECT_TYPE_BLOCKREFTREE) {
                    self.refuse(
                        &rules::SNAP_EXTENTREF,
                        format!("{place}: an extent-reference tree of subtype {subtype:?}"),
                    );
                }
                let spec = TreeSpec {
                    what: format!("{place}'s extent-reference tree"),
                    subtype: Some(OBJECT_TYPE_BLOCKREFTREE),
                    key_size: None,
                    val_size: None,
                    order: None,
                    strict: false,
                    hash: None,
                    load: &*load,
                };
                self.tree(&spec, at, bytes);
            }
            Err(e) => self.refuse(
                &rules::SNAP_EXTENTREF,
                format!("{place}: the extent-reference tree: {e}"),
            ),
        }
    }

    /// A volume whose file-system tree is still the one of the snapshot at
    /// `root` got no file data since, so its own extent-reference tree names
    /// no new extent: a revert to the snapshot would free it (O51).
    fn unchanged_since(&mut self, v: &Volume, place: &str, root: u64) {
        let c = self.c;
        if v.fs_root(c).map_or(true, |(now, _)| now != root) {
            return;
        }
        let new = v.phys_extents(c).map_or(0, |e| {
            e.iter().filter(|p| p.kind == volume::APFS_KIND_NEW).count()
        });
        if new > 0 {
            self.refuse(
                &rules::SNAP_EXTENTREF,
                format!(
                    "{place}: the volume did not change since, and its own extent-reference tree has {new} new extents"
                ),
            );
        }
    }
}
