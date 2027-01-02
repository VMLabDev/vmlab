//! The dispatches of a compute job on the renderer's device (phase asahi
//! GS2, card GZ14c of `hv/docs/plans/phase-asahi/GS1-GPU.md`, GD9, GD10,
//! GD4, GD7): the [`compute::Dispatcher`] of [`super::VulkanRenderer`].
//!
//! - **A pipeline per translated kernel and local size**, cached by its
//!   SPIR-V, which holds the local size (GD7). Its layout is the uniform
//!   buffer of the kernel's USC words at set 0 and the push constants of a
//!   kernel: the address table, sixteen zero bytes, the global size, the
//!   budget of a thread's steps and the status word
//!   (`translate::KERNEL_PUSH_BYTES`). At [`MAX_KERNEL_PIPELINES`] the cache
//!   is dropped, after the dispatches recorded so far have finished.
//! - **One dispatch per launch** (GD10): the host's group count is the
//!   global size divided by the local size, rounded up, and the guard of the
//!   global size in the kernel stops the threads past it. Dispatches are
//!   recorded into one command buffer with a barrier between each two, so a
//!   launch sees the stores of the launches before it (GD9). A launch of
//!   more groups than `cdm::first_part` gives runs in parts, each its own
//!   submission from its first group (GZ28y: in the push constants,
//!   `translate::PUSH_GROUP_BASE`, so that a part has at most
//!   `cdm::MAX_GROUPS` groups on an axis however many the launch has), sized by the
//!   time of the part before it to `cdm::PART_TARGET_NS` (#1882; #1937:
//!   the device's time, under `cdm::SUBMISSION_BOUND_NS`): one
//!   submission that runs past amdgpu's `lockup_timeout` of 2 s resets the
//!   queue, and the device is lost at the next. A loop of one thread is not
//!   split: each thread has a budget of steps a submission
//!   (`translate::PUSH_BUDGET`), sized by `cdm::next_budget` from the rate
//!   of the submissions before on the device (#1889: it grows back after
//!   fast ones; #1928: the device's time, so the first submission of a
//!   device, whose host time holds the driver's start-up, needs no rule of
//!   its own), and a thread past it sets a status word,
//!   by which the job is refused by name after its submission. #1912: a
//!   kernel whose threads are independent saves such a thread instead, in
//!   a save area of the launch (`cdm::save_bytes`), and the part is
//!   submitted at once and again, resumed, until no thread saved itself,
//!   at most `cdm::MAX_RESUMES` times.
//! - **A wait** submits the command buffer and waits for its fence, as a
//!   fragment job does (`Gpu::wait_for_device`). [`compute::run`] waits before an
//!   indirect launch, whose words it then reads from guest memory, and after
//!   the last launch, before the job's stamp (GD9, GD10).
//! - **The stores reach guest RAM** (GD4) through the import of guest RAM,
//!   which the kernels write by device address, or, for a region that is not
//!   imported, through copies: every page of the context that is not
//!   imported is copied at the first dispatch (at most [`MAX_COPY_PAGES`]),
//!   and at each wait each byte of a copy that a dispatch changed is written
//!   back to its page. The other bytes of the page are left as they are.
//!
//! - **The images of a kernel** (GZ16, GD14): each image a dispatch names
//!   is one storage image of the host for the whole job, found by the
//!   address of its view and its level, so a later launch's load reads what
//!   an earlier one wrote. At its first use the view is read from guest
//!   memory in its layout (`image.rs`) and copied into the image ahead of
//!   the dispatch; at each wait every image a dispatch since the last wait
//!   wrote is copied out and written back in its layout, only the bytes
//!   that differ from guest memory, and the ranges are given to the
//!   renderer, whose texture cache drops what they cover. A launch that
//!   names another view of an image the job holds, in another format or
//!   layout, follows a wait and the drop of the job's images (GZ31o,
//!   `compute::run`), so it reads that view from guest memory. GZ33e:
//!   two uses of one launch that name the same texels in two formats of
//!   one texel size (a mutable-format image) share one host image, made
//!   with a mutable format, each through a view of its own format. At most
//!   [`MAX_JOB_IMAGE_BYTES`] of images a job (GR8). A format the host does
//!   not bind as a storage image is refused by name (GH10). The host image
//!   stays after the job for the next one that names the same view
//!   ([`KeptImages`], card #3001): that job reads the view's guest memory as
//!   before, and uploads the rows whose bytes are not those of the image.
//!
//! - **The rows that a kernel wrote** (card #3010): for an image of
//!   [`RECORD_FROM_BYTES`] and more, the kernel sets a flag for each group of
//!   rows that it stores into (`translate/written.rs`, [`Written`]). A wait
//!   then ends the launches first, reads the flags, and copies and compares
//!   only those rows. An image with a launch that records nothing, or with no
//!   memory for the flags, is copied whole as before, behind the launches in
//!   their own submission.
//!
//! - **The textures of a kernel** (#1843): each texture a dispatch samples
//!   is read from guest memory when the dispatch is recorded, converted to
//!   its host layout (`miptree.rs`, `etc.rs`) and uploaded into a sampled
//!   image of its own ahead of the dispatch, beside its samplers and the
//!   job's sampler heap (GD19), all freed after the wait. `compute::run`
//!   waits before such a dispatch, so guest memory holds what the
//!   dispatches before it stored.
//!
//! Sources: the Vulkan 1.3 specification (compute pipelines, push
//! constants, `vkCmdDispatch`, memory barriers, storage images, copies
//! between buffers and images).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ash::vk;
use vmlab_hv_agx::translate::{
    HEAP_BINDING, KERNEL_PUSH_BYTES, PROBE_BYTES, PROBE_SLOTS_AT, PUSH_GROUP_BASE,
    PUSH_KERNEL_LOOKUP, PUSH_KERNEL_PROBE, PUSH_WRITTEN, SAMPLER_TABLE_BINDING, TABLE_BINDING,
    TEXTURE_BINDING, UNIFORM_BINDING, WRITTEN_ENTRY_BYTES, WRITTEN_FLAGS, WRITTEN_HEIGHT,
    WRITTEN_LAYERS, WRITTEN_SHIFT,
};

use super::super::build_line::{BuildLine, Place};
use super::super::cdm;
use super::super::compute::{self, Dispatch, ImageUse, KernelComputed};
use super::super::draw::TextureUse;
use super::super::image::WrittenImage;
use super::super::miptree::{Band, Bands, Miptree};
use super::super::sampling;
use super::super::shader_list::Slots;
use super::super::spent::Spent;
use super::super::texture::Dimension;
use super::super::uat::{self, UserVm};
use super::{
    Allocation, Gpu, KERNEL_TIMESTAMPS, MarksIn, Table, VkResult, host_module, on_device, vkerr,
};

/// The most bytes the storage images of one job take on the host (GR8).
pub const MAX_JOB_IMAGE_BYTES: usize = 512 << 20;

/// GZ31p (M3), GZ31r: the bytes of `tree` from the image's address that a
/// storage image of the host takes from guest memory and writes back: all
/// of them but for a texel buffer, whose texture descriptor names its count
/// of elements ([`ImageUse::elements`]) and whose last row runs past the
/// buffer into memory that need not map. The width alone is no sign: a real
/// image may be as wide, and it is read whole, so a page of it that does not
/// map names the fault.
fn image_span(u: &ImageUse, tree: &Miptree) -> u64 {
    match u.elements {
        Some(n) => n
            .saturating_mul(u64::from(u.image.shape.element.bytes))
            .min(tree.size),
        None => tree.size,
    }
}

/// The view type of a host storage image of `dimension`.
fn view_type(dimension: Dimension) -> vk::ImageViewType {
    match dimension {
        Dimension::D3 => vk::ImageViewType::TYPE_3D,
        Dimension::D2 => vk::ImageViewType::TYPE_2D,
        _ => vk::ImageViewType::TYPE_2D_ARRAY,
    }
}

/// The one level and `layers` layers of a host storage image.
fn color_range(layers: u32) -> vk::ImageSubresourceRange {
    vk::ImageSubresourceRange {
        aspect_mask: vk::ImageAspectFlags::COLOR,
        base_mip_level: 0,
        level_count: 1,
        base_array_layer: 0,
        layer_count: layers,
    }
}

/// The bytes of an image from which its kernels record the rows they write
/// (card #3010). Under it the copy and the compare of the whole image cost
/// less than the submission more that the record needs: the numbers are in
/// `hv/docs/plans/phase-macos-m1/reports/card-3010.md`.
pub const RECORD_FROM_BYTES: usize = 1 << 20;

/// The most flags of an image, and the power of two of the fewest rows of one.
const MAX_FLAGS: u32 = 1 << 14;
const FLAG_ROWS_SHIFT: u32 = 3;

/// The record of the rows of an image that its kernels wrote (card #3010):
/// what an entry of the kernel's table names, and the flags of it.
struct Written {
    flags: Allocation,
    height: u32,
    layers: u32,
    /// The power of two of the rows of a flag, and the flags of a layer.
    shift: u32,
    row: u32,
}

impl Written {
    /// The shift and the flags of a layer for `layers` of `height` rows.
    fn groups(height: u32, layers: u32) -> (u32, u32) {
        let mut shift = FLAG_ROWS_SHIFT;
        while shift < 31
            && u64::from(height.div_ceil(1 << shift)) * u64::from(layers) > u64::from(MAX_FLAGS)
        {
            shift += 1;
        }
        (shift, height.div_ceil(1 << shift))
    }

    fn len(&self) -> usize {
        self.row as usize * self.layers as usize
    }

    /// The entry of the kernel's table.
    fn entry(&self) -> [u8; WRITTEN_ENTRY_BYTES as usize] {
        let mut out = [0; WRITTEN_ENTRY_BYTES as usize];
        out[..8].copy_from_slice(&self.flags.address.to_le_bytes());
        for (at, v) in [
            (WRITTEN_HEIGHT, self.height),
            (WRITTEN_LAYERS, self.layers),
            (WRITTEN_SHIFT, self.shift),
            (WRITTEN_FLAGS, self.row),
        ] {
            out[at as usize..at as usize + 4].copy_from_slice(&v.to_le_bytes());
        }
        out
    }

    /// The flags set since the last take, cleared.
    ///
    /// # Safety
    ///
    /// No command that writes them is pending.
    unsafe fn take(&self) -> Vec<u32> {
        // SAFETY: the function's contract: the mapping holds `len` words.
        let words =
            unsafe { std::slice::from_raw_parts_mut(self.flags.map.cast::<u32>(), self.len()) };
        let out = words.to_vec();
        words.fill(0);
        out
    }

    /// The rows of `band` that `flags` name, in runs.
    fn runs(&self, flags: &[u32], band: &Band) -> Vec<std::ops::Range<u32>> {
        let mut out: Vec<std::ops::Range<u32>> = Vec::new();
        for group in band.rows.start >> self.shift..=(band.rows.end - 1) >> self.shift {
            if flags[(band.layer * self.row + group) as usize] == 0 {
                continue;
            }
            let rows = (group << self.shift).max(band.rows.start)
                ..((group + 1) << self.shift).min(band.rows.end);
            match out.last_mut() {
                Some(last) if last.end == rows.start => last.end = rows.end,
                _ => out.push(rows),
            }
        }
        out
    }
}

/// A storage image of a job (GZ16): the host image of a view, and what it
/// was made from, so that a later job can take it again (card #3001).
///
/// The image, `now` and `guest` hold the same texels while the image is
/// neither [`HostImage::uploading`] nor [`HostImage::dirty`].
pub(super) struct HostImage {
    image: vk::Image,
    view: vk::ImageView,
    /// The format of `view`, the image's own.
    format: vk::Format,
    /// GZ33e (C1 of GZ33d): the image was made with a mutable format, as
    /// another use of its dispatch names its texels in another format, and
    /// the views of those formats beside `view`.
    mutable: bool,
    views: Vec<(vk::Format, vk::ImageView)>,
    memory: vk::DeviceMemory,
    /// The image's texels in the host's packed form, mapped: what the device
    /// uploads from.
    now: Allocation,
    /// Where the device puts the texels that a dispatch wrote, made for the
    /// first of them.
    back: Option<Allocation>,
    /// The bytes of `tree` in guest memory that `now` is the packed form of.
    guest: Vec<u8>,
    info: WrittenImage,
    tree: Miptree,
    bands: Bands,
    /// GZ31p (M3): the bytes of `tree` from the image's address that are
    /// read and written back; the rest reads zero.
    span: u64,
    extent: vk::Extent3D,
    layers: u32,
    /// The bytes of the level in the packed form.
    len: usize,
    /// An upload is recorded and no submission that holds it has ended.
    uploading: bool,
    /// A dispatch was recorded that writes the image, and it is not written
    /// back.
    dirty: bool,
    /// The record of the rows written (card #3010), of an image that is
    /// large enough for one; whether a dispatch since the last write-back
    /// wrote the image without it; and the flags that the wait found, `None`
    /// where the whole image is copied.
    written: Option<Written>,
    whole: bool,
    found: Option<Vec<u32>>,
}

impl HostImage {
    /// The rows of `band` to copy back and compare.
    fn runs(&self, band: &Band) -> Vec<std::ops::Range<u32>> {
        match (&self.written, &self.found) {
            (Some(w), Some(flags)) => w.runs(flags, band),
            _ => vec![band.rows.clone()],
        }
    }

    /// The bytes of `rows` of `band` in the packed form.
    fn packed(&self, band: &Band, rows: &std::ops::Range<u32>) -> std::ops::Range<usize> {
        let at = |y: u32| band.host.start + (y - band.rows.start) as usize * self.bands.row;
        at(rows.start)..at(rows.end)
    }

    /// The copy of `rows` of layer `layer` between the image and the packed
    /// form at `offset` of a buffer.
    fn rows_copy(
        &self,
        layer: u32,
        rows: &std::ops::Range<u32>,
        offset: usize,
    ) -> vk::BufferImageCopy {
        let three = self.info.dimension == Dimension::D3;
        vk::BufferImageCopy::default()
            .buffer_offset(offset as u64)
            .image_subresource(vk::ImageSubresourceLayers {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                mip_level: 0,
                base_array_layer: if three { 0 } else { layer },
                layer_count: 1,
            })
            .image_offset(vk::Offset3D {
                x: 0,
                y: rows.start as i32,
                z: if three { layer as i32 } else { 0 },
            })
            .image_extent(vk::Extent3D {
                width: self.extent.width,
                height: rows.len() as u32,
                depth: 1,
            })
    }

