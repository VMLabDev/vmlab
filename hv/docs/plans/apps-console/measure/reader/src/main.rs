//! The host reader of the apps-console capture spike (AC2, P0 proof 3).
//!
//! `reader --pid PID [--seconds S] [--poll-us U] [--out FILE]` maps the window
//! region of the vmlab-hv process PID (its memfd `vmlab-vdisplay`, through
//! /proc), keeps the host clock in the spike's measure page, and reads slot 0
//! the way the AC1 reader does: the sequence, the fields, the checks of L5,
//! the copy of the front buffer into a buffer of its own (W6), the sequence
//! again, three tries (L4). It prints a JSON summary.
//!
//! It polls the sequence every U microseconds (200) because the doorbell's
//! eventfd belongs to vmlab-hv. The poll adds at most U to each latency.

#[path = "../../layout.rs"]
mod layout;

use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::ptr::{read_volatile, write_volatile};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering, fence};
use std::time::Duration;

use layout::*;

fn now_ns() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: a valid out pointer.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

#[derive(Clone, Copy)]
struct Region {
    base: *mut u8,
    size: u64,
}
// SAFETY: the mapping is shared memory, read and written with volatile access only.
unsafe impl Send for Region {}
unsafe impl Sync for Region {}

impl Region {
    fn map(file: &File, size: u64) -> Self {
        // SAFETY: a shared mapping of the whole file; checked for MAP_FAILED.
        let base = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                size as usize,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                file.as_raw_fd(),
                0,
            )
        };
        assert!(
            base != libc::MAP_FAILED,
            "mmap: {}",
            std::io::Error::last_os_error()
        );
        Self {
            base: base as *mut u8,
            size,
        }
    }
    fn r32(&self, o: u64) -> u32 {
        assert!(o + 4 <= self.size);
        // SAFETY: checked above.
        unsafe { read_volatile(self.base.add(o as usize) as *const u32) }
    }
    fn r64(&self, o: u64) -> u64 {
        assert!(o + 8 <= self.size);
        // SAFETY: checked above.
        unsafe { read_volatile(self.base.add(o as usize) as *const u64) }
    }
    fn w32(&self, o: u64, v: u32) {
        assert!(o + 4 <= self.size);
        // SAFETY: checked above.
        unsafe { write_volatile(self.base.add(o as usize) as *mut u32, v) }
    }
    fn w64(&self, o: u64, v: u64) {
        assert!(o + 8 <= self.size);
        // SAFETY: checked above.
        unsafe { write_volatile(self.base.add(o as usize) as *mut u64, v) }
    }
}

#[derive(Default)]
struct Samples(Vec<f64>);

impl Samples {
    fn push(&mut self, v: f64) {
        self.0.push(v);
    }
    fn json(&self) -> String {
        if self.0.is_empty() {
            return "{\"n\":0}".into();
        }
        let mut s = self.0.clone();
        s.sort_by(|a, b| a.total_cmp(b));
        let n = s.len();
        let at = |q: f64| s[((n as f64 - 1.0) * q).round() as usize];
        let mean = s.iter().sum::<f64>() / n as f64;
        format!(
            "{{\"n\":{n},\"mean\":{mean:.3},\"p50\":{:.3},\"p95\":{:.3},\"max\":{:.3}}}",
            at(0.5),
            at(0.95),
            s[n - 1]
        )
    }
}

/// What a read of slot 0 found.
enum Read {
    Nothing,
    Refused(&'static str),
    Torn,
    Frame {
        seq: u32,
        retries: u32,
        full_us: f64,
        damage_us: f64,
    },
}

struct Fields {
    front: u32,
    width: u32,
    height: u32,
    stride: u32,
    format: u32,
    damage: [u32; 4],
    buffers: [u64; 3],
    lengths: [u64; 3],
}

/// The checks of L5, before any pixel is read.
fn check(region: &Region, f: &Fields) -> Result<u64, &'static str> {
    let heap = region.r64(H_HEAP);
    let heap_end = heap + region.r64(H_HEAP_SIZE);
    let count = if f.buffers[2] != 0 { 3 } else { 2 };
    if f.front >= count {
        return Err("front buffer");
    }
    if f.width == 0
        || f.height == 0
        || f.width > region.r32(H_MAX_WIDTH)
        || f.height > region.r32(H_MAX_HEIGHT)
    {
        return Err("size");
    }
    if f.stride < f.width * 4 || f.stride % 4 != 0 {
        return Err("stride");
    }
    if f.format != XRGB8888 {
        return Err("format");
    }
    for i in 0..count as usize {
        let (o, l) = (f.buffers[i], f.lengths[i]);
        if o % PAGE != 0 || o < heap || o.checked_add(l).is_none_or(|e| e > heap_end) {
            return Err("extent");
        }
        if f.stride as u64 * f.height as u64 > l {
            return Err("extent length");
        }
    }
    let [x, y, w, h] = f.damage;
    if x as u64 + w as u64 > f.width as u64 || y as u64 + h as u64 > f.height as u64 {
        return Err("damage");
    }
    Ok(f.buffers[f.front as usize])
}

