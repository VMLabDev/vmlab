//! The render targets, kept between the fragment jobs (phase macos-m1, card
//! #3169).
//!
//! A job loads its render targets from guest memory and stores them there
//! (GD6). The counts of the card: in a login and in Safari over 99 % of the
//! bytes loaded were those that the model had stored before, and 96 to 98 %
//! of the bytes stored did not change. So a target keeps its bytes in guest
//! memory ([`Part`]) and its host form, and a job reads again only the pages
//! that something wrote, and stores only the rows that its draws changed.
//!
//! The truth is guest memory (GD7), at the end of each job as before: nothing
//! is held back, as nothing would say that the guest's CPU reads it.
//!
//! # Who can write a target, and how the model sees it
//!
//! - **A vCPU, and a device** (the disk, the display, a device behind a DART):
//!   the page watch ([`PageWatch`]) logs the first write into an armed page.
//!   A page is armed before it is read, so a write is in what the read gets
//!   or in the log. [`PageLog`] gives the log to each cache that asks.
//! - **The model's own stores** through `GuestMemory`: a job's write-back,
//!   that of a kernel's image, a query's result, the copies of GD4. The watch
//!   logs them as a device's.
//! - **A kernel or a shader that stores by address**: the host GPU writes
//!   guest memory itself, and no watch sees it. The shader marks each page
//!   that it stores into (card #3215, `translate::Bindings::mark_writes`), and
//!   after the job these pages are in the log for each reader
//!   ([`PageLog::stored`]), as those that a CPU wrote. After a job that failed
//!   the marks are not read, and every target is under suspicion
//!   ([`KeptTargets::suspect`]), of each context, as two contexts can map one
//!   page: the next job that takes it reads all its bytes and compares them.
//! - **The page tables**: a job takes a target only where its address gives
//!   the pages that it gave before.
//! - **A reset, the power domain going off, a restore of a snapshot**: the
//!   renderer's reset drops every target.
//!
//! # What stays on the device
//!
//! A target of many bytes keeps its images on the device too (card #3205,
//! `vulkan::stays_on_device`), and a job copies in only the rows that
//! [`Kept::refresh`] or the store of the job before changed. After the
//! draws the device compares the attachment with the buffer, writes the texels
//! that differ into it and gives the first and the last of each row, and the CPU
//! stores the texels between them alone. It compares whole words: what is not
//! between them is equal byte for byte.
//!
//! Without a watch (a test, or a host that cannot order it) nothing is kept.

use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use std::sync::{Arc, Mutex};

use vm_memory::{Bytes, GuestAddress};

use super::target::{Rows, Target};
use super::texcache;
use super::uat::UserVm;
use super::vulkan::ranges;
use crate::{PageWatch, WATCH_PAGE};

/// The most bytes of the host that the kept targets take, and the most of
/// them (GR8): a target of 1920 by 1080 with half floats takes 75 MiB with its
/// two images on the device, and a desktop draws into three of them and about
/// 60 small ones.
pub const MAX_KEPT_TARGET_BYTES: usize = 512 << 20;
pub const MAX_KEPT_TARGETS: usize = 128;

/// The caches that ask the one log of the page watch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reader {
    Textures,
    Targets,
}

/// The log of the page watch for more than one cache: a page that one of
/// them takes out of it is kept for the others, once however often it is
/// logged (GR8): a reader that never asks holds no more than the pages of RAM.
pub struct PageLog {
    watch: Arc<dyn PageWatch>,
    pending: Mutex<[BTreeSet<u64>; 2]>,
}

impl PageLog {
    pub fn new(watch: Arc<dyn PageWatch>) -> Self {
        Self {
            watch,
            pending: Mutex::default(),
        }
    }

    /// The watch as `reader` sees it.
    pub fn of(&self, reader: Reader) -> LogOf<'_> {
        LogOf { log: self, reader }
    }

    /// A shader stored into `pages`, the GPU's, by address, which the watch does
    /// not see (card #3215): each reader finds them in its log.
    pub fn stored(&self, pages: &[u64]) {
        let mut pending = self.pending.lock().unwrap();
        for of in pending.iter_mut() {
            of.extend(
                pages
                    .iter()
                    .flat_map(|page| (*page..page + super::uat::PAGE).step_by(WATCH_PAGE as usize)),
            );
        }
    }

    /// The pages that wait for `reader`.
    #[cfg(test)]
    pub(super) fn waiting(&self, reader: Reader) -> usize {
        self.pending.lock().unwrap()[reader as usize].len()
    }
}