    /// The copies out of the image into its buffer: the view's level, every
    /// layer, packed as `Miptree::to_host` packs it, or the rows that the
    /// kernels wrote, those that follow one another as one. Their bytes too.
    fn downloads(&self) -> (Vec<vk::BufferImageCopy>, usize) {
        if self.found.is_none() {
            let all = vk::BufferImageCopy::default()
                .image_subresource(vk::ImageSubresourceLayers {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    mip_level: 0,
                    base_array_layer: 0,
                    layer_count: self.layers,
                })
                .image_extent(self.extent);
            return (vec![all], self.len);
        }
        let mut runs: Vec<(u32, std::ops::Range<u32>, usize)> = Vec::new();
        for band in &self.bands.list {
            for rows in self.runs(band) {
                match runs.last_mut() {
                    Some((layer, last, _)) if *layer == band.layer && last.end == rows.start => {
                        last.end = rows.end;
                    }
                    _ => {
                        let at = self.packed(band, &rows).start;
                        runs.push((band.layer, rows, at));
                    }
                }
            }
        }
        let bytes = runs.iter().map(|(_, r, _)| r.len() * self.bands.row).sum();
        let copies = runs
            .iter()
            .map(|(layer, r, at)| self.rows_copy(*layer, r, *at));
        (copies.collect(), bytes)
    }

    /// The host's bytes behind the image: its own, the mapped buffers and
    /// the copy of guest memory.
    fn bytes(&self) -> usize {
        let flags = self.written.as_ref().map_or(0, |w| 4 * w.len());
        self.len * (2 + usize::from(self.back.is_some())) + self.guest.len() + flags
    }

    /// Whether the image can be taken again. One that a failed job left half
    /// done cannot, nor one with texels past the bytes that are read
    /// ([`image_span`]), which read zero in each job.
    fn settled(&self) -> bool {
        !self.uploading && !self.dirty && self.span == self.tree.size
    }
}

/// The most bytes of the host that the images kept between jobs take, and the
/// most of them (GR8). The window server's kernels work on images of up to
/// 121 MiB, two in turn, and one with its copies ([`HostImage::bytes`]) takes
/// four times that.
pub const MAX_KEPT_IMAGE_BYTES: usize = 1 << 30;
pub const MAX_KEPT_IMAGES: usize = 64;

/// The storage images of the compute jobs so far, the one used last at the
/// end (card #3001). A job that takes one reads all its bytes in guest memory
/// and compares them with those the image was made from
/// ([`UserVm::refresh`]), and uploads the rows of those that differ. So it
/// does not matter who wrote them, the guest's CPU, another job, a device or
/// the display: nothing has to say that it did, and an image is never older
/// than the read that each job made before. For the same reason the context
/// is not part of what names an image.
pub(super) struct KeptImages {
    list: Vec<HostImage>,
    /// [`MAX_KEPT_IMAGE_BYTES`], less in a test.
    pub(super) limit: usize,
    /// [`RECORD_FROM_BYTES`], another in a test: `usize::MAX` for no record.
    pub(super) record_from: usize,
    /// The new images that a test has refused.
    #[cfg(test)]
    pub(super) refuse: std::sync::atomic::AtomicUsize,
}

impl Default for KeptImages {
    fn default() -> Self {
        Self {
            list: Vec::new(),
            limit: MAX_KEPT_IMAGE_BYTES,
            record_from: RECORD_FROM_BYTES,
            #[cfg(test)]
            refuse: Default::default(),
        }
    }
}

impl KeptImages {
    pub(super) fn len(&self) -> usize {
        self.list.len()
    }

    /// The host's bytes that they take.
    pub(super) fn bytes(&self) -> usize {
        self.list.iter().map(HostImage::bytes).sum()
    }

    /// Take the image of `info`, its first `span` bytes read, that can have
    /// views of other formats where `mutable` asks for it.
    fn take(&mut self, info: &WrittenImage, span: u64, mutable: bool) -> Option<HostImage> {
        let at = self
            .list
            .iter()
            .position(|h| h.info == *info && h.span == span && (h.mutable || !mutable))?;
        Some(self.list.remove(at))
    }

    /// Keep `h`, and give those that go for it: one of the same view, and
    /// those not used for longest past the bounds.
    fn keep(&mut self, h: HostImage) -> Vec<HostImage> {
        let same = |k: &HostImage| k.info == h.info && k.span == h.span;
        let mut out: Vec<HostImage> = Vec::new();
        while let Some(at) = self.list.iter().position(same) {
            out.push(self.list.remove(at));
        }
        self.list.push(h);
        while self.list.len() > MAX_KEPT_IMAGES || self.bytes() > self.limit {
            out.push(self.list.remove(0));
        }
        out
    }
}

/// The host's time of one compute job by part (card #3001), for the log and
/// the measurement: the storage images and the textures at the start, the
/// submissions, and the write-back of the images.
#[derive(Clone, Copy, Debug, Default)]
pub struct Parts {
    /// The storage images the job took, and those of them that a job before
    /// it left.
    pub images: usize,
    pub kept: usize,
    /// The bytes of texels uploaded, and those written back, by whole rows.
    pub uploaded: usize,
    pub stored: usize,
    /// The bytes of texels copied out of the images after the launches (card
    /// #3010).
    pub copied: usize,
    /// The host images and their buffers made.
    pub make: Duration,
    /// Guest memory read, and compared with what a kept image was made from.
    pub read: Duration,
    /// The conversion to the host's packed form.
    pub convert: Duration,
    /// The textures the kernels sample: all of these.
    pub textures: Duration,
    /// Their count and their bytes in the guest's layout, and the parts of
    /// that time (card #3581): guest memory read, the conversion, and the host
    /// images with their upload buffers. What the thread spent beside it tells
    /// work from a wait.
    pub sampled: usize,
    pub sampled_bytes: u64,
    pub sampled_read: Duration,
    pub sampled_convert: Duration,
    pub sampled_make: Duration,
    pub sampled_spent: Spent,
    /// The submissions, which hold the device's copies: the host's time,
    /// and the device's.
    pub run: Duration,
    pub device: Duration,
    /// The result compared with what the image held, the rows that changed
    /// converted back, and their bytes written to guest memory.
    pub store: Duration,
}

impl std::fmt::Display for Parts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let us = |d: Duration| d.as_micros();
        write!(
            f,
            "{} image(s), {} kept, {} KiB uploaded, {} KiB copied back, {} KiB stored: make {} us, read {} us, conversion {} us, textures {} us ({} of {} KiB: read {} us, conversion {} us, make {} us; {}), submissions {} us ({} us on the device), store {} us",
            self.images,
            self.kept,
            self.uploaded >> 10,
            self.copied >> 10,
            self.stored >> 10,
            us(self.make),
            us(self.read),
            us(self.convert),
            us(self.textures),
            self.sampled,
            self.sampled_bytes >> 10,
            us(self.sampled_read),
            us(self.sampled_convert),
            us(self.sampled_make),
            self.sampled_spent,
            us(self.run),
            us(self.device),
            us(self.store)
        )
    }
}

/// Add the time since `from` to `part`, and start the next part.
fn lap(from: &mut Instant, part: &mut Duration) {
    let now = Instant::now();
    *part += now - *from;
    *from = now;
}

/// The most kernel pipelines the renderer keeps (GR8, GD7). One job of the
/// macOS desktop brought about 40 new ones to the 39 it had (card #3180).
pub const MAX_KERNEL_PIPELINES: usize = 128;
/// The same for the pipelines that resume saved threads (card #3221).
const MAX_RESUMING_PIPELINES: usize = 32;

/// A build of a kernel's pipeline that takes longer gets a line at WARN with
/// its size (card #3180): the thread that made the call stands for that time.
pub const SLOW_BUILD: Duration = Duration::from_millis(250);

/// The most threads that build the pipelines of one job's kernels at the same
/// time, and the stack of each: the 2 MiB of a Rust thread are little for a
/// compiler that recurses through a large kernel (card #3180).
pub const BUILD_THREADS: usize = 8;
pub const BUILD_STACK: usize = 8 << 20;

/// The same for the kernels of a compute job, which are built while its first
/// launches run (stop G3120, card #3942): half of the host's CPUs, within these
/// two. 112 kernels took 40 s of builds, so 8 threads alone needed the 5 s that
/// the guest gives the job.
const KERNEL_BUILD_THREADS: std::ops::RangeInclusive<usize> = BUILD_THREADS..=16;

/// How long a launch waits for the build of its kernel before it looks whether
/// the firmware stops the job.
const BUILD_LOOK: Duration = Duration::from_millis(5);

/// A kernel whose pipeline is built on another thread.
pub(super) struct KernelBuild {
    /// Where its first launch is, for the log.
    at: u64,
    spirv: Vec<u32>,
    slots: Slots,
    recipe: Arc<super::super::shader_list::Recipe>,
}

/// The descriptors that a pool of sets has, or a launch needs: of uniform
/// buffers, storage images, sampled images and samplers.
type Descriptors = [u32; 4];

const DESCRIPTOR_TYPES: [vk::DescriptorType; 4] = [
    vk::DescriptorType::UNIFORM_BUFFER,
    vk::DescriptorType::STORAGE_IMAGE,
    vk::DescriptorType::SAMPLED_IMAGE,
    vk::DescriptorType::SAMPLER,
];

/// The sets of one descriptor pool, and its descriptors: room for the launches
/// between two waits of most jobs. A launch that needs more has a pool of its own
/// size.
const POOL_SETS: u32 = 32;
const POOL_DESCRIPTORS: Descriptors = [POOL_SETS, 64, 256, 256];

/// A descriptor pool of the launches of a job, and what is left of it.
struct SetPool {
    pool: vk::DescriptorPool,
    most: Descriptors,
    sets: u32,
    left: Descriptors,
}

impl SetPool {
    fn of(pool: vk::DescriptorPool, most: Descriptors) -> Self {
        Self {
            pool,
            most,
            sets: POOL_SETS,
            left: most,
        }
    }

    /// Take the room of one set of `needs`: whether there was enough.
    fn take(&mut self, needs: Descriptors) -> bool {
        let fits = self.left.iter().zip(needs).all(|(left, n)| *left >= n);
        if self.sets == 0 || !fits {
            return false;
        }
        self.sets -= 1;
        for (left, n) in self.left.iter_mut().zip(needs) {
            *left -= n;
        }
        true
    }
}

/// The kernels that are built beside the launches, and since when.
#[derive(Default)]
pub(super) struct KernelBuilds {
    line: BuildLine<KernelBuild, KernelPipeline>,
    /// The start of the builds, how many were done since, and the time that they
    /// took one after the other.
    since: Option<Instant>,
    built: usize,
    alone: Duration,
    /// The most that were not built when a launch had its kernel.
    #[cfg(test)]
    pub(super) left: usize,
    /// The time that each build takes longer.
    #[cfg(test)]
    pub(super) longer: Duration,
}

/// The most pages of a context that the fallback of GD4 copies for a compute
/// job (GR8): 64 MiB.
pub const MAX_COPY_PAGES: usize = 4096;

/// The Vulkan objects of a translated kernel (GD7: cached).
#[derive(Clone, Copy)]
pub(super) struct KernelPipeline {
    module: vk::ShaderModule,
    set_layout: vk::DescriptorSetLayout,
    layout: vk::PipelineLayout,
    pipeline: vk::Pipeline,
}

/// The dispatches of one compute job, recorded and run on `gpu`.
pub(super) struct Dispatches<'a> {
    gpu: &'a mut Gpu,
    slot: u32,
    /// The address table and the copies, made at the first dispatch.
    table: Option<Table>,
    /// The copies as they were at the last wait, to find what a dispatch
    /// changed.
    before: Vec<u8>,
    zero: Option<Allocation>,
    /// The word a thread past its budget of steps sets (#1882,
    /// `translate::PUSH_STATUS`), made with the zero bytes.
    status: Option<Allocation>,
    /// The addresses of the launches recorded since the last submission,
    /// which a refusal names.
    launches: Vec<u64>,
    /// The save area of the job's launches (#1912): zeros, but for what the
    /// threads of the launch that runs have saved.
    save: Option<Allocation>,
    /// How many of its first bytes are zeros only after the device fills them.
    save_used: u64,
    /// The command buffer whose submission has ended, for the next one: a new
    /// one takes up to 0.8 ms of the host on the RTX 5090 (stop G3120).
    ended: vk::CommandBuffer,
    /// The command buffer being recorded, and how many dispatches it holds.
    cb: vk::CommandBuffer,
    recorded: usize,
    /// GZ31o (M2): a part of a launch was submitted since the last wait
    /// (#1882, #1912), so the wait has images and copies to write back
    /// even when no command buffer is left to submit.
    submitted: bool,
    /// The submissions of this job so far, over its waits (GD32).
    job_submissions: u64,
    /// The uniform buffers of the recorded dispatches: freed after the wait.
    held: Vec<Allocation>,
    /// The pools of their descriptor sets, the last with room for more. One is
    /// kept over the waits of the job.
    pools: Vec<SetPool>,
    /// The sampled images and samplers of the recorded dispatches (#1843):
    /// freed after the wait.
    textures: Vec<(vk::Image, vk::ImageView, vk::DeviceMemory)>,
    samplers: Vec<vk::Sampler>,
    /// The host bytes of those sampled images, held until the wait: at
    /// most [`sampling::MAX_JOB_TEXTURE_BYTES`] (GR8).
    texture_bytes: u64,
    /// The storage images of the job, by the address of the view's first
    /// layer and its level (GZ16).
    images: HashMap<(u64, u32), HostImage>,
    image_bytes: usize,
    /// The guest physical ranges of the images written back, which the
    /// renderer's texture cache drops.
    pub(super) written: Vec<(u64, u64)>,
    /// A dispatch of the job held a `store` (GD14).
    pub(super) stores: bool,
    /// The pages that the dispatches with an address table freed since stored
    /// into (card #3215).
    marked: Vec<u64>,
    /// GZ28v: the probe's buffer of the probe recorded since the last
    /// wait, mapped, and its bytes once the wait has run; and the miss
    /// count of each real launch with a table since the last wait, by its
    /// address.
    probe_map: Option<*mut u8>,
    probe_bytes: Option<Vec<u8>>,
    misses: Vec<(u64, *mut u8, vmlab_hv_agx::translate::Dependence)>,
    parts: Parts,
}