fn read_slot(region: &Region, last: u32, out: &mut [u8]) -> Read {
    let table = region.r64(H_TABLE);
    let s = |o| region.r32(table + o);
    let mut retries = 0;
    for _ in 0..3 {
        let seq = s(S_SEQ);
        if seq == 0 || seq == last || s(S_STATE) != 1 {
            return Read::Nothing;
        }
        let buf2 = region.r64(table + S_SPIKE_BUF2);
        let f = Fields {
            front: s(S_FRONT),
            width: s(S_WIDTH),
            height: s(S_HEIGHT),
            stride: s(S_STRIDE),
            format: s(S_FORMAT),
            damage: [0, 4, 8, 12].map(|o| s(S_DAMAGE + o)),
            buffers: [region.r64(table + S_BUF0), region.r64(table + S_BUF1), buf2],
            lengths: [
                region.r64(table + S_BUF0 + 8),
                region.r64(table + S_BUF1 + 8),
                if buf2 != 0 {
                    region.r64(table + S_BUF0 + 8)
                } else {
                    0
                },
            ],
        };
        fence(Ordering::Acquire);
        if seq != s(S_SEQ) {
            retries += 1;
            continue;
        }
        let offset = match check(region, &f) {
            Ok(o) => o,
            Err(why) => return Read::Refused(why),
        };
        let length = (f.stride as u64 * f.height as u64) as usize;
        let t0 = now_ns();
        // SAFETY: the extent was checked against the heap, which is inside the region.
        unsafe {
            std::ptr::copy_nonoverlapping(
                region.base.add(offset as usize),
                out.as_mut_ptr(),
                length,
            )
        };
        let t1 = now_ns();
        let [_, y, _, h] = f.damage;
        let (y, h) = if h == 0 { (0, f.height) } else { (y, h) };
        let start = y as usize * f.stride as usize;
        let len = h as usize * f.stride as usize;
        // SAFETY: the damage was checked against the frame.
        unsafe {
            std::ptr::copy_nonoverlapping(
                region.base.add(offset as usize + start),
                out.as_mut_ptr().add(length + start % 4096),
                len,
            )
        };
        let t2 = now_ns();
        fence(Ordering::Acquire);
        if seq != s(S_SEQ) {
            retries += 1;
            continue;
        }
        return Read::Frame {
            seq,
            retries,
            full_us: (t1 - t0) as f64 / 1000.0,
            damage_us: (t2 - t1) as f64 / 1000.0,
        };
    }
    Read::Torn
}

fn find_memfd(pid: &str) -> Result<String, String> {
    let dir = format!("/proc/{pid}/fd");
    for entry in std::fs::read_dir(&dir).map_err(|e| format!("{dir}: {e}"))? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if let Ok(target) = std::fs::read_link(&path)
            && target.to_string_lossy().contains("memfd:vmlab-vdisplay")
        {
            return Ok(path.to_string_lossy().into_owned());
        }
    }
    Err(format!("no memfd vmlab-vdisplay among {dir}"))
}

