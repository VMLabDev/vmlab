//! A2 (hv-audio SPEC, "Testing decisions"): virtio-snd driven through the
//! virtio-pci transport, exactly the way a driver sees it — PCI discovery,
//! common-configuration queue setup, control messages and PCM messages on
//! the tx and rx queues — with playback landing in the recording backend
//! and capture served from a script. The pacing cases use a host double
//! whose queue depth and latency the test controls, because completions
//! must follow host consumption, not the guest's pace.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use parking_lot::Mutex;
use vm_memory::{Bytes, GuestAddress, Le16, Le32};

use super::VirtioSnd;
use crate::Snapshot;
use crate::audio::recording::RecordingHost;
use crate::audio::ring::SpscRing;
use crate::audio::{AudioClock, CaptureSource, HostAudio, PlaybackSink};
use crate::virtio::pci::VirtioPciDevice;
use crate::virtio::sound::SoundPci;
use crate::virtio::testing::{RecIrq, RecMsi};
use crate::{DeviceError, GuestMemory, PciDevice, VirtioDevice};

// Driver-side constants mirrored from the transport's BAR layout
// (VIRTIO 1.2 §4.1.4-4.1.5): one 64-bit BAR carries everything.
const COMMON_CFG: u64 = 0x0000;
const NOTIFY: u64 = 0x1000;
const DEVICE_CFG: u64 = 0x3000;
const MSIX_TABLE: u64 = 0x4000;

const QUEUE_SELECT: u64 = COMMON_CFG + 0x16;
const QUEUE_SIZE: u64 = COMMON_CFG + 0x18;
const QUEUE_MSIX_VECTOR: u64 = COMMON_CFG + 0x1A;
const QUEUE_ENABLE: u64 = COMMON_CFG + 0x1C;
const QUEUE_DESC: u64 = COMMON_CFG + 0x20;
const QUEUE_AVAIL: u64 = COMMON_CFG + 0x28;
const QUEUE_USED: u64 = COMMON_CFG + 0x30;
const NUM_QUEUES: u64 = COMMON_CFG + 0x12;
const DEVICE_STATUS: u64 = COMMON_CFG + 0x14;
const GUEST_FEATURE_SELECT: u64 = COMMON_CFG + 0x08;
const GUEST_FEATURE: u64 = COMMON_CFG + 0x0C;

/// Descriptor flags (VIRTIO 1.2 §2.6.5).
const NEXT: u16 = 1;
const WRITE: u16 = 2;

const VQ_CONTROL: u16 = 0;
const VQ_TX: u16 = 2;
const VQ_RX: u16 = 3;
const SIZE: u16 = 64;

// Guest memory map: four descriptor/avail/used ring sets, then control,
// tx and rx message buffers.
fn rings(queue: u16) -> (u64, u64, u64) {
    let base = 0x20000 + u64::from(queue) * 0x8000;
    (base, base + 0x1000, base + 0x2000)
}
const CTRL_REQ: u64 = 0x40000;
const CTRL_RESP: u64 = 0x42000;
const TX_BASE: u64 = 0x50000;
const RX_BASE: u64 = 0x60000;

/// One control message code per name, for readable request builders.
const R_PCM_INFO: u32 = 0x0100;
const R_PCM_SET_PARAMS: u32 = 0x0101;
const R_PCM_PREPARE: u32 = 0x0102;
const R_PCM_RELEASE: u32 = 0x0103;
const R_PCM_START: u32 = 0x0104;
const R_PCM_STOP: u32 = 0x0105;
const R_CTL_INFO: u32 = 0x0300;
const R_JACK_INFO: u32 = 1;

const S_OK: u32 = 0x8000;
const S_BAD_MSG: u32 = 0x8001;
const S_NOT_SUPP: u32 = 0x8002;
const S_IO_ERR: u32 = 0x8003;

const PCM_FMT_S16: u8 = 5;
const PCM_FMT_FLOAT: u8 = 19;
const PCM_RATE_44100: u8 = 6;
const PCM_RATE_48000: u8 = 7;
const PCM_RATE_96000: u8 = 10;

/// A host the test paces: playback lands in `pcm`, `queued` only shrinks
/// when the test says the host consumed, and `latency_bytes` reports the
/// queue plus a constant graph offset so the two are distinguishable.
/// Capture serves a script, one entry per pull, then silence.
#[derive(Default)]
struct PacedState {
    playback_opens: usize,
    capture_opens: usize,
    pcm: Vec<u8>,
    queued: usize,
    script: std::collections::VecDeque<Vec<u8>>,
    pulls: Vec<usize>,
}

#[derive(Clone, Default)]
struct PacedHost(Arc<Mutex<PacedState>>);

impl PacedHost {
    fn with_script(script: Vec<Vec<u8>>) -> Self {
        let host = Self::default();
        host.0.lock().script = script.into();
        host
    }

    /// The host consumed `bytes` of what the device pushed.
    fn drain(&self, bytes: usize) {
        let mut state = self.0.lock();
        state.queued = state.queued.saturating_sub(bytes);
    }

    fn pcm(&self) -> Vec<u8> {
        self.0.lock().pcm.clone()
    }

    fn playback_opens(&self) -> usize {
        self.0.lock().playback_opens
    }

    fn capture_opens(&self) -> usize {
        self.0.lock().capture_opens
    }

    /// The sizes, in order, of every capture pull (script or silence).
    fn pulls(&self) -> Vec<usize> {
        self.0.lock().pulls.clone()
    }
}

struct PacedSink(Arc<Mutex<PacedState>>);

impl PlaybackSink for PacedSink {
    fn write_period(&mut self, pcm: &[u8]) {
        let mut state = self.0.lock();
        state.pcm.extend_from_slice(pcm);
        state.queued += pcm.len();
    }
    fn latency_bytes(&self) -> usize {
        // The graph offset proves the device reports latency, not queue
        // depth, in virtio_snd_pcm_status.
        self.0.lock().queued + 123
    }
    fn queued_bytes(&self) -> usize {
        self.0.lock().queued
    }
}

struct PacedSource(Arc<Mutex<PacedState>>);

impl CaptureSource for PacedSource {
    fn read_period(&mut self, out: &mut [u8]) {
        let mut state = self.0.lock();
        state.pulls.push(out.len());
        match state.script.pop_front() {
            Some(pcm) => {
                let n = out.len().min(pcm.len());
                out[..n].copy_from_slice(&pcm[..n]);
                out[n..].fill(0);
            }
            None => out.fill(0),
        }
    }
    fn latency_bytes(&self) -> usize {
        0
    }
}

impl HostAudio for PacedHost {
    fn name(&self) -> &'static str {
        "paced"
    }
    fn open_playback(
        &self,
        _: crate::audio::AudioFormat,
    ) -> Result<Box<dyn PlaybackSink>, DeviceError> {
        self.0.lock().playback_opens += 1;
        Ok(Box::new(PacedSink(self.0.clone())))
    }
    fn open_capture(
        &self,
        _: crate::audio::AudioFormat,
    ) -> Result<Box<dyn CaptureSource>, DeviceError> {
        self.0.lock().capture_opens += 1;
        Ok(Box::new(PacedSource(self.0.clone())))
    }
}

/// A virtio-snd function behind the real transport, driven like a driver
/// drives it: PCI config, BAR4 common configuration, queue kicks.
struct Guest {
    pci: VirtioPciDevice,
    mem: GuestMemory,
    device: Arc<Mutex<VirtioSnd>>,
    msi: Arc<RecMsi>,
    irq: Arc<RecIrq>,
    avail_idx: [u16; 4],
    /// Next free descriptor-table entry per queue.
    next_desc: [u16; 4],
}

impl Guest {
    /// A machine with `host`'s audio; `microphone` adds the capture stream.
    fn new(host: Arc<dyn HostAudio>, microphone: bool) -> Self {
        let mem = GuestMemory::from_ranges(&[(GuestAddress(0), 1 << 20)]).unwrap();
        let msi = Arc::new(RecMsi::default());
        let irq = Arc::new(RecIrq::default());
        let (device, sound) = VirtioSnd::new_shared("virtio-snd@guest", host, microphone);
        let pci = VirtioPciDevice::new(
            "pci@00:05.0",
            Box::new(sound),
            mem.clone(),
            Some(msi.clone()),
            Some(irq.clone()),
        );
        Self {
            pci,
            mem,
            device,
            msi,
            irq,
            avail_idx: [0; 4],
            next_desc: [0; 4],
        }
    }