impl<'a> Dispatches<'a> {
    pub(super) fn new(gpu: &'a mut Gpu, slot: u32) -> Self {
        Self {
            gpu,
            slot,
            table: None,
            before: Vec::new(),
            zero: None,
            status: None,
            launches: Vec::new(),
            save: None,
            save_used: 0,
            ended: vk::CommandBuffer::null(),
            cb: vk::CommandBuffer::null(),
            recorded: 0,
            submitted: false,
            job_submissions: 0,
            held: Vec::new(),
            pools: Vec::new(),
            textures: Vec::new(),
            samplers: Vec::new(),
            texture_bytes: 0,
            images: HashMap::new(),
            image_bytes: 0,
            written: Vec::new(),
            stores: false,
            marked: Vec::new(),
            probe_map: None,
            probe_bytes: None,
            misses: Vec::new(),
            parts: Parts::default(),
        }
    }

    /// The guest physical address of each page that the dispatches stored into
    /// by address (card #3215). No command is pending.
    pub(super) fn stored(&mut self) -> Vec<u64> {
        // SAFETY: every submit is waited for.
        unsafe { self.free_table() };
        std::mem::take(&mut self.marked)
    }

    /// Free the address table, whose marks are taken before. No command is
    /// pending.
    unsafe fn free_table(&mut self) {
        // SAFETY: the function's contract, and a table of this device.
        unsafe {
            if let Some(table) = self.table.take() {
                self.marked.extend(table.stored().unwrap_or_default());
                self.gpu.free_table(table);
            }
        }
    }

    /// Free what the job made, and give its time by part. No command is
    /// pending: every submit is waited for.
    pub(super) fn release(mut self) -> Parts {
        // SAFETY: handles of this device that no pending command uses.
        unsafe {
            self.drop_recorded();
            if self.ended != vk::CommandBuffer::null() {
                let buffers = [self.ended];
                self.gpu
                    .device
                    .free_command_buffers(self.gpu.pool, &buffers);
            }
            for pool in self.pools.drain(..) {
                self.gpu.device.destroy_descriptor_pool(pool.pool, None);
            }
            self.free_table();
            if let Some(zero) = self.zero.take() {
                self.gpu.free(&zero);
            }
            if let Some(status) = self.status.take() {
                self.gpu.free(&status);
            }
            if let Some(save) = self.save.take() {
                #[cfg(test)]
                {
                    let bytes = std::slice::from_raw_parts(save.map, save.bytes as usize);
                    let zeros = &bytes[self.save_used as usize..];
                    self.gpu.save_areas.1 &= zeros.iter().all(|b| *b == 0);
                }
                self.gpu.free(&save);
            }
            self.leave_images();
        }
        self.parts
    }

    /// Give up the images of the job: a later dispatch or job takes one again
    /// once it has compared it with guest memory. No command is pending.
    unsafe fn leave_images(&mut self) {
        for (_, h) in self.images.drain() {
            let gone = if h.settled() {
                self.gpu.kept_images.keep(h)
            } else {
                vec![h]
            };
            for h in gone {
                // SAFETY: the function's contract.
                unsafe { self.gpu.destroy_image(&h) };
            }
        }
    }

    /// Free the command buffer and the objects of its dispatches.
    unsafe fn drop_recorded(&mut self) {
        // SAFETY: the function's contract: handles of this device that no
        // pending command uses.
        unsafe {
            self.end_commands();
            for (n, pool) in std::mem::take(&mut self.pools).into_iter().enumerate() {
                let flags = vk::DescriptorPoolResetFlags::empty();
                let d = &self.gpu.device;
                if n == 0 && d.reset_descriptor_pool(pool.pool, flags).is_ok() {
                    self.pools.push(SetPool::of(pool.pool, pool.most));
                } else {
                    d.destroy_descriptor_pool(pool.pool, None);
                }
            }
            for allocation in self.held.drain(..) {
                self.gpu.free(&allocation);
            }
            for made in self.textures.drain(..) {
                self.gpu.destroy_made(made);
            }
            for sampler in self.samplers.drain(..) {
                self.gpu.device.destroy_sampler(sampler, None);
            }
            self.texture_bytes = 0;
            self.recorded = 0;
            self.submitted = false;
            self.launches.clear();
            self.probe_map = None;
            self.misses.clear();
        }
    }

    /// Put the command buffer aside for the next submission of the job. Nothing
    /// that is recorded in it runs again.
    unsafe fn end_commands(&mut self) {
        let cb = std::mem::take(&mut self.cb);
        if cb == vk::CommandBuffer::null() {
            return;
        }
        let before = std::mem::replace(&mut self.ended, cb);
        if before != vk::CommandBuffer::null() {
            let d = &self.gpu.device;
            // SAFETY: the function's contract: no pending command uses it.
            unsafe { d.free_command_buffers(self.gpu.pool, &[before]) };
        }
    }

    /// A descriptor set of `layout`, which has `needs`.
    unsafe fn descriptor_set(
        &mut self,
        layout: vk::DescriptorSetLayout,
        needs: Descriptors,
    ) -> VkResult<vk::DescriptorSet> {
        let d = &self.gpu.device;
        if !self.pools.last_mut().is_some_and(|p| p.take(needs)) {
            let most = std::array::from_fn(|n| POOL_DESCRIPTORS[n].max(needs[n]));
            let size = |(ty, count)| vk::DescriptorPoolSize {
                ty,
                descriptor_count: count,
            };
            let sizes: Vec<_> = DESCRIPTOR_TYPES.into_iter().zip(most).map(size).collect();
            let info = vk::DescriptorPoolCreateInfo::default()
                .max_sets(POOL_SETS)
                .pool_sizes(&sizes);
            // SAFETY: the function's contract: a handle of this live device.
            let pool = unsafe { d.create_descriptor_pool(&info, None) };
            let mut pool = SetPool::of(pool.map_err(vkerr("vkCreateDescriptorPool"))?, most);
            pool.take(needs);
            self.pools.push(pool);
            #[cfg(test)]
            {
                self.gpu.set_pools += 1;
            }
        }
        let layouts = [layout];
        let info = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(self.pools.last().expect("made above").pool)
            .set_layouts(&layouts);
        // SAFETY: the function's contract, and the pool has room for the set.
        let sets = unsafe { d.allocate_descriptor_sets(&info) };
        Ok(sets.map_err(vkerr("vkAllocateDescriptorSets"))?[0])
    }

