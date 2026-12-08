//! The dispatches of a compute job on the renderer's device (phase asahi
//! GS2, card GZ14c of `hv/docs/plans/phase-asahi/GS1-GPU.md`, GD9, GD10,
//! GD4, GD7): the [`compute::Dispatcher`] of [`super::VulkanRenderer`].
//!
//! - **A pipeline per translated kernel and local size**, cached by its
//!   SPIR-V, which holds the local size (GD7). Its layout is the uniform
//!   buffer of the kernel's USC words at set 0 and the push constants of a
//!   kernel: the address table, eight zero bytes and the global size
//!   (`translate::KERNEL_PUSH_BYTES`). At [`MAX_KERNEL_PIPELINES`] the cache
//!   is dropped, after the dispatches recorded so far have finished.
//! - **One dispatch per launch** (GD10): the host's group count is the
//!   global size divided by the local size, rounded up, and the guard of the
//!   global size in the kernel stops the threads past it. Dispatches are
//!   recorded into one command buffer with a barrier between each two, so a
//!   launch sees the stores of the launches before it (GD9).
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
//! Sources: the Vulkan 1.3 specification (compute pipelines, push
//! constants, `vkCmdDispatch`, memory barriers).

use ash::vk;
use vm_memory::{Bytes, GuestAddress};
use vmlab_hv_agx::translate::{KERNEL_PUSH_BYTES, UNIFORM_BINDING};

use super::super::compute::{self, Dispatch};
use super::super::uat::{self, UserVm};
use super::{Allocation, Gpu, Table, VkResult, vkerr};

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
    /// The command buffer being recorded, and how many dispatches it holds.
    cb: vk::CommandBuffer,
    recorded: usize,
    /// The uniform buffers and descriptor pools of the recorded dispatches:
    /// freed after the wait.
    held: Vec<Allocation>,
    pools: Vec<vk::DescriptorPool>,
}

impl<'a> Dispatches<'a> {
    pub(super) fn new(gpu: &'a mut Gpu, slot: u32) -> Self {
        Self {
            gpu,
            slot,
            table: None,
            before: Vec::new(),
            zero: None,
            cb: vk::CommandBuffer::null(),
            recorded: 0,
            held: Vec::new(),
            pools: Vec::new(),
        }
    }

