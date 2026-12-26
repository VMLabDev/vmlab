//! The USB sound device behind the xHCI, through the guest's interface
//! (card #3409).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use vm_memory::{Bytes, GuestAddress};

use super::{Driver, Trb};
use crate::audio::{AudioFormat, CaptureSource, HostAudio, PlaybackSink, SampleFormat};
use crate::usb::{SetupPacket, UsbAudio, UsbDevice, UsbTransfer, XhciController};
use crate::{BusDevice, DeviceError, Snapshot};

const OUT_RING: u64 = 0x8000;
const SOUND: u64 = 0x1_0000;
/// Isoch, chain, interrupt on completion, start as soon as possible.
const ISOCH: u32 = 5 << 10;
const NORMAL: u32 = 1 << 10;
const CHAIN: u32 = 1 << 4;
const IOC: u32 = 1 << 5;
const SIA: u32 = 1 << 31;

/// A sound server whose queue is the sink's own buffer. It panics on PCM
/// that somebody copied for it first.
#[derive(Clone, Default)]
struct Server(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    pcm: Vec<u8>,
    periods: usize,
    queued: usize,
    opened: usize,
    refuses: bool,
    wait: Duration,
    /// The calls of `open_playback` that run, the sinks that exist, and the
    /// most of both together at any time.
    opening: usize,
    sinks: usize,
    most_opening: usize,
    most: usize,
}

struct Sink(Server);

impl Drop for Sink {
    fn drop(&mut self) {
        self.0.0.lock().unwrap().sinks -= 1;
    }
}

impl HostAudio for Server {
    fn name(&self) -> &'static str {
        "test"
    }
    fn open_playback(&self, format: AudioFormat) -> Result<Box<dyn PlaybackSink>, DeviceError> {
        assert_eq!(
            format,
            AudioFormat {
                sample_format: SampleFormat::S16Le,
                channels: 2,
                rate: 48_000
            }
        );
        let mut state = self.0.lock().unwrap();
        state.opening += 1;
        state.most_opening = state.most_opening.max(state.opening);
        state.most = state.most.max(state.opening + state.sinks);
        let wait = state.wait;
        drop(state);
        std::thread::sleep(wait);
        let mut state = self.0.lock().unwrap();
        state.opening -= 1;
        state.opened += 1;
        if state.refuses {
            return Err(DeviceError::Other("no server".into()));
        }
        state.sinks += 1;
        Ok(Box::new(Sink(self.clone())))
    }
    fn open_capture(&self, _: AudioFormat) -> Result<Box<dyn CaptureSource>, DeviceError> {
        panic!("the device has no input")
    }
}

impl PlaybackSink for Sink {
    fn write_period(&mut self, _: &[u8]) {
        panic!("the PCM was copied on its way")
    }
    fn write_period_with(
        &mut self,
        len: usize,
        fill: &mut dyn FnMut(&mut [u8]) -> Result<(), DeviceError>,
    ) -> Result<(), DeviceError> {
        let mut state = self.0.0.lock().unwrap();
        let start = state.pcm.len();
        state.pcm.resize(start + len, 0);
        let filled = fill(&mut state.pcm[start..]);
        if filled.is_err() {
            state.pcm.truncate(start);
        } else {
            state.periods += 1;
        }
        filled
    }
    fn latency_bytes(&self) -> usize {
        self.0.0.lock().unwrap().queued
    }
    fn queue_limit_bytes(&self) -> Option<usize> {
        Some(512 * 4)
    }
}

fn setup(bytes: [u8; 8]) -> SetupPacket {
    SetupPacket::from_bytes(bytes)
}

fn ask(device: &mut UsbAudio, bytes: [u8; 8]) -> Vec<u8> {
    match device.control(setup(bytes), &[]) {
        UsbTransfer::Ack(bytes) => bytes,
        other => panic!("{bytes:x?}: {other:?}"),
    }
}

/// Repeat a request that the device NAKs, as the controller does.
fn wait(device: &mut UsbAudio, bytes: [u8; 8]) {
    let end = Instant::now() + Duration::from_secs(5);
    while device.control(setup(bytes), &[]) == UsbTransfer::Nak {
        assert!(Instant::now() < end, "the stream did not open");
        std::thread::sleep(Duration::from_millis(1));
    }
}