    /// The address of `bytes` bytes of zeros where the threads of a launch save
    /// themselves (#1912). One area serves every launch of a job (stop G3120):
    /// only a thread that saves itself writes there, and the next launch that
    /// takes the area fills it with zeros again then. It was made and filled for
    /// each launch before, and that of 58,368 threads is 36 MiB. The device
    /// fills it, in its own memory where it has some.
    unsafe fn save_area(&mut self, bytes: u64) -> VkResult<u64> {
        // SAFETY: the function's contract. What is recorded may still use a
        // smaller area, which is freed after the wait. Nothing that is recorded
        // or pending uses the bytes that are filled: a launch whose threads
        // saved themselves was waited for.
        unsafe {
            if self.save.as_ref().is_none_or(|a| a.bytes < bytes) {
                let size = bytes.next_power_of_two();
                let reads = self.gpu.shader_reads();
                let area = self.gpu.overwritten_buffer(size, reads)?;
                self.save_used = area.bytes;
                self.held.extend(self.save.replace(area));
                #[cfg(test)]
                {
                    self.gpu.save_areas.0 += 1;
                }
            }
            let cb = match self.save_used {
                0 => None,
                _ => Some(self.begin()?),
            };
            let area = self.save.as_ref().expect("made above");
            if let Some(cb) = cb {
                let d = &self.gpu.device;
                d.cmd_fill_buffer(cb, area.buffer, 0, self.save_used, 0);
                let filled = vk::MemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::SHADER_READ | vk::AccessFlags::SHADER_WRITE);
                d.cmd_pipeline_barrier(
                    cb,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::DependencyFlags::empty(),
                    &[filled],
                    &[],
                    &[],
                );
                self.save_used = 0;
            }
            Ok(area.address)
        }
    }

    /// The address table of the job's context and the zero bytes, at the
    /// first dispatch.
    unsafe fn tables(&mut self, users: &UserVm) -> VkResult<(u64, u64)> {
        // SAFETY: the function's contract: handles of this live device.
        unsafe {
            if self.table.is_none() {
                let marks = match self.gpu.features.own_memory {
                    true => MarksIn::Card,
                    false => MarksIn::Host,
                };
                let table = self
                    .gpu
                    .table(users, self.slot, |_| true, MAX_COPY_PAGES, marks)?;
                if let Some(copies) = &table.copies {
                    let len = table.copied.len() * uat::PAGE as usize;
                    self.before = std::slice::from_raw_parts(copies.map, len).to_vec();
                }
                self.table = Some(table);
            }
            if self.zero.is_none() {
                let zero = self.gpu.host_buffer(16)?;
                std::ptr::write_bytes(zero.map, 0, 16);
                self.zero = Some(zero);
            }
            if self.status.is_none() {
                let status = self.gpu.host_buffer(16)?;
                std::ptr::write_bytes(status.map, 0, 16);
                self.status = Some(status);
            }
            Ok((
                self.table.as_ref().unwrap().table.address,
                self.zero.as_ref().unwrap().address,
            ))
        }
    }

    /// Write back each byte of a copy that a dispatch changed (GD4's
    /// fallback), and remember the copies as they are now.
    unsafe fn write_back(&mut self, users: &UserVm) -> VkResult<()> {
        let Some(table) = &self.table else {
            return Ok(());
        };
        // SAFETY: the copies' mapping holds a page for each copied page,
        // and no command is pending.
        unsafe { super::write_back_copies(users, table, &mut self.before) }
    }

    /// The pipeline of `dispatch`'s kernel, from the cache or made.
    unsafe fn pipeline(
        &mut self,
        users: &mut UserVm,
        dispatch: &Dispatch,
    ) -> VkResult<KernelPipeline> {
        if let Some(k) = self.gpu.kernels.get(&dispatch.spirv) {
            return Ok(*k);
        }
        // SAFETY: the function's contract.
        if unsafe { self.gpu.wait_for_kernel(&dispatch.spirv)? } {
            return Ok(self.gpu.kernels[&dispatch.spirv]);
        }
        // SAFETY: the function's contract.
        unsafe { self.make_room(users, 1)? };
        let started = Instant::now();
        let layout = slots_of(dispatch);
        let waited = self.gpu.waited();
        // SAFETY: the function's contract.
        let k = unsafe { self.gpu.kernel_pipeline(&dispatch.spirv, &layout)? };
        drop(waited);
        slow_build(dispatch.at, dispatch.spirv.len(), started.elapsed());
        self.gpu
            .kernel_built(&dispatch.recipe, &dispatch.spirv, layout);
        self.gpu.kernels.insert(dispatch.spirv.clone(), k);
        Ok(k)
    }

    /// The pipeline that resumes the threads which a submission of
    /// `dispatch` saved (card #3221), from its cache or made. Its set and
    /// push constants are those of the first one. The caller has waited for
    /// every submission and recorded nothing since, so a full cache is
    /// dropped at once.
    unsafe fn resuming_pipeline(&mut self, dispatch: &Dispatch) -> VkResult<KernelPipeline> {
        let what = |e: String| format!("the launch at {:#x}: {e}", dispatch.at);
        let resuming = dispatch.resuming.as_ref();
        let resuming =
            resuming.ok_or_else(|| what("no module resumes its saved threads (G1431)".into()))?;
        let spirv = resuming.spirv().map_err(what)?;
        if let Some(k) = self.gpu.resuming.get(spirv) {
            return Ok(*k);
        }
        if self.gpu.resuming.len() >= MAX_RESUMING_PIPELINES {
            for old in std::mem::take(&mut self.gpu.resuming).into_values() {
                // SAFETY: handles of this device that no pending command uses.
                unsafe { self.gpu.destroy_kernel(&old) };
            }
        }
        let started = Instant::now();
        // SAFETY: the function's contract.
        let k = unsafe { self.gpu.kernel_pipeline(spirv, &slots_of(dispatch))? };
        slow_build(dispatch.at, dispatch.spirv.len(), started.elapsed());
        self.gpu.resuming.insert(spirv.to_vec(), k);
        Ok(k)
    }

    /// Room in the cache of pipelines for `count` more.
    ///
    /// GR8: a full cache is dropped (GD7), once no recorded dispatch uses it.
    unsafe fn make_room(&mut self, users: &mut UserVm, count: usize) -> VkResult<()> {
        use compute::Dispatcher;
        let made = self.gpu.kernels.len() + self.gpu.kernel_builds.line.len();
        if made + count <= MAX_KERNEL_PIPELINES {
            return Ok(());
        }
        if self.recorded != 0 {
            self.wait(users)?;
        }
        for old in std::mem::take(&mut self.gpu.kernels).into_values() {
            // SAFETY: handles of this device that no pending command uses.
            unsafe { self.gpu.destroy_kernel(&old) };
        }
        Ok(())
    }

    /// The command buffer, begun when there is none.
    unsafe fn begin(&mut self) -> VkResult<vk::CommandBuffer> {
        if self.cb != vk::CommandBuffer::null() {
            return Ok(self.cb);
        }
        // SAFETY: the function's contract: handles of this live device.
        unsafe {
            let d = &self.gpu.device;
            let cb = match std::mem::take(&mut self.ended) {
                cb if cb != vk::CommandBuffer::null() => {
                    // Freed with the job when the reset fails.
                    self.ended = cb;
                    d.reset_command_buffer(cb, vk::CommandBufferResetFlags::empty())
                        .map_err(vkerr("vkResetCommandBuffer"))?;
                    self.ended = vk::CommandBuffer::null();
                    cb
                }
                _ => {
                    let info = vk::CommandBufferAllocateInfo::default()
                        .command_pool(self.gpu.pool)
                        .level(vk::CommandBufferLevel::PRIMARY)
                        .command_buffer_count(1);
                    #[cfg(test)]
                    {
                        self.gpu.kernel_commands += 1;
                    }
                    d.allocate_command_buffers(&info)
                        .map_err(vkerr("vkAllocateCommandBuffers"))?[0]
                }
            };
            self.cb = cb;
            d.begin_command_buffer(
                cb,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )
            .map_err(vkerr("vkBeginCommandBuffer"))?;
            // #1916: the device's time of the submission starts here.
            self.gpu.time_from(cb, KERNEL_TIMESTAMPS);
            Ok(cb)
        }
    }

    /// The view of the storage image of `u`: the job's, or made, read from
    /// guest memory and its upload recorded into the command buffer.
    ///
    /// GZ33e (C1 of GZ33d): `mutable` when another use of the dispatch
    /// names the same texels in another format ([`WrittenImage::same_texels`]):
    /// the image is made with a mutable format, and each such use gets a
    /// view of its own format onto the same bytes.
    unsafe fn host_image(
        &mut self,
        users: &mut UserVm,
        u: &ImageUse,
        mutable: bool,
    ) -> VkResult<vk::ImageView> {
        let key = (u.image.address, u.image.level);
        let what =
            |e: String| format!("the image at {:#x} (slot {}): {e}", u.image.address, u.slot);
        if let Some(h) = self.images.get_mut(&key) {
            // GZ31o: `compute::run` writes back and forgets the images
            // before a launch that views one in another format or layout
            // (`WrittenImage::aliases`), so two views here are two
            // descriptors of one launch. GZ33e: views of the same texels in
            // two formats share the host image, each through a view of its
            // format; any other difference is refused.
            if !h.info.same_texels(&u.image) {
                return Err(what(
                    "two descriptors of one launch name it with two layouts".into(),
                ));
            }
            let format = u.image.storage_format().map_err(what)?;
            let view = if format == h.format {
                h.view
            } else if let Some(&(_, v)) = h.views.iter().find(|(f, _)| *f == format) {
                v
            } else {
                if !h.mutable {
                    return Err(what(format!(
                        "two descriptors of one launch name it in {:?} and {format:?}, and its host image was made in one format",
                        h.format
                    )));
                }
                // SAFETY: the function's contract: handles of this live
                // device, the image made with a mutable format.
                let v = unsafe {
                    let props = self
                        .gpu
                        .instance
                        .get_physical_device_format_properties(self.gpu.physical, format);
                    if !props
                        .optimal_tiling_features
                        .contains(vk::FormatFeatureFlags::STORAGE_IMAGE)
                    {
                        return Err(what(format!(
                            "{} binds no storage image of {format:?} (GH10)",
                            self.gpu.name
                        )));
                    }
                    self.gpu
                        .device
                        .create_image_view(
                            &vk::ImageViewCreateInfo::default()
                                .image(h.image)
                                .view_type(view_type(u.image.dimension))
                                .format(format)
                                .subresource_range(color_range(h.layers)),
                            None,
                        )
                        .map_err(|e| what(format!("the image's view in {format:?}: {e}")))?
                };
                h.views.push((format, v));
                v
            };
            if u.written {
                // SAFETY: the function's contract.
                unsafe { self.gpu.back_buffer(h).map_err(what)? };
                h.dirty = true;
            }
            return Ok(view);
        }
        if !self.gpu.features.storage_without_format {
            return Err(what(format!(
                "{} reads and writes no storage image without a format (GH10)",
                self.gpu.name
            )));
        }
        let format = u.image.storage_format().map_err(what)?;
        // GZ28j (F9): the span ends at the view's level, which a one-level
        // view near the end of an image does not read past.
        let tree = u
            .image
            .miptree()
            .map_err(what)?
            .through_level(u.image.level);
        let (_, layers) = u.image.extent(&tree);
        let (_, len) = u.image.view_range(&tree);
        if self.image_bytes + len > MAX_JOB_IMAGE_BYTES {
            return Err(what(format!(
                "the images of the job take more than {MAX_JOB_IMAGE_BYTES} bytes (GR8)"
            )));
        }
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds; the command buffer is waited for
        // before any object it uses is freed.
        unsafe {
            let props = self
                .gpu
                .instance
                .get_physical_device_format_properties(self.gpu.physical, format);
            let need = vk::FormatFeatureFlags::STORAGE_IMAGE
                | vk::FormatFeatureFlags::TRANSFER_SRC
                | vk::FormatFeatureFlags::TRANSFER_DST;
            if !props.optimal_tiling_features.contains(need) {
                return Err(what(format!(
                    "{} binds no storage image of {format:?} (GH10)",
                    self.gpu.name
                )));
            }
            let span = image_span(u, &tree);
            let mut from = Instant::now();
            let made = self.gpu.kept_images.take(&u.image, span, mutable);
            let kept = made.is_some();
            // The parts of guest memory that the image does not hold yet.
            let (mut h, changed) = match made {
                Some(mut h) => match users.refresh(self.slot, u.image.address, &mut h.guest) {
                    Ok(changed) => (h, changed),
                    Err(f) => {
                        self.gpu.destroy_image(&h);
                        return Err(what(f.to_string()));
                    }
                },
                None => {
                    let mut guest = vec![0u8; tree.size as usize];
                    users
                        .read(self.slot, u.image.address, &mut guest[..span as usize])
                        .map_err(|f| what(f.to_string()))?;
                    lap(&mut from, &mut self.parts.read);
                    let all = 0..guest.len();
                    // The images kept for later jobs give way to this one.
                    let h = match self.gpu.make_image(u, format, mutable, &tree, span) {
                        Err(e) if self.gpu.kept_images.len() != 0 => {
                            log::debug!("apple/agx: {e}: the kept images are dropped");
                            self.gpu.drop_kept_images();
                            self.gpu.make_image(u, format, mutable, &tree, span)
                        }
                        made => made,
                    };
                    let h = HostImage {
                        guest,
                        ..h.map_err(what)?
                    };
                    lap(&mut from, &mut self.parts.make);
                    log::debug!(
                        "apple/agx: a storage image of {}x{}x{}, {} layers, {} bytes a pixel, {:?}, {} bytes",
                        h.extent.width,
                        h.extent.height,
                        h.extent.depth,
                        h.layers,
                        h.info.shape.element.bytes,
                        h.info.shape.tiling,
                        h.len
                    );
                    (h, vec![all])
                }
            };
            lap(&mut from, &mut self.parts.read);
            if u.written
                && let Err(e) = self.gpu.back_buffer(&mut h)
            {
                self.gpu.destroy_image(&h);
                return Err(what(e));
            }
            self.parts.images += 1;
            self.parts.kept += usize::from(kept);
            h.dirty = u.written;
            // The rows of the parts that changed, and their copies into the
            // image.
            let now = std::slice::from_raw_parts_mut(h.now.map, len);
            let mut copies = Vec::new();
            for band in &h.bands.list {
                let meets = |c: &std::ops::Range<usize>| {
                    c.start < band.guest.end && band.guest.start < c.end
                };
                if !changed.iter().any(meets) {
                    continue;
                }
                let host = &mut now[band.host.clone()];
                h.tree.band_to_host(&h.bands, band, &h.guest, host);
                self.parts.uploaded += band.host.len();
                copies.push(h.rows_copy(band.layer, &band.rows, band.host.start));
            }
            lap(&mut from, &mut self.parts.convert);
            h.uploading = !copies.is_empty() || !kept;
            let (image, view, buffer) = (h.image, h.view, h.now.buffer);
            self.image_bytes += len;
            self.images.insert(key, h);
            if kept && copies.is_empty() {
                return Ok(view);
            }
            // The upload, ahead of the dispatch: to the image in the
            // general layout, which the kernel and the copies use. A kept
            // image is in it, and its other rows stay.
            let cb = self.begin()?;
            let d = &self.gpu.device;
            let to_dst = vk::ImageMemoryBarrier::default()
                .src_access_mask(vk::AccessFlags::empty())
                .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                .old_layout(if kept {
                    vk::ImageLayout::GENERAL
                } else {
                    vk::ImageLayout::UNDEFINED
                })
                .new_layout(vk::ImageLayout::GENERAL)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .image(image)
                .subresource_range(color_range(layers));
            d.cmd_pipeline_barrier(
                cb,
                vk::PipelineStageFlags::TOP_OF_PIPE,
                vk::PipelineStageFlags::TRANSFER,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[to_dst],
            );
            d.cmd_copy_buffer_to_image(cb, buffer, image, vk::ImageLayout::GENERAL, &copies);
            let to_kernel = to_dst
                .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                .dst_access_mask(vk::AccessFlags::SHADER_READ | vk::AccessFlags::SHADER_WRITE)
                .old_layout(vk::ImageLayout::GENERAL);
            d.cmd_pipeline_barrier(
                cb,
                vk::PipelineStageFlags::TRANSFER,
                vk::PipelineStageFlags::COMPUTE_SHADER,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[to_kernel],
            );
            Ok(view)
        }
    }

    /// Card #3010: the table of the record of `dispatch`, whose images the job
    /// holds: an entry for each image that it stores into, one that records
    /// nothing where the image is copied whole; empty when no image has a
    /// record. An image that the dispatch writes with no record is marked so.
    unsafe fn written_table(&mut self, dispatch: &Dispatch) -> Vec<u8> {
        let mut table = vec![0; dispatch.recorded.len() * WRITTEN_ENTRY_BYTES as usize];
        let mut any = false;
        for u in dispatch.images.iter().filter(|u| u.written) {
            let Some(h) = self.images.get_mut(&(u.image.address, u.image.level)) else {
                continue;
            };
            // SAFETY: the function's contract: this live device.
            unsafe { self.gpu.record_buffer(h) };
            let place = dispatch.recorded.iter().position(|slot| *slot == u.slot);
            let (Some(place), Some(w)) = (place, &h.written) else {
                h.whole = true;
                continue;
            };
            let entry = w.entry();
            table[place * entry.len()..][..entry.len()].copy_from_slice(&entry);
            any = true;
        }
        match any {
            true => table,
            false => Vec::new(),
        }
    }

    /// Record the copy of every image written since the last wait into its
    /// buffer, for the write-back after the wait.
    unsafe fn record_downloads(&mut self) {
        let cb = self.cb;
        // SAFETY: the function's contract: a command buffer of this device
        // in the recording state, and images of this device.
        unsafe {
            let d = &self.gpu.device;
            for h in self.images.values().filter(|h| h.dirty) {
                let Some(back) = &h.back else { continue };
                let (copies, bytes) = h.downloads();
                if copies.is_empty() {
                    continue;
                }
                self.parts.copied += bytes;
                d.cmd_pipeline_barrier(
                    cb,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::DependencyFlags::empty(),
                    &[vk::MemoryBarrier::default()
                        .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                        .dst_access_mask(vk::AccessFlags::TRANSFER_READ)],
                    &[],
                    &[],
                );
                d.cmd_copy_image_to_buffer(
                    cb,
                    h.image,
                    vk::ImageLayout::GENERAL,
                    back.buffer,
                    &copies,
                );
            }
            d.cmd_pipeline_barrier(
                cb,
                vk::PipelineStageFlags::TRANSFER,
                vk::PipelineStageFlags::HOST,
                vk::DependencyFlags::empty(),
                &[vk::MemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::HOST_READ)],
                &[],
                &[],
            );
        }
    }

    /// Write every image a dispatch wrote back to guest memory in its
    /// layout: the bytes that the dispatches changed, in runs (GD14). The
    /// result is compared with what the image held before by rows, and a row
    /// that is the same is neither converted nor written (card #3001). Of an
    /// image whose kernels recorded their rows, only those are compared (card
    /// #3010).
    fn write_back_images(&mut self, users: &mut UserVm) -> VkResult<()> {
        let mut from = Instant::now();
        for h in self.images.values_mut().filter(|h| h.dirty) {
            let at = h.info.address;
            let what = |e: String| format!("the write-back of the image at {at:#x}: {e}");
            let Some(back) = &h.back else {
                return Err(what("no buffer holds it".into()));
            };
            // SAFETY: both buffers map `len` bytes, the copy into `back` has
            // completed (the wait), and no other command is pending.
            let (now, new) = unsafe {
                (
                    std::slice::from_raw_parts_mut(h.now.map, h.len),
                    std::slice::from_raw_parts(back.map, h.len),
                )
            };
            let row = h.bands.row;
            for band in &h.bands.list {
                let runs = h.runs(band);
                let same = |r: &std::ops::Range<u32>| {
                    let at = h.packed(band, r);
                    now[at.clone()] == new[at]
                };
                if runs.iter().all(same) {
                    continue;
                }
                let old = h.guest[band.guest.clone()].to_vec();
                for y in runs.into_iter().flatten() {
                    let at = h.packed(band, &(y..y + 1));
                    let (now, new) = (&mut now[at.clone()], &new[at]);
                    if now != new {
                        now.copy_from_slice(new);
                        h.tree.row_to_guest(&h.bands, band, y, new, &mut h.guest);
                        self.parts.stored += row;
                    }
                }
                // GZ31p (M3): nothing past the span is written back.
                let bytes = band.guest.start..band.guest.end.min(h.span as usize);
                if bytes.is_empty() {
                    continue;
                }
                let va = at + bytes.start as u64;
                let old = &old[..bytes.len()];
                users
                    .write_changed(self.slot, va, old, &h.guest[bytes.clone()])
                    .map_err(|f| what(f.to_string()))?;
                let ranges =
                    super::ranges(users, self.slot, va, bytes.len() as u64).map_err(what)?;
                self.written.extend(ranges);
            }
            h.dirty = false;
            h.whole = false;
            h.found = None;
        }
        lap(&mut from, &mut self.parts.store);
        Ok(())
    }

    /// The view of a texture `dispatch` samples (#1843): its bytes read
    /// from guest memory now, in the host layout, copied into a sampled
    /// image of its own by a copy recorded into the command buffer, which
    /// leaves it ready for the compute stage.
    unsafe fn texture(&mut self, users: &mut UserVm, t: &TextureUse) -> VkResult<vk::ImageView> {
        // GZ33i (C10 of GZ33d): llvmpipe rounds a filtered 8-bit unorm
        // texel to 8 bits.
        let widened;
        let t = if self.gpu.features.widen_unorm8 {
            widened = TextureUse {
                image: sampling::widened_unorm8(t.image),
                ..t.clone()
            };
            &widened
        } else {
            t
        };
        let what = |e: String| format!("the texture at {:#x}: {e}", t.texture.address);
        if t.image.samples > 1 {
            // GZ32c (V12): a null descriptor of a multisampled binding reads
            // 0 through its view, every channel of which is the constant 0
            // (`sampling::null_texture`), so its image needs no texel.
            if sampling::is_null(&t.texture) {
                // SAFETY: the function's contract.
                return unsafe { self.blank(&t.image) };
            }
            // GZ26b2d: a draw's multisampled texture is filled by a pass
            // of a render pass, which a kernel's job does not record.
            return Err(what("a multisampled texture in a kernel".into()));
        }
        // GZ28l (F9): the span ends at the view's last level.
        let tree = t.texture.read_tree().map_err(what)?;
        self.parts.sampled_bytes += tree.size;
        let mut from = Instant::now();
        let mut before_read = self.texture_bytes;
        let guest = if t.texture.sparse {
            // GZ27, #1890: a texture in sparse mode, as a draw's: its page
            // table at the descriptor's address, then each enabled page by
            // its own address, a page that is not enabled zero.
            let table = super::super::sparse::Table::new(&tree).map_err(what)?;
            sampling::charge_texture_bytes(&mut before_read, tree.size).map_err(what)?;
            let mut bytes = vec![0u8; table.bytes() as usize];
            users
                .read(self.slot, t.texture.address, &mut bytes)
                .map_err(|f| what(format!("the sparse page table: {f}")))?;
            let pages = super::super::sparse::Pages::read(table, &bytes).map_err(what)?;
            pages
                .assemble(&tree, |va, into| {
                    users.read(self.slot, va, into).map_err(|f| f.to_string())
                })
                .map_err(what)?
        } else {
            // GR8: the guest bytes are mapped and fit the batch's budget
            // before any is allocated, and the host bytes are what the
            // batch holds.
            // GZ28r: a texel buffer's last row past its elements reads
            // zero.
            let span = super::super::texture::read_span(&t.descriptor, &t.texture, &tree);
            super::ranges(users, self.slot, t.texture.address, span).map_err(what)?;
            sampling::charge_texture_bytes(&mut before_read, tree.size).map_err(what)?;
            let mut guest = vec![0u8; tree.size as usize];
            users
                .read(self.slot, t.texture.address, &mut guest[..span as usize])
                .map_err(|f| what(f.to_string()))?;
            // GZ28a (#1945): a compressed texture is read through its
            // metadata, which `libagx_fast_clear` marks solid.
            if let Some((va, size)) = super::metadata_span(&t.texture, &tree).map_err(what)? {
                super::ranges(users, self.slot, va, size).map_err(what)?;
                let mut meta = vec![0u8; size as usize];
                users
                    .read(self.slot, va, &mut meta)
                    .map_err(|f| what(format!("the metadata at {va:#x}: {f}")))?;
                let undefined = tree.resolve_compression(&mut guest, &meta).map_err(what)?;
                super::note_undefined_tiles(t.texture.address, undefined);
            }
            guest
        };
        lap(&mut from, &mut self.parts.sampled_read);
        let mut host = tree.to_host(&guest);
        // G52: the second plane behind the first, as a draw's.
        let plane = super::super::texture::second_plane(&t.descriptor, &t.texture);
        let plane = plane.map_err(what)?;
        if let Some((va, second)) = &plane {
            super::ranges(users, self.slot, *va, second.size).map_err(what)?;
            sampling::charge_texture_bytes(&mut before_read, second.size).map_err(what)?;
            let bytes = super::second_plane_bytes(users, self.slot, &plane).map_err(what)?;
            host.extend(second.to_host(&bytes));
        }
        let host = match t.image.format.decoded {
            Some(d) => d.decode_host(&tree, &host),
            None => host,
        };
        sampling::charge_texture_bytes(&mut self.texture_bytes, host.len() as u64).map_err(what)?;
        lap(&mut from, &mut self.parts.sampled_convert);
        // SAFETY: the function's contract.
        let made = unsafe { self.upload(&t.image, &host, &sampling::copies(&tree, &t.image)) };
        lap(&mut from, &mut self.parts.sampled_make);
        made
    }

    /// A sampled image of `image` whose texels are not written, moved to
    /// the layout the compute stage reads (GZ32c, V12): for a view that
    /// reads no texel, such as a null descriptor's; freed after the wait.
    unsafe fn blank(&mut self, image: &sampling::HostImage) -> VkResult<vk::ImageView> {
        // SAFETY: the function's contract: handles of this live device; the
        // command buffer is waited for before any object it uses is freed.
        unsafe {
            // Never one of an earlier job, as nothing writes it.
            let (made, _) = self.gpu.new_sampled_image(image)?;
            self.textures.push(made);
            let range = vk::ImageSubresourceRange {
                aspect_mask: image.aspect(),
                base_mip_level: 0,
                level_count: image.levels,
                base_array_layer: 0,
                layer_count: image.layers,
            };
            let cb = self.begin()?;
            self.gpu.device.cmd_pipeline_barrier(
                cb,
                vk::PipelineStageFlags::TOP_OF_PIPE,
                vk::PipelineStageFlags::COMPUTE_SHADER,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[vk::ImageMemoryBarrier::default()
                    .image(made.0)
                    .subresource_range(range)
                    .old_layout(vk::ImageLayout::UNDEFINED)
                    .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                    .src_access_mask(vk::AccessFlags::empty())
                    .dst_access_mask(vk::AccessFlags::SHADER_READ)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)],
            );
            Ok(made.1)
        }
    }

    /// A sampled image of `image` made from the host bytes `host` by a copy
    /// recorded into the command buffer, which leaves it ready for the
    /// compute stage; freed after the wait.
    unsafe fn upload(
        &mut self,
        image: &sampling::HostImage,
        host: &[u8],
        copies: &[sampling::Copy],
    ) -> VkResult<vk::ImageView> {
        // SAFETY: the function's contract: handles of this live device; the
        // command buffer is waited for before any object it uses is freed.
        unsafe {
            let size = (host.len() as u64).max(16);
            let staging = self
                .gpu
                .taken_or_new(size, super::Reads::Device, host.len() as u64)?;
            std::ptr::copy_nonoverlapping(host.as_ptr(), staging.map, host.len());
            let buffer = staging.buffer;
            self.held.push(staging);
            let made = self.gpu.sampled_image(image)?;
            self.textures.push(made);
            let copies: Vec<vk::BufferImageCopy> = copies
                .iter()
                .map(|c| {
                    vk::BufferImageCopy::default()
                        .buffer_offset(c.offset)
                        .image_subresource(vk::ImageSubresourceLayers {
                            aspect_mask: image.aspect(),
                            mip_level: c.level,
                            base_array_layer: 0,
                            layer_count: c.layers,
                        })
                        .image_extent(vk::Extent3D {
                            width: c.extent.0,
                            height: c.extent.1,
                            depth: c.extent.2,
                        })
                })
                .collect();
            let range = vk::ImageSubresourceRange {
                aspect_mask: image.aspect(),
                base_mip_level: 0,
                level_count: image.levels,
                base_array_layer: 0,
                layer_count: image.layers,
            };
            let cb = self.begin()?;
            let d = &self.gpu.device;
            let barrier = |old, new, src, dst| {
                vk::ImageMemoryBarrier::default()
                    .image(made.0)
                    .subresource_range(range)
                    .old_layout(old)
                    .new_layout(new)
                    .src_access_mask(src)
                    .dst_access_mask(dst)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            };
            d.cmd_pipeline_barrier(
                cb,
                vk::PipelineStageFlags::TOP_OF_PIPE,
                vk::PipelineStageFlags::TRANSFER,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[barrier(
                    vk::ImageLayout::UNDEFINED,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    vk::AccessFlags::empty(),
                    vk::AccessFlags::TRANSFER_WRITE,
                )],
            );
            d.cmd_copy_buffer_to_image(
                cb,
                buffer,
                made.0,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &copies,
            );
            d.cmd_pipeline_barrier(
                cb,
                vk::PipelineStageFlags::TRANSFER,
                vk::PipelineStageFlags::COMPUTE_SHADER,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[barrier(
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                    vk::AccessFlags::TRANSFER_WRITE,
                    vk::AccessFlags::SHADER_READ,
                )],
            );
            Ok(made.1)
        }
    }

    /// Record `dispatch` into the command buffer, after a barrier when it
    /// holds dispatches already.
    unsafe fn record(&mut self, users: &mut UserVm, dispatch: &Dispatch) -> VkResult<()> {
        let local = dispatch.grid.local;
        let limits = self.gpu.limits;
        let host = vmlab_hv_agx::translate::host_group(local);
        if (0..3).any(|d| host[d] > limits.size[d])
            || dispatch.grid.threads_per_group() > limits.invocations
        {
            return Err(format!(
                "the launch at {:#x}: a thread group of {local:?}, past the device's {:?} and {} threads (GH7)",
                dispatch.at, limits.size, limits.invocations
            ));
        }
        self.stores |= dispatch.stores;
        if dispatch.computed != KernelComputed::None && !self.gpu.features.computed {
            return Err(format!(
                "the launch at {:#x}: a descriptor at an offset the kernel computes, which needs shaderBufferInt64Atomics and shaderSampledImageArrayNonUniformIndexing, which {} lacks (GZ28v)",
                dispatch.at, self.gpu.name
            ));
        }
        if dispatch.sampler_per_thread && !self.gpu.features.computed {
            return Err(format!(
                "the launch at {:#x}: a sampler that a register names, which needs shaderSampledImageArrayNonUniformIndexing, which {} lacks (G2559)",
                dispatch.at, self.gpu.name
            ));
        }
        // GD11, O2 of GZ13: a kernel whose local memory the device does not
        // have is refused by name; GU8 found none in the corpus
        // (`GZ15-REPORT.md`).
        // GD13: the hidden array of a kernel's subgroup exchanges is work
        // group memory beside its own.
        let shared = dispatch.local_bytes.next_multiple_of(4) + dispatch.exchange_bytes;
        if shared > limits.shared {
            return Err(format!(
                "the launch at {:#x}: {} bytes of local memory and {} of the subgroup exchanges, past the device's {} (GD11, GD13)",
                dispatch.at, dispatch.local_bytes, dispatch.exchange_bytes, limits.shared
            ));
        }
        // SAFETY: the function's contract: handles of this live device; the
        // command buffer is waited for before any object it uses is freed.
        unsafe {
            let (table, zero) = self.tables(users)?;
            let k = self.pipeline(users, dispatch)?;
            let had = self.recorded != 0 && self.cb != vk::CommandBuffer::null();
            if had {
                // GD9: the barrier after a launch ends its dispatch; the
                // next sees its stores, and an image upload recorded now
                // comes after them.
                self.gpu.device.cmd_pipeline_barrier(
                    self.cb,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::PipelineStageFlags::COMPUTE_SHADER | vk::PipelineStageFlags::TRANSFER,
                    vk::DependencyFlags::empty(),
                    &[vk::MemoryBarrier::default()
                        .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                        .dst_access_mask(
                            vk::AccessFlags::SHADER_READ
                                | vk::AccessFlags::SHADER_WRITE
                                | vk::AccessFlags::TRANSFER_READ,
                        )],
                    &[],
                    &[],
                );
            }
            let mut views = Vec::with_capacity(dispatch.images.len());
            for u in &dispatch.images {
                // GZ33e (C1 of GZ33d): another use names its texels in
                // another format.
                let mutable = dispatch.images.iter().any(|o| {
                    o.image.same_texels(&u.image)
                        && o.image.storage_format().ok() != u.image.storage_format().ok()
                });
                views.push((
                    TEXTURE_BINDING + u.slot,
                    self.host_image(users, u, mutable)?,
                ));
            }
            // #1843: the textures, samplers and heap the kernel samples.
            let sampled = &dispatch.sampled;
            let (mut from, before) = (Instant::now(), Spent::now());
            let mut texture_views = Vec::with_capacity(sampled.textures.len());
            for t in &sampled.textures {
                texture_views.push((t.binding, self.texture(users, t)?));
            }
            lap(&mut from, &mut self.parts.textures);
            self.parts.sampled += sampled.textures.len();
            self.parts.sampled_spent += before.since();
            let mut samplers = Vec::with_capacity(sampled.samplers.len());
            for s in &sampled.samplers {
                let made = self.gpu.sampler(&s.sampler)?;
                self.samplers.push(made);
                samplers.push((s.binding, made));
            }
            let mut heap = Vec::with_capacity(sampled.heap.len());
            let mut distinct: Vec<(&super::super::sampling::HostSampler, vk::Sampler)> = Vec::new();
            for h in &sampled.heap {
                let made = match distinct.iter().find(|(d, _)| *d == h) {
                    Some((_, s)) => *s,
                    None => {
                        let s = self.gpu.sampler(h)?;
                        self.samplers.push(s);
                        distinct.push((h, s));
                        s
                    }
                };
                heap.push(made);
            }
            // GZ28v: the table of a real launch of a kernel that computes a
            // descriptor's offset: its images, or one blank one, and its
            // samplers.
            let mut table_views = Vec::new();
            let mut table_samplers = Vec::new();
            if let KernelComputed::Table { parts, .. } = &dispatch.computed {
                for t in &parts.textures {
                    table_views.push(self.texture(users, t)?);
                }
                if let Some((blank, elements)) = &parts.blank {
                    let (host, copies) = sampling::blank_upload(blank);
                    let view = self.upload(blank, &host, &copies)?;
                    table_views.extend((0..*elements).map(|_| view));
                }
                for h in &parts.samplers {
                    let made = self.gpu.sampler(h)?;
                    self.samplers.push(made);
                    table_samplers.push(made);
                }
            }
            // Card #3010: the table of the record is behind the uniforms.
            let written = self.written_table(dispatch);
            let table_at = dispatch.uniforms.len().next_multiple_of(16);
            let uniforms = self.gpu.shader_buffer((table_at + written.len()) as u64)?;
            std::ptr::copy_nonoverlapping(
                written.as_ptr(),
                uniforms.map.add(table_at),
                written.len(),
            );
            let written = match written.is_empty() {
                true => 0,
                false => uniforms.address + table_at as u64,
            };
            std::ptr::copy_nonoverlapping(
                dispatch.uniforms.as_ptr(),
                uniforms.map,
                dispatch.uniforms.len(),
            );
            let buffer = uniforms.buffer;
            self.held.push(uniforms);
            let samplers_needed = samplers.len() + heap.len() + table_samplers.len();
            let needs = [
                1,
                views.len() as u32,
                (texture_views.len() + table_views.len()) as u32,
                samplers_needed as u32,
            ];
            let set = self.descriptor_set(k.set_layout, needs)?;
            let d = &self.gpu.device;
            let info = [vk::DescriptorBufferInfo::default()
                .buffer(buffer)
                .offset(0)
                .range(dispatch.uniforms.len() as u64)];
            let image_infos: Vec<[vk::DescriptorImageInfo; 1]> = views
                .iter()
                .map(|(_, view)| {
                    [vk::DescriptorImageInfo::default()
                        .image_view(*view)
                        .image_layout(vk::ImageLayout::GENERAL)]
                })
                .collect();
            let mut writes = vec![
                vk::WriteDescriptorSet::default()
                    .dst_set(set)
                    .dst_binding(UNIFORM_BINDING)
                    .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                    .buffer_info(&info),
            ];
            for ((binding, _), image_info) in views.iter().zip(&image_infos) {
                writes.push(
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(*binding)
                        .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                        .image_info(image_info),
                );
            }
            let texture_infos: Vec<[vk::DescriptorImageInfo; 1]> = texture_views
                .iter()
                .map(|(_, view)| {
                    [vk::DescriptorImageInfo::default()
                        .image_view(*view)
                        .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)]
                })
                .collect();
            for ((binding, _), info) in texture_views.iter().zip(&texture_infos) {
                writes.push(
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(*binding)
                        .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                        .image_info(info),
                );
            }
            let sampler_infos: Vec<[vk::DescriptorImageInfo; 1]> = samplers
                .iter()
                .map(|(_, s)| [vk::DescriptorImageInfo::default().sampler(*s)])
                .collect();
            for ((binding, _), info) in samplers.iter().zip(&sampler_infos) {
                writes.push(
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(*binding)
                        .descriptor_type(vk::DescriptorType::SAMPLER)
                        .image_info(info),
                );
            }
            let heap_infos: Vec<vk::DescriptorImageInfo> = heap
                .iter()
                .map(|s| vk::DescriptorImageInfo::default().sampler(*s))
                .collect();
            if !heap_infos.is_empty() {
                writes.push(
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(HEAP_BINDING)
                        .descriptor_type(vk::DescriptorType::SAMPLER)
                        .image_info(&heap_infos),
                );
            }
            let table_infos: Vec<vk::DescriptorImageInfo> = table_views
                .iter()
                .map(|view| {
                    vk::DescriptorImageInfo::default()
                        .image_view(*view)
                        .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                })
                .collect();
            if !table_infos.is_empty() {
                writes.push(
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(TABLE_BINDING)
                        .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                        .image_info(&table_infos),
                );
            }
            let table_sampler_infos: Vec<vk::DescriptorImageInfo> = table_samplers
                .iter()
                .map(|s| vk::DescriptorImageInfo::default().sampler(*s))
                .collect();
            if !table_sampler_infos.is_empty() {
                writes.push(
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(SAMPLER_TABLE_BINDING)
                        .descriptor_type(vk::DescriptorType::SAMPLER)
                        .image_info(&table_sampler_infos),
                );
            }
            d.update_descriptor_sets(&writes, &[]);
            let mut push = [0u8; KERNEL_PUSH_BYTES as usize];
            // GZ28v: the probe's buffer, zeroed, of a probe (its set) or of
            // a real launch with a table (its misses), and the table's
            // sorted keys.
            let word = |push: &mut [u8], at: u32, v: u64| {
                push[at as usize..at as usize + 8].copy_from_slice(&v.to_le_bytes());
            };
            match &dispatch.computed {
                KernelComputed::None => {}
                KernelComputed::Probe => {
                    let buffer = self.gpu.host_buffer(PROBE_BYTES)?;
                    std::ptr::write_bytes(buffer.map, 0, PROBE_BYTES as usize);
                    word(&mut push, PUSH_KERNEL_PROBE, buffer.address);
                    self.probe_map = Some(buffer.map);
                    self.held.push(buffer);
                }
                KernelComputed::Table {
                    keys, dependence, ..
                } => {
                    let buffer = self.gpu.host_buffer(PROBE_SLOTS_AT)?;
                    std::ptr::write_bytes(buffer.map, 0, PROBE_SLOTS_AT as usize);
                    word(&mut push, PUSH_KERNEL_PROBE, buffer.address);
                    self.misses.push((dispatch.at, buffer.map, *dependence));
                    self.held.push(buffer);
                    let bytes = 8 * keys.len().max(1);
                    let table = self.gpu.shader_buffer(bytes as u64)?;
                    for (i, k) in keys.iter().enumerate() {
                        std::ptr::copy_nonoverlapping(
                            k.to_le_bytes().as_ptr(),
                            table.map.add(8 * i),
                            8,
                        );
                    }
                    word(&mut push, PUSH_KERNEL_LOOKUP, table.address);
                    self.held.push(table);
                }
            }
            push[..8].copy_from_slice(&table.to_le_bytes());
            push[8..16].copy_from_slice(&zero.to_le_bytes());
            word(&mut push, PUSH_WRITTEN, written);
            push[16..40].copy_from_slice(&dispatch.global_words());
            // #1882: the budget of steps of each thread, and the word that
            // a thread past it sets.
            push[40..48].copy_from_slice(&self.gpu.step_budget.to_le_bytes());
            let status = self.status.as_ref().expect("made with the tables").address;
            push[48..56].copy_from_slice(&status.to_le_bytes());
            // #1912: the save area of a kernel whose threads save
            // themselves past their budget, zeros: no thread has saved.
            #[cfg(test)]
            let resume_bytes = if self.gpu.save_always {
                dispatch.resume_bytes.max(4)
            } else {
                dispatch.resume_bytes
            };
            #[cfg(not(test))]
            let resume_bytes = dispatch.resume_bytes;
            let save_bytes = cdm::save_bytes(dispatch.grid.global, resume_bytes);
            let save = match save_bytes {
                Some(bytes) => self.save_area(bytes)?,
                None => 0,
            };
            push[56..64].copy_from_slice(&save.to_le_bytes());
            let groups = dispatch.grid.groups();
            let total = dispatch.grid.group_count();
            log::debug!(
                "apple/agx: the launch at {:#x}: {} SPIR-V words, global {:?}, local {:?}, {total} thread groups{}",
                dispatch.at,
                dispatch.spirv.len(),
                dispatch.grid.global,
                dispatch.grid.local,
                if save != 0 {
                    ", threads that save themselves"
                } else {
                    ""
                },
            );
            // #1882: a launch of many groups runs as several submissions,
            // each sized to stay far below the host's limit of a
            // submission's time; the groups of one launch are independent,
            // and a part's `WorkgroupId` counts from its base.
            // #1889: the first part from a safe start, before any rate of
            // the launch is known.
            let mut start = 0;
            let mut max = cdm::first_part(dispatch.grid.threads_per_group()).min(total);
            loop {
                let part = cdm::part(groups, start, max);
                push[64..72].copy_from_slice(&0u64.to_le_bytes());
                self.record_part(k, set, &push, part, dispatch.at, false)?;
                start += part.groups();
                if save == 0 {
                    if start >= total {
                        return Ok(());
                    }
                    let (took, _) = self.submit_part()?;
                    max = cdm::next_part(part.groups(), took);
                    continue;
                }
                // #1912: the part runs now, and again while a thread of it
                // saved itself, each time from where the threads stopped.
                let (mut took, mut saved) = self.submit_part()?;
                let mut resumes = 0;
                while saved {
                    resumes += 1;
                    if resumes > cdm::MAX_RESUMES {
                        return Err(format!(
                            "a thread of the launch at {:#x} still ran after {} submissions (#1912)",
                            dispatch.at,
                            cdm::MAX_RESUMES
                        ));
                    }
                    push[64..72].copy_from_slice(&1u64.to_le_bytes());
                    // The budget the last submission sized.
                    push[40..48].copy_from_slice(&self.gpu.step_budget.to_le_bytes());
                    let back = self.resuming_pipeline(dispatch)?;
                    self.record_part(back, set, &push, part, dispatch.at, true)?;
                    (took, saved) = self.submit_part()?;
                    // Counted once it ran: a late job stops before it (GD32).
                    self.gpu.resumes += 1;
                }
                if resumes != 0 {
                    // The records of another kernel have other places, so its
                    // threads would read these as their own.
                    self.save_used = self.save_used.max(save_bytes.unwrap_or(0));
                    log::debug!(
                        "apple/agx: the launch at {:#x}: a part of {} groups went on in {resumes} more submissions",
                        dispatch.at,
                        part.groups()
                    );
                }
                if start >= total {
                    return Ok(());
                }
                max = cdm::next_part(part.groups(), took);
            }
        }
    }

    /// Record `part` of a launch of the pipeline `k` with its set and push
    /// constants into the command buffer. A part that resumes (#1912)
    /// starts with a barrier, so that it sees what the submission before it
    /// stored, the records of the saved threads among it.
    unsafe fn record_part(
        &mut self,
        k: KernelPipeline,
        set: vk::DescriptorSet,
        push: &[u8],
        part: cdm::Part,
        at: u64,
        resumes: bool,
    ) -> VkResult<()> {
        // SAFETY: the function's contract: handles of this live device.
        unsafe {
            let cb = self.begin()?;
            let d = &self.gpu.device;
            if resumes {
                d.cmd_pipeline_barrier(
                    cb,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::DependencyFlags::empty(),
                    &[vk::MemoryBarrier::default()
                        .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                        .dst_access_mask(
                            vk::AccessFlags::SHADER_READ | vk::AccessFlags::SHADER_WRITE,
                        )],
                    &[],
                    &[],
                );
            }
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, k.pipeline);
            d.cmd_bind_descriptor_sets(
                cb,
                vk::PipelineBindPoint::COMPUTE,
                k.layout,
                0,
                &[set],
                &[],
            );
            // GZ28y: the part's first group is the kernel's, in its push
            // constants: `vkCmdDispatchBase`'s base counts toward the
            // host's `maxComputeWorkGroupCount`, and a launch may have more
            // groups on an axis than that.
            let mut push = push.to_vec();
            for (c, b) in part.base.iter().enumerate() {
                let w = PUSH_GROUP_BASE as usize + 8 * c;
                push[w..w + 8].copy_from_slice(&u64::from(*b).to_le_bytes());
            }
            d.cmd_push_constants(cb, k.layout, vk::ShaderStageFlags::COMPUTE, 0, &push);
            let [cx, cy, cz] = part.count;
            d.cmd_dispatch(cb, cx, cy, cz);
            self.recorded += 1;
            self.launches.push(at);
        }
        Ok(())
    }

    /// Run a part of a split launch and what was recorded before it, and
    /// wait (#1882): only the command buffer is freed, the descriptor sets,
    /// uniforms, images and samplers stay for the next part. The time of
    /// the submission (#1937: on the device too, which sizes the next
    /// part), and whether a thread of it saved itself (#1912).
    unsafe fn submit_part(&mut self) -> VkResult<(cdm::SubmissionTime, bool)> {
        // SAFETY: the function's contract: a command buffer of this device
        // in the recording state, freed once its submission is waited for.
        unsafe {
            let waited = self.submit_and_wait(false);
            self.end_commands();
            self.recorded = 0;
            self.submitted = true;
            waited
        }
    }

    /// Submit what is recorded with the copies out of the images written, and
    /// wait: whether a thread saved itself. Card #3010: where the kernels
    /// recorded the rows of an image, what is recorded runs first, and the
    /// copies follow in a submission of their own, or none where no row was
    /// written.
    unsafe fn run_and_copy_out(&mut self) -> VkResult<bool> {
        // SAFETY: the function's contract: a command buffer of this device in
        // the recording state, freed once its submission is waited for.
        unsafe {
            let named = |h: &HostImage| h.dirty && !h.whole && h.written.is_some();
            if !self.images.values().any(named) {
                self.record_downloads();
                return Ok(self.submit_and_wait(false)?.1);
            }
            // After a launch that ran as it was recorded (#1912) the command
            // buffer can be empty.
            if self.recorded != 0 && self.submit_part()?.1 {
                return Ok(true);
            }
            for h in self.images.values_mut().filter(|h| h.dirty) {
                // The flags of an image that is copied whole are cleared too.
                let flags = h.written.as_ref().map(|w| w.take());
                h.found = flags.filter(|_| !h.whole);
            }
            let nothing =
                |h: &HostImage| h.found.as_ref().is_some_and(|f| f.iter().all(|w| *w == 0));
            if self.images.values().filter(|h| h.dirty).all(nothing) {
                return Ok(false);
            }
            self.begin()?;
            self.record_downloads();
            Ok(self.submit_and_wait(true)?.1)
        }
    }

    /// Submit the command buffer and wait for it; the time of the
    /// submission and whether a thread saved itself (#1912). `copies`: it holds
    /// only the copies out of the images of launches that have ended (card
    /// #3010), so it is part of their job whatever the deadline says, and its
    /// time says nothing of a thread's steps.
    unsafe fn submit_and_wait(&mut self, copies: bool) -> VkResult<(cdm::SubmissionTime, bool)> {
        // GD32: no submission after the job's first past its deadline.
        // Card #3220: none, the first too, when the firmware halts.
        if self.job_submissions == 0 && !copies {
            self.gpu
                .stop_checked("the first submission of the job's launches")?;
        } else if !copies {
            self.gpu.deadline_checked(&format!(
                "submission {} of the job's launches",
                self.job_submissions
            ))?;
        }
        self.job_submissions += 1;
        // SAFETY: the function's contract: a command buffer of this device
        // in the recording state.
        unsafe {
            let d = &self.gpu.device;
            let cb = self.cb;
            d.cmd_pipeline_barrier(
                cb,
                vk::PipelineStageFlags::COMPUTE_SHADER,
                vk::PipelineStageFlags::HOST,
                vk::DependencyFlags::empty(),
                &[vk::MemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                    .dst_access_mask(vk::AccessFlags::HOST_READ)],
                &[],
                &[],
            );
            self.gpu.time_to(cb, KERNEL_TIMESTAMPS);
            if let Some(table) = &self.table {
                self.gpu.copy_marks(cb, table);
            }
            d.end_command_buffer(cb)
                .map_err(vkerr("vkEndCommandBuffer"))?;
            let buffers = [cb];
            let started = std::time::Instant::now();
            d.queue_submit(
                self.gpu.queue,
                &[vk::SubmitInfo::default().command_buffers(&buffers)],
                self.gpu.fence,
            )
            .map_err(vkerr("vkQueueSubmit"))?;
            // A job is done when the call returns (queue.rs).
            self.gpu.wait_for_device("kernels")?;
            let took = started.elapsed();
            for h in self.images.values_mut() {
                h.uploading = false;
            }
            // #1916: the device's time of the job beside the host's, so
            // that the trace tells the job from what the driver does
            // around it; #1928: the device's sizes the next budget.
            let took = cdm::SubmissionTime {
                host_ns: u64::try_from(took.as_nanos()).unwrap_or(u64::MAX),
                device_ns: self.gpu.timed(KERNEL_TIMESTAMPS)?,
            };
            self.parts.run += Duration::from_nanos(took.host_ns);
            self.parts.device += Duration::from_nanos(took.device_ns.unwrap_or(0));
            log::debug!(
                "apple/agx: a submission of {} dispatches took {} us on the host{}",
                self.recorded,
                took.host_ns / 1000,
                on_device(took)
            );
            if copies {
                return Ok((took, false));
            }
            self.log_misses();
            let launches = std::mem::take(&mut self.launches);
            self.names_checked(&launches)?;
            let saved = self.steps_checked(&launches, took)?;
            Ok((took, saved))
        }
    }

    /// N1 of #2006: the misses (GX16) of each real launch with a table
    /// recorded since the last wait, logged after every submission and set
    /// back to 0, so that a launch submitted in parts, or one whose last
    /// part was submitted as it was recorded (#1912), logs every miss once.
    unsafe fn log_misses(&mut self) {
        for (at, map, dependence) in &self.misses {
            // SAFETY: the function's contract: the buffer of
            // `PROBE_SLOTS_AT` bytes is held until the next wait, mapped
            // and host-coherent, and the submission that wrote it has been
            // waited for.
            let bytes = unsafe { std::slice::from_raw_parts_mut(*map, PROBE_SLOTS_AT as usize) };
            let misses = super::super::probe_set::take_misses(bytes);
            if misses != 0 {
                log::warn!(
                    "apple/agx: GX16: the launch at {at:#x} took {misses} sample(s) of descriptors at computed offsets its probe did not see (rung 3 of GD18{}): they gave zero",
                    super::super::draw::dependent_note(*dependence)
                );
            }
        }
    }

    /// After a submission of `launches`, the refusal of the job when a thread
    /// wrote a block at a level its image does not have (G2054, card #3484), or
    /// named a texture that it cannot sample by a register (G2559, card #3640).
    unsafe fn names_checked(&mut self, launches: &[u64]) -> VkResult<()> {
        let Some(status) = &self.status else {
            return Ok(());
        };
        // SAFETY: the function's contract: the submission that wrote the
        // host-coherent words has been waited for.
        let take = |at: u64| unsafe {
            let word = status.map.cast::<u32>().add(at as usize / 4);
            let value = std::ptr::read_volatile(word);
            std::ptr::write_volatile(word, 0);
            value
        };
        let level = take(vmlab_hv_agx::translate::STATUS_LEVEL);
        let texture = take(vmlab_hv_agx::translate::STATUS_TEXTURE);
        let did = match (level, texture) {
            (0, 0) => return Ok(()),
            (0, n) => format!(
                "took texture {} from a register, which is no texture of the kind that it samples (G2559)",
                n - 1
            ),
            (vmlab_hv_agx::translate::LEVEL_STATUS_BLOCK, _) => {
                "wrote a block at a tile offset where its kernel stores none (G2561)".to_string()
            }
            _ => "wrote a block at a level that its image does not have (G2054)".to_string(),
        };
        let at: Vec<String> = launches.iter().map(|a| format!("{a:#x}")).collect();
        Err(format!("a thread of the launch at {} {did}", at.join(", ")))
    }

    /// After a submission of `launches` that took `took` (#1882): the
    /// budget of steps for the next, from this one's rate on the device
    /// (#1928), and the refusal of the job when a thread ran past its
    /// budget.
    /// #1912: whether a thread saved itself instead, which ran its whole
    /// budget as a refused one did and sizes the next budget so.
    unsafe fn steps_checked(
        &mut self,
        launches: &[u64],
        took: cdm::SubmissionTime,
    ) -> VkResult<bool> {
        let Some(status) = &self.status else {
            return Ok(false);
        };
        // SAFETY: the function's contract: the submission that wrote the
        // host-coherent words has been waited for.
        let (over, uncalled, saved) = unsafe {
            let words = status.map.cast::<u32>();
            let saved_at = words.add(vmlab_hv_agx::translate::STATUS_SAVED as usize / 4);
            let state = std::ptr::read_volatile(words);
            let saved = std::ptr::read_volatile(saved_at);
            std::ptr::write_volatile(words, 0);
            std::ptr::write_volatile(saved_at, 0);
            let uncalled = state == vmlab_hv_agx::translate::UNCALLED;
            (state != 0 && !uncalled, uncalled, saved != 0)
        };
        let budget = self.gpu.step_budget;
        self.gpu.step_budget =
            cdm::next_budget(budget, self.gpu.step_most, took.budget_ns(), over || saved);
        if self.gpu.step_budget != budget {
            log::debug!(
                "apple/agx: the budget of a thread is now {} steps, after a submission of {} us",
                self.gpu.step_budget,
                took.budget_ns() / 1000
            );
        }
        if !over && !uncalled {
            return Ok(saved);
        }
        let at: Vec<String> = launches.iter().map(|a| format!("{a:#x}")).collect();
        if uncalled {
            return Err(format!(
                "a thread of the launch at {} called a function through a register that its probe did not show",
                at.join(", ")
            ));
        }
        Err(format!(
            "a thread of the launch at {} ran past its {budget} steps of one submission (#1882): a loop of one thread cannot be split into parts, and the host would run it past its time of a submission",
            at.join(", ")
        ))
    }
}