fn arg<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let path = match (arg(&args, "--region"), arg(&args, "--pid")) {
        (Some(p), _) => p.to_string(),
        (None, Some(pid)) => find_memfd(pid).unwrap_or_else(|e| {
            eprintln!("reader: {e}");
            std::process::exit(1)
        }),
        _ => {
            eprintln!(
                "usage: reader --pid PID | --region PATH [--seconds S] [--poll-us U] [--out FILE]"
            );
            std::process::exit(2)
        }
    };
    let seconds: u64 = arg(&args, "--seconds").map_or(30, |v| v.parse().expect("--seconds"));
    let poll_us: u64 = arg(&args, "--poll-us").map_or(200, |v| v.parse().expect("--poll-us"));
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .unwrap_or_else(|e| {
            eprintln!("reader: {path}: {e}");
            std::process::exit(1)
        });
    let size = file.metadata().expect("metadata").len();
    let region = Region::map(&file, size);

    // The host clock for the guest, as fresh as a 20 us sleep allows.
    let stop = Arc::new(AtomicBool::new(false));
    let clock = {
        let stop = stop.clone();
        std::thread::spawn(move || {
            // Both every time: a standalone writer clears the page when it starts.
            while !stop.load(Ordering::Relaxed) {
                region.w64(M_HOST_NOW, now_ns());
                region.w32(M_READER, READER_ALIVE);
                std::thread::sleep(Duration::from_micros(20));
            }
            region.w32(M_READER, 0);
        })
    };

    // The display server's buffer: a memfd of its own, as W6 copies into.
    // SAFETY: a NUL-terminated name.
    let fd = unsafe { libc::memfd_create(c"spike-display".as_ptr(), libc::MFD_CLOEXEC) };
    assert!(fd >= 0);
    // SAFETY: memfd_create returned this descriptor.
    let out_file = unsafe { <File as std::os::fd::FromRawFd>::from_raw_fd(fd) };
    let out_len = 2 * (MAX_WIDTH as u64 * MAX_HEIGHT as u64 * 4) + 8192;
    out_file.set_len(out_len).expect("set_len");
    let out_region = Region::map(&out_file, out_len);
    // SAFETY: the mapping is out_len bytes and only this thread uses it.
    let out = unsafe { std::slice::from_raw_parts_mut(out_region.base, out_len as usize) };

    let (mut full, mut damage, mut lat_app, mut lat_wgc, mut lat_pub) = (
        Samples::default(),
        Samples::default(),
        Samples::default(),
        Samples::default(),
        Samples::default(),
    );
    let (mut frames, mut retries, mut torn, mut missed, mut no_record) =
        (0u64, 0u64, 0u64, 0u64, 0u64);
    let mut refused: Vec<&'static str> = Vec::new();
    let mut last = 0u32;
    let mut first_at = 0u64;
    let mut last_at = 0u64;
    let end = now_ns() + seconds * 1_000_000_000;
    while now_ns() < end {
        match read_slot(&region, last, out) {
            Read::Nothing => std::thread::sleep(Duration::from_micros(poll_us)),
            Read::Refused(why) => {
                refused.push(why);
                last = region.r32(region.r64(H_TABLE) + S_SEQ);
            }
            Read::Torn => torn += 1,
            Read::Frame {
                seq,
                retries: r,
                full_us,
                damage_us,
            } => {
                let done = now_ns();
                if last != 0 && seq > last + 1 {
                    missed += (seq - last - 1) as u64;
                }
                last = seq;
                frames += 1;
                retries += r as u64;
                if first_at == 0 {
                    first_at = done;
                }
                last_at = done;
                full.push(full_us);
                damage.push(damage_us);
                let e = ring_entry(seq);
                if region.r32(e + R_SEQ) == seq {
                    let ms = |t: u64| (done as f64 - t as f64) / 1e6;
                    let app = region.r64(e + R_APP_PRESENT);
                    if app != 0 {
                        lat_app.push(ms(app));
                    }
                    let wgc = region.r64(e + R_WGC_PRESENT);
                    if wgc != 0 {
                        lat_wgc.push(ms(wgc));
                    }
                    let publish = region.r64(e + R_PUBLISH);
                    if publish != 0 {
                        lat_pub.push(ms(publish));
                    }
                } else {
                    no_record += 1;
                }
            }
        }
    }
    stop.store(true, Ordering::Relaxed);
    clock.join().unwrap();
    let span = (last_at.saturating_sub(first_at)) as f64 / 1e9;
    refused.sort();
    refused.dedup();
    let summary = format!(
        "{{\"region_bytes\":{size},\"poll_us\":{poll_us},\"frames\":{frames},\"fps\":{:.2},\"missed\":{missed},\
\"retries\":{retries},\"torn\":{torn},\"no_record\":{no_record},\"refused\":{refused:?},\
\"copy_us\":{{\"full\":{},\"damage\":{}}},\"latency_ms\":{{\"app_present_to_reader\":{},\
\"wgc_present_to_reader\":{},\"publish_to_reader\":{}}}}}",
        if span > 0.0 {
            (frames.saturating_sub(1)) as f64 / span
        } else {
            0.0
        },
        full.json(),
        damage.json(),
        lat_app.json(),
        lat_wgc.json(),
        lat_pub.json(),
    );
    println!("{summary}");
    if let Some(p) = arg(&args, "--out") {
        std::fs::write(p, summary + "\n").expect("--out");
    }
}