    /// Free what the job made. No command is pending: every submit is
    /// waited for.
    pub(super) fn release(mut self) {
        // SAFETY: handles of this device that no pending command uses.
        unsafe {
            self.drop_recorded();
            if let Some(table) = self.table.take() {
                self.gpu.free_table(&table);
            }
            if let Some(zero) = self.zero.take() {
                self.gpu.free(&zero);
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
            self.recorded = 0;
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
        let Some(copies) = &table.copies else {
            return Ok(());
        };
        let page = uat::PAGE as usize;
        for (n, (va, pa)) in table.copied.iter().enumerate() {
            // SAFETY: the copies' mapping holds a page for each copied
            // page, and no command is pending.
            let now = unsafe { std::slice::from_raw_parts(copies.map.add(n * page), page) };
            let before = &mut self.before[n * page..(n + 1) * page];
            if now == before {
                continue;
            }
            let mut ram = vec![0u8; page];
            users
                .memory()
                .read_slice(&mut ram, GuestAddress(*pa))
                .map_err(|e| format!("the page at {va:#x}: {e}"))?;
            for ((r, n), b) in ram.iter_mut().zip(now).zip(before.iter()) {
                if n != b {
                    *r = *n;
                }
            }
            users
                .memory()
                .write_slice(&ram, GuestAddress(*pa))
                .map_err(|e| format!("the write-back of the page at {va:#x}: {e}"))?;
            before.copy_from_slice(now);
        }
        Ok(())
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
        // SAFETY: the function's contract.
        let k = unsafe { self.gpu.kernel_pipeline(&dispatch.spirv)? };
        self.gpu.kernels.insert(dispatch.spirv.clone(), k);
        Ok(k)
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
        // GD11, O2 of GZ13: a kernel whose local memory the device does not
        // have is refused by name; GU8 found none in the corpus
        // (`GZ15-REPORT.md`).
        if dispatch.local_bytes.next_multiple_of(4) > limits.shared {
            return Err(format!(
                "the launch at {:#x}: {} bytes of local memory, past the device's {} (GD11)",
                dispatch.at, dispatch.local_bytes, limits.shared
            ));
        }
        // SAFETY: the function's contract: handles of this live device; the
        // command buffer is waited for before any object it uses is freed.
        unsafe {
            let (table, zero) = self.tables(users)?;
            let k = self.pipeline(users, dispatch)?;
            let uniforms = self.gpu.host_buffer(dispatch.uniforms.len() as u64)?;
            std::ptr::copy_nonoverlapping(
                dispatch.uniforms.as_ptr(),
                uniforms.map,
                dispatch.uniforms.len(),
            );
            let buffer = uniforms.buffer;
            self.held.push(uniforms);
            let d = &self.gpu.device;
            let sizes = [vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::UNIFORM_BUFFER)
                .descriptor_count(1)];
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
            d.update_descriptor_sets(
                &[vk::WriteDescriptorSet::default()
                    .dst_set(set)
                    .dst_binding(UNIFORM_BINDING)
                    .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                    .buffer_info(&info)],
                &[],
            );
            if self.cb == vk::CommandBuffer::null() {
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
            } else if self.recorded != 0 {
                // GD9: the barrier after a launch ends its dispatch; the
                // next sees its stores.
                d.cmd_pipeline_barrier(
                    self.cb,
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
            let cb = self.cb;
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, k.pipeline);
            d.cmd_bind_descriptor_sets(
                cb,
                vk::PipelineBindPoint::COMPUTE,
                k.layout,
                0,
                &[set],
                &[],
            );
            let mut push = [0u8; KERNEL_PUSH_BYTES as usize];
            push[..8].copy_from_slice(&table.to_le_bytes());
            push[8..16].copy_from_slice(&zero.to_le_bytes());
            push[16..].copy_from_slice(&dispatch.global_words());
            d.cmd_push_constants(cb, k.layout, vk::ShaderStageFlags::COMPUTE, 0, &push);
            let [x, y, z] = dispatch.grid.groups();
            d.cmd_dispatch(cb, x, y, z);
            self.recorded += 1;
            Ok(())
        }
    }

    /// Submit the command buffer and wait for it.
    unsafe fn submit_and_wait(&mut self) -> VkResult<()> {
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
            d.end_command_buffer(cb)
                .map_err(vkerr("vkEndCommandBuffer"))?;
            let buffers = [cb];
            d.queue_submit(
                self.gpu.queue,
                &[vk::SubmitInfo::default().command_buffers(&buffers)],
                self.gpu.fence,
            )
            .map_err(vkerr("vkQueueSubmit"))?;
            // A job is done when the call returns (queue.rs): wait for the
            // device, with no limit of time.
            let waited = d.wait_for_fences(&[self.gpu.fence], true, u64::MAX);
            d.reset_fences(&[self.gpu.fence])
                .map_err(vkerr("vkResetFences"))?;
            waited.map_err(vkerr("vkWaitForFences"))
        }
    }
}

impl compute::Dispatcher for Dispatches<'_> {
    fn dispatch(&mut self, users: &mut UserVm, dispatch: Dispatch) -> Result<(), String> {
        // SAFETY: see `record`.
        unsafe { self.record(users, &dispatch) }
    }

    fn wait(&mut self, users: &mut UserVm) -> Result<(), String> {
        if self.cb == vk::CommandBuffer::null() {
            return Ok(());
        }
        // SAFETY: the command buffer is this device's and recording; its
        // objects are freed only after the wait.
        unsafe {
            let waited = self.submit_and_wait();
            self.drop_recorded();
            waited?;
            self.write_back(users)
        }
    }
}

impl Gpu {
    /// A compute pipeline of the translated kernel `spirv`, with the layout
    /// of a kernel.
    pub(super) unsafe fn kernel_pipeline(&self, spirv: &[u32]) -> VkResult<KernelPipeline> {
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
                    .create_shader_module(&vk::ShaderModuleCreateInfo::default().code(spirv), None)
                    .map_err(vkerr("vkCreateShaderModule of a translated kernel"))?;
                let bindings = [vk::DescriptorSetLayoutBinding::default()
                    .binding(UNIFORM_BINDING)
                    .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                    .descriptor_count(1)
                    .stage_flags(vk::ShaderStageFlags::COMPUTE)];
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