/// The page watch for one of its readers ([`PageLog::of`]).
pub struct LogOf<'a> {
    log: &'a PageLog,
    reader: Reader,
}

impl PageWatch for LogOf<'_> {
    fn arm(&self, address: u64, len: u64) -> bool {
        self.log.watch.arm(address, len)
    }

    fn arm_all(&self, ranges: &[(u64, u64)]) -> bool {
        self.log.watch.arm_all(ranges)
    }

    fn take(&self) -> Vec<u64> {
        let mut pending = self.log.pending.lock().unwrap();
        let new = self.log.watch.take();
        for of in pending.iter_mut() {
            of.extend(&new);
        }
        std::mem::take(&mut pending[self.reader as usize])
            .into_iter()
            .collect()
    }
}

/// One image of a target in guest memory: the target, or one of its two
/// planes (G162).
struct Part {
    target: Target,
    rows: Rows,
    ranges: Vec<(u64, u64)>,
    /// Its bytes in guest memory.
    span: Vec<u8>,
}

/// The metadata of a compressed target.
struct Meta {
    address: u64,
    ranges: Vec<(u64, u64)>,
    bytes: Vec<u8>,
}

/// A piece of a watched page: where it is in guest memory, and the bytes of
/// part `part` that it holds; the metadata is the part after the last.
struct Piece {
    at: u64,
    part: usize,
    bytes: Range<usize>,
}

/// A target as guest memory holds it.
pub struct Kept {
    context: u64,
    target: Target,
    parts: Vec<Part>,
    meta: Option<Meta>,
    /// Every tile is marked uncompressed, or there is no metadata: the texels
    /// in guest memory are the target. Otherwise a store writes all of them.
    plain: bool,
    /// The host form ([`Target::packed_size`]).
    packed: Vec<u8>,
    pieces: Vec<Piece>,
    /// Every range is armed, so the target can be kept.
    armed: bool,
    /// The pieces that the log named, each once (GR8: a target that shares
    /// the page arms it again), and whether a store by address may have
    /// reached any.
    stale: BTreeSet<usize>,
    suspect: bool,
    /// Its pages are counted in [`KeptTargets::pages`], also while a job has
    /// it.
    counted: bool,
}

/// What the kept targets did, for the log and the tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// The targets read whole, and those taken again.
    pub loaded: u64,
    pub taken: u64,
    /// The bytes of guest memory read, whole or by page, and those written.
    pub read: u64,
    pub written: u64,
    /// The targets whose changed rows the device found (card #3205).
    pub found: u64,
    /// The bytes copied into the images of the targets that the device finds
    /// the rows of, and how many of these images were made.
    pub uploaded: u64,
    pub images: u64,
    /// The pages counted for the log, once for a target that jobs take
    /// again and again.
    pub pages: u64,
}

/// A row of the host form and the texels of it, from the first that a job
/// changed through the last.
pub type Span = (usize, Range<usize>);

/// The rows of the host form that a store changed, in order, and those of them
/// whose bytes a load gives otherwise than the job drew them.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Stored {
    pub changed: Vec<usize>,
    pub rounded: Vec<usize>,
}

/// The pieces of the pages of `ranges`, which hold part `part`.
fn pieces_of(part: usize, ranges: &[(u64, u64)]) -> impl Iterator<Item = Piece> {
    let of = move |(at, bytes)| Piece { at, part, bytes };
    texcache::pieces(ranges).into_iter().map(of)
}

/// `list` sorted, the ranges that meet as one.
fn merged(mut list: Vec<Range<usize>>) -> Vec<Range<usize>> {
    list.sort_unstable_by_key(|r| r.start);
    let mut out: Vec<Range<usize>> = Vec::new();
    for r in list {
        match out.last_mut() {
            Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
            _ => out.push(r),
        }
    }
    out
}