#[cfg(test)]
impl Dispatches<'_> {
    /// The view of `t` as a launch of context `slot` takes it, its commands
    /// submitted and waited for, then everything freed: for a test of
    /// what a kernel's texture needs (GZ32c, V12).
    pub(super) fn texture_alone(
        gpu: &mut Gpu,
        users: &mut UserVm,
        slot: u32,
        t: &TextureUse,
    ) -> Result<(), String> {
        let mut d = Dispatches::new(gpu, slot);
        // SAFETY: the command buffer is waited for before `release` frees
        // what it uses.
        let made = unsafe { d.texture(users, t) }.map(|_| ());
        let waited = compute::Dispatcher::wait(&mut d, users);
        d.release();
        made.and(waited)
    }
}

impl compute::Dispatcher for Dispatches<'_> {
    fn dispatch(&mut self, users: &mut UserVm, dispatch: Dispatch) -> Result<(), String> {
        if dispatch.sample_offsets && !self.gpu.features.sample_offsets {
            return Err(format!(
                "the launch at {:#x}: a sample at a texel offset the kernel computes, outside a gather, which needs VK_KHR_maintenance8 and shaderImageGatherExtended, which {} lacks (GZ28c)",
                dispatch.at, self.gpu.name
            ));
        }
        // SAFETY: see `record`.
        unsafe { self.record(users, &dispatch) }
    }

    fn lacks(&self, dispatch: &Dispatch) -> bool {
        let is = |k: &KernelBuild| k.spirv == dispatch.spirv;
        !self.gpu.kernels.contains_key(&dispatch.spirv)
            && self.gpu.kernel_builds.line.place(is) == Place::Nowhere
    }

    fn build(&mut self, users: &mut UserVm, kernels: &[Dispatch]) -> Result<(), String> {
        let mut seen = HashSet::new();
        let mut new: Vec<&Dispatch> = kernels
            .iter()
            .filter(|d| self.lacks(d) && seen.insert(&d.spirv))
            .collect();
        let builds = self.gpu.kernel_builds.line.len();
        new.truncate(MAX_KERNEL_PIPELINES.saturating_sub(builds));
        // One kernel is built by its launch.
        if new.len() < 2 {
            return Ok(());
        }
        // SAFETY: see `record`.
        unsafe { self.make_room(users, new.len())? };
        let new = new.into_iter().map(|d| KernelBuild {
            at: d.at,
            spirv: d.spirv.clone(),
            slots: slots_of(d),
            recipe: d.recipe.clone(),
        });
        self.gpu.build_kernels(new.collect());
        Ok(())
    }

    fn probe(&mut self, users: &mut UserVm, dispatch: Dispatch) -> Result<Vec<u8>, String> {
        self.probe_bytes = None;
        self.dispatch(users, dispatch)?;
        self.wait(users)?;
        // A launch whose threads save themselves was submitted and waited
        // for as it was recorded (#1912), and the wait had nothing to run.
        if self.probe_bytes.is_none()
            && let Some(map) = self.probe_map.take()
        {
            // SAFETY: the buffer is held until the next wait, and its
            // submission was waited for.
            self.probe_bytes =
                Some(unsafe { std::slice::from_raw_parts(map, PROBE_BYTES as usize) }.to_vec());
        }
        self.probe_bytes
            .take()
            .ok_or_else(|| "the probe of a launch read back no set (GZ28v)".to_string())
    }

    fn wait(&mut self, users: &mut UserVm) -> Result<(), String> {
        if self.cb == vk::CommandBuffer::null() {
            if !self.submitted {
                return Ok(());
            }
            // M2 of `hv/docs/plans/phase-asahi/gz31-report/GZ31o.md`:
            // a launch whose threads save
            // themselves was submitted as it was recorded (#1912), and
            // left no command buffer. The images it wrote are copied out
            // and written back, and GD4's copies too, all the same: before,
            // the wait returned here, and a later launch or job read the
            // image from guest memory as it was before the launch (dEQP's
            // `synchronization` kernels of one thread that loops over a
            // storage image).
            // SAFETY: a command buffer of this live device, begun.
            unsafe { self.begin()? };
        }
        // SAFETY: the command buffer is this device's and recording; its
        // objects are freed only after the wait.
        unsafe {
            let waited = self.run_and_copy_out();
            // GZ28v: the probe's set, before its buffer is freed (the
            // misses of the real launches are taken at each submission).
            if waited.is_ok()
                && let Some(map) = self.probe_map
            {
                self.probe_bytes =
                    Some(std::slice::from_raw_parts(map, PROBE_BYTES as usize).to_vec());
            }
            self.drop_recorded();
            // #1912: a launch whose threads save themselves was submitted
            // when it was recorded, so none is left to save here.
            if waited? {
                return Err(
                    "a thread saved itself in a submission that does not resume it (#1912)".into(),
                );
            }
            self.write_back(users)?;
        }
        self.write_back_images(users)
    }

    fn forget_images(&mut self) {
        // SAFETY: called after a wait, so no pending command uses these
        // handles (`compute::run`); a recorded command buffer is freed
        // first all the same.
        unsafe {
            self.drop_recorded();
            // GD4's copies were taken from guest memory before the images
            // were written back into it: the next dispatch takes them
            // again.
            self.free_table();
            self.before.clear();
            self.leave_images();
        }
        self.image_bytes = 0;
    }

    fn binds_storage(&self, format: vk::Format) -> bool {
        if !self.gpu.features.storage_without_format {
            return false;
        }
        // SAFETY: a query of this live instance's physical device.
        let props = unsafe {
            self.gpu
                .instance
                .get_physical_device_format_properties(self.gpu.physical, format)
        };
        let need = vk::FormatFeatureFlags::STORAGE_IMAGE
            | vk::FormatFeatureFlags::TRANSFER_SRC
            | vk::FormatFeatureFlags::TRANSFER_DST;
        props.optimal_tiling_features.contains(need)
    }
}

