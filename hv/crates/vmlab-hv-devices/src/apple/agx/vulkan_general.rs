//! Compiling the modules of the general shader beside the jobs (card #3736), in
//! the way of the list of pipelines (`vulkan_fill.rs`): on a few threads of low
//! priority, from when the device opens. Each module is a part that the pipelines
//! link (`parts.rs`), and it stays until the device goes. A draw takes one only
//! when it is compiled, so no job waits for these builds.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Instant;

use ash::vk;
use vmlab_hv_agx::translate::PLANES_PUSH_BYTES;
use vmlab_hv_agx::translate::general::forms;

use super::super::general::{self, Set};
use super::fill::{NICE, threads};
use super::kernels::BUILD_STACK;
use super::{FragmentPart, Gpu, Held, Maker, ModuleKey, PUSH_STAGES, VkResult, host_module, vkerr};

/// The components of the position and of every varying, and of the planes with their
/// reference corner.
const VARYINGS: u32 = 4 + forms::INPUTS;
const PLANES: u32 = 4 * (1 + forms::PLANES);

/// What the threads share.
struct Work {
    maker: Maker,
    set: Arc<Set>,
    stop: Arc<AtomicBool>,
    next: AtomicUsize,
    /// They stay in [`Maker::parts`] as long as something holds them.
    held: Mutex<Vec<Held<FragmentPart>>>,
    started: Instant,
}

/// The threads of a device, and what they compiled.
pub(super) struct Compiling {
    work: Arc<Work>,
    threads: Vec<JoinHandle<()>>,
}

impl Compiling {
    /// Wait for the threads.
    #[cfg(test)]
    pub fn wait(&mut self) {
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

impl Drop for Compiling {
    fn drop(&mut self) {
        self.work.stop.store(true, Ordering::Relaxed);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

impl Work {
    fn run(&self) {
        // SAFETY: a plain call; 0 is this thread.
        unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, NICE) };
        while !self.stop.load(Ordering::Relaxed) {
            let n = self.next.fetch_add(1, Ordering::Relaxed);
            if n >= general::COUNT {
                return;
            }
            let started = Instant::now();
            // SAFETY: the device's drop waits for this thread first.
            match unsafe { self.compile(n) } {
                Ok(part) => {
                    let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
                    held.push(part);
                    drop(held);
                    self.set.is_built(n);
                    log::info!(
                        "apple/agx: module {n} of the general shader was compiled in {} ms",
                        started.elapsed().as_millis()
                    );
                    if self.set.all_ready() {
                        log::info!(
                            "apple/agx: the general shader is there {} ms after the device opened: {} modules",
                            self.started.elapsed().as_millis(),
                            general::COUNT
                        );
                    }
                }
                Err(why) => {
                    log::warn!("apple/agx: module {n} of the general shader is not compiled: {why}")
                }
            }
        }
    }

    /// # Safety
    ///
    /// The device lives until the call is over.
    unsafe fn compile(&self, n: usize) -> VkResult<Held<FragmentPart>> {
        // SAFETY: the function's contract.
        unsafe { self.maker.general_part(n) }
    }
}

/// The key that the pipelines of a draw with the general shader find its part by
/// (`Maker::draw_pipeline`).
fn stages() -> vk::ShaderStageFlags {
    PUSH_STAGES | vk::ShaderStageFlags::GEOMETRY
}

impl Maker {
    /// The part of module `n` of the general shader, compiled if it is not there.
    ///
    /// # Safety
    ///
    /// The device lives until the call is over.
    unsafe fn general_part(&self, n: usize) -> VkResult<Held<FragmentPart>> {
        let d = &self.device;
        let fs = general::blank(n);
        let features = &self.features;
        let words = host_module(&fs.spirv, features.fused_fma, features.float_preserve)?;
        let bindings = self.set_bindings(&fs, &general::slots(n), vk::ShaderStageFlags::FRAGMENT);
        // SAFETY: handles of this live device and structures that ash builds. A
        // pipeline and its layout do not need the module and the set's layout once
        // they are made.
        unsafe {
            let module = d
                .create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&words), None)
                .map_err(vkerr("vkCreateShaderModule of the general shader"))?;
            let made = (|| {
                let set = d
                    .create_descriptor_set_layout(
                        &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
                        None,
                    )
                    .map_err(vkerr("vkCreateDescriptorSetLayout"))?;
                let sets = [set, vk::DescriptorSetLayout::null()];
                let ranges = [vk::PushConstantRange::default()
                    .stage_flags(stages())
                    .size(PLANES_PUSH_BYTES)];
                let info = vk::PipelineLayoutCreateInfo::default()
                    .flags(vk::PipelineLayoutCreateFlags::INDEPENDENT_SETS_EXT)
                    .set_layouts(&sets)
                    .push_constant_ranges(&ranges);
                let layout = d
                    .create_pipeline_layout(&info, None)
                    .map_err(vkerr("vkCreatePipelineLayout"));
                d.destroy_descriptor_set_layout(set, None);
                let layout = layout?;
                let key = (ModuleKey(fs.spirv.clone()), PLANES_PUSH_BYTES, stages(), 1);
                self.parts.of(
                    key,
                    || self.fragment_part(module, layout, 1),
                    |old| self.destroy_part(&old),
                )
            })();
            d.destroy_shader_module(module, None);
            made
        }
    }
}

impl Gpu {
    /// Compile the modules of `set` in the background, where this device has what
    /// they need.
    pub(super) fn compile_general(&mut self, set: &Arc<Set>) -> Result<(), &'static str> {
        let f = &self.features;
        let needs = [
            (f.pipeline_parts, "no pipelines in parts"),
            (f.primitive_id, "no geometry shaders"),
            // The position and every place, which the geometry shader takes, and
            // the planes, which it adds.
            (f.geometry_components >= VARYINGS, "too few varyings"),
            (f.geometry_outputs >= VARYINGS + PLANES, "too few planes"),
            (f.native_halves, "no 16-bit floats"),
            (f.computed, "no indices that differ by thread"),
            (f.fragment_stores, "no stores in a fragment shader"),
            (f.quad_swaps, "no exchange in a quad"),
            (f.scalar_layout, "no scalar layout"),
            (self.local_read, "no local read"),
        ];
        if let Some((_, lacks)) = needs.iter().find(|n| !n.0) {
            return Err(lacks);
        }
        let work = Arc::new(Work {
            maker: self.maker(),
            set: set.clone(),
            stop: Arc::default(),
            next: AtomicUsize::new(0),
            held: Mutex::default(),
            started: Instant::now(),
        });
        let threads = (0..threads())
            .filter_map(|_| {
                let work = work.clone();
                std::thread::Builder::new()
                    .name("agx-general".into())
                    .stack_size(BUILD_STACK)
                    .spawn(move || work.run())
                    .ok()
            })
            .collect();
        self.compiling = Some(Compiling { work, threads });
        Ok(())
    }
}
