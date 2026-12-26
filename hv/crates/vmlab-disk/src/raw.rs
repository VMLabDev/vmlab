//! Raw images: the file is the disk. No snapshots.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};

use crate::{DiskImage, Error, Result, SnapshotInfo};

pub struct RawImage {
    file: File,
    pub(crate) path: PathBuf,
    size: u64,
    read_only: bool,
    pub(crate) syncs: crate::Syncs,
}

impl RawImage {
    pub fn open(path: &Path, read_only: bool) -> Result<Self> {
        let file = OpenOptions::new().read(true).write(!read_only).open(path)?;
        if !read_only {
            crate::lock_writer(&file, path)?;
        }
        let size = file.metadata()?.len();
        Ok(RawImage {
            file,
            path: path.to_path_buf(),
            size,
            read_only,
            syncs: crate::Syncs::default(),
        })
    }
}

impl Drop for RawImage {
    fn drop(&mut self) {
        if !self.read_only {
            let _ = self.file.unlock();
        }
    }
}

impl DiskImage for RawImage {
    fn size(&self) -> u64 {
        self.size
    }

    fn read_only(&self) -> bool {
        self.read_only
    }

    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<()> {
        let end = offset
            .checked_add(buf.len() as u64)
            .ok_or_else(|| Error::Unsupported("read offset+len overflows u64".into()))?;
        if end > self.size {
            return Err(Error::Unsupported(format!(
                "read beyond end of raw image {} (offset {offset}, len {})",
                self.path.display(),
                buf.len()
            )));
        }
        self.file.seek(SeekFrom::Start(offset))?;
        self.file.read_exact(buf)?;
        Ok(())
    }

    fn write_at(&mut self, offset: u64, buf: &[u8]) -> Result<()> {
        if self.read_only {
            return Err(Error::ReadOnly);
        }
        let end = offset
            .checked_add(buf.len() as u64)
            .ok_or_else(|| Error::Unsupported("write offset+len overflows u64".into()))?;
        if end > self.size {
            return Err(Error::Unsupported(format!(
                "write beyond end of raw image {} (offset {offset}, len {})",
                self.path.display(),
                buf.len()
            )));
        }
        self.file.seek(SeekFrom::Start(offset))?;
        self.file.write_all(buf)?;
        Ok(())
    }

    fn read_into(
        &mut self,
        offset: u64,
        len: usize,
        target: &mut dyn crate::ReadTarget,
    ) -> Result<()> {
        crate::check_read(offset, len, self.size)?;
        target.read_file(&self.file, offset, len)
    }

    fn flush(&mut self) -> Result<()> {
        if !self.read_only {
            self.file.flush()?;
            self.syncs.run(&self.file)?;
        }
        Ok(())
    }

    fn flush_start(&mut self) -> Result<crate::FlushStep> {
        if self.read_only {
            return Ok(crate::FlushStep::Done);
        }
        self.file.flush()?;
        let (file, syncs) = (self.file.try_clone()?, self.syncs.clone());
        Ok(crate::FlushStep::Sync(crate::SyncJob::new(move || {
            syncs.run(&file)
        })))
    }

    fn writer(&self) -> Result<Option<crate::ImageWriter>> {
        if self.read_only {
            return Ok(None);
        }
        let file = self.file.try_clone()?;
        let size = self.size;
        Ok(Some(crate::ImageWriter::new(move |offset, bytes| {
            if offset
                .checked_add(bytes.len() as u64)
                .is_none_or(|end| end > size)
            {
                return Err(std::io::Error::other("write beyond end of raw image"));
            }
            file.write_all_at(bytes, offset)
        })))
    }

    fn discard(&mut self, _offset: u64, _len: u64) -> Result<()> {
        if self.read_only {
            return Err(Error::ReadOnly);
        }
        // A hint; this implementation ignores it.
        Ok(())
    }

    fn snapshots(&self) -> Result<Vec<SnapshotInfo>> {
        Ok(Vec::new())
    }

    fn snapshot_create(
        &mut self,
        _name: &str,
        _vm_state_size: u64,
        _vm_clock_nsec: u64,
    ) -> Result<()> {
        Err(Error::Unsupported("raw images have no snapshots".into()))
    }

    fn snapshot_apply(&mut self, _name: &str) -> Result<SnapshotInfo> {
        Err(Error::Unsupported("raw images have no snapshots".into()))
    }

