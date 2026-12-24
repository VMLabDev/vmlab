//! Patches of jumps in code that other threads run: whether each runner
//! goes the old way or the new way and never a third one, and what a patch
//! costs the runners.
//!
//! The code is a ring of `BLOCKS` blocks in a memfd that is mapped twice, as
//! the code region of `vmlab-hv` is. Each block counts itself, does a few
//! additions and ends in a jump to the next one. The patcher points the jump
//! of a random block at a stub far away, which counts itself and goes to the
//! same next block, and later back. So a runner counts each block once a
//! turn, whichever way it goes.
//!
//! `form=aligned`: the four bytes of the displacement are at a multiple of 4.
//! `form=crossing`: they cross a line of the host's cache. `form=cell`: no
//! code is patched. The jump goes through a cell of data.
//!
//! Source: the Intel 64 and IA-32 Architectures Software Developer's Manual,
//! volume 2, for the encodings.

use crate::{Random, argument, number, tsc, tsc_per_us};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*};

const BLOCKS: usize = 1024;
const STRIDE: usize = 128;
/// Far enough that every byte of the two displacements differs.
const STUBS: usize = 0x0135_4000;
const CELLS: usize = 0x0200_0000;
const SIZE: usize = 0x0220_0000;

struct Code {
    write: *mut u8,
    exec: *mut u8,
}
// SAFETY: the patcher writes with one store of four or eight bytes. Whether
// that is enough for the runners is what the test asks.
unsafe impl Sync for Code {}

impl Code {
    fn new() -> Self {
        // SAFETY: new mappings of a new file.
        unsafe {
            let fd = libc::memfd_create(c"sharedcache".as_ptr(), 0);
            assert!(fd >= 0 && libc::ftruncate(fd, SIZE as i64) == 0);
            let view = |rights| {
                let null = std::ptr::null_mut();
                let at = libc::mmap(null, SIZE, rights, libc::MAP_SHARED, fd, 0);
                assert_ne!(at, libc::MAP_FAILED);
                at.cast::<u8>()
            };
            Self {
                write: view(libc::PROT_READ | libc::PROT_WRITE),
                exec: view(libc::PROT_READ | libc::PROT_EXEC),
            }
        }
    }
    fn entry(&self) -> *mut u8 {
        self.exec
    }
    fn put(&self, at: usize, bytes: &[u8]) {
        assert!(at + bytes.len() <= SIZE);
        // SAFETY: inside the mapping, before a runner starts.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), self.write.add(at), bytes.len()) }
    }
}

fn displacement(from: usize, to: usize) -> [u8; 4] {
    (to as i64 - from as i64 - 4).to_le_bytes()[..4].try_into().unwrap()
}

/// `add qword [rdi + 8 * counter], 1`
fn count(counter: usize) -> [u8; 8] {
    let at = (8 * counter as u32).to_le_bytes();
    [0x48, 0x83, 0x87, at[0], at[1], at[2], at[3], 1]
}

/// Where the displacement of the jump of a block is, from its start.
fn place(form: &str) -> usize {
    match form {
        "aligned" | "cell" => 60,
        "crossing" => 62,
        other => panic!("form={other}"),
    }
}

fn build(code: &Code, form: &str) {
    let tail = BLOCKS * STRIDE;
    let at = place(form);
    for i in 0..BLOCKS {
        let (start, next) = (i * STRIDE, (i + 1) * STRIDE);
        code.put(start, &[0x90; STRIDE]);
        code.put(start, &count(i));
        for n in 0..7 {
            // add rax, imm32
            code.put(start + 8 + 6 * n, &[0x48, 0x05, n as u8, 1, 2, 3]);
        }
        if form == "cell" {
            // jmp [rip + displacement]
            code.put(start + at - 2, &[0xff, 0x25]);
            code.put(start + at, &displacement(start + at, CELLS + 8 * i));
            let address = code.exec as u64 + next as u64;
            code.put(CELLS + 8 * i, &address.to_le_bytes());
        } else {
            code.put(start + at - 1, &[0xe9]);
            code.put(start + at, &displacement(start + at, next));
        }
        let stub = STUBS + 64 * i;
        code.put(stub, &count(BLOCKS + i));
        code.put(stub + 8, &[0xe9]);
        code.put(stub + 9, &displacement(stub + 9, next));
    }
    // dec rsi; jnz the first block; ret
    code.put(tail, &[0x48, 0xff, 0xce, 0x0f, 0x85]);
    code.put(tail + 5, &displacement(tail + 5, 0));
    code.put(tail + 9, &[0xc3]);
}