impl Kept {
    /// Read `target` of context `slot` whole, each page armed before. With
    /// `overwritten` the job writes every pixel and the metadata is not read
    /// into the host form (GZ11e L10).
    pub fn load(
        users: &mut UserVm,
        slot: u32,
        watch: &dyn PageWatch,
        target: &Target,
        overwritten: bool,
        counts: &mut Counts,
    ) -> Result<Kept, String> {
        let context = users
            .ttb0(slot)
            .map_err(|f| format!("the table base of context {slot}: {f}"))?;
        let mut armed = true;
        let mut read = |users: &mut UserVm, va: u64, bytes: &mut [u8]| {
            // A page that does not map is named by the read.
            let at = ranges(users, slot, va, bytes.len() as u64).unwrap_or_default();
            armed &= !at.is_empty() && watch.arm_all(&at);
            counts.read += bytes.len() as u64;
            users.read(slot, va, bytes).map(|()| at)
        };
        let mut parts = Vec::new();
        for plane in target.planes() {
            let mut span = vec![0u8; plane.reach(false)];
            let ranges = read(users, plane.address, &mut span).map_err(|f| {
                format!(
                    "render target {} at {:#x}: {f}",
                    target.index, plane.address
                )
            })?;
            parts.push(Part {
                rows: plane.rows(),
                target: plane,
                ranges,
                span,
            });
        }
        let meta = match target.view.meta {
            Some(address) => {
                let mut bytes = vec![0u8; target.meta_bytes()];
                let ranges = read(users, address, &mut bytes).map_err(|f| {
                    format!(
                        "the metadata of render target {} at {address:#x}: {f}",
                        target.index
                    )
                })?;
                Some(Meta {
                    address,
                    ranges,
                    bytes,
                })
            }
            None => None,
        };
        counts.loaded += 1;
        let mut kept = Kept {
            context,
            target: *target,
            plain: meta.as_ref().is_none_or(|m| target.plain_meta(&m.bytes)),
            packed: vec![0u8; target.packed_size()],
            pieces: Vec::new(),
            parts,
            meta,
            armed,
            stale: BTreeSet::new(),
            suspect: false,
            counted: false,
        };
        let whole = 0..target.width as usize;
        let rows: Vec<Span> = (0..kept.rows()).map(|n| (n, whole.clone())).collect();
        kept.pack(&rows);
        if let (false, false, Some(m)) = (kept.plain, overwritten, &kept.meta) {
            let found = target.load_meta(&kept.parts[0].span, &m.bytes, &mut kept.packed)?;
            super::vulkan::note_undefined_target_tiles(target.index, m.address, found.undefined);
        }
        for (n, part) in kept.parts.iter().enumerate() {
            kept.pieces.extend(pieces_of(n, &part.ranges));
        }
        if let Some(m) = &kept.meta {
            let part = kept.parts.len();
            kept.pieces.extend(pieces_of(part, &m.ranges));
        }
        Ok(kept)
    }

    /// The rows of the host form, those of each layer behind one another.
    fn rows(&self) -> usize {
        self.target.height as usize * self.target.view.layers as usize
    }

    /// The bytes of a row of the host form.
    fn row(&self) -> usize {
        self.packed.len() / self.rows()
    }

    /// The host form.
    pub fn packed(&self) -> &[u8] {
        &self.packed
    }

    /// The bytes of `span` in the host form.
    fn of(&self, (n, at): &Span) -> Range<usize> {
        let row = self.row();
        let texel = row / self.target.width as usize;
        n * row + at.start * texel..n * row + at.end * texel
    }

    /// Make the host form of `spans`, in order, from the guest's bytes.
    fn pack(&mut self, spans: &[Span]) {
        let row = self.row();
        let Kept {
            target,
            parts,
            packed,
            ..
        } = self;
        let forms: Vec<Form> = parts.iter().map(|p| (&p.target, &p.rows)).collect();
        let guest: Vec<&[u8]> = parts.iter().map(|p| &p.span[..]).collect();
        // Guest memory is only read, so a band can end at each row.
        let cuts = bands(spans, |_| true, threads());
        let mut packed = Rest::new(packed);
        let bands: Vec<_> = cuts
            .into_iter()
            .map(|cut| {
                let spans = &spans[cut];
                let first = spans[0].0;
                (spans, first, packed.take(first * row, last(spans) * row))
            })
            .collect();
        on_threads(bands, |(spans, first, packed)| {
            let guest: Vec<_> = guest.iter().map(|g| (0, *g)).collect();
            load_rows(target, &forms, spans, &guest, packed, first, row);
        });
    }