/// What the build of a kernel's pipeline takes of the renderer. Unlike it,
/// this may go to another thread: Vulkan lets threads create objects of one
/// device at the same time.
#[derive(Clone, Copy)]
pub(super) struct Builder<'a> {
    pub(super) device: &'a ash::Device,
    pub(super) fused_fma: bool,
    pub(super) float_preserve: bool,
    pub(super) stage_samplers: u32,
}

impl Builder<'_> {
    /// [`Gpu::kernel_pipeline`].
    pub(super) unsafe fn build(&self, spirv: &[u32], layout: &Slots) -> VkResult<KernelPipeline> {
        let samplers = layout.samplers.len();
        super::super::draw::check_sampler_count("kernel", samplers, self.stage_samplers)?;
        let host = host_module(spirv, self.fused_fma, self.float_preserve)?;
        let mut k = KernelPipeline {
            module: vk::ShaderModule::null(),
            set_layout: vk::DescriptorSetLayout::null(),
            layout: vk::PipelineLayout::null(),
            pipeline: vk::Pipeline::null(),
        };
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        let made = unsafe {
            (|| -> VkResult<()> {
                k.module = self
                    .device
                    .create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&host), None)
                    .map_err(vkerr("vkCreateShaderModule of a translated kernel"))?;
                let mut bindings = vec![
                    vk::DescriptorSetLayoutBinding::default()
                        .binding(UNIFORM_BINDING)
                        .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                        .descriptor_count(1)
                        .stage_flags(vk::ShaderStageFlags::COMPUTE),
                ];
                let binding = |n: u32, ty: vk::DescriptorType, count: u32| {
                    vk::DescriptorSetLayoutBinding::default()
                        .binding(n)
                        .descriptor_type(ty)
                        .descriptor_count(count)
                        .stage_flags(vk::ShaderStageFlags::COMPUTE)
                };
                // GZ16: the storage image of each image the kernel names.
                for b in &layout.images {
                    bindings.push(binding(*b, vk::DescriptorType::STORAGE_IMAGE, 1));
                }
                // #1843: the textures it samples, their samplers and the
                // heap.
                for b in &layout.textures {
                    bindings.push(binding(*b, vk::DescriptorType::SAMPLED_IMAGE, 1));
                }
                for b in &layout.samplers {
                    bindings.push(binding(*b, vk::DescriptorType::SAMPLER, 1));
                }
                if layout.heap != 0 {
                    bindings.push(binding(
                        HEAP_BINDING,
                        vk::DescriptorType::SAMPLER,
                        layout.heap,
                    ));
                }
                // GZ28v: the arrays of the table of computed descriptors.
                if layout.table_images != 0 {
                    bindings.push(binding(
                        TABLE_BINDING,
                        vk::DescriptorType::SAMPLED_IMAGE,
                        layout.table_images,
                    ));
                }
                if layout.table_samplers != 0 {
                    bindings.push(binding(
                        SAMPLER_TABLE_BINDING,
                        vk::DescriptorType::SAMPLER,
                        layout.table_samplers,
                    ));
                }
                k.set_layout = self
                    .device
                    .create_descriptor_set_layout(
                        &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
                        None,
                    )
                    .map_err(vkerr("vkCreateDescriptorSetLayout"))?;
                let sets = [k.set_layout];
                let ranges = [vk::PushConstantRange::default()
                    .stage_flags(vk::ShaderStageFlags::COMPUTE)
                    .size(KERNEL_PUSH_BYTES)];
                k.layout = self
                    .device
                    .create_pipeline_layout(
                        &vk::PipelineLayoutCreateInfo::default()
                            .set_layouts(&sets)
                            .push_constant_ranges(&ranges),
                        None,
                    )
                    .map_err(vkerr("vkCreatePipelineLayout"))?;
                let stage = vk::PipelineShaderStageCreateInfo::default()
                    .stage(vk::ShaderStageFlags::COMPUTE)
                    .module(k.module)
                    .name(c"main");
                // GZ28y: a part of a split launch names its first group in
                // the push constants, not with `vkCmdDispatchBase`.
                let info = vk::ComputePipelineCreateInfo::default()
                    .stage(stage)
                    .layout(k.layout);
                k.pipeline = self
                    .device
                    .create_compute_pipelines(vk::PipelineCache::null(), &[info], None)
                    .map_err(|(_, e)| format!("vkCreateComputePipelines: {e}"))?[0];
                Ok(())
            })()
        };
        match made {
            Ok(()) => Ok(k),
            Err(why) => {
                // SAFETY: the handles are this device's, or null.
                unsafe { self.destroy(&k) };
                Err(why)
            }
        }
    }

    pub(super) unsafe fn destroy(&self, k: &KernelPipeline) {
        // SAFETY: the function's contract: handles of this device, or null,
        // that no pending command uses.
        unsafe {
            self.device.destroy_pipeline(k.pipeline, None);
            self.device.destroy_pipeline_layout(k.layout, None);
            self.device
                .destroy_descriptor_set_layout(k.set_layout, None);
            self.device.destroy_shader_module(k.module, None);
        }
    }
}

