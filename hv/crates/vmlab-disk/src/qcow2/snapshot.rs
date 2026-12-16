//! qcow2 internal snapshots: the snapshot table, snapshot L1 tables and the
//! vmstate area. See `DESIGN.md` for the QEMU-observed layout this mirrors.

use std::time::{SystemTime, UNIX_EPOCH};

use super::{COMPRESSED_BIT, COPIED_BIT, OFFSET_MASK, Qcow2Image, ZERO_BIT, checked_file_range};
use crate::{Error, Result, SnapshotInfo};

/// One snapshot table entry, as stored on disk.
pub(crate) struct SnapshotEntry {
    l1_table_offset: u64,
    l1_size: u32,
    offset: u64,
    len: u64,
    id: Vec<u8>,
    name: Vec<u8>,
    date_sec: u32,
    date_nsec: u32,
    vm_clock_nsec: u64,
    /// Bytes 32-35; ignored when `vm_state_size_large` is present.
    vm_state_size: u32,
    vm_state_size_large: Option<u64>,
    /// Virtual disk size at snapshot time (extra data, if present).
    disk_size: Option<u64>,
}

impl SnapshotEntry {
    fn effective_vm_state_size(&self) -> u64 {
        self.vm_state_size_large
            .unwrap_or(self.vm_state_size as u64)
    }

    fn info(&self) -> SnapshotInfo {
        SnapshotInfo {
            id: String::from_utf8_lossy(&self.id).into_owned(),
            name: String::from_utf8_lossy(&self.name).into_owned(),
            vm_state_size: self.effective_vm_state_size(),
            date_sec: self.date_sec as u64,
            date_nsec: self.date_nsec,
            vm_clock_nsec: self.vm_clock_nsec,
        }
    }
}

fn unique_index(entries: &[SnapshotEntry], name: &str) -> Result<usize> {
    let mut matches = entries
        .iter()
        .enumerate()
        .filter(|(_, e)| e.name == name.as_bytes());
    let (index, _) = matches
        .next()
        .ok_or_else(|| Error::SnapshotNotFound(name.to_string()))?;
    if matches.next().is_some() {
        return Err(Error::Unsupported(format!(
            "ambiguous snapshot name {name:?}"
        )));
    }
    Ok(index)
}

