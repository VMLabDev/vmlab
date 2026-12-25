//! The scene on the display and who reads it (phase macos-m1, card #3178,
//! stops G1000 and G1001).
//!
//! The machine's display reads the surfaces of the scene on the host's
//! clock, and one read of them takes milliseconds. The guest may unmap a
//! surface, or draw into it again, once the swap that replaced it has
//! completed. Source: W5 at `asahi-7.3.4-2`, `iomfb_template.c`, the
//! comment in `iomfb_flush` where the driver keeps the old framebuffer: it
//! has to live until the swap complete of the swap that takes it off, or
//! the display gets IOVA faults. So a real display has stopped reading a
//! surface when it says `D589` for the next swap, and the model says it
//! only when no read of an older scene goes on ([`Scanout::reads_before`]).

use std::sync::Arc;

use parking_lot::{Mutex, MutexGuard};

use super::scanout::Scene;

/// The scene on the display, shared with the machine's frame source:
/// `None` until the first swap (I13).
#[derive(Clone, Default)]
pub struct Scanout(Arc<Shared>);

/// `reads` is locked inside `scene`, never around it.
#[derive(Default)]
struct Shared {
    scene: Mutex<Option<Scene>>,
    reads: Mutex<Reads>,
}

#[derive(Default)]
struct Reads {
    /// The last swap in the scene.
    swap: u32,
    /// The last swap in the scene that the display reads now.
    reading: Option<u32>,
}

impl Scanout {
    /// The scene, for a look at it that reads no surface.
    pub fn lock(&self) -> MutexGuard<'_, Option<Scene>> {
        self.0.scene.lock()
    }

    /// `scene` is on the display from now on, and `swap` is the last swap
    /// in it.
    pub(super) fn show(&self, scene: Option<Scene>, swap: u32) {
        let mut shown = self.0.scene.lock();
        *shown = scene;
        self.0.reads.lock().swap = swap;
    }

    /// The scene, to read its surfaces until the [`Reading`] is dropped.
    /// The machine has one display, which makes one read at a time.
    pub fn read(&self) -> Option<Reading<'_>> {
        let shown = self.0.scene.lock();
        let scene = shown.clone()?;
        let mut reads = self.0.reads.lock();
        reads.reading = Some(reads.swap);
        Some(Reading { scene, of: self })
    }

    /// Whether the display reads a scene from before `swap`. The IDs count
    /// up and wrap.
    pub(super) fn reads_before(&self, swap: u32) -> bool {
        let reading = self.0.reads.lock().reading;
        reading.is_some_and(|read| swap.wrapping_sub(read) as i32 > 0)
    }
}

/// A read of the surfaces of `scene` that goes on.
pub struct Reading<'a> {
    pub scene: Scene,
    of: &'a Scanout,
}

impl Drop for Reading<'_> {
    fn drop(&mut self) {
        self.of.0.reads.lock().reading = None;
    }
}
