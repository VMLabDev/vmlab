//! The host audio of the guest's sound devices: the backends of
//! `vmlab-hv-audio`, what the display server gives to others ([`tap`]), and
//! the microphone that comes from there ([`microphone`]).

pub mod microphone;
pub mod tap;

pub use vmlab_hv_audio::*;

use crate::DeviceError;

/// A guest audio device paced by the machine's running-time clock.
///
/// The VMM's chipset advances its platform timers from one clock that
/// only runs while the machine does; audio devices join the same clock so
/// their guest-visible progress follows real playback and freezes on
/// pause. [`crate::hda::Hda`] walks its DMA by it; virtio-snd paces its
/// PCM message completions by it.
pub trait AudioClock: Send {
    /// Service `elapsed` of unpaused machine time.
    fn advance(&mut self, elapsed: std::time::Duration) -> Result<(), DeviceError>;
    /// Freeze (true) or resume (false) guest-visible progress.
    fn set_paused(&mut self, paused: bool);
}