const CONFIGURE: [u8; 8] = [0, 9, 1, 0, 0, 0, 0, 0];
const PLAY: [u8; 8] = [1, 11, 1, 0, 1, 0, 0, 0];
const STOP: [u8; 8] = [1, 11, 0, 0, 1, 0, 0, 0];

#[test]
fn the_descriptors_are_one_playback_function_of_the_audio_class() {
    let mut device = UsbAudio::new("s", Arc::new(Server::default()));
    let mut bytes = ask(&mut device, [0x80, 6, 0, 1, 0, 0, 255, 0]);
    assert_eq!(bytes.len(), 18);
    let config = ask(&mut device, [0x80, 6, 0, 2, 0, 0, 255, 0]);
    assert_eq!(usize::from(config[2]), config.len());
    // Each descriptor's length leads to the next one.
    let mut parts = Vec::new();
    let mut rest = &config[..];
    while let Some(&len) = rest.first() {
        let (part, more) = rest.split_at(usize::from(len));
        parts.push(part);
        rest = more;
    }
    // The class descriptors of the control interface, by the length that
    // their header gives (UAC2 4.7.2).
    let header = parts.iter().position(|p| p[..3] == [9, 0x24, 1]).unwrap();
    let end = parts[header..].iter().position(|p| p[1] == 4).unwrap() + header;
    let length: usize = parts[header..end].iter().map(|p| p.len()).sum();
    assert_eq!(usize::from(parts[header][6]), length);

    bytes.extend(&config);
    let tree = crate::usb::host::descriptor::parse_usbfs_descriptors(&bytes).unwrap();
    let config = tree.get_config_descriptor(1).unwrap();
    let stream = config.get_interface_descriptor(1, 1).unwrap();
    let endpoint = |n| {
        let e = stream.get_endpoint_descriptor(n).unwrap();
        (e.bEndpointAddress, e.bmAttributes, e.bInterval)
    };
    assert_eq!(endpoint(0), (0x01, 0x09, 4));
    // No feedback endpoint: macOS restarts the sound when it is late with
    // the packets of one (card #3430, stop G1943).
    assert!(stream.get_endpoint_descriptor(1).is_none());
    assert!(config.get_interface_descriptor(1, 0).is_some());

    // The other speed differs in its type and in the interval.
    let here = ask(&mut device, [0x80, 6, 0, 2, 0, 0, 255, 0]);
    let other = ask(&mut device, [0x80, 6, 0, 7, 0, 0, 255, 0]);
    let changed: Vec<_> = (0..here.len())
        .filter(|&i| here[i] != other[i])
        .map(|i| (here[i], other[i]))
        .collect();
    assert_eq!(changed, [(2, 7), (4, 1)]);
    for index in 0..4 {
        let string = ask(&mut device, [0x80, 6, index, 3, 9, 4, 255, 0]);
        assert_eq!(usize::from(string[0]), string.len());
    }
    // A short request gets the start.
    assert_eq!(ask(&mut device, [0x80, 6, 0, 1, 0, 0, 8, 0]).len(), 8);
}

#[test]
fn the_clock_has_one_rate_and_refuses_another() {
    let mut device = UsbAudio::new("s", Arc::new(Server::default()));
    let rate = 48_000u32.to_le_bytes();
    assert_eq!(ask(&mut device, [0xa1, 1, 0, 1, 0, 4, 4, 0]), rate);
    assert_eq!(ask(&mut device, [0xa1, 1, 0, 2, 0, 4, 1, 0]), [1]);
    let range = ask(&mut device, [0xa1, 2, 0, 1, 0, 4, 14, 0]);
    assert_eq!(range[..2], [1, 0]);
    assert_eq!((&range[2..6], &range[6..10]), (&rate[..], &rate[..]));
    assert_eq!(range[10..], [0; 4]);
    let set = setup([0x21, 1, 0, 1, 0, 4, 4, 0]);
    assert_eq!(device.control(set, &rate), UsbTransfer::Ack(vec![]));
    let other = 44_100u32.to_le_bytes();
    assert_eq!(device.control(set, &other), UsbTransfer::Stall);
    assert_eq!(device.control(set, &[]), UsbTransfer::Stall);
    // No entity 2, and no stream before a configuration.
    let entity = setup([0xa1, 1, 0, 1, 0, 2, 4, 0]);
    assert_eq!(device.control(entity, &[]), UsbTransfer::Stall);
    assert_eq!(device.control(setup(PLAY), &[]), UsbTransfer::Stall);
}