    fn cfg32(&mut self, off: u64) -> u32 {
        self.pci.config_read((off / 4) as usize)
    }

    fn cfg16_write(&mut self, off: u64, value: u16) {
        self.pci
            .config_write((off / 4) as usize, off % 4, &value.to_le_bytes());
    }

    fn bar_write(&mut self, off: u64, bytes: &[u8]) {
        self.pci.bar_write(4, off, bytes);
    }

    fn bar8_write(&mut self, off: u64, value: u8) {
        self.bar_write(off, &[value]);
    }

    fn bar16_write(&mut self, off: u64, value: u16) {
        self.bar_write(off, &value.to_le_bytes());
    }

    fn bar32_write(&mut self, off: u64, value: u32) {
        self.bar_write(off, &value.to_le_bytes());
    }

    fn bar32_read(&mut self, off: u64) -> u32 {
        let mut bytes = [0u8; 4];
        self.pci.bar_read(4, off, &mut bytes);
        u32::from_le_bytes(bytes)
    }

    fn bar16_read(&mut self, off: u64) -> u16 {
        let mut bytes = [0u8; 2];
        self.pci.bar_read(4, off, &mut bytes);
        u16::from_le_bytes(bytes)
    }

    /// Enable MSI-X with vector 0 recorded by the test sink.
    fn setup_msix(&mut self) {
        self.cfg16_write(0x42, 0x8000);
        self.bar32_write(MSIX_TABLE, 0xFEE0_0000);
        self.bar32_write(MSIX_TABLE + 4, 0);
        self.bar32_write(MSIX_TABLE + 8, 0x41);
    }

    /// Acknowledge, accept VERSION_1 only, and reach FEATURES_OK.
    fn negotiate(&mut self) {
        // The offered set is the device's features plus VERSION_1; the
        // driver takes VERSION_1 and leaves RING_EVENT_IDX out, so every
        // completion raises the queue interrupt.
        self.bar32_write(GUEST_FEATURE_SELECT, 0);
        self.bar32_write(GUEST_FEATURE, 0);
        self.bar32_write(GUEST_FEATURE_SELECT, 1);
        self.bar32_write(GUEST_FEATURE, 1); // the high half of VERSION_1
        self.bar8_write(DEVICE_STATUS, 0x03); // ACKNOWLEDGE | DRIVER
        self.bar8_write(DEVICE_STATUS, 0x0B); // | FEATURES_OK
        assert_ne!(self.bar32_read(DEVICE_STATUS) & 8, 0);
    }

    /// Configure all four queues with their ring addresses and enable.
    fn setup_queues(&mut self) {
        for queue in 0..4u16 {
            let (desc, avail, used) = rings(queue);
            self.bar16_write(QUEUE_SELECT, queue);
            assert_eq!(self.bar16_read(QUEUE_SIZE), 64);
            self.bar16_write(QUEUE_SIZE, SIZE);
            self.bar32_write(QUEUE_DESC, desc as u32);
            self.bar32_write(QUEUE_DESC + 4, 0);
            self.bar32_write(QUEUE_AVAIL, avail as u32);
            self.bar32_write(QUEUE_AVAIL + 4, 0);
            self.bar32_write(QUEUE_USED, used as u32);
            self.bar32_write(QUEUE_USED + 4, 0);
            self.bar16_write(QUEUE_MSIX_VECTOR, 0);
            self.bar16_write(QUEUE_ENABLE, 1);
        }
        self.bar8_write(DEVICE_STATUS, 0x0F); // | DRIVER_OK
    }

    fn notify(&mut self, queue: u16) {
        self.bar_write(NOTIFY + u64::from(queue) * 4, &[0, 0, 0, 0]);
    }

    /// Publish a descriptor chain on `queue` and kick it. Each chain gets
    /// its own descriptor-table slots, as a real driver allocates: a held
    /// message's descriptors must survive later submissions.
    fn submit(&mut self, queue: u16, descriptors: &[(u64, u32, u16)]) {
        let (desc_table, avail, _) = rings(queue);
        let first = self.next_desc[queue as usize];
        for (i, &(addr, len, flags)) in descriptors.iter().enumerate() {
            let mut entry = [0u8; 16];
            entry[0..8].copy_from_slice(&addr.to_le_bytes());
            entry[8..12].copy_from_slice(&len.to_le_bytes());
            entry[12..14].copy_from_slice(
                &(flags | if i + 1 < descriptors.len() { NEXT } else { 0 }).to_le_bytes(),
            );
            entry[14..16].copy_from_slice(
                &(if i + 1 < descriptors.len() {
                    first + i as u16 + 1
                } else {
                    0
                })
                .to_le_bytes(),
            );
            self.mem
                .write_slice(
                    &entry,
                    GuestAddress(desc_table + u64::from(first + i as u16) * 16),
                )
                .unwrap();
        }
        self.next_desc[queue as usize] = first + descriptors.len() as u16;
        let slot = self.avail_idx[queue as usize];
        self.mem
            .write_obj(
                Le16::from(first),
                GuestAddress(avail + 4 + 2 * u64::from(slot)),
            )
            .unwrap();
        self.avail_idx[queue as usize] += 1;
        self.mem
            .write_obj(
                Le16::from(self.avail_idx[queue as usize]),
                GuestAddress(avail + 2),
            )
            .unwrap();
        self.notify(queue);
    }

    /// The used ring index of `queue`.
    fn used_idx(&self, queue: u16) -> u16 {
        let (_, _, used) = rings(queue);
        self.mem
            .read_obj::<Le16>(GuestAddress(used + 2))
            .unwrap()
            .to_native()
    }

    /// One used entry: (descriptor head, written length).
    fn used_entry(&self, queue: u16, slot: u64) -> (u16, u32) {
        let (_, _, used) = rings(queue);
        let id = self
            .mem
            .read_obj::<Le16>(GuestAddress(used + 4 + slot * 8))
            .unwrap()
            .to_native();
        let len = self
            .mem
            .read_obj::<Le32>(GuestAddress(used + 8 + slot * 8))
            .unwrap()
            .to_native();
        (id, len)
    }

    fn write_bytes(&self, addr: u64, bytes: &[u8]) {
        self.mem.write_slice(bytes, GuestAddress(addr)).unwrap();
    }

    fn read_bytes(&self, addr: u64, len: usize) -> Vec<u8> {
        let mut out = vec![0u8; len];
        self.mem.read_slice(&mut out, GuestAddress(addr)).unwrap();
        out
    }

    /// Send one control message and return the full response. Control
    /// processing is synchronous — the device answers before the kick
    /// returns — so the harness reclaims the chain's descriptors, the way
    /// a driver recycles them once the used ring reports them done.
    fn control(&mut self, request: &[u8], response_len: usize) -> Vec<u8> {
        self.write_bytes(CTRL_REQ, request);
        self.mem
            .write_slice(&vec![0u8; response_len], GuestAddress(CTRL_RESP))
            .unwrap();
        let first = self.next_desc[VQ_CONTROL as usize];
        self.submit(
            VQ_CONTROL,
            &[
                (CTRL_REQ, request.len() as u32, NEXT),
                (CTRL_RESP, response_len as u32, WRITE),
            ],
        );
        self.next_desc[VQ_CONTROL as usize] = first;
        self.read_bytes(CTRL_RESP, response_len)
    }

    fn control_status(&mut self, request: &[u8]) -> u32 {
        let response = self.control(request, 4);
        u32::from_le_bytes(response[0..4].try_into().unwrap())
    }

    /// `VIRTIO_SND_R_PCM_SET_PARAMS` for `stream`.
    fn set_params(&mut self, stream: u32, buffer: u32, period: u32) -> u32 {
        let mut request = Vec::new();
        request.extend_from_slice(&R_PCM_SET_PARAMS.to_le_bytes());
        request.extend_from_slice(&stream.to_le_bytes());
        request.extend_from_slice(&buffer.to_le_bytes());
        request.extend_from_slice(&period.to_le_bytes());
        request.extend_from_slice(&0u32.to_le_bytes()); // features: none
        request.push(2); // channels: stereo
        request.push(PCM_FMT_S16);
        request.push(PCM_RATE_48000);
        request.push(0); // padding
        self.control_status(&request)
    }

