//! The host's logical device, which may be left with work in flight (G2511,
//! card #3648).
//!
//! A host whose GPU does not end a submission gives no way to stop it, and
//! nothing that the submission uses may be destroyed before its end. So a
//! device that does not answer is [left](HostDevice::leave): each `destroy` and
//! `free` of its objects does nothing from then on, and the job unwinds as
//! after any error. The objects stay until the process ends.

use std::cell::Cell;

use ash::vk;

/// An [`ash::Device`] whose objects are kept once it was left.
pub(super) struct HostDevice {
    device: ash::Device,
    left: Cell<bool>,
}

impl std::ops::Deref for HostDevice {
    type Target = ash::Device;

    fn deref(&self) -> &ash::Device {
        &self.device
    }
}

/// The calls that end an object, by their names in [`ash::Device`], which these
/// hide.
macro_rules! ends {
    ($($name:ident($($arg:ident: $of:ty),+);)+) => {
        $(
            /// # Safety
            ///
            /// As for the call of [`ash::Device`] with this name, except that
            /// work of a device that was left may use the object.
            pub(super) unsafe fn $name(&self, $($arg: $of),+) {
                if !self.left.get() {
                    // SAFETY: the function's contract.
                    unsafe { self.device.$name($($arg),+) }
                }
            }
        )+
    };
}

type Callbacks<'a> = Option<&'a vk::AllocationCallbacks<'a>>;

impl HostDevice {
    pub(super) fn new(device: ash::Device) -> Self {
        Self {
            device,
            left: Cell::new(false),
        }
    }

    /// Keep every object of the device from now on: work that uses them did not
    /// end.
    pub(super) fn leave(&self) {
        self.left.set(true);
    }

    pub(super) fn was_left(&self) -> bool {
        self.left.get()
    }

    ends! {
        destroy_buffer(buffer: vk::Buffer, with: Callbacks<'_>);
        destroy_command_pool(pool: vk::CommandPool, with: Callbacks<'_>);
        destroy_descriptor_pool(pool: vk::DescriptorPool, with: Callbacks<'_>);
        destroy_descriptor_set_layout(layout: vk::DescriptorSetLayout, with: Callbacks<'_>);
        destroy_device(with: Callbacks<'_>);
        destroy_fence(fence: vk::Fence, with: Callbacks<'_>);
        destroy_image(image: vk::Image, with: Callbacks<'_>);
        destroy_image_view(view: vk::ImageView, with: Callbacks<'_>);
        destroy_pipeline(pipeline: vk::Pipeline, with: Callbacks<'_>);
        destroy_pipeline_layout(layout: vk::PipelineLayout, with: Callbacks<'_>);
        destroy_query_pool(pool: vk::QueryPool, with: Callbacks<'_>);
        destroy_sampler(sampler: vk::Sampler, with: Callbacks<'_>);
        destroy_shader_module(module: vk::ShaderModule, with: Callbacks<'_>);
        free_command_buffers(pool: vk::CommandPool, buffers: &[vk::CommandBuffer]);
        free_memory(memory: vk::DeviceMemory, with: Callbacks<'_>);
    }
}