#[test]
fn a_start_waits_for_the_sound_server_without_holding_the_controller() {
    let server = Server::default();
    server.0.lock().unwrap().wait = Duration::from_millis(100);
    let mut device = UsbAudio::new("s", Arc::new(server.clone()));
    ask(&mut device, CONFIGURE);
    let began = Instant::now();
    assert_eq!(device.control(setup(PLAY), &[]), UsbTransfer::Nak);
    assert!(began.elapsed() < Duration::from_millis(90), "it blocked");
    assert_eq!(device.transfer(1, &[0; 192], 192), UsbTransfer::Stall);
    wait(&mut device, PLAY);
    assert_eq!(server.0.lock().unwrap().opened, 1);
    assert_eq!(ask(&mut device, [0x81, 10, 0, 0, 1, 0, 1, 0]), [1]);
    assert_eq!(device.transfer(1, &[7; 192], 192), UsbTransfer::Out(192));
    assert_eq!(server.0.lock().unwrap().pcm, [7; 192]);
    ask(&mut device, STOP);
    assert_eq!(ask(&mut device, [0x81, 10, 0, 0, 1, 0, 1, 0]), [0]);
    assert_eq!(device.transfer(1, &[0; 192], 192), UsbTransfer::Stall);
    assert_eq!(device.transfer(0x81, &[], 4), UsbTransfer::Stall);
}

/// Review of card #3409, F1: a guest that starts and gives the start up, as
/// fast as it can, by each of its three ways.
#[test]
fn starts_that_the_guest_gives_up_open_one_stream_at_a_time() {
    let server = Server::default();
    server.0.lock().unwrap().wait = Duration::from_millis(50);
    let mut device = UsbAudio::new("s", Arc::new(server.clone()));
    let began = Instant::now();
    let mut rounds = 0;
    while began.elapsed() < Duration::from_millis(400) {
        ask(&mut device, CONFIGURE);
        // An open that ends right now serves this start at once.
        let answer = device.control(setup(PLAY), &[]);
        assert!(matches!(answer, UsbTransfer::Nak | UsbTransfer::Ack(_)));
        match rounds % 3 {
            0 => drop(ask(&mut device, STOP)),
            1 => drop(ask(&mut device, CONFIGURE)),
            _ => device.reset(),
        }
        rounds += 1;
    }
    let state = server.0.lock().unwrap();
    assert_eq!(state.most_opening, 1);
    assert!(state.most <= 2, "{} streams", state.most);
    assert!(state.opened <= 9, "{} opens", state.opened);
    assert!(rounds > 100, "{rounds}");
    drop(state);
    // The last start of a guest is served, by the thread that runs already.
    ask(&mut device, CONFIGURE);
    wait(&mut device, PLAY);
    assert_eq!(device.transfer(1, &[7; 192], 192), UsbTransfer::Out(192));
    assert_eq!(server.0.lock().unwrap().pcm, [7; 192]);
}