/// The bindings of the set of `dispatch`'s kernel beside its uniform buffer: its
/// storage images (GZ16), its sampled images and samplers, the size of the array
/// of the sampler heap, 0 for none (#1843), and those of the arrays of a table of
/// computed textures and samplers (GZ28v).
fn slots_of(dispatch: &Dispatch) -> Slots {
    let sampled = &dispatch.sampled;
    let slot = |u: &ImageUse| TEXTURE_BINDING + u.slot;
    let (table_images, table_samplers) = match &dispatch.computed {
        KernelComputed::Table { parts, .. } => (
            parts.textures.len() as u32 + parts.blank.map_or(0, |(_, n)| n),
            parts.samplers.len() as u32,
        ),
        _ => (0, 0),
    };
    Slots {
        images: dispatch.images.iter().map(slot).collect(),
        textures: sampled.textures.iter().map(|t| t.binding).collect(),
        samplers: sampled.samplers.iter().map(|s| s.binding).collect(),
        heap: sampled.heap.len() as u32,
        table_images,
        table_samplers,
    }
}

/// A line for a build of `words` words, for the launch at `at`, that took longer
/// than [`SLOW_BUILD`].
fn slow_build(at: u64, words: usize, took: Duration) {
    if took > SLOW_BUILD {
        log::warn!(
            "apple/agx: the host's pipeline of the kernel of the launch at {at:#x} took {} ms: {words} words of SPIR-V",
            took.as_millis(),
        );
    }
}