    fn pcm_command(&mut self, code: u32, stream: u32) -> u32 {
        let mut request = Vec::new();
        request.extend_from_slice(&code.to_le_bytes());
        request.extend_from_slice(&stream.to_le_bytes());
        self.control_status(&request)
    }

    /// Prepare and start both directions the machine has.
    fn start_streams(&mut self) {
        assert_eq!(self.set_params(0, 4096, 1024), S_OK);
        assert_eq!(self.pcm_command(R_PCM_PREPARE, 0), S_OK);
        assert_eq!(self.pcm_command(R_PCM_START, 0), S_OK);
        if self.bar32_read(DEVICE_CFG + 4) >= 2 {
            assert_eq!(self.set_params(1, 4096, 1024), S_OK);
            assert_eq!(self.pcm_command(R_PCM_PREPARE, 1), S_OK);
            assert_eq!(self.pcm_command(R_PCM_START, 1), S_OK);
        }
    }

    /// Post one tx message: xfer header plus PCM, then a status buffer.
    fn tx(&mut self, slot: u64, stream: u32, pcm: &[u8]) {
        let base = TX_BASE + slot * 0x2000;
        let mut message = Vec::with_capacity(4 + pcm.len());
        message.extend_from_slice(&stream.to_le_bytes());
        message.extend_from_slice(pcm);
        self.write_bytes(base, &message);
        self.submit(
            VQ_TX,
            &[
                (base, message.len() as u32, NEXT),
                (base + 0x1000, 8, WRITE),
            ],
        );
    }

    /// Post one rx message: xfer header, a `capacity` capture buffer, then
    /// a status buffer.
    fn rx(&mut self, slot: u64, stream: u32, capacity: u32) {
        let base = RX_BASE + slot * 0x2000;
        self.write_bytes(base, &stream.to_le_bytes());
        self.submit(
            VQ_RX,
            &[
                (base, 4, NEXT),
                (base + 0x10, capacity, NEXT | WRITE),
                (base + 0x10 + u64::from(capacity), 8, WRITE),
            ],
        );
    }

    /// The status written into the tail buffer of tx message `slot`.
    fn tx_status(&self, slot: u64) -> (u32, u32) {
        let base = TX_BASE + slot * 0x2000 + 0x1000;
        let bytes = self.read_bytes(base, 8);
        (
            u32::from_le_bytes(bytes[0..4].try_into().unwrap()),
            u32::from_le_bytes(bytes[4..8].try_into().unwrap()),
        )
    }

    /// The captured PCM and status of rx message `slot`.
    fn rx_payload(&self, slot: u64, capacity: u32) -> (Vec<u8>, (u32, u32)) {
        let base = RX_BASE + slot * 0x2000 + 0x10;
        let status = self.read_bytes(base + u64::from(capacity), 8);
        (
            self.read_bytes(base, capacity as usize),
            (
                u32::from_le_bytes(status[0..4].try_into().unwrap()),
                u32::from_le_bytes(status[4..8].try_into().unwrap()),
            ),
        )
    }

    /// Run the machine clock forward, as the chipset's timer would.
    fn advance(&self, elapsed: Duration) {
        self.device.lock().advance(elapsed).unwrap();
    }
}

/// 256 frames of a recognisable pattern, one per call.
fn period_pcm(marker: u8) -> Vec<u8> {
    vec![marker; 1024]
}

/// One 256-frame period of machine time at 48 kHz.
fn period_time() -> Duration {
    Duration::from_nanos(5_333_334)
}

#[test]
fn pci_discovery_and_config_space() {
    let mut g = Guest::new(Arc::new(RecordingHost::new()), true);
    // Virtio-snd is device type 25: PCI 1af4:1059, revision 2.
    assert_eq!(g.cfg32(0x00), (0x1059 << 16) | 0x1AF4);
    // Multimedia audio: Linux assigns no BAR to a function without a class,
    // so its driver would never find the device on `virt`.
    assert_eq!(g.cfg32(0x08), 0x0401_0002);
    g.negotiate();
    assert_eq!(g.bar16_read(NUM_QUEUES), 4);
    // jacks 0, streams 2, chmaps 0, controls 0 (microphone on).
    assert_eq!(g.bar32_read(DEVICE_CFG), 0);
    assert_eq!(g.bar32_read(DEVICE_CFG + 4), 2);
    assert_eq!(g.bar32_read(DEVICE_CFG + 8), 0);
    assert_eq!(g.bar32_read(DEVICE_CFG + 12), 0);

    let mut g = Guest::new(Arc::new(RecordingHost::new()), false);
    g.negotiate();
    assert_eq!(g.bar32_read(DEVICE_CFG + 4), 1);
}

#[test]
fn pcm_info_reports_the_streams() {
    let mut g = Guest::new(Arc::new(RecordingHost::new()), true);
    g.negotiate();
    g.setup_queues();
    let mut request = Vec::new();
    request.extend_from_slice(&R_PCM_INFO.to_le_bytes());
    request.extend_from_slice(&0u32.to_le_bytes()); // start_id
    request.extend_from_slice(&2u32.to_le_bytes()); // count
    request.extend_from_slice(&32u32.to_le_bytes()); // size
    let response = g.control(&request, 4 + 2 * 32);
    assert_eq!(u32::from_le_bytes(response[0..4].try_into().unwrap()), S_OK);
    for (i, expected_direction) in [(0usize, 0u8), (1, 1)] {
        let entry = &response[4 + i * 32..4 + (i + 1) * 32];
        assert_eq!(u32::from_le_bytes(entry[0..4].try_into().unwrap()), 0); // hda_fn_nid
        assert_eq!(u32::from_le_bytes(entry[4..8].try_into().unwrap()), 0); // features
        assert_eq!(
            u64::from_le_bytes(entry[8..16].try_into().unwrap()),
            (1u64 << PCM_FMT_S16) | (1u64 << PCM_FMT_FLOAT)
        );
        assert_eq!(
            u64::from_le_bytes(entry[16..24].try_into().unwrap()),
            (1u64 << PCM_RATE_44100) | (1u64 << PCM_RATE_48000) | (1u64 << PCM_RATE_96000)
        );
        assert_eq!(entry[24], expected_direction);
        assert_eq!(entry[25], 1);
        assert_eq!(entry[26], 2);
        assert!(
            entry[27..32].iter().all(|&b| b == 0),
            "padding must be zero"
        );
    }

    // Out of range: the driver must never ask, the device says BAD_MSG.
    let mut request = Vec::new();
    request.extend_from_slice(&R_PCM_INFO.to_le_bytes());
    request.extend_from_slice(&1u32.to_le_bytes());
    request.extend_from_slice(&2u32.to_le_bytes());
    request.extend_from_slice(&32u32.to_le_bytes());
    assert_eq!(g.control_status(&request), S_BAD_MSG);
}