    /// The rows whose bytes in part `part` are among `bytes`.
    fn rows_at(&self, part: usize, bytes: &[Range<usize>]) -> Vec<usize> {
        let rows = &self.parts[part].rows;
        let whole = 0..self.target.width as usize;
        (0..self.rows())
            .filter(|n| {
                let row = rows.guest(*n, whole.clone());
                bytes.iter().any(|b| b.start < row.end && row.start < b.end)
            })
            .collect()
    }

    /// Bring the target to what guest memory holds now. Gives the parts of the
    /// host form that changed, or `None` where the target must be read whole:
    /// its pages are others, or a compressed one changed.
    pub fn refresh(
        &mut self,
        users: &mut UserVm,
        slot: u32,
        watch: &dyn PageWatch,
        counts: &mut Counts,
    ) -> Option<Vec<Range<usize>>> {
        // A compressed target that no job stored yet, as after a probe: the
        // job before may have left its metadata out (`overwritten`).
        if !self.plain {
            return None;
        }
        let mut same = |va: u64, len: usize, had: &[(u64, u64)]| {
            ranges(users, slot, va, len as u64).is_ok_and(|now| now == had)
        };
        let part = |p: &Part| (p.target.address, p.span.len());
        if !self.parts.iter().all(|p| {
            let (va, len) = part(p);
            same(va, len, &p.ranges)
        }) || !self
            .meta
            .iter()
            .all(|m| same(m.address, m.bytes.len(), &m.ranges))
        {
            return None;
        }
        let mut stale = std::mem::take(&mut self.stale);
        if std::mem::take(&mut self.suspect) {
            stale = (0..self.pieces.len()).collect();
        }
        // Armed before a byte is read; pages that follow one another at once.
        let mut runs: Vec<(u64, u64)> = Vec::new();
        for n in &stale {
            let p = &self.pieces[*n];
            match runs.last_mut() {
                Some((at, len)) if *at + *len == p.at => *len += p.bytes.len() as u64,
                _ => runs.push((p.at, p.bytes.len() as u64)),
            }
        }
        if !watch.arm_all(&runs) {
            return None;
        }
        let mut changed: Vec<Vec<Range<usize>>> = vec![Vec::new(); self.parts.len()];
        let mut now = [0u8; WATCH_PAGE as usize];
        for n in stale {
            let Piece { at, part, bytes } = &self.pieces[n];
            let now = &mut now[..bytes.len()];
            users.memory().read_slice(now, GuestAddress(*at)).ok()?;
            counts.read += now.len() as u64;
            let had = match self.parts.get_mut(*part) {
                Some(p) => &mut p.span[bytes.clone()],
                None => &mut self.meta.as_mut()?.bytes[bytes.clone()],
            };
            if had != now {
                if self.target.view.meta.is_some() {
                    return None;
                }
                had.copy_from_slice(now);
                changed[*part].push(bytes.clone());
            }
        }
        counts.taken += 1;
        let mut rows: Vec<usize> = Vec::new();
        for (part, bytes) in changed.into_iter().enumerate() {
            if !bytes.is_empty() {
                rows.extend(self.rows_at(part, &merged(bytes)));
            }
        }
        rows.sort_unstable();
        rows.dedup();
        let whole = 0..self.target.width as usize;
        let spans: Vec<Span> = rows.iter().map(|n| (*n, whole.clone())).collect();
        self.pack(&spans);
        let row = self.row();
        Some(merged(
            rows.iter().map(|n| n * row..(n + 1) * row).collect(),
        ))
    }