impl Gpu {
    /// The host image of `u`, the view of `tree`, with nothing in it yet and
    /// no copy of guest memory: in `format`, `span` bytes of it to be read.
    unsafe fn make_image(
        &self,
        u: &ImageUse,
        format: vk::Format,
        mutable: bool,
        tree: &Miptree,
        span: u64,
    ) -> VkResult<HostImage> {
        #[cfg(test)]
        {
            use std::sync::atomic::Ordering::Relaxed;
            let refuse = &self.kept_images.refuse;
            if refuse.load(Relaxed) != 0 {
                refuse.fetch_sub(1, Relaxed);
                return Err("no memory for an image (a test)".into());
            }
        }
        let (extent, layers) = u.image.extent(tree);
        let (_, len) = u.image.view_range(tree);
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        unsafe {
            let now = self.read_back_buffer(len as u64)?;
            let three = u.image.dimension == Dimension::D3;
            let d = &self.device;
            let image = match d.create_image(
                &vk::ImageCreateInfo::default()
                    .flags(if mutable {
                        vk::ImageCreateFlags::MUTABLE_FORMAT
                    } else {
                        vk::ImageCreateFlags::empty()
                    })
                    .image_type(if three {
                        vk::ImageType::TYPE_3D
                    } else {
                        vk::ImageType::TYPE_2D
                    })
                    .format(format)
                    .extent(extent)
                    .mip_levels(1)
                    .array_layers(layers)
                    .samples(vk::SampleCountFlags::TYPE_1)
                    .tiling(vk::ImageTiling::OPTIMAL)
                    .usage(
                        vk::ImageUsageFlags::STORAGE
                            | vk::ImageUsageFlags::TRANSFER_SRC
                            | vk::ImageUsageFlags::TRANSFER_DST,
                    ),
                None,
            ) {
                Ok(image) => image,
                Err(e) => {
                    self.free(&now);
                    return Err(format!("vkCreateImage: {e}"));
                }
            };
            let req = d.get_image_memory_requirements(image);
            let memory = self
                .memory_type(req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL)
                .ok_or_else(|| "no device-local memory type for an image".to_string())
                .and_then(|index| {
                    d.allocate_memory(
                        &vk::MemoryAllocateInfo::default()
                            .allocation_size(req.size)
                            .memory_type_index(index),
                        None,
                    )
                    .map_err(|e| format!("vkAllocateMemory of an image: {e}"))
                });
            let memory = match memory {
                Ok(m) => m,
                Err(e) => {
                    d.destroy_image(image, None);
                    self.free(&now);
                    return Err(e);
                }
            };
            let range = color_range(layers);
            let view = d.bind_image_memory(image, memory, 0).and_then(|()| {
                d.create_image_view(
                    &vk::ImageViewCreateInfo::default()
                        .image(image)
                        .view_type(view_type(u.image.dimension))
                        .format(format)
                        .subresource_range(range),
                    None,
                )
            });
            let view = match view {
                Ok(v) => v,
                Err(e) => {
                    d.destroy_image(image, None);
                    d.free_memory(memory, None);
                    self.free(&now);
                    return Err(format!("the image's view: {e}"));
                }
            };
            Ok(HostImage {
                image,
                view,
                format,
                mutable,
                views: Vec::new(),
                memory,
                now,
                back: None,
                guest: Vec::new(),
                info: u.image,
                bands: tree.bands(u.image.level),
                tree: tree.clone(),
                span,
                extent,
                layers,
                len,
                uploading: true,
                dirty: false,
                written: None,
                whole: false,
                found: None,
            })
        }
    }

    /// The buffer that `h` is copied into once a dispatch wrote it.
    unsafe fn back_buffer(&self, h: &mut HostImage) -> VkResult<()> {
        if h.back.is_none() {
            // SAFETY: the function's contract.
            h.back = Some(unsafe { self.read_back_buffer(h.len as u64)? });
        }
        Ok(())
    }

    /// Card #3010: the flags of the rows of `h` that its kernels write, all 0,
    /// for an image that is large enough. Without memory for them the image
    /// is copied whole.
    unsafe fn record_buffer(&self, h: &mut HostImage) {
        if h.written.is_some() || h.len < self.kept_images.record_from {
            return;
        }
        let height = h.extent.height;
        // The slices of a 3D image are its layers.
        let layers = h.layers * h.extent.depth;
        let (shift, row) = Written::groups(height, layers);
        let bytes = 4 * row as usize * layers as usize;
        // SAFETY: the function's contract: this live device, and a mapping of
        // `bytes` that nothing uses yet.
        unsafe {
            let flags = match self.read_back_buffer(bytes as u64) {
                Ok(flags) => flags,
                Err(e) => {
                    log::debug!("apple/agx: {e}: an image without the record of its rows");
                    return;
                }
            };
            std::ptr::write_bytes(flags.map, 0, bytes);
            h.written = Some(Written {
                flags,
                height,
                layers,
                shift,
                row,
            });
        }
    }

    unsafe fn destroy_image(&self, h: &HostImage) {
        // SAFETY: the function's contract: handles of this device that no
        // pending command uses.
        unsafe {
            for (_, v) in &h.views {
                self.device.destroy_image_view(*v, None);
            }
            self.device.destroy_image_view(h.view, None);
            self.device.destroy_image(h.image, None);
            self.device.free_memory(h.memory, None);
            self.free(&h.now);
            if let Some(back) = &h.back {
                self.free(back);
            }
            if let Some(w) = &h.written {
                self.free(&w.flags);
            }
        }
    }

    /// Drop the images kept between jobs. No command is pending.
    pub(super) unsafe fn drop_kept_images(&mut self) {
        for h in std::mem::take(&mut self.kept_images.list) {
            // SAFETY: the function's contract.
            unsafe { self.destroy_image(&h) };
        }
    }

    /// A compute pipeline of the translated kernel `spirv`, with the layout
    /// of a kernel.
    unsafe fn kernel_pipeline(&self, spirv: &[u32], layout: &Slots) -> VkResult<KernelPipeline> {
        // SAFETY: the function's contract.
        unsafe { self.builder().build(spirv, layout) }
    }

    /// Build `kernels` on other threads, in their order.
    fn build_kernels(&mut self, kernels: Vec<KernelBuild>) {
        let cpus = std::thread::available_parallelism().map_or(1, usize::from);
        let (least, most) = KERNEL_BUILD_THREADS.into_inner();
        let threads = (cpus / 2).clamp(least, most).min(cpus);
        let mut builds = std::mem::take(&mut self.kernel_builds);
        #[cfg(test)]
        let longer = builds.longer;
        let make = || {
            let waited = self.waited();
            let device = self.device.clone();
            let of = self.builder();
            let (fused_fma, float_preserve) = (of.fused_fma, of.float_preserve);
            let stage_samplers = of.stage_samplers;
            move |k: &KernelBuild| {
                let _waits = &waited;
                #[cfg(test)]
                std::thread::sleep(longer);
                let builder = Builder {
                    device: &device,
                    fused_fma,
                    float_preserve,
                    stage_samplers,
                };
                // SAFETY: the device outlives the thread: its drop waits for the
                // builds first.
                unsafe { builder.build(&k.spirv, &k.slots) }
            }
        };
        builds.since.get_or_insert_with(Instant::now);
        builds.line.put(kernels, threads, BUILD_STACK, make);
        self.kernel_builds = builds;
    }

    /// Keep the kernels that were built on other threads since the last call.
    fn take_kernels(&mut self) {
        for done in self.kernel_builds.line.take() {
            let (k, builds) = (done.key, &mut self.kernel_builds);
            builds.built += 1;
            builds.alone += done.took;
            slow_build(k.at, k.spirv.len(), done.took);
            match done.made {
                Ok(made) => {
                    self.kernel_built(&k.recipe, &k.spirv, k.slots.clone());
                    self.kernels.insert(k.spirv.clone(), made);
                }
                // The launch builds it again, and gives the refusal.
                Err(e) => log::debug!("apple/agx: a kernel is not built ahead: {e}"),
            }
        }
        if self.kernel_builds.line.len() == 0
            && let Some(since) = self.kernel_builds.since.take()
        {
            let builds = &mut self.kernel_builds;
            log::info!(
                "apple/agx: {} kernels built beside the launches in {} ms, one after the other {} ms",
                std::mem::take(&mut builds.built),
                since.elapsed().as_millis(),
                std::mem::take(&mut builds.alone).as_millis()
            );
        }
    }

    /// Wait for the kernel of `spirv` where another thread builds it: whether it
    /// is there. `Err` when the firmware stops the job; the builds go on.
    unsafe fn wait_for_kernel(&mut self, spirv: &[u32]) -> VkResult<bool> {
        let is = |k: &KernelBuild| k.spirv == spirv;
        loop {
            self.take_kernels();
            if self.kernels.contains_key(spirv) {
                #[cfg(test)]
                {
                    let builds = &mut self.kernel_builds;
                    builds.left = builds.left.max(builds.line.len());
                }
                return Ok(true);
            }
            let line = &self.kernel_builds.line;
            match line.place(is) {
                Place::Nowhere => return Ok(false),
                // No thread started: the launch builds it.
                Place::Waits if !line.works() => {
                    line.withdraw(is);
                    return Ok(false);
                }
                _ => line.wait(BUILD_LOOK),
            }
            self.stop_checked("the build of a launch's kernel")?;
        }
    }

    /// Wait for the threads that build kernels, and destroy what they made.
    ///
    /// # Safety
    ///
    /// The device lives.
    pub(super) unsafe fn end_kernel_builds(&mut self) {
        for done in self.kernel_builds.line.end() {
            if let Ok(made) = done.made {
                // SAFETY: a handle of this device that no command uses.
                unsafe { self.destroy_kernel(&made) };
            }
        }
    }

    fn builder(&self) -> Builder<'_> {
        Builder {
            device: &self.device,
            fused_fma: self.features.fused_fma,
            float_preserve: self.features.float_preserve,
            stage_samplers: self.features.stage_samplers,
        }
    }

    /// The time to build a kernel of `spirv` that binds no image, for a test.
    #[cfg(test)]
    pub(super) fn time_of_build(&self, spirv: &[u32]) -> VkResult<Duration> {
        let layout = Slots::default();
        let started = Instant::now();
        // SAFETY: handles of this live device; no command uses the pipeline.
        unsafe {
            let k = self.kernel_pipeline(spirv, &layout)?;
            let took = started.elapsed();
            self.destroy_kernel(&k);
            Ok(took)
        }
    }

    pub(super) unsafe fn destroy_kernel(&self, k: &KernelPipeline) {
        // SAFETY: the function's contract.
        unsafe { self.builder().destroy(k) };
    }
}