#[test]
fn pcm_lifecycle_validates_transitions_and_parameters() {
    let mut g = Guest::new(Arc::new(RecordingHost::new()), true);
    g.negotiate();
    g.setup_queues();

    // Nothing works before the parameters are set.
    assert_eq!(g.pcm_command(R_PCM_START, 0), S_BAD_MSG);
    assert_eq!(g.pcm_command(R_PCM_PREPARE, 0), S_BAD_MSG);
    assert_eq!(g.pcm_command(R_PCM_RELEASE, 0), S_BAD_MSG);
    assert_eq!(g.pcm_command(R_PCM_STOP, 0), S_BAD_MSG);

    // Parameter validation: unsupported values are NOT_SUPP, structural
    // nonsense is BAD_MSG, unknown streams are BAD_MSG.
    let mut raw = |buffer: u32, period: u32, features: u32, channels: u8, format: u8, rate: u8| {
        let mut request = Vec::new();
        request.extend_from_slice(&R_PCM_SET_PARAMS.to_le_bytes());
        request.extend_from_slice(&0u32.to_le_bytes());
        request.extend_from_slice(&buffer.to_le_bytes());
        request.extend_from_slice(&period.to_le_bytes());
        request.extend_from_slice(&features.to_le_bytes());
        request.push(channels);
        request.push(format);
        request.push(rate);
        request.push(0);
        g.control_status(&request)
    };
    assert_eq!(
        raw(4096, 1024, 1, 2, PCM_FMT_S16, PCM_RATE_48000),
        S_NOT_SUPP
    );
    assert_eq!(
        raw(4096, 1024, 0, 3, PCM_FMT_S16, PCM_RATE_48000),
        S_NOT_SUPP
    );
    assert_eq!(raw(4096, 1024, 0, 2, 4, PCM_RATE_48000), S_NOT_SUPP);
    assert_eq!(raw(4096, 1024, 0, 2, PCM_FMT_S16, 3), S_NOT_SUPP);
    assert_eq!(raw(1000, 300, 0, 2, PCM_FMT_S16, PCM_RATE_48000), S_BAD_MSG);
    assert_eq!(raw(0, 1024, 0, 2, PCM_FMT_S16, PCM_RATE_48000), S_BAD_MSG);
    assert_eq!(
        raw(4096, 1000, 0, 2, PCM_FMT_S16, PCM_RATE_48000),
        S_BAD_MSG
    );
    assert_eq!(g.set_params(5, 4096, 1024), S_BAD_MSG);

    // The full lifecycle, twice over.
    for _ in 0..2 {
        assert_eq!(g.set_params(0, 4096, 1024), S_OK);
        assert_eq!(g.pcm_command(R_PCM_PREPARE, 0), S_OK);
        assert_eq!(g.pcm_command(R_PCM_START, 0), S_OK);
        // While started the device still accepts the underrun-recovery
        // forms (§5.14.6.6.1 bounds the driver, not the device) but keeps
        // refusing to touch a stream it knows nothing about.
        assert_eq!(g.pcm_command(R_PCM_PREPARE, 0), S_OK);
        assert_eq!(g.pcm_command(R_PCM_START, 0), S_OK);
        assert_eq!(g.pcm_command(R_PCM_STOP, 0), S_OK);
        assert_eq!(g.pcm_command(R_PCM_STOP, 0), S_OK); // idempotent
        // Stopped: restart or release; a second release also answers, and
        // parameters may be re-negotiated at any point past the first.
        assert_eq!(g.set_params(0, 8192, 1024), S_OK);
        assert_eq!(g.pcm_command(R_PCM_RELEASE, 0), S_OK);
        assert_eq!(g.pcm_command(R_PCM_RELEASE, 0), S_OK);
        assert_eq!(g.pcm_command(R_PCM_START, 0), S_BAD_MSG);
        // The Linux driver frees parameters it never prepared.
        assert_eq!(g.pcm_command(R_PCM_RELEASE, 0), S_OK);
    }

    // This device has no jacks and no control elements.
    assert_eq!(g.control_status(&R_JACK_INFO.to_le_bytes()), S_NOT_SUPP);
    assert_eq!(g.control_status(&R_CTL_INFO.to_le_bytes()), S_NOT_SUPP);
    assert_eq!(g.control_status(&0x0123_4567u32.to_le_bytes()), S_NOT_SUPP);
}

#[test]
fn tx_completions_follow_host_consumption() {
    let host = PacedHost::default();
    let mut g = Guest::new(Arc::new(host.clone()), true);
    g.setup_msix();
    g.negotiate();
    g.setup_queues();
    g.start_streams();

    g.tx(0, 0, &period_pcm(0xAA));
    g.tx(1, 0, &period_pcm(0xBB));
    g.tx(2, 0, &period_pcm(0xCC));

    // One period fits the watermark: the first message is consumed and
    // completed, with the host's latency in its status.
    g.advance(period_time());
    assert_eq!(g.used_idx(VQ_TX), 1);
    assert_eq!(g.tx_status(0), (S_OK, 1024 + 123));
    assert_eq!(g.used_entry(VQ_TX, 0).1, 8);
    assert_eq!(host.pcm(), period_pcm(0xAA));

    // The host has not consumed: however much machine time banks, the
    // watermark holds the rest of the queue.
    for _ in 0..10 {
        g.advance(period_time());
    }
    assert_eq!(g.used_idx(VQ_TX), 1);
    assert_eq!(host.pcm(), period_pcm(0xAA));

    // Consumption paces the next completion.
    host.drain(1024);
    g.advance(period_time());
    assert_eq!(g.used_idx(VQ_TX), 2);
    // The message's own PCM is queued host-side at completion: that plus
    // the graph offset is the latency the guest sees.
    assert_eq!(g.tx_status(1), (S_OK, 1024 + 123));
    assert_eq!(host.pcm(), [period_pcm(0xAA), period_pcm(0xBB)].concat());

    host.drain(2048);
    g.advance(period_time());
    assert_eq!(g.used_idx(VQ_TX), 3);
    assert_eq!(
        host.pcm(),
        [period_pcm(0xAA), period_pcm(0xBB), period_pcm(0xCC)].concat()
    );

    // The completions raised the tx queue's MSI-X vector.
    assert!(!g.msi.messages.lock().is_empty());
    let _ = g.irq;
}

#[test]
fn playback_does_not_bank_time_without_transmit_buffers() {
    let mut g = Guest::new(Arc::new(RecordingHost::new()), false);
    g.negotiate();
    g.setup_queues();
    assert_eq!(g.set_params(0, 8192, 1024), S_OK);
    assert_eq!(g.pcm_command(R_PCM_PREPARE, 0), S_OK);
    assert_eq!(g.pcm_command(R_PCM_START, 0), S_OK);

    g.advance(Duration::from_secs(1));
    for slot in 0..8 {
        g.tx(slot, 0, &period_pcm(0x51));
    }
    assert_eq!(
        g.used_idx(VQ_TX),
        0,
        "refilling must not complete a whole ring"
    );
    g.advance(period_time());
    assert_eq!(g.used_idx(VQ_TX), 1);
    assert_eq!(g.tx_status(0).0, S_OK);
}

#[test]
fn playback_does_not_complete_a_ring_after_a_clock_stall() {
    let mut g = Guest::new(Arc::new(RecordingHost::new()), false);
    g.negotiate();
    g.setup_queues();
    assert_eq!(g.set_params(0, 8192, 1024), S_OK);
    assert_eq!(g.pcm_command(R_PCM_PREPARE, 0), S_OK);
    for slot in 0..8 {
        g.tx(slot, 0, &period_pcm(0x51));
    }
    assert_eq!(g.pcm_command(R_PCM_START, 0), S_OK);
    g.advance(Duration::from_secs(1));
    assert_eq!(g.used_idx(VQ_TX), 1);
    g.advance(Duration::ZERO);
    assert_eq!(g.used_idx(VQ_TX), 1);
    g.advance(period_time());
    assert_eq!(g.used_idx(VQ_TX), 2);
}

#[test]
fn playback_release_completes_every_pending_message() {
    let mut g = Guest::new(Arc::new(RecordingHost::new()), false);
    g.negotiate();
    g.setup_queues();
    assert_eq!(g.set_params(0, 8192, 1024), S_OK);
    assert_eq!(g.pcm_command(R_PCM_PREPARE, 0), S_OK);
    for slot in 0..8 {
        g.tx(slot, 0, &period_pcm(0x51));
    }
    assert_eq!(g.pcm_command(R_PCM_RELEASE, 0), S_OK);
    assert_eq!(g.used_idx(VQ_TX), 8);
    for slot in 0..8 {
        assert_eq!(g.tx_status(slot).0, S_IO_ERR);
    }
}

#[test]
fn tx_pre_buffers_until_started_and_rejects_foreign_streams() {
    let host = PacedHost::default();
    let mut g = Guest::new(Arc::new(host.clone()), true);
    g.negotiate();
    g.setup_queues();
    // Prepared, not started: the lifecycle's pre-buffering window.
    assert_eq!(g.set_params(0, 4096, 1024), S_OK);
    assert_eq!(g.pcm_command(R_PCM_PREPARE, 0), S_OK);

    g.tx(0, 0, &period_pcm(0x11));
    g.tx(1, 7, &period_pcm(0x22)); // no such stream
    g.advance(Duration::from_millis(20));
    assert_eq!(g.used_idx(VQ_TX), 0, "a prepared stream must hold messages");
    assert!(host.pcm().is_empty());

    // Started: the pre-buffered message plays, and the message naming a
    // nonexistent stream completes cancelled.
    assert_eq!(g.pcm_command(R_PCM_START, 0), S_OK);
    g.advance(period_time());
    assert_eq!(g.used_idx(VQ_TX), 1);
    assert_eq!(g.tx_status(0), (S_OK, 1024 + 123));
    assert_eq!(host.pcm(), period_pcm(0x11));
    host.drain(1024);
    g.advance(period_time());
    assert_eq!(g.used_idx(VQ_TX), 2);
    assert_eq!(g.tx_status(1), (S_IO_ERR, 0));
    assert_eq!(
        host.pcm(),
        period_pcm(0x11),
        "a cancelled message plays nothing"
    );
}