    /// Store `drawn`, the host form after a job, in guest memory (GD6): the
    /// rows that differ, and of their bytes the pieces of a watched page that
    /// change. The padding stays, and a compressed target's tiles are marked
    /// uncompressed. `drawn` is after it what a load gives, which a format
    /// of fewer bits than its host form rounds. `found` are the rows that
    /// differ, in order, with their first and last texel that does, where the
    /// device found them (card #3205); without it every row is compared here.
    pub fn store(
        &mut self,
        users: &mut UserVm,
        slot: u32,
        drawn: &mut [u8],
        found: Option<Vec<Span>>,
        counts: &mut Counts,
    ) -> Result<Stored, String> {
        counts.found += u64::from(found.is_some());
        let whole = 0..self.target.width as usize;
        let spans: Vec<Span> = found.filter(|_| self.plain).unwrap_or_else(|| {
            (0..self.rows())
                .map(|n| (n, whole.clone()))
                .filter(|s| !self.plain || drawn[self.of(s)] != self.packed[self.of(s)])
                .collect()
        });
        let index = self.target.index;
        let row = self.row();
        let Kept {
            target,
            parts,
            packed,
            plain,
            ..
        } = self;
        let (target, all) = (&*target, !*plain);
        let mut forms: Vec<Form> = Vec::new();
        let mut guest: Vec<Rest> = Vec::new();
        for part in parts.iter_mut() {
            forms.push((&part.target, &part.rows));
            guest.push(Rest::new(&mut part.span));
        }
        // G3022: a new wallpaper changes 10 million texels, and one thread took
        // 0.6 s to move them.
        let cuts = bands(&spans, apart(&forms, &spans), threads());
        let mut packed = Rest::new(packed);
        let mut drawn = Rest::new(drawn);
        let bands: Vec<Band> = cuts
            .into_iter()
            .map(|cut| {
                let spans = &spans[cut];
                let (first, end) = (spans[0].0, last(spans));
                let guest = guest.iter_mut().zip(&forms).map(|(rest, (_, rows))| {
                    let from = spans.iter().map(|(n, _)| rows.start(*n)).min();
                    let to = spans.iter().map(|(n, at)| rows.guest(*n, at.clone()).end);
                    let from = from.expect("a band has a row");
                    (from, rest.take(from, to.max().expect("a band has a row")))
                });
                Band {
                    spans,
                    first,
                    guest: guest.collect(),
                    packed: packed.take(first * row, end * row),
                    drawn: drawn.take(first * row, end * row),
                }
            })
            .collect();
        let moved = on_threads(bands, |band| band.store(target, &forms, row, all));
        // The guest's memory and its page tables, on this thread alone.
        for (which, part) in self.parts.iter().enumerate() {
            let address = part.target.address;
            let mut dropped = 0;
            for &(at, len) in moved.iter().flat_map(|m| &m.pieces[which]) {
                let from = (at - address) as usize;
                // Page by page (GZ27b, GD20): a page of a sparse
                // attachment that no table maps is dropped.
                dropped += users
                    .write_bound(slot, at, &part.span[from..from + len])
                    .map_err(|f| {
                        format!("the write-back of render target {index} at {address:#x}: {f}")
                    })?;
                counts.written += len as u64;
            }
            if dropped > 0 {
                log::debug!(
                    "apple/agx: the write-back of render target {index} at {address:#x} dropped {dropped} bytes on pages that are not mapped"
                );
            }
        }
        if let Some(m) = &mut self.meta {
            let mut marked = m.bytes.clone();
            self.target.mark_meta(&mut marked);
            if marked != m.bytes {
                users.write(slot, m.address, &marked).map_err(|f| {
                    format!(
                        "the write-back of the metadata of render target {index} at {:#x}: {f}",
                        m.address
                    )
                })?;
                counts.written += marked.len() as u64;
                m.bytes = marked;
            }
            self.plain = true;
        }
        Ok(Stored {
            changed: spans.into_iter().map(|(n, _)| n).collect(),
            rounded: moved.into_iter().flat_map(|m| m.rounded).collect(),
        })
    }

    /// The host's bytes behind it, `staging` those of its mapped buffer.
    fn bytes(&self, staging: usize) -> usize {
        self.parts.iter().map(|p| p.span.len()).sum::<usize>() + self.packed.len() + staging
    }
}

/// An image of a target and where its rows are.
pub(super) type Form<'a> = (&'a Target, &'a Rows);

/// The texels that a band has at least (G3022): one thread moves them in
/// about 4 ms, and a job of fewer starts no thread. A window of 840 by 840
/// texels is in eight bands (card #3729).
const BAND_TEXELS: usize = 1 << 16;

