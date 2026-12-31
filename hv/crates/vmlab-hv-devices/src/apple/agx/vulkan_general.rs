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
use vmlab_hv_agx::translate::GENERAL_PUSH_BYTES;
use vmlab_hv_agx::translate::general::forms;

use super::super::general::{self, Set, Stages};
use super::fill::{NICE, threads};
use super::kernels::BUILD_STACK;
use super::{
    Gpu, Held, HostRaster, Maker, ModuleKey, PUSH_STAGES, ShaderPart, Share, VkResult, host_module,
    vkerr,
};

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
    held: Mutex<Vec<Held<ShaderPart>>>,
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
            if n >= general::PARTS {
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
                            general::PARTS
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
    unsafe fn compile(&self, n: usize) -> VkResult<Held<ShaderPart>> {
        // SAFETY: the function's contract.
        unsafe {
            match n.checked_sub(general::COUNT) {
                None => self.maker.general_part(n),
                Some(n) => self.maker.general_stages(Stages::ALL[n], HostRaster::FILL),
            }
        }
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
    unsafe fn general_part(&self, n: usize) -> VkResult<Held<ShaderPart>> {
        let fs = general::blank(n);
        let bindings = self.set_bindings(&fs, &general::slots(n), vk::ShaderStageFlags::FRAGMENT);
        let key = (
            ModuleKey(fs.spirv.clone()),
            GENERAL_PUSH_BYTES,
            stages(),
            1,
            None,
        );
        // SAFETY: handles of this live device; a pipeline does not need its module
        // once it is made.
        unsafe {
            let make = || {
                let module = self.general_module(&fs.spirv)?;
                let made = self
                    .general_layout(&bindings, 0)
                    .and_then(|layout| self.fragment_part(module, layout, 1));
                self.device.destroy_shader_module(module, None);
                made
            };
            self.parts.of(key, make, |old| self.destroy_part(&old))
        }
    }

    /// The part of the general vertex shader for `of`, rasterizing as `rasterize`,
    /// compiled if it is not there (card #3851). A capture rasterizes nothing.
    ///
    /// # Safety
    ///
    /// The device lives until the call is over.
    pub(super) unsafe fn general_stages(
        &self,
        of: Stages,
        rasterize: HostRaster,
    ) -> VkResult<Held<ShaderPart>> {
        let capture = of == Stages::Capture;
        let vs = general::blank_vertex();
        let bindings = self.set_bindings(&vs, &vs.slots(), vk::ShaderStageFlags::VERTEX);
        let words = of.vertex();
        let key = (
            ModuleKey(words.clone()),
            GENERAL_PUSH_BYTES,
            stages(),
            1,
            Some((of, rasterize)),
        );
        // SAFETY: as in `general_part`.
        unsafe {
            let make = || {
                let vert = self.general_module(&words)?;
                let geom = of.geometry(self.features.float64);
                let geom = geom.map_or(Ok(vk::ShaderModule::null()), |words| {
                    let info = vk::ShaderModuleCreateInfo::default().code(&words);
                    let made = self.device.create_shader_module(&info, None);
                    made.map_err(vkerr("vkCreateShaderModule of a geometry shader"))
                });
                let made = geom.and_then(|geom| {
                    let layout = self.general_layout(&bindings, 1);
                    let made = layout.and_then(|layout| {
                        let zs = (vk::Format::UNDEFINED, vk::Format::UNDEFINED);
                        let made = self.pipeline_of(
                            vert,
                            geom,
                            vk::ShaderModule::null(),
                            layout,
                            &[],
                            vk::PrimitiveTopology::TRIANGLE_LIST,
                            false,
                            !capture,
                            (!capture).then_some(zs),
                            false,
                            false,
                            &[],
                            1,
                            HostRaster {
                                discard: rasterize.discard || capture,
                                ..rasterize
                            },
                            match capture {
                                true => Share::Capture,
                                false => Share::Stages,
                            },
                        );
                        if made.is_err() {
                            self.device.destroy_pipeline_layout(layout, None);
                        }
                        Ok(ShaderPart {
                            pipeline: made?,
                            layout,
                        })
                    });
                    self.device.destroy_shader_module(geom, None);
                    made
                });
                self.device.destroy_shader_module(vert, None);
                made
            };
            self.parts.of(key, make, |old| self.destroy_part(&old))
        }
    }

    unsafe fn general_module(&self, words: &[u32]) -> VkResult<vk::ShaderModule> {
        let f = &self.features;
        let words = host_module(words, f.fused_fma, f.float_preserve)?;
        // SAFETY: the function's contract: a live device.
        unsafe {
            self.device
                .create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&words), None)
                .map_err(vkerr("vkCreateShaderModule of the general shader"))
        }
    }

    /// The layout of a part of the general shader, whose descriptors are
    /// `bindings` in set `at`: the other set is the other shader's.
    unsafe fn general_layout(
        &self,
        bindings: &[vk::DescriptorSetLayoutBinding],
        at: usize,
    ) -> VkResult<vk::PipelineLayout> {
        let d = &self.device;
        // SAFETY: handles of this live device and structures that ash builds. A
        // layout does not need its sets' once it is made.
        unsafe {
            let info = vk::DescriptorSetLayoutCreateInfo::default().bindings(bindings);
            let set = d
                .create_descriptor_set_layout(&info, None)
                .map_err(vkerr("vkCreateDescriptorSetLayout"))?;
            let mut sets = [vk::DescriptorSetLayout::null(); 2];
            sets[at] = set;
            let ranges = [vk::PushConstantRange::default()
                .stage_flags(stages())
                .size(GENERAL_PUSH_BYTES)];
            let info = vk::PipelineLayoutCreateInfo::default()
                .flags(vk::PipelineLayoutCreateFlags::INDEPENDENT_SETS_EXT)
                .set_layouts(&sets)
                .push_constant_ranges(&ranges);
            let layout = d.create_pipeline_layout(&info, None);
            d.destroy_descriptor_set_layout(set, None);
            layout.map_err(vkerr("vkCreatePipelineLayout"))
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
