//! The dispatches of a compute job on the renderer's device (phase asahi
//! GS2, card GZ14c of `hv/docs/plans/phase-asahi/GS1-GPU.md`, GD9, GD10,
//! GD4, GD7): the [`compute::Dispatcher`] of [`super::VulkanRenderer`].
//!
//! - **A pipeline per translated kernel and local size**, cached by its
//!   SPIR-V, which holds the local size (GD7). Its layout is the uniform
//!   buffer of the kernel's USC words at set 0 and the push constants of a
//!   kernel: the address table, eight zero bytes, the global size, the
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
//! - **A wait** submits the command buffer and waits for its fence, with no
//!   limit of time, as a fragment job does. [`compute::run`] waits before an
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

use std::collections::HashMap;
use std::time::{Duration, Instant};

use ash::vk;
use vmlab_hv_agx::translate::{
    HEAP_BINDING, KERNEL_PUSH_BYTES, PROBE_BYTES, PROBE_SLOTS_AT, PUSH_GROUP_BASE,
    PUSH_KERNEL_LOOKUP, PUSH_KERNEL_PROBE, SAMPLER_TABLE_BINDING, TABLE_BINDING, TEXTURE_BINDING,
    UNIFORM_BINDING,
};

use super::super::cdm;
use super::super::compute::{self, Dispatch, ImageUse, KernelComputed};
use super::super::draw::TextureUse;
use super::super::image::WrittenImage;
use super::super::miptree::{Bands, Miptree};
use super::super::sampling;
use super::super::texture::Dimension;
use super::super::uat::{self, UserVm};
use super::{Allocation, Gpu, KERNEL_TIMESTAMPS, Table, VkResult, on_device, vkerr};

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
}

impl HostImage {
    /// The host's bytes behind the image: its own, the mapped buffers and
    /// the copy of guest memory.
    fn bytes(&self) -> usize {
        self.len * (2 + usize::from(self.back.is_some())) + self.guest.len()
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
}

impl Default for KeptImages {
    fn default() -> Self {
        Self {
            list: Vec::new(),
            limit: MAX_KEPT_IMAGE_BYTES,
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
    /// The host images and their buffers made.
    pub make: Duration,
    /// Guest memory read, and compared with what a kept image was made from.
    pub read: Duration,
    /// The conversion to the host's packed form.
    pub convert: Duration,
    /// The textures the kernels sample: all of these.
    pub textures: Duration,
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
            "{} image(s), {} kept, {} KiB uploaded, {} KiB stored: make {} us, read {} us, conversion {} us, textures {} us, submissions {} us ({} us on the device), store {} us",
            self.images,
            self.kept,
            self.uploaded >> 10,
            self.stored >> 10,
            us(self.make),
            us(self.read),
            us(self.convert),
            us(self.textures),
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

/// The most kernel pipelines the renderer keeps (GR8, GD7).
pub const MAX_KERNEL_PIPELINES: usize = 64;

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
    /// The command buffer being recorded, and how many dispatches it holds.
    cb: vk::CommandBuffer,
    recorded: usize,
    /// GZ31o (M2): a part of a launch was submitted since the last wait
    /// (#1882, #1912), so the wait has images and copies to write back
    /// even when no command buffer is left to submit.
    submitted: bool,
    /// The submissions of this job so far, over its waits (GD32).
    job_submissions: u64,
    /// The uniform buffers and descriptor pools of the recorded dispatches:
    /// freed after the wait.
    held: Vec<Allocation>,
    pools: Vec<vk::DescriptorPool>,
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
            probe_map: None,
            probe_bytes: None,
            misses: Vec::new(),
            parts: Parts::default(),
        }
    }

