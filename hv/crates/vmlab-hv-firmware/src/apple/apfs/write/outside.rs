//! Files whose content the writer does not hold (card #3100).
//!
//! The OS cryptex that the Preboot volume keeps as a file has more than
//! 4 GB. The writer gives such a file its size and its blocks
//! ([`super::files::FileSpec::outside`]), and the composer reads its bytes
//! from their source a piece at a time when the disk is read or written.

use std::rc::Rc;

use super::super::Source;
use super::super::container::Container;
use super::super::volume::Volume;
use super::inplace::Made;

/// The most bytes read in one piece.
pub const PIECE: u64 = 4 << 20;

/// The content of files from outside, at the blocks the writer gave them.
pub struct Outside<'s> {
    sources: Vec<&'s dyn Source>,
    /// Of each piece: its source, and its offset and length in bytes there.
    pieces: Vec<(usize, u64, u64)>,
    ranges: Vec<(u64, u64)>,
}

impl<'s> Outside<'s> {
    /// The content `files`, each the path of a file of the volume `v` of
    /// the written container `c` and the source of its bytes.
    pub fn new(
        c: &Container<'_>,
        v: &Volume,
        files: &[(String, &'s dyn Source)],
    ) -> Result<Outside<'s>, String> {
        let bs = u64::from(c.block_size);
        let mut pieces = Vec::new();
        for (i, (path, source)) in files.iter().enumerate() {
            let inode = v.inode(c, v.lookup(c, path)?)?;
            let size = source.size();
            if inode.dstream.map(|(size, _)| size) != Some(size) {
                return Err(format!(
                    "{path}: the file does not have the size of its source"
                ));
            }
            for (logical, len, block) in v.extents(c, inode.private_id)? {
                let mut done = 0;
                while done < len {
                    let blocks = (PIECE / bs).min((len - done) / bs).max(1);
                    let at = logical + done;
                    let bytes = (blocks * bs).min(size.saturating_sub(at));
                    pieces.push(((block + done / bs, blocks), (i, at, bytes)));
                    done += blocks * bs;
                }
            }
        }
        pieces.sort();
        let (ranges, pieces) = pieces.into_iter().unzip();
        Ok(Outside {
            sources: files.iter().map(|(_, source)| *source).collect(),
            pieces,
            ranges,
        })
    }
}

impl Made for Outside<'_> {
    fn ranges(&self) -> &[(u64, u64)] {
        &self.ranges
    }

    fn bytes(&self, index: usize) -> Result<Rc<Vec<u8>>, String> {
        let &(source, at, len) = self
            .pieces
            .get(index)
            .ok_or_else(|| format!("no piece {index} of the files from outside"))?;
        let mut bytes = vec![0; len as usize];
        self.sources[source].read_at(at, &mut bytes)?;
        Ok(Rc::new(bytes))
    }
}