/// The same with a server that answers at once, whose streams each have
/// sound left at the stop. The third waits until the first has ended.
#[test]
fn streams_that_play_their_end_are_two_at_most() {
    let server = Server::default();
    server.0.lock().unwrap().queued = 4;
    let mut device = UsbAudio::new("s", Arc::new(server.clone()));
    ask(&mut device, CONFIGURE);
    let began = Instant::now();
    for _ in 0..5 {
        wait(&mut device, PLAY);
        ask(&mut device, STOP);
    }
    assert!(began.elapsed() > Duration::from_millis(400), "none waited");
    assert_eq!(server.0.lock().unwrap().most, 2);
    drop(device);
    let end = Instant::now() + Duration::from_secs(5);
    while server.0.lock().unwrap().sinks != 0 {
        assert!(Instant::now() < end, "a stream stayed open");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A backend that panics leaves a guest that plays to nothing.
#[test]
fn a_guest_does_not_wait_for_a_sound_backend_that_panicked() {
    struct Broken;
    impl HostAudio for Broken {
        fn name(&self) -> &'static str {
            "broken"
        }
        fn open_playback(&self, _: AudioFormat) -> Result<Box<dyn PlaybackSink>, DeviceError> {
            panic!("a test of the backend's panic")
        }
        fn open_capture(&self, _: AudioFormat) -> Result<Box<dyn CaptureSource>, DeviceError> {
            unreachable!()
        }
    }
    let mut device = UsbAudio::new("s", Arc::new(Broken));
    ask(&mut device, CONFIGURE);
    for _ in 0..2 {
        wait(&mut device, PLAY);
        assert_eq!(device.transfer(1, &[7; 192], 192), UsbTransfer::Out(192));
        ask(&mut device, STOP);
    }
}

#[test]
fn a_guest_plays_to_nothing_when_the_sound_server_refuses() {
    let server = Server::default();
    server.0.lock().unwrap().refuses = true;
    let mut device = UsbAudio::new("s", Arc::new(server.clone()));
    ask(&mut device, CONFIGURE);
    wait(&mut device, PLAY);
    assert_eq!(device.transfer(1, &[7; 192], 192), UsbTransfer::Out(192));
    assert!(server.0.lock().unwrap().pcm.is_empty());
}

/// A host with no sound server gets the null backend (card #3429).
#[test]
fn a_guest_plays_on_with_no_sound_server_at_all() {
    let mut device = UsbAudio::new("s", Arc::new(crate::audio::null::NullHost));
    ask(&mut device, CONFIGURE);
    for _ in 0..3 {
        wait(&mut device, PLAY);
        for _ in 0..500 {
            assert_eq!(device.transfer(1, &[7; 192], 192), UsbTransfer::Out(192));
        }
        ask(&mut device, STOP);
    }
}

#[test]
fn the_log_says_a_refusal_once_until_a_stream_opens_again() {
    let mut device = UsbAudio::new("s", Arc::new(Server::default()));
    let starts = [true, true, true, false, false, true, true];
    let said = starts.map(|refused| device.says(refused));
    assert_eq!(said, [true, false, false, false, false, true, false]);
}

/// The hub of the Apple M1 machine (card #3429): the state of its ports, of
/// its keyboard and of a stream that plays comes back in another hub, and a
/// hub without the sound device refuses it.
#[test]
fn a_hub_with_a_stream_that_plays_comes_back_from_a_snapshot() {
    use crate::usb::{Hub, Keyboard, LAN7515_HUB};
    let hub = |server: Option<&Server>| {
        let mut hub = Hub::new(LAN7515_HUB);
        hub.attach(1, Box::new(Keyboard::new("k"))).unwrap();
        if let Some(server) = server {
            let device = UsbAudio::new("s", Arc::new(server.clone()));
            hub.attach(4, Box::new(device)).unwrap();
        }
        hub
    };
    let server = Server::default();
    let mut saved = hub(Some(&server));
    // Configured, with its port 4 powered and reset.
    for request in [
        CONFIGURE,
        [0x23, 3, 8, 0, 4, 0, 0, 0],
        [0x23, 3, 4, 0, 4, 0, 0, 0],
    ] {
        assert_eq!(saved.control(setup(request), &[]), UsbTransfer::Ack(vec![]));
    }
    let play = |hub: &mut Hub, packet: u8| {
        let device = hub.port_device(4).expect("the sound device");
        device.transfer(1, &[packet; 192], 192)
    };
    let device = saved.port_device(4).expect("the sound device");
    device.control(setup(CONFIGURE), &[]);
    let end = Instant::now() + Duration::from_secs(5);
    while device.control(setup(PLAY), &[]) == UsbTransfer::Nak {
        assert!(Instant::now() < end, "the stream did not open");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(play(&mut saved, 7), UsbTransfer::Out(192));
    assert_eq!(server.0.lock().unwrap().pcm, [7; 192]);

    let state = saved.save_state().unwrap();
    let other = Server::default();
    let mut restored = hub(Some(&other));
    restored.restore_state(&state).unwrap();
    assert_eq!(restored.save_state().unwrap(), state);
    let end = Instant::now() + Duration::from_secs(5);
    while other.0.lock().unwrap().pcm.is_empty() {
        assert!(Instant::now() < end, "the stream did not go on");
        assert_eq!(play(&mut restored, 9), UsbTransfer::Out(192));
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(hub(None).restore_state(&state).is_err());
}

#[test]
fn a_sound_server_that_stands_still_leaves_no_long_queue_behind() {
    let server = Server::default();
    let mut device = UsbAudio::new("s", Arc::new(server.clone()));
    ask(&mut device, CONFIGURE);
    wait(&mut device, PLAY);
    // The queue in frames, and whether it gets the next packet. Its limit
    // is 512 frames, and a packet has 48: the queue never passes 1024.
    for (frames, takes) in [
        (976, true),
        (977, false),
        (976, false),
        (385, false),
        (384, true),
        (976, true),
    ] {
        let mut state = server.0.lock().unwrap();
        state.queued = frames * 4;
        let before = state.periods;
        drop(state);
        assert_eq!(device.transfer(1, &[1; 192], 192), UsbTransfer::Out(192));
        let after = server.0.lock().unwrap().periods;
        assert_eq!(after - before, usize::from(takes), "{frames}");
    }
}

/// A controller with the sound device in root port 6, its stream on. The
/// endpoint of the sound (context 2) has an interval of 8 microframes.
fn playing(server: &Server) -> Driver {
    let mut d = Driver::new();
    d.hc.attach(6, Box::new(UsbAudio::new("s", Arc::new(server.clone()))))
        .unwrap();
    d.start();
    d.write(0x490, 0x210);
    assert_eq!(d.event(34).parameter, 6 << 24);
    d.slot = d.command(9, 0, 0).control >> 24;
    d.mem64(0x4000 + u64::from(d.slot) * 8, 0x5000);
    d.mem32(0x6004, 3);
    d.mem32(0x6020, (3 << 20) | (1 << 27));
    d.mem32(0x6024, 6 << 16);
    d.mem32(0x6044, (4 << 3) | (64 << 16));
    d.mem64(0x6048, 0x7001);
    assert_eq!(d.command(11, 0x6000, d.slot << 24).status >> 24, 1);
    d.control(CONFIGURE, 0);
    d.mem32(0x6000, 0);
    d.mem32(0x6004, 1 | 1 << 2);
    d.mem32(0x6020, (3 << 20) | (3 << 27));
    d.mem32(0x6060, 3 << 16);
    d.mem32(0x6064, (1 << 3) | (196 << 16));
    d.mem64(0x6068, OUT_RING | 1);
    assert_eq!(d.command(12, 0x6000, d.slot << 24).status >> 24, 1);
    assert_eq!(d.control(PLAY, 0)[0].status >> 24, 1);
    d
}

fn ring(d: &mut Driver, endpoint: u32) {
    d.write(0x2000 + u64::from(d.slot) * 4, endpoint);
}

/// The frame count of the MFINDEX register.
fn frame(d: &mut Driver) -> u32 {
    d.read(0x1000) >> 3
}

/// `count` packets of 192 bytes, each of its own value.
fn packets(d: &mut Driver, count: u64, flags: u32) {
    for n in 0..count {
        let data = [n as u8 + 1; 192];
        d.mem
            .write_slice(&data, GuestAddress(SOUND + n * 192))
            .unwrap();
        d.trb(OUT_RING + n * 16, SOUND + n * 192, 192, ISOCH | IOC | flags);
    }
    ring(d, 2);
}

fn played(server: &Server) -> Vec<u8> {
    let state = server.0.lock().unwrap();
    state.pcm.chunks(192).map(|p| p[0]).collect()
}

#[test]
fn packets_play_one_in_each_frame_and_a_dry_ring_is_reported() {
    let server = Server::default();
    let mut d = playing(&server);
    let began = Instant::now();
    packets(&mut d, 8, SIA);
    assert!(played(&server).is_empty(), "the first waits for its frame");
    for n in 0..8 {
        let event = d.event(32);
        assert_eq!(
            (event.status, event.parameter),
            (1 << 24, OUT_RING + n * 16)
        );
    }
    assert!(began.elapsed() >= Duration::from_millis(7));
    assert_eq!(played(&server), [1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(server.0.lock().unwrap().periods, 8, "one write for each");
    let event = d.event(32);
    assert_eq!(event.status >> 24, 14, "Ring Underrun");
    assert_eq!((event.control >> 16) & 31, 2);
    // A doorbell starts the endpoint again.
    d.trb(OUT_RING + 8 * 16, SOUND, 192, ISOCH | IOC | SIA);
    ring(&mut d, 2);
    assert_eq!(d.event(32).status, 1 << 24);
}

#[test]
fn a_late_poll_loses_no_packet_that_was_queued_in_time() {
    let server = Server::default();
    let mut d = playing(&server);
    packets(&mut d, 8, SIA);
    std::thread::sleep(Duration::from_millis(12));
    d.hc.poll();
    assert_eq!(played(&server), [1, 2, 3, 4, 5, 6, 7, 8]);
}

/// Card #3430: a machine that polls when the controller says so serves each
/// packet in the microframe of its time. The times are those of the frame
/// clock, one millisecond apart, also after a poll that came late.
#[test]
fn the_controller_names_the_time_of_the_next_packet() {
    let server = Server::default();
    let mut d = playing(&server);
    assert_eq!(d.hc.iso_due(), None, "no packet waits");
    // The host can take the thread away between any two lines, so the first
    // time is compared with the times before and after the doorbell.
    let before = Instant::now();
    packets(&mut d, 20, SIA);
    let first = d.hc.iso_due().expect("the first packet waits");
    assert!(first > before, "not before the doorbell");
    assert!(
        first <= Instant::now() + Duration::from_millis(1),
        "at the next frame"
    );
    for n in 0..20 {
        let due = d.hc.iso_due().unwrap();
        assert_eq!(due - first, Duration::from_millis(n));
        if let Some(early) =
            (due - Duration::from_micros(300)).checked_duration_since(Instant::now())
        {
            std::thread::sleep(early);
            d.hc.poll();
            // A loaded host can take the thread away here.
            if Instant::now() < due {
                assert_eq!(played(&server).len() as u64, n, "before its time");
            }
        }
        while Instant::now() < due {
            std::hint::spin_loop();
        }
        if n == 7 {
            std::thread::sleep(Duration::from_micros(700));
        }
        d.hc.poll();
        assert!(played(&server).len() as u64 > n, "at its time");
        if played(&server).len() as u64 > n + 1 {
            // The host was away for a whole packet: nothing more to compare.
            return;
        }
    }
    // The time at which the ring runs dry, and then none. A last poll that
    // came after that time has seen the dry ring already.
    let dry = first + Duration::from_millis(20);
    match d.hc.iso_due() {
        Some(due) => assert_eq!(due, dry),
        None => assert!(Instant::now() >= dry, "dry before its time"),
    }
    std::thread::sleep(dry.saturating_duration_since(Instant::now()));
    d.hc.poll();
    assert_eq!(d.hc.iso_due(), None);
}

#[test]
fn a_packet_that_names_its_frame_waits_for_it_and_a_late_one_is_missed() {
    let server = Server::default();
    let mut d = playing(&server);
    let now = frame(&mut d);
    let named = |frame: u32| ISOCH | IOC | ((frame & 0x7ff) << 20);
    d.mem.write_slice(&[9; 192], GuestAddress(SOUND)).unwrap();
    d.trb(OUT_RING, SOUND, 192, named(now.wrapping_sub(5)));
    d.trb(OUT_RING + 16, SOUND, 192, named(now + 100));
    d.trb(OUT_RING + 32, SOUND, 192, named(now + 101));
    ring(&mut d, 2);
    let event = d.event(32);
    assert_eq!((event.status >> 24, event.parameter), (23, OUT_RING));
    assert!(played(&server).is_empty());
    assert_eq!(d.event(32).status, 1 << 24);
    assert!((frame(&mut d).wrapping_sub(now) & 0x7ff) >= 100);
    assert_eq!(d.event(32).status, 1 << 24);
    assert_eq!(played(&server), [9, 9]);
}

/// MFINDEX has 14 bits. A guest that enables the event of its wrap gets one
/// for each, and the packets go on over it.
#[test]
fn the_wrap_of_the_frame_index_is_an_event_for_a_guest_that_asks() {
    let server = Server::default();
    let mut d = playing(&server);
    d.hc.pass_microframes(1 << 14);
    d.hc.poll();
    let none = Trb::read(&d.mem, d.event).unwrap();
    assert_eq!(none.control & 1, 0, "nobody asked");
    // Run, interrupts and Enable Wrap Event.
    d.write(0x40, 5 | 1 << 10);
    let left = 0x4000 - d.read(0x1000);
    d.hc.pass_microframes(left - 400);
    packets(&mut d, 100, SIA);
    let mut wraps = 0;
    for _ in 0..101 {
        let kind = loop {
            let event = Trb::read(&d.mem, d.event).unwrap();
            if event.control & 1 != 0 {
                break event.kind();
            }
            std::thread::sleep(Duration::from_micros(200));
            d.hc.poll();
        };
        assert_eq!(d.event(kind).status, 1 << 24);
        wraps += usize::from(kind == 39);
    }
    assert_eq!(wraps, 1);
    assert_eq!(played(&server).len(), 100);
}

#[test]
fn a_packet_in_pieces_arrives_whole() {
    let server = Server::default();
    let mut d = playing(&server);
    let sound: Vec<u8> = (0..196).map(|n| n as u8).collect();
    d.mem
        .write_slice(&sound[..100], GuestAddress(SOUND))
        .unwrap();
    d.mem
        .write_slice(&sound[108..], GuestAddress(0x2_0000))
        .unwrap();
    let inline = u64::from_le_bytes(sound[100..108].try_into().unwrap());
    d.trb(OUT_RING, SOUND, 100, ISOCH | CHAIN | SIA);
    d.trb(OUT_RING + 16, inline, 8, NORMAL | CHAIN | 64);
    d.trb(OUT_RING + 32, 0x2_0000, 88, NORMAL | IOC);
    ring(&mut d, 2);
    assert_eq!(d.event(32).status, 1 << 24);
    assert_eq!(server.0.lock().unwrap().pcm, sound);
}

/// Sizes that a guest should not send: each packet ends with an answer and
/// the endpoint goes on.
#[test]
fn packets_of_a_wrong_size_do_not_stop_the_stream() {
    let server = Server::default();
    let mut d = playing(&server);
    for (n, length) in [200u32, 65_536, 0, 6, 192].into_iter().enumerate() {
        d.trb(OUT_RING + n as u64 * 16, SOUND, length, ISOCH | IOC | SIA);
    }
    ring(&mut d, 2);
    let codes: Vec<_> = (0..5).map(|_| d.event(32).status >> 24).collect();
    assert_eq!(codes, [3, 3, 1, 1, 1]);
    // Of six bytes, one whole frame of four.
    assert_eq!(server.0.lock().unwrap().pcm.len(), 4 + 192);
}

#[test]
fn a_packet_outside_the_memory_halts_the_controller_and_plays_nothing() {
    let server = Server::default();
    let mut d = playing(&server);
    for address in [0x4000_0000, u64::MAX - 16] {
        d.trb(OUT_RING, address, 192, ISOCH | IOC | SIA);
        ring(&mut d, 2);
        std::thread::sleep(Duration::from_millis(3));
        d.hc.poll();
        assert_ne!(d.read(0x44) & 0x1000, 0, "HCE");
        assert!(played(&server).is_empty());
        d = playing(&server);
    }
}

#[test]
fn a_stream_that_the_guest_stops_in_the_middle_plays_no_more() {
    let server = Server::default();
    let mut d = playing(&server);
    packets(&mut d, 200, SIA);
    for _ in 0..3 {
        assert_eq!(d.event(32).status, 1 << 24);
    }
    // Stop Endpoint, 10 ms after the last poll. The packets of these 10 ms
    // come first.
    let before = played(&server).len();
    std::thread::sleep(Duration::from_millis(10));
    d.trb(d.command, 0, 0, (15 << 10) | (2 << 16) | (d.slot << 24));
    d.command += 16;
    d.write(0x2000, 0);
    let mut events = Vec::new();
    loop {
        let event = Trb::read(&d.mem, d.event).unwrap();
        if event.kind() == 33 {
            assert_eq!(d.event(33).status >> 24, 1);
            break;
        }
        events.push(d.event(32).status >> 24);
    }
    assert_eq!(events.pop(), Some(26), "Stopped");
    let count = played(&server).len();
    assert!(count >= before + 9, "{before} {count}");
    std::thread::sleep(Duration::from_millis(5));
    d.hc.poll();
    assert_eq!(played(&server).len(), count);
    // The alternate setting without a stream, and a doorbell all the same.
    d.control(STOP, 0);
    ring(&mut d, 2);
    assert_eq!(d.event(32).status >> 24, 6, "a packet for no stream");
    assert_eq!(played(&server).len(), count);
}

#[test]
fn a_snapshot_in_a_stream_goes_on_in_another_controller() {
    let server = Server::default();
    let mut d = playing(&server);
    packets(&mut d, 200, SIA);
    for _ in 0..3 {
        d.event(32);
    }
    let state = d.hc.save_state().unwrap();
    let count = played(&server).len();
    let other = Server::default();
    let mut hc = XhciController::new("xhci0", d.mem.clone(), d.irq.clone(), None);
    hc.attach(6, Box::new(UsbAudio::new("s", Arc::new(other.clone()))))
        .unwrap();
    hc.restore_state(&state).unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    while played(&other).last() != Some(&200) {
        assert!(Instant::now() < end, "the stream did not go on");
        std::thread::sleep(Duration::from_millis(1));
        hc.poll();
    }
    // The packets before the sound server answered are lost, no other.
    let rest = played(&other);
    assert!(rest[0] as usize > count);
    assert!(rest.windows(2).all(|w| w[1] == w[0] + 1));
    let mut index = [0; 4];
    hc.read(0x1000, &mut index);

    // A state with a time that no stream can have, or none of ours.
    let mut device = UsbAudio::new("s", Arc::new(other));
    let good = device.save_state().unwrap();
    device.restore_state(&good).unwrap();
    for (at, value) in [(0, 0), (8, 2), (16, 1), (16, 2)] {
        let mut bad = good.clone();
        bad[at] = value;
        assert!(device.restore_state(&bad).is_err(), "{at} {value}");
    }
    assert!(device.restore_state(&good[..20]).is_err());
}

/// Card #3430, G1902: a player of macOS once waited for ever. A guest that
/// lets its rings run dry, queues late, and stops in the middle still hears
/// of each packet that it did not take back itself.
#[test]
fn a_stream_that_starves_and_stops_at_any_time_reports_each_packet() {
    let mut seed = 0x3430_u64;
    let mut random = move |below: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % below
    };
    for _ in 0..12 {
        let server = Server::default();
        let mut d = playing(&server);
        // The TDs queued so far, and those of them with no event yet.
        let (mut queued, mut waiting) = (0, Vec::new());
        for _ in 0..16 {
            for _ in 0..random(6) {
                let at = OUT_RING + queued * 16;
                d.trb(at, SOUND, 192, ISOCH | IOC | SIA);
                waiting.push(at);
                queued += 1;
            }
            ring(&mut d, 2);
            std::thread::sleep(Duration::from_micros(random(5000)));
            d.hc.poll();
            if random(3) != 0 {
                continue;
            }
            // Stop Endpoint and Set TR Dequeue Pointer.
            for (kind, parameter) in [(15, 0), (16, (OUT_RING + queued * 16) | 1)] {
                d.trb(
                    d.command,
                    parameter,
                    0,
                    (kind << 10) | (d.slot << 24) | (2 << 16),
                );
                d.command += 16;
                d.write(0x2000, 0);
            }
            let mut answers = 0;
            while answers < 2 {
                let event = Trb::read(&d.mem, d.event).unwrap();
                d.event(event.kind());
                if event.kind() == 33 {
                    assert_eq!(event.status >> 24, 1);
                    answers += 1;
                }
            }
            waiting.clear();
        }
        let end = Instant::now() + Duration::from_secs(1);
        while !waiting.is_empty() {
            assert!(Instant::now() < end, "no event for {waiting:x?}");
            d.hc.poll();
            while Trb::read(&d.mem, d.event).unwrap().control & 1 == 1 {
                let event = d.event(32);
                waiting.retain(|at| *at != event.parameter);
            }
            std::thread::sleep(Duration::from_micros(200));
        }
    }
}