    /// Free what the job made, and give its time by part. No command is
    /// pending: every submit is waited for.
    pub(super) fn release(mut self) -> Parts {
        // SAFETY: handles of this device that no pending command uses.
        unsafe {
            self.drop_recorded();
            if let Some(table) = self.table.take() {
                self.gpu.free_table(&table);
            }
            if let Some(zero) = self.zero.take() {
                self.gpu.free(&zero);
            }
            if let Some(status) = self.status.take() {
                self.gpu.free(&status);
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
            if self.cb != vk::CommandBuffer::null() {
                self.gpu
                    .device
                    .free_command_buffers(self.gpu.pool, &[self.cb]);
                self.cb = vk::CommandBuffer::null();
            }
            for pool in self.pools.drain(..) {
                self.gpu.device.destroy_descriptor_pool(pool, None);
            }
            for allocation in self.held.drain(..) {
                self.gpu.free(&allocation);
            }
            for (image, view, memory) in self.textures.drain(..) {
                self.gpu.device.destroy_image_view(view, None);
                self.gpu.device.destroy_image(image, None);
                self.gpu.device.free_memory(memory, None);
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

    /// The address table of the job's context and the zero bytes, at the
    /// first dispatch.
    unsafe fn tables(&mut self, users: &UserVm) -> VkResult<(u64, u64)> {
        // SAFETY: the function's contract: handles of this live device.
        unsafe {
            if self.table.is_none() {
                let table = self.gpu.table(users, self.slot, |_| true, MAX_COPY_PAGES)?;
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
        if self.gpu.kernels.len() >= MAX_KERNEL_PIPELINES {
            // GR8: drop the cache (GD7), once no recorded dispatch uses it.
            use compute::Dispatcher;
            if self.recorded != 0 {
                self.wait(users)?;
            }
            for old in std::mem::take(&mut self.gpu.kernels).into_values() {
                // SAFETY: handles of this device that no pending command
                // uses.
                unsafe { self.gpu.destroy_kernel(&old) };
            }
        }
        let images: Vec<u32> = dispatch
            .images
            .iter()
            .map(|u| TEXTURE_BINDING + u.slot)
            .collect();
        let sampled = &dispatch.sampled;
        let layout = KernelLayout {
            images: &images,
            textures: &sampled
                .textures
                .iter()
                .map(|t| t.binding)
                .collect::<Vec<_>>(),
            samplers: &sampled
                .samplers
                .iter()
                .map(|s| s.binding)
                .collect::<Vec<_>>(),
            heap: sampled.heap.len() as u32,
            table_images: match &dispatch.computed {
                KernelComputed::Table { parts, .. } => {
                    (parts.textures.len() + usize::from(parts.blank.is_some())) as u32
                }
                _ => 0,
            },
            table_samplers: match &dispatch.computed {
                KernelComputed::Table { parts, .. } => parts.samplers.len() as u32,
                _ => 0,
            },
        };
        // SAFETY: the function's contract.
        let k = unsafe { self.gpu.kernel_pipeline(&dispatch.spirv, &layout)? };
        self.gpu.kernels.insert(dispatch.spirv.clone(), k);
        Ok(k)
    }

    /// The command buffer, begun when there is none.
    unsafe fn begin(&mut self) -> VkResult<vk::CommandBuffer> {
        if self.cb != vk::CommandBuffer::null() {
            return Ok(self.cb);
        }
        // SAFETY: the function's contract: handles of this live device.
        unsafe {
            let d = &self.gpu.device;
            let cb = d
                .allocate_command_buffers(
                    &vk::CommandBufferAllocateInfo::default()
                        .command_pool(self.gpu.pool)
                        .level(vk::CommandBufferLevel::PRIMARY)
                        .command_buffer_count(1),
                )
                .map_err(vkerr("vkAllocateCommandBuffers"))?[0];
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
        let (extent, layers) = u.image.extent(&tree);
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
            let three = u.image.dimension == Dimension::D3;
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
                copies.push(
                    vk::BufferImageCopy::default()
                        .buffer_offset(band.host.start as u64)
                        .image_subresource(vk::ImageSubresourceLayers {
                            aspect_mask: vk::ImageAspectFlags::COLOR,
                            mip_level: 0,
                            base_array_layer: if three { 0 } else { band.layer },
                            layer_count: 1,
                        })
                        .image_offset(vk::Offset3D {
                            x: 0,
                            y: band.rows.start as i32,
                            z: if three { band.layer as i32 } else { 0 },
                        })
                        .image_extent(vk::Extent3D {
                            width: extent.width,
                            height: band.rows.len() as u32,
                            depth: 1,
                        }),
                );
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

    /// The copy of a host image into its buffer: the view's
    /// level, every layer, packed as `Miptree::to_host` packs it.
    fn region(h: &HostImage) -> vk::BufferImageCopy {
        vk::BufferImageCopy::default()
            .buffer_offset(0)
            .image_subresource(vk::ImageSubresourceLayers {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                mip_level: 0,
                base_array_layer: 0,
                layer_count: h.layers,
            })
            .image_extent(h.extent)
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
                    &[Self::region(h)],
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
    /// that is the same is neither converted nor written (card #3001).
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
                let (now, new) = (&mut now[band.host.clone()], &new[band.host.clone()]);
                if now == new {
                    continue;
                }
                let old = h.guest[band.guest.clone()].to_vec();
                let rows = now.chunks_exact_mut(row).zip(new.chunks_exact(row));
                for (y, (now, new)) in band.rows.clone().zip(rows) {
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
        // SAFETY: the function's contract.
        unsafe { self.upload(&t.image, &host, &sampling::copies(&tree, &t.image)) }
    }

    /// A sampled image of `image` whose texels are not written, moved to
    /// the layout the compute stage reads (GZ32c, V12): for a view that
    /// reads no texel, such as a null descriptor's; freed after the wait.
    unsafe fn blank(&mut self, image: &sampling::HostImage) -> VkResult<vk::ImageView> {
        // SAFETY: the function's contract: handles of this live device; the
        // command buffer is waited for before any object it uses is freed.
        unsafe {
            let made = self.gpu.sampled_image(image)?;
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
            let staging = self.gpu.host_buffer((host.len() as u64).max(16))?;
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
        if (0..3).any(|d| local[d] > limits.size[d])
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
            let mut from = Instant::now();
            let mut texture_views = Vec::with_capacity(sampled.textures.len());
            for t in &sampled.textures {
                texture_views.push((t.binding, self.texture(users, t)?));
            }
            lap(&mut from, &mut self.parts.textures);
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
                if let Some(blank) = &parts.blank {
                    let (host, copies) = sampling::blank_upload(blank);
                    table_views.push(self.upload(blank, &host, &copies)?);
                }
                for h in &parts.samplers {
                    let made = self.gpu.sampler(h)?;
                    self.samplers.push(made);
                    table_samplers.push(made);
                }
            }
            let uniforms = self.gpu.host_buffer(dispatch.uniforms.len() as u64)?;
            std::ptr::copy_nonoverlapping(
                dispatch.uniforms.as_ptr(),
                uniforms.map,
                dispatch.uniforms.len(),
            );
            let buffer = uniforms.buffer;
            self.held.push(uniforms);
            let d = &self.gpu.device;
            let mut sizes = vec![
                vk::DescriptorPoolSize::default()
                    .ty(vk::DescriptorType::UNIFORM_BUFFER)
                    .descriptor_count(1),
            ];
            if !views.is_empty() {
                sizes.push(
                    vk::DescriptorPoolSize::default()
                        .ty(vk::DescriptorType::STORAGE_IMAGE)
                        .descriptor_count(views.len() as u32),
                );
            }
            if !texture_views.is_empty() || !table_views.is_empty() {
                sizes.push(
                    vk::DescriptorPoolSize::default()
                        .ty(vk::DescriptorType::SAMPLED_IMAGE)
                        .descriptor_count((texture_views.len() + table_views.len()) as u32),
                );
            }
            let sampler_count = samplers.len() + heap.len() + table_samplers.len();
            if sampler_count != 0 {
                sizes.push(
                    vk::DescriptorPoolSize::default()
                        .ty(vk::DescriptorType::SAMPLER)
                        .descriptor_count(sampler_count as u32),
                );
            }
            let pool = d
                .create_descriptor_pool(
                    &vk::DescriptorPoolCreateInfo::default()
                        .max_sets(1)
                        .pool_sizes(&sizes),
                    None,
                )
                .map_err(vkerr("vkCreateDescriptorPool"))?;
            self.pools.push(pool);
            let layouts = [k.set_layout];
            let set = d
                .allocate_descriptor_sets(
                    &vk::DescriptorSetAllocateInfo::default()
                        .descriptor_pool(pool)
                        .set_layouts(&layouts),
                )
                .map_err(vkerr("vkAllocateDescriptorSets"))?[0];
            let info = [vk::DescriptorBufferInfo::default()
                .buffer(buffer)
                .offset(0)
                .range(vk::WHOLE_SIZE)];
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
                    let table = self.gpu.host_buffer(bytes as u64)?;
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
            push[16..40].copy_from_slice(&dispatch.global_words());
            // #1882: the budget of steps of each thread, and the word that
            // a thread past it sets.
            push[40..48].copy_from_slice(&self.gpu.step_budget.to_le_bytes());
            let status = self.status.as_ref().expect("made with the tables").address;
            push[48..56].copy_from_slice(&status.to_le_bytes());
            // #1912: the save area of a kernel whose threads save
            // themselves past their budget, zeroed: no thread has saved.
            #[cfg(test)]
            let resume_bytes = if self.gpu.save_always {
                dispatch.resume_bytes.max(4)
            } else {
                dispatch.resume_bytes
            };
            #[cfg(not(test))]
            let resume_bytes = dispatch.resume_bytes;
            let save = match cdm::save_bytes(dispatch.grid.global, resume_bytes) {
                Some(bytes) => {
                    let area = self.gpu.host_buffer(bytes)?;
                    std::ptr::write_bytes(area.map, 0, bytes as usize);
                    let address = area.address;
                    self.held.push(area);
                    address
                }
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
                    self.record_part(k, set, &push, part, dispatch.at, true)?;
                    (took, saved) = self.submit_part()?;
                    // Counted once it ran: a late job stops before it (GD32).
                    self.gpu.resumes += 1;
                }
                if resumes != 0 {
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
            let waited = self.submit_and_wait();
            self.gpu
                .device
                .free_command_buffers(self.gpu.pool, &[self.cb]);
            self.cb = vk::CommandBuffer::null();
            self.recorded = 0;
            self.submitted = true;
            waited
        }
    }

    /// Submit the command buffer and wait for it; the time of the
    /// submission and whether a thread saved itself (#1912).
    unsafe fn submit_and_wait(&mut self) -> VkResult<(cdm::SubmissionTime, bool)> {
        // GD32: no submission after the job's first past its deadline.
        if self.job_submissions != 0 {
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
            // A job is done when the call returns (queue.rs): wait for the
            // device, with no limit of time.
            let waited = d.wait_for_fences(&[self.gpu.fence], true, u64::MAX);
            let took = started.elapsed();
            d.reset_fences(&[self.gpu.fence])
                .map_err(vkerr("vkResetFences"))?;
            waited.map_err(vkerr("vkWaitForFences"))?;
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
            self.log_misses();
            let launches = std::mem::take(&mut self.launches);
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
        let (over, saved) = unsafe {
            let words = status.map.cast::<u32>();
            let saved_at = words.add(vmlab_hv_agx::translate::STATUS_SAVED as usize / 4);
            let over = std::ptr::read_volatile(words);
            let saved = std::ptr::read_volatile(saved_at);
            std::ptr::write_volatile(words, 0);
            std::ptr::write_volatile(saved_at, 0);
            (over != 0, saved != 0)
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
        if !over {
            return Ok(saved);
        }
        let at: Vec<String> = launches.iter().map(|a| format!("{a:#x}")).collect();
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
            self.record_downloads();
            let waited = self.submit_and_wait();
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
            if waited?.1 {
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
            if let Some(table) = self.table.take() {
                self.gpu.free_table(&table);
            }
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

/// The bindings of a kernel's set beside its uniform buffer: its storage
/// images (GZ16), its sampled images and samplers, and the size of the
/// array of the sampler heap, 0 for none (#1843).
pub(super) struct KernelLayout<'a> {
    pub(super) images: &'a [u32],
    pub(super) textures: &'a [u32],
    pub(super) samplers: &'a [u32],
    pub(super) heap: u32,
    /// GZ28v: the sizes of the arrays of a table of computed textures and
    /// samplers, 0 for none.
    pub(super) table_images: u32,
    pub(super) table_samplers: u32,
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
    pub(super) unsafe fn kernel_pipeline(
        &self,
        spirv: &[u32],
        layout: &KernelLayout,
    ) -> VkResult<KernelPipeline> {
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
                    .create_shader_module(
                        &vk::ShaderModuleCreateInfo::default().code(&self.host_module(spirv)?),
                        None,
                    )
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
                for b in layout.images {
                    bindings.push(binding(*b, vk::DescriptorType::STORAGE_IMAGE, 1));
                }
                // #1843: the textures it samples, their samplers and the
                // heap.
                for b in layout.textures {
                    bindings.push(binding(*b, vk::DescriptorType::SAMPLED_IMAGE, 1));
                }
                for b in layout.samplers {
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
                unsafe { self.destroy_kernel(&k) };
                Err(why)
            }
        }
    }

    pub(super) unsafe fn destroy_kernel(&self, k: &KernelPipeline) {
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