/// Review virtio-devices F4: `size` is the guest's, so it cannot size a
/// host allocation.
#[test]
fn pcm_info_with_a_huge_size_is_refused_or_bounded() {
    let mut g = Guest::new(Arc::new(PacedHost::with_script(vec![])), true);
    g.negotiate();
    g.setup_queues();
    let mut request = Vec::new();
    request.extend_from_slice(&R_PCM_INFO.to_le_bytes());
    request.extend_from_slice(&0u32.to_le_bytes()); // start_id
    request.extend_from_slice(&2u32.to_le_bytes()); // count
    request.extend_from_slice(&0x1000_0000u32.to_le_bytes()); // size
    let response = g.device.lock().control(&request);
    assert_eq!(response.len(), 4, "the reply is a bare status");
    assert_eq!(response, S_BAD_MSG.to_le_bytes());
    assert_eq!(g.control_status(&request), S_BAD_MSG);

    // A size above the structure's is still answered, zero-padded.
    request[12..16].copy_from_slice(&40u32.to_le_bytes());
    let response = g.control(&request, 4 + 2 * 40);
    assert_eq!(u32::from_le_bytes(response[0..4].try_into().unwrap()), S_OK);
    assert_eq!(response[4 + 24], 0); // stream 0: output
    assert!(response[4 + 32..4 + 40].iter().all(|&b| b == 0));
    assert_eq!(response[4 + 40 + 24], 1); // stream 1: input
}

/// Review virtio-devices F5: no request this device serves is longer than
/// SET_PARAMS, so a longer chain is refused without being copied.
#[test]
fn control_request_longer_than_any_request_is_bad_msg() {
    let mut g = Guest::new(Arc::new(PacedHost::with_script(vec![])), true);
    g.negotiate();
    g.setup_queues();
    let mut request = Vec::new();
    request.extend_from_slice(&R_PCM_INFO.to_le_bytes());
    request.extend_from_slice(&0u32.to_le_bytes()); // start_id
    request.extend_from_slice(&1u32.to_le_bytes()); // count
    request.extend_from_slice(&32u32.to_le_bytes()); // size
    assert_eq!(g.control_status(&request), S_OK);
    request.resize(4096, 0);
    assert_eq!(g.control_status(&request), S_BAD_MSG);

    // 64 descriptors that alias one megabyte: nothing of it is read.
    let descriptors: Vec<(u64, u32, u16)> = (0..63)
        .map(|_| (0u64, 1 << 20, NEXT))
        .chain([(CTRL_RESP, 4, WRITE)])
        .collect();
    g.write_bytes(CTRL_RESP, &[0; 4]);
    g.next_desc[VQ_CONTROL as usize] = 0;
    g.submit(VQ_CONTROL, &descriptors);
    assert_eq!(g.read_bytes(CTRL_RESP, 4), S_BAD_MSG.to_le_bytes());
}

/// Review virtio-devices F5: a tx message above the stream's `buffer_bytes`
/// completes with an I/O error and none of it is copied.
#[test]
fn tx_message_larger_than_the_buffer_is_not_copied_whole() {
    let host = PacedHost::default();
    let mut g = Guest::new(Arc::new(host.clone()), true);
    g.negotiate();
    g.setup_queues();
    g.start_streams();
    g.advance(period_time());

    let base = TX_BASE;
    g.write_bytes(base, &0u32.to_le_bytes());
    // 32 descriptors that alias one 32 KiB region: 1 MiB of PCM against
    // the 4096 bytes of `buffer_bytes`.
    let mut descriptors = vec![(base, 4, NEXT)];
    descriptors.extend((0..32).map(|_| (0x80000u64, 32 * 1024u32, NEXT)));
    descriptors.push((base + 0x1000, 8, WRITE));
    g.submit(VQ_TX, &descriptors);
    g.advance(period_time());
    assert_eq!(g.used_idx(VQ_TX), 1);
    assert_eq!(g.tx_status(0), (S_IO_ERR, 0));
    assert!(host.pcm().is_empty(), "{} bytes played", host.pcm().len());

    // The queue still serves a message of the negotiated size.
    g.tx(1, 0, &period_pcm(0x33));
    g.advance(period_time());
    assert_eq!(g.used_idx(VQ_TX), 2);
    assert_eq!(g.tx_status(1).0, S_OK);
    assert_eq!(host.pcm(), period_pcm(0x33));
}

/// Review virtio-devices F5: an rx message with more room than the buffer
/// the guest negotiated is not filled. The guest picks the chain's length,
/// and aliased descriptors make a huge one cost it nothing.
#[test]
fn rx_message_larger_than_the_buffer_is_not_filled() {
    let host = PacedHost::with_script(vec![period_pcm(0x61)]);
    let mut g = Guest::new(Arc::new(host.clone()), true);
    g.negotiate();
    g.setup_queues();
    g.start_streams();

    // 16 writable descriptors that alias one 32 KiB region, then the status.
    let base = RX_BASE;
    g.write_bytes(base, &1u32.to_le_bytes());
    let mut descriptors = vec![(base, 4, NEXT)];
    descriptors.extend((0..16).map(|_| (0x80000u64, 32 * 1024u32, NEXT | WRITE)));
    descriptors.push((base + 0x1000, 8, WRITE));
    g.submit(VQ_RX, &descriptors);
    g.advance(period_time());
    assert_eq!(g.used_idx(VQ_RX), 1);
    assert!(host.pulls().is_empty(), "pulled {:?}", host.pulls());
    assert_eq!(g.used_entry(VQ_RX, 0).1, 8);
    let status = g.read_bytes(base + 0x1000, 4);
    assert_eq!(status, S_IO_ERR.to_le_bytes());

    // The queue still serves a message of the negotiated size.
    g.rx(1, 1, 1024);
    g.advance(period_time());
    assert_eq!(g.used_idx(VQ_RX), 2);
    assert_eq!(g.rx_payload(1, 1024), (period_pcm(0x61), (S_OK, 0)));
}

/// Review virtio-devices N10: an rx message is filled whole, so the status
/// lands right after the data the used length counts, also for a buffer of
/// part frames (its tail is silence) or of more than a period.
#[test]
fn rx_status_follows_the_counted_data() {
    let host = PacedHost::with_script(vec![vec![0x71; 2048], vec![0x72; 1024]]);
    let mut g = Guest::new(Arc::new(host.clone()), true);
    g.negotiate();
    g.setup_queues();
    g.start_streams();

    // 1022 bytes: 255 frames and half of one.
    g.rx(0, 1, 1022);
    g.advance(period_time());
    assert_eq!(g.used_idx(VQ_RX), 1);
    assert_eq!(g.used_entry(VQ_RX, 0).1, 1022 + 8);
    let (pcm, status) = g.rx_payload(0, 1022);
    assert_eq!(status, (S_OK, 0));
    assert_eq!(pcm[..1020], vec![0x71; 1020][..]);
    assert_eq!(pcm[1020..], [0, 0], "a part frame is silence");
}

/// Review virtio-devices N10: an rx message of more than a period is filled
/// whole and pays for all of its frames, so the next one waits for the
/// clock to cover them.
#[test]
fn rx_message_of_two_periods_pays_for_both() {
    let host = PacedHost::with_script(vec![vec![0x81; 2048], period_pcm(0x82)]);
    let mut g = Guest::new(Arc::new(host.clone()), true);
    g.negotiate();
    g.setup_queues();
    g.start_streams();

    g.rx(0, 1, 2048);
    g.rx(1, 1, 1024);
    g.advance(period_time());
    assert_eq!(g.used_idx(VQ_RX), 1);
    assert_eq!(host.pulls(), [2048]);
    assert_eq!(g.used_entry(VQ_RX, 0).1, 2048 + 8);
    assert_eq!(g.rx_payload(0, 2048), (vec![0x81; 2048], (S_OK, 0)));

    // The second period of the first message is still owed.
    g.advance(period_time());
    assert_eq!(g.used_idx(VQ_RX), 1, "the clock has not paid the debt");
    g.advance(period_time());
    assert_eq!(g.used_idx(VQ_RX), 2);
    assert_eq!(g.rx_payload(1, 1024), (period_pcm(0x82), (S_OK, 0)));
}

