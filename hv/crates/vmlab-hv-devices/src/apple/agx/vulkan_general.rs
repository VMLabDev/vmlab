//! Compiling the modules of the general shader beside the jobs (card #3736), in
//! the way of the list of pipelines (`vulkan_fill.rs`): on a few threads of low
//! priority, from when the device opens. Each module is a part that the pipelines
//! link (`parts.rs`), and it stays until the device goes. A draw takes one only
//! when it is compiled, so no job waits for these builds.
//!
//! G3141: each is also linked to a whole pipeline here. The driver of an RTX 5090
//! does most of the work for a module when a pipeline links it for the first time
//! (1.8 s to 2.1 s in a job of 27.3.1), and 3 to 12 ms for each one after that.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Instant;

use ash::vk;
use vmlab_hv_agx::translate::general::forms;
use vmlab_hv_agx::translate::{self, PLANES_PUSH_BYTES};

use super::super::draw::{Shader, Topology};
use super::super::general::{self, Set};
use super::fill::{NICE, threads};
use super::kernels::BUILD_STACK;
use super::{DrawPipeline, Gpu, HostRaster, Maker, VkResult};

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
    /// The pipelines, whose modules stay in [`Maker::parts`] as long as
    /// something holds them.
    held: Mutex<Vec<DrawPipeline>>,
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

    /// The whole pipelines that are there.
    #[cfg(test)]
    pub fn linked(&self) -> usize {
        let held = self.work.held.lock().unwrap();
        held.iter()
            .filter(|p| p.pipeline != vk::Pipeline::null() && p.part.is_some())
            .count()
    }
}

impl Drop for Compiling {
    fn drop(&mut self) {
        self.work.stop.store(true, Ordering::Relaxed);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
        let mut held = (self.work.held.lock()).unwrap_or_else(PoisonError::into_inner);
        for pipeline in held.drain(..) {
            // SAFETY: handles of the device, whose drop comes after this one, and
            // which no command names.
            unsafe { self.work.maker.destroy_draw(&pipeline) };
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
            match unsafe { self.maker.general_pipeline(n) } {
                Ok(pipeline) => {
                    let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
                    held.push(pipeline);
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
}

impl Maker {
    /// A pipeline of module `n` of the general shader, whose vertex shader writes a
    /// position alone. The module is the part that the draws find
    /// (`Maker::draw_pipeline`).
    ///
    /// # Safety
    ///
    /// The device lives until the call is over.
    unsafe fn general_pipeline(&self, n: usize) -> VkResult<DrawPipeline> {
        let vs = Shader {
            spirv: Arc::new(translate::position_alone()),
            ..Shader::none()
        };
        let slots = [general::slots(n), vs.slots()];
        // SAFETY: the function's contract.
        unsafe {
            self.draw_pipeline(
                &vs,
                &general::blank(n),
                &slots,
                &formats(n),
                (vk::Format::UNDEFINED, vk::Format::UNDEFINED),
                Topology::Triangles,
                false,
                PLANES_PUSH_BYTES,
                false,
                n.is_multiple_of(2),
                1,
                HostRaster::FILL,
            )
        }
    }
}

/// Formats of the classes of the render targets of module `n`.
fn formats(n: usize) -> Vec<vk::Format> {
    let targets = forms::FORMS[n / 2].targets;
    let slots = targets.iter().map(|t| t.0 as usize + 1).max().unwrap_or(0);
    let mut formats = vec![vk::Format::UNDEFINED; slots];
    for &(target, integer) in targets {
        formats[target as usize] = match (target, integer) {
            (_, true) => vk::Format::R32G32B32A32_UINT,
            (0, false) => vk::Format::B8G8R8A8_UNORM,
            (_, false) => vk::Format::R16G16B16A16_SFLOAT,
        };
    }
    formats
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