/// The threads that move the texels of one target or texture.
pub(super) fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get().min(8))
}

/// The row after the last of `spans`.
fn last(spans: &[Span]) -> usize {
    spans.last().map_or(0, |(n, _)| n + 1)
}

/// `spans` in at most `most` bands of about as many texels, none of them
/// empty. A band ends before a span only where `apart` says so.
pub(super) fn bands(
    spans: &[Span],
    apart: impl Fn(usize) -> bool,
    most: usize,
) -> Vec<Range<usize>> {
    let texels: usize = spans.iter().map(|(_, at)| at.len()).sum();
    let least = texels.div_ceil(most.max(1)).max(BAND_TEXELS);
    let mut out = Vec::new();
    let (mut from, mut has) = (0, 0);
    for (i, (_, at)) in spans.iter().enumerate() {
        if has >= least && apart(i) {
            out.push(from..i);
            (from, has) = (i, 0);
        }
        has += at.len();
    }
    if from < spans.len() {
        out.push(from..spans.len());
    }
    out
}

/// Whether in each of `forms` every byte of the spans before one is before
/// every byte of those from it on. The rows of a tile share its bytes' range.
pub(super) fn apart(forms: &[Form], spans: &[Span]) -> impl Fn(usize) -> bool {
    let mut cut = vec![true; spans.len() + 1];
    for (_, rows) in forms {
        let mut start = vec![usize::MAX; spans.len() + 1];
        for (i, (n, _)) in spans.iter().enumerate().rev() {
            start[i] = start[i + 1].min(rows.start(*n));
        }
        let mut end = 0;
        for (i, (n, at)) in spans.iter().enumerate() {
            cut[i] &= end <= start[i];
            end = end.max(rows.guest(*n, at.clone()).end);
        }
    }
    move |i| cut[i]
}

/// Bytes of which each band takes its own, in order.
struct Rest<'a> {
    at: usize,
    bytes: &'a mut [u8],
}

impl<'a> Rest<'a> {
    fn new(bytes: &'a mut [u8]) -> Self {
        Self { at: 0, bytes }
    }

    /// The bytes `from..to`, which are behind those taken before.
    fn take(&mut self, from: usize, to: usize) -> &'a mut [u8] {
        let bytes = std::mem::take(&mut self.bytes);
        let (taken, rest) = bytes[from - self.at..].split_at_mut(to - from);
        (self.at, self.bytes) = (to, rest);
        taken
    }
}

/// `work` on each of `bands`, the first on this thread and each other on one of
/// its own. What each gives, in order.
pub(super) fn on_threads<B: Send, R: Send>(bands: Vec<B>, work: impl Fn(B) -> R + Sync) -> Vec<R> {
    let work = &work;
    std::thread::scope(|s| {
        let mut bands = bands.into_iter();
        let first = bands.next();
        let others: Vec<_> = bands.map(|band| s.spawn(move || work(band))).collect();
        let mut out: Vec<R> = first.map(work).into_iter().collect();
        for other in others {
            match other.join() {
                Ok(made) => out.push(made),
                Err(why) => std::panic::resume_unwind(why),
            }
        }
        out
    })
}

/// Make the host form of `spans` from `guest`, of each of `forms` its bytes and
/// where they start in its span. `packed` starts with row `first`.
fn load_rows(
    target: &Target,
    forms: &[Form],
    spans: &[Span],
    guest: &[(usize, &[u8])],
    packed: &mut [u8],
    first: usize,
    row: usize,
) {
    let texel = row / target.width as usize;
    let mut read = vec![Vec::new(); forms.len()];
    for (n, at) in spans {
        for (((form, rows), guest), out) in forms.iter().zip(guest).zip(&mut read) {
            form.load_row(rows, *n, at.clone(), *guest, out);
        }
        let start = (n - first) * row;
        let to = &mut packed[start + at.start * texel..start + at.end * texel];
        match &read[..] {
            [colour, alpha] => target.join(colour, alpha, to),
            _ => to.copy_from_slice(&read[0]),
        }
    }
}