#[test]
fn capture_paces_from_the_scripted_source() {
    // The recording backend (seam A1): scripted periods, in order.
    let script = vec![period_pcm(0x51), period_pcm(0x52)];
    let host = RecordingHost::with_capture_script(script.clone());
    let mut g = Guest::new(Arc::new(host), true);
    g.negotiate();
    g.setup_queues();
    g.start_streams();

    g.rx(0, 1, 1024);
    g.rx(1, 1, 1024);
    g.rx(2, 1, 1024);

    // A period of machine time fills exactly one message. 256 frames at
    // 48 kHz is 5⅓ ms.
    g.advance(Duration::from_nanos(5_333_334));
    assert_eq!(g.used_idx(VQ_RX), 1);
    let (pcm, status) = g.rx_payload(0, 1024);
    assert_eq!(pcm, period_pcm(0x51));
    assert_eq!(status, (S_OK, 0));
    assert_eq!(g.used_entry(VQ_RX, 0).1, 1024 + 8);

    g.advance(Duration::from_nanos(5_333_334));
    assert_eq!(g.used_idx(VQ_RX), 2);
    assert_eq!(g.rx_payload(1, 1024).0, period_pcm(0x52));

    // The script is exhausted: the host supplies silence, still paced.
    g.advance(Duration::from_nanos(5_333_334));
    assert_eq!(g.used_idx(VQ_RX), 3);
    assert_eq!(g.rx_payload(2, 1024).0, vec![0u8; 1024]);

    // Time does not accumulate without the clock: no more completions.
    g.rx(3, 1, 1024);
    assert_eq!(g.used_idx(VQ_RX), 3);
}

#[test]
fn capture_does_not_bank_time_without_receive_buffers() {
    let host = RecordingHost::with_capture_script(vec![period_pcm(0x51)]);
    let mut g = Guest::new(Arc::new(host), true);
    g.negotiate();
    g.setup_queues();
    assert_eq!(g.set_params(1, 8192, 1024), S_OK);
    assert_eq!(g.pcm_command(R_PCM_PREPARE, 1), S_OK);
    assert_eq!(g.pcm_command(R_PCM_START, 1), S_OK);

    // A starved receive queue cannot record PCM for future buffers.
    g.advance(Duration::from_secs(1));
    for slot in 0..8 {
        g.rx(slot, 1, 1024);
    }
    assert_eq!(
        g.used_idx(VQ_RX),
        0,
        "refilling must not complete a whole ring"
    );
    g.advance(period_time());
    assert_eq!(g.used_idx(VQ_RX), 1);
    assert_eq!(g.rx_payload(0, 1024), (period_pcm(0x51), (S_OK, 0)));

    // Exhausting posted buffers also drops time before the next refill.
    for _ in 1..8 {
        g.advance(period_time());
    }
    assert_eq!(g.used_idx(VQ_RX), 8);
    g.advance(Duration::from_secs(1));
    for slot in 8..16 {
        g.rx(slot, 1, 1024);
    }
    assert_eq!(g.used_idx(VQ_RX), 8);
    g.advance(period_time());
    assert_eq!(g.used_idx(VQ_RX), 9);
    assert_eq!(g.rx_payload(8, 1024).1, (S_OK, 0));
}

#[test]
fn capture_does_not_complete_a_ring_after_a_clock_stall() {
    let mut g = Guest::new(Arc::new(RecordingHost::new()), true);
    g.negotiate();
    g.setup_queues();
    assert_eq!(g.set_params(1, 8192, 1024), S_OK);
    assert_eq!(g.pcm_command(R_PCM_PREPARE, 1), S_OK);
    for slot in 0..8 {
        g.rx(slot, 1, 1024);
    }
    g.advance(Duration::from_secs(1));
    assert_eq!(g.used_idx(VQ_RX), 0);
    assert_eq!(g.pcm_command(R_PCM_START, 1), S_OK);

    // A delayed host tick must not wrap the guest's whole PCM pointer.
    g.advance(Duration::from_secs(1));
    assert_eq!(g.used_idx(VQ_RX), 1);
    g.advance(Duration::ZERO);
    assert_eq!(g.used_idx(VQ_RX), 1);
    g.advance(period_time());
    assert_eq!(g.used_idx(VQ_RX), 2);
    assert_eq!(g.rx_payload(0, 1024).1, (S_OK, 0));

    // Sub-period ticks retain their remainder and the negotiated rate.
    for _ in 0..32 {
        g.advance(Duration::from_millis(1));
    }
    assert_eq!(g.used_idx(VQ_RX), 8);
}

#[test]
fn microphone_off_opens_no_capture_stream() {
    let host = RecordingHost::new();
    let mut g = Guest::new(Arc::new(host.clone()), false);
    g.negotiate();
    g.setup_queues();
    g.start_streams(); // playback only: stream 1 does not exist

    g.rx(0, 1, 1024);
    g.advance(Duration::from_millis(100));
    // The message completes cancelled, and no host capture stream opened.
    assert_eq!(g.used_idx(VQ_RX), 1);
    assert_eq!(g.rx_payload(0, 1024).1, (S_IO_ERR, 0));
    assert!(!host.capture_opened(), "the microphone is off (D1)");
}

#[test]
fn stop_freezes_and_release_completes_the_pending() {
    let host = PacedHost::default();
    let mut g = Guest::new(Arc::new(host.clone()), true);
    g.negotiate();
    g.setup_queues();
    g.start_streams();

    g.tx(0, 0, &period_pcm(0x0A));
    g.tx(1, 0, &period_pcm(0x0B));
    g.advance(period_time());
    assert_eq!(g.used_idx(VQ_TX), 1);

    // STOP: the second message is held, its PCM never reaches the host.
    assert_eq!(g.pcm_command(R_PCM_STOP, 0), S_OK);
    host.drain(1024);
    g.advance(period_time());
    g.advance(period_time());
    assert_eq!(g.used_idx(VQ_TX), 1, "a stopped stream holds its messages");

    // RELEASE completes every pending message before answering: the used
    // entry lands before the control response, cancelled.
    assert_eq!(g.pcm_command(R_PCM_RELEASE, 0), S_OK);
    assert_eq!(g.used_idx(VQ_TX), 2, "RELEASE must complete pending I/O");
    assert_eq!(g.tx_status(1), (S_IO_ERR, 0));
    assert_eq!(host.pcm(), period_pcm(0x0A));
}

#[test]
fn pause_freezes_both_directions() {
    let host = PacedHost::with_script(vec![period_pcm(0x77)]);
    let mut g = Guest::new(Arc::new(host.clone()), true);
    g.negotiate();
    g.setup_queues();
    g.start_streams();

    // Completions need banked machine time, so nothing completes at the
    // kick; the pause then holds both directions for as long as it lasts.
    g.tx(0, 0, &period_pcm(0x33));
    g.rx(0, 1, 1024);
    assert_eq!(g.used_idx(VQ_TX), 0);
    g.device.lock().set_paused(true);
    g.advance(Duration::from_secs(1));
    assert_eq!(g.used_idx(VQ_TX), 0, "a paused machine completes nothing");
    assert_eq!(g.used_idx(VQ_RX), 0);
    assert!(host.pcm().is_empty(), "a paused machine plays nothing");
    assert!(host.pulls().is_empty(), "a paused machine captures nothing");

    // Resumed: a paused machine loses no time and drops no message.
    g.device.lock().set_paused(false);
    g.advance(period_time());
    assert_eq!(g.used_idx(VQ_TX), 1);
    assert_eq!(host.pcm(), period_pcm(0x33));
    assert_eq!(g.used_idx(VQ_RX), 1);
    assert_eq!(g.rx_payload(0, 1024).0, period_pcm(0x77));
}