fn measure(form: &str, rate: f64, seconds: f64, runners: usize) {
    let code = Code::new();
    build(&code, form);
    // Half of the jumps go the new way from the start, so that a run without
    // patches takes the same ways as one with many.
    let mut random = Random(5);
    let mut away = vec![false; BLOCKS];
    for i in 0..BLOCKS {
        away[i] = random.below(2) == 0;
        if away[i] {
            let (to, at) = (STUBS + 64 * i, i * STRIDE + place(form));
            if form == "cell" {
                code.put(CELLS + 8 * i, &(code.exec as u64 + to as u64).to_le_bytes());
            } else {
                code.put(at, &displacement(at, to));
            }
        }
    }
    let per_us = tsc_per_us();
    let (stop, blocks, bad, ways) = (
        AtomicBool::new(false),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
    );
    let mut patches = 0u64;
    let began = tsc();
    std::thread::scope(|scope| {
        for _ in 0..runners {
            let code = &code;
            let (stop, blocks, bad, ways) = (&stop, &blocks, &bad, &ways);
            scope.spawn(move || {
                let mut counters = vec![0u64; 2 * BLOCKS];
                let mut turns = 0u64;
                // SAFETY: the code of `build` is a function of the System V
                // ABI that writes the counters and RAX, RSI and the flags.
                let run: extern "sysv64" fn(*mut u64, u64) =
                    unsafe { std::mem::transmute(code.entry()) };
                while !stop.load(Relaxed) {
                    run(counters.as_mut_ptr(), 100);
                    turns += 100;
                }
                blocks.fetch_add(turns * BLOCKS as u64, Relaxed);
                bad.fetch_add(counters[..BLOCKS].iter().filter(|c| **c != turns).count() as u64, Relaxed);
                ways.fetch_add(counters[BLOCKS..].iter().sum(), Relaxed);
            });
        }
        let step = if rate > 0.0 { (1e6 * per_us / rate) as u64 } else { u64::MAX / 4 };
        let end = began + (seconds * 1e6 * per_us) as u64;
        let mut due = began + step;
        while tsc() < end {
            if tsc() < due {
                std::hint::spin_loop();
                continue;
            }
            due += step;
            let i = random.below(BLOCKS);
            away[i] = !away[i];
            let to = if away[i] { STUBS + 64 * i } else { (i + 1) * STRIDE };
            let at = i * STRIDE + place(form);
            // SAFETY: inside the mapping. The store is one `mov`, also where
            // it crosses a line, which is the case that `crossing` asks about.
            unsafe {
                if form == "cell" {
                    AtomicU64::from_ptr(code.write.add(CELLS + 8 * i).cast())
                        .store(code.exec as u64 + to as u64, Release);
                } else if form == "aligned" {
                    AtomicU32::from_ptr(code.write.add(at).cast())
                        .store(u32::from_le_bytes(displacement(at, to)), Release);
                } else {
                    let bytes = u32::from_le_bytes(displacement(at, to));
                    core::arch::asm!("mov dword ptr [{}], {:e}", in(reg) code.write.add(at), in(reg) bytes);
                }
            }
            patches += 1;
        }
        stop.store(true, Relaxed);
    });
    let (blocks, time) = (blocks.into_inner() as f64, (tsc() - began) as f64);
    println!(
        "patch {form} runners={runners}: {:.0} patches/s, {:.3} ns a block, {:.2} G blocks, {:.2} M the new way, blocks counted wrong {}",
        patches as f64 / (time / per_us / 1e6),
        time / per_us * 1e3 * runners as f64 / blocks,
        blocks / 1e9,
        ways.into_inner() as f64 / 1e6,
        bad.into_inner()
    );
}

pub fn run() {
    let seconds = number("seconds", 5.0);
    let runners = number("runners", 7.0) as usize;
    for form in argument("form", "aligned,cell,crossing").split(',') {
        for rate in argument("rate", "0,20000,200000,1000000").split(',') {
            let rate: f64 = rate.parse().expect("a rate");
            // A process of its own: a runner that takes a third way crashes.
            // SAFETY: this process has one thread.
            unsafe {
                let child = libc::fork();
                if child == 0 {
                    measure(form, rate, seconds, runners);
                    libc::exit(0);
                }
                let mut status = 0;
                libc::waitpid(child, &mut status, 0);
                if libc::WIFSIGNALED(status) {
                    println!("patch {form} {rate}/s: a runner died of signal {}", libc::WTERMSIG(status));
                }
            }
        }
    }
}