/// Rows that one thread stores, and their bytes, which no other thread has.
struct Band<'a> {
    spans: &'a [Span],
    /// The row that `packed` and `drawn` start with.
    first: usize,
    /// Of each part its bytes, and where they start in its span.
    guest: Vec<(usize, &'a mut [u8])>,
    packed: &'a mut [u8],
    drawn: &'a mut [u8],
}

/// What a [`Band`] gives: of each part the pieces that go to guest memory, and
/// the rows that a load gives otherwise than the job drew them.
struct Moved {
    pieces: Vec<Vec<(u64, usize)>>,
    rounded: Vec<usize>,
}

impl Band<'_> {
    /// Put `drawn` into the guest's form, and make the host form and `drawn`
    /// what a load of it gives. With `all` every piece goes to guest memory.
    fn store(mut self, target: &Target, forms: &[Form], row: usize, all: bool) -> Moved {
        let texel = row / target.width as usize;
        let of = |(n, at): &Span| {
            let start = (n - self.first) * row;
            start + at.start * texel..start + at.end * texel
        };
        let split: Vec<(Vec<u8>, Vec<u8>)> = match forms.len() {
            2 => self
                .spans
                .iter()
                .map(|s| target.split(&self.drawn[of(s)]))
                .collect(),
            _ => Vec::new(),
        };
        let mut pieces = Vec::new();
        for (which, ((form, rows), (start, guest))) in forms.iter().zip(&mut self.guest).enumerate()
        {
            let touched = self.spans.iter().map(|(n, at)| {
                let at = rows.guest(*n, at.clone());
                at.start - *start..at.end - *start
            });
            let touched = merged(touched.collect());
            let before: Vec<Vec<u8>> = touched.iter().map(|r| guest[r.clone()].to_vec()).collect();
            for (i, span) in self.spans.iter().enumerate() {
                let from = match split.get(i) {
                    Some((colour, _)) if which == 0 => &colour[..],
                    Some((_, alpha)) => &alpha[..],
                    None => &self.drawn[of(span)],
                };
                form.store_row(rows, span.0, span.1.clone(), from, (*start, &mut **guest));
            }
            let address = form.address + *start as u64;
            let changed = touched.iter().zip(&before).flat_map(|(range, before)| {
                changed_pieces(
                    address + range.start as u64,
                    before,
                    &guest[range.clone()],
                    all,
                )
            });
            pieces.push(changed.collect());
        }
        let guest: Vec<_> = self.guest.iter().map(|(at, g)| (*at, &**g)).collect();
        load_rows(
            target,
            forms,
            self.spans,
            &guest,
            self.packed,
            self.first,
            row,
        );
        // Of a resolve, `drawn` is a copy.
        let mut rounded = Vec::new();
        for span in self.spans {
            let (drawn, now) = (&mut self.drawn[of(span)], &self.packed[of(span)]);
            if drawn != now {
                drawn.copy_from_slice(now);
                rounded.push(span.0);
            }
        }
        Moved { pieces, rounded }
    }
}

/// The pieces of watched pages, address and length, in which `now`, the bytes
/// at `va`, differs from `before`, or `all` of them; those that follow one
/// another as one. The offset in a page is that of the address in guest
/// memory, as the pages of the GPU are larger.
fn changed_pieces(va: u64, before: &[u8], now: &[u8], all: bool) -> Vec<(u64, usize)> {
    let mut out: Vec<(u64, usize)> = Vec::new();
    let mut done = 0;
    while done < now.len() {
        let at = va + done as u64;
        let take = ((WATCH_PAGE - at % WATCH_PAGE) as usize).min(now.len() - done);
        let piece = done..done + take;
        done += take;
        if !all && before[piece.clone()] == now[piece] {
            continue;
        }
        match out.last_mut() {
            Some((from, len)) if *from + *len as u64 == at => *len += take,
            _ => out.push((at, take)),
        }
    }
    out
}

/// The targets kept between jobs, each with the renderer's mapped buffer of
/// its host form, the one used last at the end.
pub struct KeptTargets<B> {
    list: Vec<(Kept, B, usize)>,
    /// For each watched page how many of the targets have it, those that a
    /// job took and gives back among them: a full screen has 2,000 to 4,000
    /// pages, and to count them again took a job about 1 ms (card #3181).
    pages: HashMap<u64, usize>,
    pub counts: Counts,
}

