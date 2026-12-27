//! Clicks through a private PipeWire, without a guest (card #3523). The
//! first test proves the tool that measures the latency of a guest's sound:
//! the example `monitor_tap` and `hv/scripts/click-latency.py`. The second
//! one measures the part of the latency that is the host's: from a packet
//! at the USB sound device to its frame in PipeWire. Nothing reaches a
//! sound card.
//!
//! Ignored, because they need PipeWire and depend on the load of the host:
//! `cargo test --release -p vmlab-hv-tests --features pipewire --test
//! audio_click -- --ignored --nocapture --test-threads 1`.
//! `VMLAB_CLICK_SECONDS` (15) is how long each of them plays.

use std::fmt::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use vmlab_hv_devices::audio::pipewire::PipeWireHost;
use vmlab_hv_devices::usb::{SetupPacket, UsbAudio, UsbDevice, UsbTransfer};
use vmlab_hv_tests::process::ManagedChild;

#[path = "support/audio_pipewire.rs"]
mod audio_pipewire;
use audio_pipewire::SilentPipeWire;

const PACKET: usize = 48;
/// A click of two packets, once in so many.
const EVERY: u64 = 450;

fn seconds() -> u64 {
    std::env::var("VMLAB_CLICK_SECONDS").map_or(15, |text| text.parse().unwrap())
}

fn now_ns() -> u64 {
    // SAFETY: a timespec of zeros is valid, and the call only writes it.
    let mut now: libc::timespec = unsafe { std::mem::zeroed() };
    // SAFETY: `now` is ours for the length of the call.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) };
    now.tv_sec as u64 * 1_000_000_000 + now.tv_nsec as u64
}

/// An example of the device crate as a client of the server in `directory`.
/// Its output goes to `<name>.log` there.
fn example(name: &str, directory: &Path, args: &[&str]) -> ManagedChild {
    let built = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .args(["build", "-q", "-p", "vmlab-hv-devices"])
        .args(["--features", "pipewire", "--example", name])
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
        .status()
        .unwrap();
    assert!(built.success());
    let target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../target"),
        Into::into,
    );
    let log = std::fs::File::create(directory.join(format!("{name}.log"))).unwrap();
    let mut command = audio_pipewire::command("true", directory);
    let environment: Vec<_> = command
        .get_envs()
        .map(|(key, value)| (key.to_owned(), value.map(ToOwned::to_owned)))
        .collect();
    command = Command::new(target.join("debug/examples").join(name));
    for (key, value) in environment {
        match value {
            Some(value) => command.env(key, value),
            None => command.env_remove(key),
        };
    }
    ManagedChild::helper(command.args(args).stdout(Stdio::from(log))).unwrap()
}

/// `monitor_tap` on the null sink, listening.
fn tap(directory: &Path) -> ManagedChild {
    let time = (seconds() + 30).to_string();
    let tap = example("monitor_tap", directory, &["quality-null", &time, "1000"]);
    let deadline = Instant::now() + Duration::from_secs(10);
    while lines(directory, "monitor_tap", "TAP-READY").is_empty() {
        assert!(Instant::now() < deadline, "the tap never listened");
        std::thread::sleep(Duration::from_millis(20));
    }
    tap
}

/// What follows `word` in the lines of an example's output.
fn lines(directory: &Path, name: &str, word: &str) -> Vec<String> {
    std::fs::read_to_string(directory.join(format!("{name}.log")))
        .unwrap()
        .lines()
        .filter_map(|line| line.strip_prefix(word))
        .map(|rest| rest.trim().to_owned())
        .collect()
}

/// Least, median and largest.
fn spread(mut values: Vec<f64>) -> [f64; 3] {
    values.sort_by(f64::total_cmp);
    [values[0], values[values.len() / 2], *values.last().unwrap()]
}