    fn snapshot_delete(&mut self, _name: &str) -> Result<()> {
        Err(Error::Unsupported("raw images have no snapshots".into()))
    }

    fn write_vmstate(&mut self, _offset: u64, _buf: &[u8]) -> Result<()> {
        Err(Error::Unsupported("raw images have no vmstate area".into()))
    }

    fn read_vmstate(&mut self, _offset: u64, _buf: &mut [u8]) -> Result<()> {
        Err(Error::Unsupported("raw images have no vmstate area".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_image(tag: &str, size: u64) -> (tempfile::TempDir, RawImage) {
        let dir = tempfile::Builder::new()
            .prefix(&format!("disk-raw-{tag}-"))
            .tempdir()
            .unwrap();
        let path = dir.path().join("disk.raw");
        let f = File::create(&path).unwrap();
        f.set_len(size).unwrap();
        f.sync_all().unwrap();
        drop(f);
        let img = RawImage::open(&path, false).unwrap();
        (dir, img)
    }

    #[test]
    fn round_trip_writes_and_reads() {
        let (_d, mut img) = tmp_image("rw", 8192);
        assert_eq!(img.size(), 8192);
        assert!(!img.read_only());
        let pattern: Vec<u8> = (0..4096u32).map(|i| (i % 251) as u8).collect();
        img.write_at(2048, &pattern).unwrap();
        img.flush().unwrap();
        let mut got = vec![0u8; pattern.len()];
        img.read_at(2048, &mut got).unwrap();
        assert_eq!(got, pattern);
        // Unwritten area reads back as zeros (sparse file).
        let mut zeros = vec![0u8; 512];
        img.read_at(0, &mut zeros).unwrap();
        assert!(zeros.iter().all(|&b| b == 0));
    }

    /// A flush in steps hands its one sync to the caller, and a read-only
    /// image has none (card #1625).
    #[test]
    fn a_flush_in_steps_is_one_sync() {
        let (_d, mut img) = tmp_image("steps", 8192);
        img.write_at(0, &[7; 512]).unwrap();
        let crate::FlushStep::Sync(job) = img.flush_start().unwrap() else {
            panic!("a writable image hands out its sync");
        };
        // The file takes a write while the caller has the sync (card #2996).
        let mut writer = img.writer().unwrap().unwrap();
        writer.write_at(512, &[9; 512]).unwrap();
        assert!(writer.write_at(8192 - 256, &[9; 512]).is_err());
        let mut got = [0; 512];
        img.read_at(512, &mut got).unwrap();
        assert_eq!(got, [9; 512]);
        job.run().unwrap();
        assert!(matches!(
            img.flush_continue().unwrap(),
            crate::FlushStep::Done
        ));
        let path = img.path.clone();
        let mut ro = RawImage::open(&path, true).unwrap();
        assert!(matches!(ro.flush_start().unwrap(), crate::FlushStep::Done));
        assert!(ro.writer().unwrap().is_none());
    }

    #[test]
    fn out_of_range_is_rejected() {
        let (_d, mut img) = tmp_image("range", 1024);
        assert!(img.read_at(512, &mut vec![0u8; 600]).is_err());
        assert!(img.write_at(1000, &[0u8; 30]).is_err());
        // Exactly at the end is fine.
        img.read_at(512, &mut vec![0u8; 512]).unwrap();
    }

    #[test]
    fn read_only_open_rejects_writes() {
        let (_d, img) = tmp_image("ro", 512);
        let path = img.path.clone();
        drop(img);
        let mut ro = RawImage::open(&path, true).unwrap();
        assert!(ro.read_only());
        assert!(matches!(ro.write_at(0, &[1]), Err(Error::ReadOnly)));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn snapshot_ops_are_unsupported() {
        let (_d, mut img) = tmp_image("snap", 512);
        assert!(matches!(
            img.snapshot_create("s", 0, 0),
            Err(Error::Unsupported(_))
        ));
        assert!(matches!(
            img.snapshot_apply("s"),
            Err(Error::Unsupported(_))
        ));
        assert!(matches!(
            img.snapshot_delete("s"),
            Err(Error::Unsupported(_))
        ));
        assert!(img.snapshots().unwrap().is_empty());
    }
}