#[test]
fn damaged_second_queue_leaves_sound_state_intact() {
    let mut g = Guest::new(Arc::new(RecordingHost::new()), true);
    g.negotiate();
    g.setup_queues();
    let mut device = g.device.lock();
    let saved = device.save_state().unwrap();
    let mut damaged = saved.clone();
    damaged[17] ^= 1; // first next_avail
    let size = 15 + super::QUEUE_STATE_BYTES + 7;
    damaged[size..size + 2].fill(0);
    assert!(device.restore_state(&damaged).is_err());
    assert_eq!(device.save_state().unwrap(), saved);
    device.reset();
    assert!(device.restore_state(&damaged).is_err());
}

#[test]
fn snapshot_round_trip_reopens_streams_and_discards_capture() {
    let host = PacedHost::with_script(vec![period_pcm(0x91), period_pcm(0x92), period_pcm(0x93)]);
    let mut g = Guest::new(Arc::new(host.clone()), true);
    g.negotiate();
    g.setup_queues();
    g.start_streams();

    // Mid-flight: one tx period played and one waiting; one rx period
    // delivered, two more banked in the capture accumulator.
    g.tx(0, 0, &period_pcm(0xD1));
    g.tx(1, 0, &period_pcm(0xD2));
    g.rx(0, 1, 1024);
    g.advance(period_time());
    assert_eq!(g.used_idx(VQ_TX), 1);
    assert_eq!(g.used_idx(VQ_RX), 1);
    assert_eq!(g.rx_payload(0, 1024).0, period_pcm(0x91));

    let state = g.device.lock().save_state().unwrap();

    // Restore, as the VMM does: the same objects, host state lost.
    g.device.lock().restore_state(&state).unwrap();
    assert_eq!(host.playback_opens(), 2, "restore reopens playback");
    assert_eq!(host.capture_opens(), 2, "restore reopens capture");
    // One period of capture was discarded: the script advanced past 0x92.
    assert_eq!(host.pulls(), vec![1024, 1024]);

    // The held tx message is still in the restored queue and plays once
    // the (fresh) host queue drains.
    host.drain(1024);
    g.advance(period_time());
    assert_eq!(g.used_idx(VQ_TX), 2);
    assert_eq!(g.tx_status(1), (S_OK, 1024 + 123));
    assert_eq!(host.pcm(), [period_pcm(0xD1), period_pcm(0xD2)].concat());

    // Capture resumes from the script's next period: 0x93.
    g.rx(1, 1, 1024);
    g.advance(Duration::from_nanos(5_333_334));
    assert_eq!(g.rx_payload(1, 1024).0, period_pcm(0x93));
}

#[test]
fn snapshot_restores_both_frame_credits_and_fraction() {
    let mut g = Guest::new(Arc::new(RecordingHost::new()), true);
    g.negotiate();
    g.setup_queues();
    g.start_streams();
    {
        let mut device = g.device.lock();
        for (i, stream) in device.streams.iter_mut().enumerate() {
            stream.due_frames = 11 + i as i64;
            stream.tx_credit = -23 - i as i64;
            stream.fraction = 345_678_901 + i as u64;
        }
    }
    let state = g.device.lock().save_state().unwrap();
    {
        let mut device = g.device.lock();
        for stream in &mut device.streams {
            stream.due_frames = 0;
            stream.tx_credit = 0;
            stream.fraction = 0;
        }
        device.restore_state(&state).unwrap();
        for (i, stream) in device.streams.iter().enumerate() {
            assert_eq!(stream.due_frames, 11 + i as i64);
            assert_eq!(stream.tx_credit, -23 - i as i64, "a debt survives");
            assert_eq!(stream.fraction, 345_678_901 + i as u64);
        }
    }
}

/// Review finding F17: a snapshot is input, not the device's own word.
/// `advance` divides by the period in frames, so a stored period of zero, or
/// of less than one frame, would panic the host on a started stream.
/// `SET_PARAMS` refuses the same values on the live path.
#[test]
fn restore_rejects_a_zero_period() {
    let mut g = Guest::new(Arc::new(RecordingHost::new()), true);
    g.negotiate();
    g.setup_queues();
    g.start_streams();
    let state = g.device.lock().save_state().unwrap();
    let stream0 = state.len() - g.device.lock().streams.len() * super::STREAM_STATE_BYTES;
    // Offsets within one stream's state: buffer_bytes 1, period_bytes 5,
    // channels 13.
    let damaged = |at: usize, bytes: &[u8]| {
        let mut state = state.clone();
        state[stream0 + at..stream0 + at + bytes.len()].copy_from_slice(bytes);
        state
    };
    let cases = [
        ("a zero period", damaged(5, &0u32.to_le_bytes())),
        ("a period below one frame", damaged(5, &3u32.to_le_bytes())),
        (
            "a period of part frames",
            damaged(5, &1026u32.to_le_bytes()),
        ),
        ("a zero buffer", damaged(1, &0u32.to_le_bytes())),
        (
            "a buffer of part periods",
            damaged(1, &4097u32.to_le_bytes()),
        ),
        ("three channels", damaged(13, &[3])),
    ];
    for (what, state) in cases {
        let restored = g.device.lock().restore_state(&state);
        assert!(restored.is_err(), "restore accepted {what}");
    }
    // The undamaged state still restores, and the clock runs on it.
    g.device.lock().restore_state(&state).unwrap();
    g.advance(period_time());
}

#[test]
fn driver_reset_returns_the_device_to_power_on() {
    let host = PacedHost::default();
    let mut g = Guest::new(Arc::new(host.clone()), true);
    g.negotiate();
    g.setup_queues();
    g.start_streams();

    // Status 0 resets the device through the transport.
    g.bar8_write(DEVICE_STATUS, 0);
    assert_eq!(g.bar32_read(DEVICE_CFG + 4), 2, "the streams are static");
    // A fresh negotiation works, and the control queue answers from a
    // clean lifecycle.
    g.negotiate();
    g.setup_queues();
    assert_eq!(g.pcm_command(R_PCM_START, 0), S_BAD_MSG);
    assert_eq!(g.set_params(0, 4096, 1024), S_OK);
    assert_eq!(g.pcm_command(R_PCM_PREPARE, 0), S_OK);
    assert_eq!(g.pcm_command(R_PCM_START, 0), S_OK);
    assert_eq!(
        host.playback_opens(),
        2,
        "the reset closed the first stream"
    );
}

/// A host whose sink is a ring of the PulseAudio backend's size (1024
/// frames of S16 stereo) that only the test reads, counting every byte a
/// push dropped.
#[derive(Clone)]
struct RingHost {
    ring: Arc<SpscRing>,
    dropped: Arc<AtomicUsize>,
}