impl Qcow2Image {
    /// Applying a legacy snapshot keeps the active size. Growing it would
    /// put the snapshot's vmstate or backing data inside the restored disk.
    pub(super) fn check_snapshot_sizes_for_growth(&self) -> Result<()> {
        if self.parse_table()?.iter().any(|s| s.disk_size.is_none()) {
            return Err(Error::Unsupported(
                "cannot grow a qcow2 image with a snapshot missing its disk size".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn finish_snapshot_change<T>(&mut self, result: Result<T>) -> Result<T> {
        if result.is_err() && self.snapshot_mutating {
            self.poisoned = true;
        }
        self.snapshot_mutating = false;
        result
    }

    fn parse_table(&self) -> Result<Vec<SnapshotEntry>> {
        Ok(self.parse_table_with_len()?.0)
    }

    /// Return the padded byte length on disk for retiring the old table.
    /// Positioned reads retain the opened inode without sharing a seek cursor.
    fn parse_table_with_len(&self) -> Result<(Vec<SnapshotEntry>, u64)> {
        if self.nb_snapshots == 0 {
            return Ok((Vec::new(), 0));
        }
        use std::os::unix::fs::FileExt;
        let file = &self.file;
        let file_len = file.metadata()?.len();
        let mut off = self.snapshots_offset;
        checked_file_range(file_len, off, u64::from(self.nb_snapshots) * 40)?;
        let mut entries = Vec::with_capacity(self.nb_snapshots as usize);
        for _ in 0..self.nb_snapshots {
            let mut fixed = [0u8; 40];
            file.read_exact_at(&mut fixed, off)?;
            let l1_table_offset = u64::from_be_bytes(fixed[0..8].try_into().unwrap());
            let l1_size = u32::from_be_bytes(fixed[8..12].try_into().unwrap());
            let id_len = u16::from_be_bytes(fixed[12..14].try_into().unwrap()) as usize;
            let name_len = u16::from_be_bytes(fixed[14..16].try_into().unwrap()) as usize;
            let date_sec = u32::from_be_bytes(fixed[16..20].try_into().unwrap());
            let date_nsec = u32::from_be_bytes(fixed[20..24].try_into().unwrap());
            let vm_clock_nsec = u64::from_be_bytes(fixed[24..32].try_into().unwrap());
            let vm_state_size = u32::from_be_bytes(fixed[32..36].try_into().unwrap());
            let extra = u32::from_be_bytes(fixed[36..40].try_into().unwrap()) as usize;
            let entry_len = (40 + extra + id_len + name_len) as u64;
            checked_file_range(file_len, off, entry_len)?;
            if l1_size > super::MAX_L1_ENTRIES {
                return Err(Error::Format {
                    format: "qcow2",
                    reason: format!("snapshot L1 table too large ({l1_size} entries)"),
                });
            }
            checked_file_range(file_len, l1_table_offset, u64::from(l1_size) * 8)?;
            // Only the first two extra fields are consumed. Never allocate
            // according to an untrusted extra-data length.
            let mut extra_buf = [0u8; 16];
            let used = extra.min(extra_buf.len());
            file.read_exact_at(&mut extra_buf[..used], off + 40)?;
            let vm_state_size_large =
                (extra >= 8).then(|| u64::from_be_bytes(extra_buf[0..8].try_into().unwrap()));
            let disk_size =
                (extra >= 16).then(|| u64::from_be_bytes(extra_buf[8..16].try_into().unwrap()));
            let mut ids = vec![0u8; id_len + name_len];
            file.read_exact_at(&mut ids, off + 40 + extra as u64)?;
            let name = ids.split_off(id_len);
            entries.push(SnapshotEntry {
                l1_table_offset,
                l1_size,
                offset: off,
                len: entry_len,
                id: ids,
                name,
                date_sec,
                date_nsec,
                vm_clock_nsec,
                vm_state_size,
                vm_state_size_large,
                disk_size,
            });
            off = off
                .checked_add(entry_len.div_ceil(8) * 8)
                .ok_or_else(|| Error::Unsupported("snapshot table offset overflow".into()))?;
        }
        Ok((entries, off - self.snapshots_offset))
    }

    pub(crate) fn list_snapshots(&self) -> Result<Vec<SnapshotInfo>> {
        Ok(self.parse_table()?.into_iter().map(|e| e.info()).collect())
    }

    /// Read a snapshot's L1 table (raw values), its info and recorded disk
    /// size.
    pub(crate) fn load_snapshot_l1(
        &mut self,
        name: &str,
    ) -> Result<(SnapshotInfo, Vec<u64>, Option<u64>)> {
        let entries = self.parse_table()?;
        let entry = &entries[unique_index(&entries, name)?];
        let info = entry.info();
        let disk_size = entry.disk_size;
        let l1_size = entry.l1_size;
        let l1_offset = entry.l1_table_offset;
        let mut bytes = vec![0u8; l1_size as usize * 8];
        self.read_file(l1_offset, &mut bytes)?;
        let l1 = bytes
            .as_chunks::<8>()
            .0
            .iter()
            .map(|c| u64::from_be_bytes(*c))
            .collect();
        Ok((info, l1, disk_size))
    }

    // ----- snapshot create -----

    pub(crate) fn snapshot_create_impl(
        &mut self,
        name: &str,
        vm_state_size: u64,
        vm_clock_nsec: u64,
    ) -> Result<()> {
        self.check_writable()?;
        if name.is_empty() || name.len() > 1023 {
            return Err(Error::Unsupported(
                "snapshot name must be 1..=1023 bytes".into(),
            ));
        }
        let (entries, old_len) = self.parse_table_with_len()?;
        if entries.iter().any(|e| e.name == name.as_bytes()) {
            return Err(Error::Unsupported(format!(
                "snapshot {name:?} already exists"
            )));
        }
        if entries.len() >= super::MAX_SNAPSHOTS as usize {
            return Err(Error::Unsupported(format!(
                "an image holds at most {} snapshots",
                super::MAX_SNAPSHOTS
            )));
        }
        let id = next_snapshot_id(&entries, name)?;

        // The active L1 must cover the vmstate area too.
        let end = self.vmstate_range(0, vm_state_size)?.end;
        let tail = end
            .checked_next_multiple_of(self.cluster_size)
            .ok_or_else(|| Error::Unsupported("vmstate alignment overflows u64".into()))?;
        self.snapshot_mutating = true;
        if vm_state_size > 0 {
            self.ensure_l1_covers(end)?;
        }

        // Apply leaves the old stream readable. Drop its unused clusters
        // before sharing the active mappings, even for a disk-only snapshot.
        self.drop_mappings_from(tail)?;

        // Everything reachable from the active L1 becomes shared with the
        // snapshot that will point at the same L2 tables and clusters.
        let snap_l1_pre = self.l1.clone();
        let mut changed = self.walk_refcounts(&snap_l1_pre, 1)?;

        // Punch the vmstate out of the active layer; the snapshot L1 (cloned
        // above) keeps pointing at the original L2 tables and data.
        if vm_state_size > 0 {
            self.punch_vmstate(vm_state_size)?;
        }

        changed.extend(
            self.l1
                .iter()
                .map(|e| e & OFFSET_MASK)
                .filter(|&host| host != 0),
        );
        self.rewrite_copied_bits(Some(&changed))?;

        // Snapshot L1 values with copied bits recomputed from the final
        // refcounts (vmstate L2s are back to rc 1; the rest is shared).
        let mut snap_l1 = snap_l1_pre;
        for entry in &mut snap_l1 {
            let l2_host = *entry & OFFSET_MASK;
            if l2_host == 0 {
                continue;
            }
            let want = if self.get_refcount(l2_host / self.cluster_size)? == 1 {
                COPIED_BIT
            } else {
                0
            };
            *entry = (*entry & !COPIED_BIT) | want;
        }

        let clusters = self.l1_bytes_clusters(snap_l1.len() as u32);
        let snap_offset = self.alloc_clusters_contiguous(clusters)?;
        let mut bytes = Vec::with_capacity(clusters as usize * self.cluster_size as usize);
        for e in &snap_l1 {
            bytes.extend_from_slice(&e.to_be_bytes());
        }
        bytes.resize(clusters as usize * self.cluster_size as usize, 0);
        self.write_file(snap_offset, &bytes)?;
        for idx in 0..clusters {
            self.set_cluster_refcount(snap_offset / self.cluster_size + idx, 1)?;
        }

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        // Only a new entry is encoded here. Keep foreign entries opaque.
        let mut entry = Vec::new();
        entry.extend_from_slice(&snap_offset.to_be_bytes());
        entry.extend_from_slice(&(snap_l1.len() as u32).to_be_bytes());
        entry.extend_from_slice(&(id.len() as u16).to_be_bytes());
        entry.extend_from_slice(&(name.len() as u16).to_be_bytes());
        entry.extend_from_slice(&(now.as_secs() as u32).to_be_bytes());
        entry.extend_from_slice(&now.subsec_nanos().to_be_bytes());
        entry.extend_from_slice(&vm_clock_nsec.to_be_bytes());
        entry.extend_from_slice(&(vm_state_size.min(u32::MAX as u64) as u32).to_be_bytes());
        entry.extend_from_slice(&24u32.to_be_bytes());
        entry.extend_from_slice(&vm_state_size.to_be_bytes());
        entry.extend_from_slice(&self.size.to_be_bytes());
        entry.extend_from_slice(&0u64.to_be_bytes()); // icount: disabled
        entry.extend_from_slice(id.as_bytes());
        entry.extend_from_slice(name.as_bytes());
        self.rewrite_snapshot_table(&entries, old_len, &entry)?;
        self.flush_metadata()?;
        self.sync_file()?;
        Ok(())
    }

    fn l1_bytes_clusters(&self, entries: u32) -> u64 {
        ((entries as u64) * 8).div_ceil(self.cluster_size).max(1)
    }

    /// Clear the active vmstate mappings, COWing L2 tables that became shared.
    pub(crate) fn punch_vmstate(&mut self, vm_state_size: u64) -> Result<()> {
        if vm_state_size == 0 {
            return Ok(());
        }
        let range = self.vmstate_range(0, vm_state_size)?;
        let base = range.start;
        let end = range.end;
        let shift = self.cluster_bits + (self.cluster_bits - 3);
        let first_l1 = (base >> shift) as usize;
        let last_l1 = ((end - 1) >> shift) as usize;
        let cleared_entry = if self.version >= 3 { ZERO_BIT } else { 0 };
        let backing_size = self.backing_chain.size();
        for l1_index in first_l1..(last_l1 + 1).min(self.l1.len()) {
            let l2_host = self.l1[l1_index] & OFFSET_MASK;
            if l2_host == 0 {
                continue;
            }
            // COW the L2 if it is now shared with the snapshot L1.
            let active_l2 = if self.get_refcount(l2_host / self.cluster_size)? > 1 {
                let content = self.read_cluster_via_cache(l2_host)?;
                let new_l2 = self.alloc_cluster()?;
                self.write_file(new_l2, &content)?;
                self.set_cluster_refcount(new_l2 / self.cluster_size, 1)?;
                self.dec_refcount(l2_host / self.cluster_size)?;
                self.l1[l1_index] = new_l2 | COPIED_BIT;
                self.l1_dirty = true;
                new_l2
            } else {
                l2_host
            };
            // Clear every vmstate cluster this entry maps.
            let l2e = self.l2_entries();
            let entry_start = l1_index as u64 * l2e * self.cluster_size;
            let idx_start = if base > entry_start {
                (base - entry_start) / self.cluster_size
            } else {
                0
            };
            let idx_end = (end - entry_start).div_ceil(self.cluster_size).min(l2e);
            for l2_index in idx_start..idx_end {
                let entry = self.l2_entry(active_l2, l2_index)?;
                if entry == 0 {
                    continue;
                }
                let cluster_off = entry_start + l2_index * self.cluster_size;
                let replacement = if self.version < 3 && cluster_off < backing_size {
                    // An unallocated entry here would expose backing data.
                    let host = self.alloc_cluster()?;
                    self.write_file(host, &vec![0; self.cluster_size as usize])?;
                    self.set_cluster_refcount(host / self.cluster_size, 1)?;
                    host | COPIED_BIT
                } else {
                    cleared_entry
                };
                if entry & COMPRESSED_BIT != 0 {
                    self.adjust_compressed_refcounts(entry, -1)?;
                } else {
                    let host = entry & OFFSET_MASK;
                    if host != 0 {
                        self.dec_refcount(host / self.cluster_size)?;
                    }
                }
                self.set_l2_entry(active_l2, l2_index, replacement)?;
            }
        }
        Ok(())
    }

    /// Recompute bit 63 of the active L1 entries and of the entries in every
    /// L2 table reachable from them, from the refcount table. The copied bit
    /// is only accurate in the active view, so it must be rebuilt whenever
    /// the active L1 or the refcounts change.
    pub(crate) fn rewrite_active_copied_bits(&mut self) -> Result<()> {
        self.rewrite_copied_bits(None)
    }

    fn rewrite_copied_bits(
        &mut self,
        changed: Option<&std::collections::BTreeSet<u64>>,
    ) -> Result<()> {
        for l1_index in 0..self.l1.len() {
            let l2_host = self.l1[l1_index] & OFFSET_MASK;
            if l2_host == 0 {
                continue;
            }
            if let Some(changed) = changed
                && !changed.contains(&l2_host)
            {
                // A COWed L2 may still reference data also held by a
                // snapshot's older L2, including aliases at other guest
                // offsets. Filter by data references, not table identity.
                if !self.l2_data_ranges.contains_key(&l2_host) {
                    self.load_l2(l2_host)?;
                }
                let &(first, last) = self.l2_data_ranges.get(&l2_host).expect("loaded range");
                if first > last || changed.range(first..=last).next().is_none() {
                    continue;
                }
            }
            let want = if self.get_refcount(l2_host / self.cluster_size)? == 1 {
                COPIED_BIT
            } else {
                0
            };
            if self.l1[l1_index] & COPIED_BIT != want {
                self.l1[l1_index] = (self.l1[l1_index] & !COPIED_BIT) | want;
                self.l1_dirty = true;
            }
            self.load_l2(l2_host)?;
            let entries: Vec<u64> = {
                let (buf, _) = self.l2_cache.get(l2_host).expect("cached");
                buf.as_chunks::<8>()
                    .0
                    .iter()
                    .map(|c| u64::from_be_bytes(*c))
                    .collect()
            };
            for (l2_index, entry) in entries.into_iter().enumerate() {
                if entry & COMPRESSED_BIT != 0 {
                    continue;
                }
                let host = entry & OFFSET_MASK;
                if host == 0 {
                    continue;
                }
                let want = if self.get_refcount(host / self.cluster_size)? == 1 {
                    COPIED_BIT
                } else {
                    0
                };
                if entry & COPIED_BIT != want {
                    self.set_l2_entry(l2_host, l2_index as u64, (entry & !COPIED_BIT) | want)?;
                }
            }
        }
        Ok(())
    }

    // ----- snapshot apply -----

    pub(crate) fn snapshot_apply_impl(&mut self, name: &str) -> Result<SnapshotInfo> {
        self.check_writable()?;
        let entries = self.parse_table()?;
        let entry = &entries[unique_index(&entries, name)?];
        let info = entry.info();
        let snap_l1_size = entry.l1_size;
        let snap_l1_offset = entry.l1_table_offset;
        let snap_disk_size = entry.disk_size;
        let mut bytes = vec![0u8; snap_l1_size as usize * 8];
        self.read_file(snap_l1_offset, &mut bytes)?;
        let snap_l1: Vec<u64> = bytes
            .as_chunks::<8>()
            .0
            .iter()
            .map(|c| u64::from_be_bytes(*c))
            .collect();

        // Finish pending guest writes before staging a separate active view.
        self.snapshot_mutating = true;
        if self.metadata_dirty() || self.writes != self.synced_writes {
            self.flush_metadata()?;
        }
        let changed = self.walk_refcounts(&snap_l1, 1)?;
        let old_offset = self.l1_table_offset;
        let old_clusters = self.l1_bytes_clusters(self.l1_size);
        let old_active = std::mem::replace(&mut self.l1, snap_l1);
        self.l1_size = snap_l1_size;
        self.size = snap_disk_size.unwrap_or(self.size);
        self.rewrite_copied_bits(Some(&changed))?;

        // Every new mapping remains shared with the snapshot even after
        // retirement. Write the final L1 (including its copied bits) now so
        // the refcount sync in flush_metadata covers it before header I/O.
        let clusters = self.l1_bytes_clusters(snap_l1_size);
        let offset = self.alloc_clusters_contiguous(clusters)?;
        let mut table = vec![0; (clusters * self.cluster_size) as usize];
        for (slot, entry) in table.as_chunks_mut::<8>().0.iter_mut().zip(&self.l1) {
            *slot = entry.to_be_bytes();
        }
        self.write_file(offset, &table)?;
        self.l1_table_offset = offset;
        self.l1_dirty = false;
        self.header_dirty = true;
        self.flush_metadata()?;

        // Only the durable header switch makes the old view unreachable.
        self.walk_refcounts(&old_active, -1)?;
        for idx in 0..old_clusters {
            self.dec_refcount(old_offset / self.cluster_size + idx)?;
        }
        self.flush_metadata()?;
        Ok(info)
    }

    // ----- snapshot delete -----

    pub(crate) fn snapshot_delete_impl(&mut self, name: &str) -> Result<()> {
        self.check_writable()?;
        let (entries, old_len) = self.parse_table_with_len()?;
        let pos = unique_index(&entries, name)?;
        let entry_l1_offset = entries[pos].l1_table_offset;
        let entry_l1_size = entries[pos].l1_size;

        let mut bytes = vec![0u8; entry_l1_size as usize * 8];
        self.read_file(entry_l1_offset, &mut bytes)?;
        let snap_l1: Vec<u64> = bytes
            .as_chunks::<8>()
            .0
            .iter()
            .map(|c| u64::from_be_bytes(*c))
            .collect();
        self.snapshot_mutating = true;
        let changed = self.walk_refcounts(&snap_l1, -1)?;
        for idx in 0..self.l1_bytes_clusters(entry_l1_size) {
            self.dec_refcount(entry_l1_offset / self.cluster_size + idx)?;
        }

        let mut remaining = entries;
        remaining.remove(pos);
        self.rewrite_snapshot_table(&remaining, old_len, &[])?;
        // Clusters that were shared with this snapshot may now be
        // exclusively owned by the active layer again.
        self.rewrite_copied_bits(Some(&changed))?;
        self.flush_metadata()?;
        self.sync_file()?;
        Ok(())
    }

    /// Write the full snapshot table to a fresh region and free the old one.
    fn rewrite_snapshot_table(
        &mut self,
        entries: &[SnapshotEntry],
        old_len: u64,
        append: &[u8],
    ) -> Result<()> {
        let old_offset = self.snapshots_offset;
        let stored: u64 = entries.iter().map(|e| e.len.next_multiple_of(8)).sum();
        let clusters = (stored + append.len() as u64).div_ceil(self.cluster_size);
        let new_offset = if clusters == 0 {
            0
        } else {
            let offset = self.alloc_clusters_contiguous(clusters)?;
            // Copy only validated bytes. QEMU can omit the last padding at
            // EOF, and the extra-data length must never size an allocation.
            let mut buf = vec![0; 64 * 1024];
            let mut dest = offset;
            for entry in entries {
                let mut copied = 0;
                while copied < entry.len {
                    let n = (entry.len - copied).min(buf.len() as u64) as usize;
                    self.read_file(entry.offset + copied, &mut buf[..n])?;
                    let padded = n.next_multiple_of(8);
                    buf[n..padded].fill(0);
                    self.write_file(dest, &buf[..padded])?;
                    dest += padded as u64;
                    copied += n as u64;
                }
            }
            if !append.is_empty() {
                self.write_file(dest, append)?;
                dest += append.len() as u64;
            }
            buf.fill(0);
            let end = offset + clusters * self.cluster_size;
            while dest < end {
                let n = (end - dest).min(buf.len() as u64) as usize;
                self.write_file(dest, &buf[..n])?;
                dest += n as u64;
            }
            offset
        };
        if old_offset != 0 {
            for idx in 0..old_len.div_ceil(self.cluster_size) {
                self.dec_refcount(old_offset / self.cluster_size + idx)?;
            }
        }
        self.nb_snapshots = entries.len() as u32 + u32::from(!append.is_empty());
        self.snapshots_offset = new_offset;
        self.header_dirty = true;
        Ok(())
    }
}

fn next_snapshot_id(entries: &[SnapshotEntry], name: &str) -> Result<String> {
    let max = entries
        .iter()
        .filter_map(|e| std::str::from_utf8(&e.id).ok()?.parse::<u64>().ok())
        .max()
        .unwrap_or(0);
    let mut candidate = max;
    loop {
        candidate = candidate
            .checked_add(1)
            .ok_or_else(|| Error::Unsupported("snapshot ID space exhausted".into()))?;
        let id = candidate.to_string();
        if id != name && !entries.iter().any(|e| e.name == id.as_bytes()) {
            return Ok(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testsupport;
    use crate::DiskImage;

    /// Review F4: an entry of an old image records no disk size. A rewrite of
    /// the table must keep it absent, not record a disk size of 0.
    #[test]
    fn a_snapshot_without_a_recorded_disk_size_keeps_the_size_through_a_rewrite() {
        let size = 8 << 20;
        let (_dir, mut img) = testsupport::blank(size);
        img.write_at(0, &[0x11; 512]).unwrap();
        img.snapshot_create("a", 0, 0).unwrap();
        img.write_at(0, &[0x22; 512]).unwrap();

        // Write entry `a` again as old QEMU does: no extra data.
        let entry = img.parse_table().unwrap().remove(0);
        let mut raw = Vec::new();
        raw.extend_from_slice(&entry.l1_table_offset.to_be_bytes());
        raw.extend_from_slice(&entry.l1_size.to_be_bytes());
        raw.extend_from_slice(&(entry.id.len() as u16).to_be_bytes());
        raw.extend_from_slice(&(entry.name.len() as u16).to_be_bytes());
        raw.extend_from_slice(&entry.date_sec.to_be_bytes());
        raw.extend_from_slice(&entry.date_nsec.to_be_bytes());
        raw.extend_from_slice(&entry.vm_clock_nsec.to_be_bytes());
        raw.extend_from_slice(&entry.vm_state_size.to_be_bytes());
        raw.extend_from_slice(&0u32.to_be_bytes()); // extra data size
        raw.extend_from_slice(&entry.id);
        raw.extend_from_slice(&entry.name);
        raw.resize(raw.len().div_ceil(8) * 8, 0);
        let table = img.snapshots_offset;
        img.write_file(table, &raw).unwrap();
        assert_eq!(img.parse_table().unwrap()[0].disk_size, None);

        img.snapshot_create("b", 0, 0).unwrap();
        img.snapshot_apply("a").unwrap();
        assert_eq!(img.size(), size);
        let mut first = [0u8; 512];
        img.read_at(0, &mut first).unwrap();
        assert_eq!(first, [0x11; 512]);
    }
}