/// A guest whose clock is hours away calls for each click a known time before
/// the source plays it. The tool must say that time.
#[test]
#[ignore = "needs PipeWire, WirePlumber and python3"]
fn the_click_tool_finds_a_known_delay_within_a_millisecond() {
    const KNOWN_MS: [u64; 3] = [12, 27, 43];
    let directory = tempfile::tempdir_in("/tmp").unwrap();
    let path = directory.path();
    let _server = SilentPipeWire::start(path);
    let _tap = tap(path);
    let time = seconds().to_string();
    let mut source = example("click_source", path, &["quality-null", &time]);
    assert!(source.wait().unwrap().success());
    std::thread::sleep(Duration::from_millis(100));

    let guest = |host: u64| host + 9_000_000_000_000;
    let clicks = lines(path, "click_source", "SOURCE");
    assert!(clicks.len() >= 20, "{clicks:?}");
    let mut log = String::new();
    // 0.4 ms there and 0.3 ms back.
    writeln!(log, "PING 1000000000 {} 1000700000", guest(1_000_400_000)).unwrap();
    log.push_str("SET 512\n");
    for (n, line) in clicks.iter().enumerate() {
        let at: u64 = line.split(' ').next().unwrap().parse().unwrap();
        let call = guest(at - KNOWN_MS[n % 3] * 1_000_000);
        writeln!(log, "CLICK {n} {call} {call} {call}").unwrap();
    }
    std::fs::write(path.join("guest.log"), log).unwrap();
    let tool = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/click-latency.py");
    let output = Command::new("python3")
        .arg(tool)
        .arg("report")
        .args([path.join("guest.log"), path.join("monitor_tap.log")])
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    eprintln!("{text}{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success());
    let line = text.lines().find(|l| l.contains("call to frame")).unwrap();
    let found: Vec<f64> = line.split(' ').filter_map(|w| w.parse().ok()).collect();
    for (found, known) in found.iter().zip(KNOWN_MS) {
        assert!((found - known as f64).abs() < 1.0, "{found} for {known}");
    }
}

/// Clicks in the packets of the USB sound device.
#[test]
#[ignore = "needs PipeWire and WirePlumber, and a host that is not busy"]
fn a_packet_of_the_usb_device_is_soon_in_pipewire() {
    let directory = tempfile::tempdir_in("/tmp").unwrap();
    let path = directory.path();
    let _server = SilentPipeWire::start(path);
    let _tap = tap(path);
    // SAFETY: the tests run one after the other, and no thread of this one
    // runs yet that reads the environment.
    unsafe {
        std::env::set_var("XDG_RUNTIME_DIR", path);
        std::env::set_var("PIPEWIRE_RUNTIME_DIR", path);
        std::env::set_var("PIPEWIRE_REMOTE", "pipewire-0");
    }
    let host = PipeWireHost::new("vmlab.test.click", "clicks").unwrap();
    let mut device = UsbAudio::new("s", std::sync::Arc::new(host));
    device.control(SetupPacket::from_bytes([0, 9, 1, 0, 0, 0, 0, 0]), &[]);
    let start = SetupPacket::from_bytes([1, 11, 1, 0, 1, 0, 0, 0]);
    while device.control(start, &[]) == UsbTransfer::Nak {
        std::thread::sleep(Duration::from_millis(1));
    }
    let began = Instant::now();
    let mut calls = Vec::new();
    for n in 0..seconds() * 1000 {
        let due = began + Duration::from_millis(n);
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
        let loud = n > 2000 && n % EVERY < 2;
        if loud && n % EVERY == 0 {
            calls.push(now_ns());
        }
        let packet = if loud {
            [0x20; PACKET * 4]
        } else {
            [0; PACKET * 4]
        };
        assert_eq!(
            device.transfer(1, &packet, packet.len()),
            UsbTransfer::Out(packet.len())
        );
    }
    std::thread::sleep(Duration::from_millis(100));
    let heard: Vec<u64> = lines(path, "monitor_tap", "CLICK")
        .iter()
        .map(|line| line.split(' ').nth(2).unwrap().parse().unwrap())
        .collect();
    assert_eq!(heard.len(), calls.len());
    let late = calls.iter().zip(&heard);
    let [least, middle, most] = spread(late.map(|(a, b)| (*b as f64 - *a as f64) / 1e6).collect());
    eprintln!(
        "a packet is in PipeWire after {least:.2} ms at least, {middle:.2} (median), {most:.2} at most"
    );
    // One callback of 256 frames and the 240 of the reserve are 10.3 ms. A
    // stream that is a cycle behind needs 15.6.
    assert!(middle < 12.0);
}