impl<B> Default for KeptTargets<B> {
    fn default() -> Self {
        Self {
            list: Vec::new(),
            pages: HashMap::new(),
            counts: Counts::default(),
        }
    }
}

impl<B> KeptTargets<B> {
    /// Take the log of `watch`, before a job takes the first of its targets:
    /// a page logged later waits for the next job's look.
    pub fn sync(&mut self, watch: &dyn PageWatch) {
        let log: Vec<u64> = watch
            .take()
            .into_iter()
            .filter(|page| self.pages.contains_key(page))
            .collect();
        if log.is_empty() {
            return;
        }
        let log: std::collections::HashSet<u64> = log.into_iter().collect();
        for (kept, ..) in &mut self.list {
            let named = |(n, p): (usize, &Piece)| {
                log.contains(&(p.at / WATCH_PAGE * WATCH_PAGE)).then_some(n)
            };
            kept.stale
                .extend(kept.pieces.iter().enumerate().filter_map(named));
        }
    }

    /// Whether a page of the guest physical `ranges` is one of a kept target:
    /// what the model drew itself, not what the guest's CPU made.
    pub fn holds(&self, ranges: &[(u64, u64)]) -> bool {
        texcache::pieces(ranges)
            .iter()
            .any(|(at, _)| self.pages.contains_key(&(at / WATCH_PAGE * WATCH_PAGE)))
    }

    /// A shader stored to guest memory by address, which no watch sees.
    pub fn suspect(&mut self) {
        for (kept, ..) in &mut self.list {
            kept.suspect = true;
        }
    }

    /// The kept form of `target` in the address space `context`, if any. It
    /// comes back by [`Self::keep`], or goes by [`Self::forget`].
    pub fn take(&mut self, context: u64, target: &Target) -> Option<(Kept, B)> {
        let same = |k: &Kept| {
            let index = target.index;
            k.context == context && Target { index, ..k.target } == *target
        };
        let at = self.list.iter().position(|(k, ..)| same(k))?;
        let (mut kept, buffer, _) = self.list.remove(at);
        kept.target = *target;
        Some((kept, buffer))
    }

    /// Keep `kept` with `buffer` of `staging` bytes. Gives the buffers that go.
    pub fn keep(&mut self, mut kept: Kept, buffer: B, staging: usize) -> Vec<B> {
        if !kept.armed {
            self.forget(kept);
            return vec![buffer];
        }
        if !std::mem::replace(&mut kept.counted, true) {
            self.counts.pages += kept.pieces.len() as u64;
            for p in &kept.pieces {
                *self
                    .pages
                    .entry(p.at / WATCH_PAGE * WATCH_PAGE)
                    .or_default() += 1;
            }
        }
        self.list.push((kept, buffer, staging));
        let mut out = Vec::new();
        while self.list.len() > MAX_KEPT_TARGETS || self.bytes() > MAX_KEPT_TARGET_BYTES {
            let (gone, buffer, _) = self.list.remove(0);
            self.forget(gone);
            out.push(buffer);
        }
        out
    }

    /// `gone` is kept no longer: its pages count no more.
    pub fn forget(&mut self, gone: Kept) {
        if !gone.counted {
            return;
        }
        for p in &gone.pieces {
            let page = p.at / WATCH_PAGE * WATCH_PAGE;
            if let Some(n) = self.pages.get_mut(&page) {
                *n -= 1;
                if *n == 0 {
                    self.pages.remove(&page);
                }
            }
        }
    }

    /// Drop every target (GD7). Gives their buffers.
    pub fn clear(&mut self) -> Vec<B> {
        self.pages.clear();
        self.list.drain(..).map(|(_, buffer, _)| buffer).collect()
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// The pieces that wait to be read again.
    #[cfg(test)]
    pub(super) fn stale(&self) -> usize {
        self.list.iter().map(|(k, ..)| k.stale.len()).sum()
    }

    /// The pages of the targets, each with how many of them have it.
    #[cfg(test)]
    pub(super) fn pages(&self) -> &HashMap<u64, usize> {
        &self.pages
    }

    /// The host's bytes that they take.
    pub fn bytes(&self) -> usize {
        self.list.iter().map(|(k, _, s)| k.bytes(*s)).sum()
    }
}