impl RingHost {
    fn new() -> Self {
        Self {
            ring: Arc::new(SpscRing::with_capacity_bytes(4 * 256 * 4)),
            dropped: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn dropped(&self) -> usize {
        self.dropped.load(Ordering::Relaxed)
    }

    /// The host plays `bytes` of what the ring holds.
    fn play(&self, bytes: usize) -> Vec<u8> {
        let mut out = vec![0; bytes];
        let moved = self.ring.pop_max(&mut out);
        out.truncate(moved);
        out
    }
}

struct RingSink(RingHost);

impl PlaybackSink for RingSink {
    fn write_period(&mut self, pcm: &[u8]) {
        let dropped = self.0.ring.push_drop_oldest(pcm);
        self.0.dropped.fetch_add(dropped, Ordering::Relaxed);
    }
    fn latency_bytes(&self) -> usize {
        self.0.ring.used_bytes()
    }
    fn room_bytes(&self) -> Option<usize> {
        Some(self.0.ring.free_bytes())
    }
}

impl HostAudio for RingHost {
    fn name(&self) -> &'static str {
        "ring"
    }
    fn open_playback(
        &self,
        _: crate::audio::AudioFormat,
    ) -> Result<Box<dyn PlaybackSink>, DeviceError> {
        Ok(Box::new(RingSink(self.clone())))
    }
    fn open_capture(
        &self,
        _: crate::audio::AudioFormat,
    ) -> Result<Box<dyn CaptureSource>, DeviceError> {
        Err(DeviceError::State("no capture".into()))
    }
}

// Review virtio-devices-2, F6.
#[test]
fn a_period_larger_than_the_sink_ring_is_not_dropped() {
    const MESSAGE: u64 = 0x80000;
    const STATUS: u64 = 0x90000;
    let host = RingHost::new();
    let mut g = Guest::new(Arc::new(host.clone()), false);
    g.negotiate();
    g.setup_queues();
    // A period of 2048 frames: twice what the ring holds.
    let period = 2048 * 4;
    assert_eq!(g.set_params(0, 4 * period, period), S_OK);
    assert_eq!(g.pcm_command(R_PCM_PREPARE, 0), S_OK);
    assert_eq!(g.pcm_command(R_PCM_START, 0), S_OK);

    let pcm: Vec<u8> = (0..period).map(|byte| (byte % 251) as u8).collect();
    let mut message = 0u32.to_le_bytes().to_vec();
    message.extend_from_slice(&pcm);
    g.write_bytes(MESSAGE, &message);
    g.submit(
        VQ_TX,
        &[(MESSAGE, message.len() as u32, NEXT), (STATUS, 8, WRITE)],
    );
    // One period of machine time lets the message play.
    g.advance(8 * period_time());
    assert_eq!(host.ring.used_bytes(), 4096, "the ring is full");
    assert_eq!(host.dropped(), 0, "the sink dropped PCM it had not played");
    // The ring holds the first half. The message is not complete.
    assert_eq!(g.used_idx(VQ_TX), 0);

    // The host plays, and the device moves the rest without a kick and
    // without a further period of machine time.
    let mut played = Vec::new();
    for _ in 0..8 {
        played.extend(host.play(1024));
        g.advance(Duration::from_millis(1));
    }
    played.extend(host.play(period as usize));
    assert_eq!(host.dropped(), 0);
    assert_eq!(played, pcm, "every frame plays one time, in order");
    assert_eq!(g.used_idx(VQ_TX), 1);
    assert_eq!(g.used_entry(VQ_TX, 0).1, 8);
    let status = g.read_bytes(STATUS, 4);
    assert_eq!(u32::from_le_bytes(status.try_into().unwrap()), S_OK);
}

// Review virtio-devices-2, F10.
#[test]
fn completions_respect_avail_no_interrupt() {
    let host = PacedHost::default();
    let mut g = Guest::new(Arc::new(host.clone()), false);
    g.setup_msix();
    g.negotiate();
    g.setup_queues();
    g.start_streams();
    g.msi.messages.lock().clear();

    // VIRTQ_AVAIL_F_NO_INTERRUPT on the control and the tx queue.
    for queue in [VQ_CONTROL, VQ_TX] {
        g.mem
            .write_obj(Le16::from(1), GuestAddress(rings(queue).1))
            .unwrap();
    }
    assert_eq!(g.pcm_command(R_PCM_STOP, 0), S_OK);
    assert_eq!(g.pcm_command(R_PCM_START, 0), S_OK);
    g.tx(0, 0, &period_pcm(0xAA));
    g.advance(period_time());
    assert_eq!(g.used_idx(VQ_TX), 1);
    assert!(
        g.msi.messages.lock().is_empty(),
        "the driver turned interrupts off on both queues"
    );
}

// The transport must see the wrapped device type even through the shared
// handle.
#[test]
fn shared_handle_is_a_virtio_device_of_type_25() {
    let (_, handle): (_, SoundPci) =
        VirtioSnd::new_shared("virtio-snd@x", Arc::new(RecordingHost::new()), false);
    assert_eq!(VirtioDevice::device_type(&handle), 25);
    assert_eq!(handle.queue_max_sizes(), &[64, 64, 64, 64]);
    assert_eq!(handle.config_len(), 16);
    assert_eq!(handle.state_id(), "virtio-snd@x");
}

/// Review virtio-devices N10: a period of one frame does not let long
/// messages pass the playback pacing. Each message pays for all of its
/// frames, into debt, and the next one waits for the clock to pay it.
#[test]
fn a_one_frame_period_does_not_pass_the_playback_pacing() {
    let host = PacedHost::default();
    let mut g = Guest::new(Arc::new(host.clone()), false);
    g.negotiate();
    g.setup_queues();
    // S16 stereo: one frame is 4 bytes.
    assert_eq!(g.set_params(0, 4096, 4), S_OK);
    assert_eq!(g.pcm_command(R_PCM_PREPARE, 0), S_OK);
    assert_eq!(g.pcm_command(R_PCM_START, 0), S_OK);
    for slot in 0..4 {
        g.tx(slot, 0, &period_pcm(0x40 + slot as u8));
    }

    // One frame of machine time at a time, the host always empty.
    let frame = Duration::from_nanos(20_834);
    for _ in 0..8 {
        host.drain(1 << 20);
        g.advance(frame);
    }
    assert_eq!(
        g.used_idx(VQ_TX),
        1,
        "eight frames of time paid for one 256-frame message"
    );

    // The rest of the first message's 256 frames, then one more frame.
    host.drain(1 << 20);
    g.advance(Duration::from_nanos(20_834 * 248));
    assert_eq!(g.used_idx(VQ_TX), 1);
    host.drain(1 << 20);
    g.advance(frame);
    assert_eq!(g.used_idx(VQ_TX), 2);
    assert_eq!(host.pcm(), [period_pcm(0x40), period_pcm(0x41)].concat());
}

/// Review virtio-devices N10: a device reset does not unpause a paused
/// machine's sound card. A snapshot load resets devices while the machine
/// is held paused.
#[test]
fn reset_keeps_the_machine_pause() {
    let host = PacedHost::default();
    let mut g = Guest::new(Arc::new(host.clone()), false);
    g.negotiate();
    g.setup_queues();
    g.device.lock().set_paused(true);
    g.bar8_write(DEVICE_STATUS, 0);
    g.negotiate();
    g.setup_queues();
    g.start_streams();
    g.tx(0, 0, &period_pcm(0x21));
    g.advance(Duration::from_secs(1));
    assert_eq!(g.used_idx(VQ_TX), 0, "a paused machine completes nothing");
    assert!(host.pcm().is_empty(), "a paused machine plays nothing");

    g.device.lock().set_paused(false);
    g.advance(period_time());
    assert_eq!(g.used_idx(VQ_TX), 1);
}

/// Review virtio-devices N10: between `quiesce` and `resume_snapshot` the
/// device touches neither guest memory nor its accumulators, from the
/// clock or from a queue kick; the held kick is served on resume.
#[test]
fn quiesce_holds_the_clock_and_the_kicks_until_resume() {
    use crate::PciSnapshot;

    let host = PacedHost::with_script(vec![period_pcm(0x55)]);
    let mut g = Guest::new(Arc::new(host.clone()), true);
    g.negotiate();
    g.setup_queues();
    g.start_streams();
    g.tx(0, 0, &period_pcm(0x33));
    g.rx(0, 1, 1024);
    let control_done = g.used_idx(VQ_CONTROL);
    let before = g.device.lock().save_state().unwrap();

    PciSnapshot::quiesce(&mut g.pci);
    g.advance(Duration::from_secs(1));
    g.tx(1, 0, &period_pcm(0x34));
    let answer = g.pcm_command(R_PCM_STOP, 1);
    assert_eq!(answer, 0, "quiesced: the control request is not answered");
    assert_eq!(g.used_idx(VQ_CONTROL), control_done);
    assert_eq!(g.used_idx(VQ_TX), 0, "quiesced: no completion");
    assert_eq!(g.used_idx(VQ_RX), 0);
    assert!(host.pcm().is_empty());
    assert!(host.pulls().is_empty());
    // The saved state is the state at the quiesce, whatever ran since.
    assert_eq!(g.device.lock().save_state().unwrap(), before);

    // The held kick runs at resume: the control request is answered.
    PciSnapshot::resume_snapshot(&mut g.pci);
    assert_eq!(g.used_idx(VQ_CONTROL), control_done + 1);
    assert_eq!(g.read_bytes(CTRL_RESP, 4), S_OK.to_le_bytes());
    // The machine time of the quiesce was not banked: playback needs the
    // clock again.
    assert_eq!(g.used_idx(VQ_TX), 0);
    g.advance(period_time());
    assert_eq!(g.used_idx(VQ_TX), 1);
    assert_eq!(host.pcm(), period_pcm(0x33));
}
