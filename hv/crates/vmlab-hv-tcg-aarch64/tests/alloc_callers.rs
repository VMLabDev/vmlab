//! Temporary diagnostic (card #1282): who makes the heap calls of a
//! translation, of linking and of unlinking.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use vmlab_hv_tcg::{FlatMemory, Memory};
use vmlab_hv_tcg_aarch64::{Cpu, State, Stop};

struct Counting;

thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    static IN: Cell<bool> = const { Cell::new(false) };
    static SEEN: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn record(kind: &str) {
    if !ON.with(Cell::get) || IN.with(Cell::get) {
        return;
    }
    IN.with(|on| on.set(true));
    record_inner(kind);
    IN.with(|on| on.set(false));
}

fn record_inner(kind: &str) {
    let trace = std::backtrace::Backtrace::force_capture().to_string();
    let mut frames = Vec::new();
    for line in trace.lines() {
        let line = line.trim();
        let Some((_, name)) = line.split_once(": ") else {
            continue;
        };
        if !line.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            continue;
        }
        if name.contains("alloc_callers::") && !name.contains("second_run") {
            continue;
        }
        if name.starts_with("alloc::")
            || name.starts_with("core::")
            || name.starts_with("std::")
            || name.starts_with("hashbrown::")
            || name.starts_with("<alloc::")
            || name.starts_with("<core::")
            || name.starts_with("__rust")
            || name.starts_with("<hashbrown::")
        {
            continue;
        }
        frames.push(name.to_string());
        if frames.len() == 3 {
            break;
        }
    }
    let entry = format!("{kind} {}", frames.join(" <- "));
    SEEN.with(|seen| seen.borrow_mut().push(entry));
}

// SAFETY: every call goes to the system allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        record("alloc");
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        record("zeroed");
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        record("realloc");
        unsafe { System.realloc(ptr, layout, new_size) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        record("free");
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const BASE: u64 = 0x4000_0000;
const COPY: u64 = 0x8000;
const DATA: u64 = 0x1_0000;
const HVC: u32 = 0xd400_0002;
const PIECE: [u32; 12] = [
    0x9100_0442,
    0xf940_0423,
    0x8b02_0063,
    0xf900_0423,
    0xf100_1464,
    0x9a83_b045,
    0xa941_1c26,
    0xa902_1c26,
    0xeb06_00bf,
    0x5400_0041,
    0x9100_0508,
    0x1400_0001,
];
const PIECES: usize = 300;

fn report(title: &str, blocks: u64) {
    let seen = SEEN.with(|seen| std::mem::take(&mut *seen.borrow_mut()));
    let mut counts: HashMap<String, u64> = HashMap::new();
    for entry in seen {
        *counts.entry(entry).or_default() += 1;
    }
    let mut counts: Vec<_> = counts.into_iter().collect();
    counts.sort_by(|a, b| b.1.cmp(&a.1));
    eprintln!("== {title}: {blocks} blocks");
    for (entry, count) in counts.iter().take(40) {
        eprintln!("{count:8} {entry}");
    }
}

fn second_run(chaining: bool) {
    let mut program = Vec::new();
    for _ in 0..PIECES {
        program.extend_from_slice(&PIECE);
    }
    program.push(HVC);
    let code: Vec<u8> = program.iter().flat_map(|word| word.to_le_bytes()).collect();
    let mut data = vec![0u8; DATA as usize + 0x1000];
    data[..code.len()].copy_from_slice(&code);
    data[COPY as usize..COPY as usize + code.len()].copy_from_slice(&code);
    let mut cpu = Cpu::new(FlatMemory::new(BASE, data), State::reset(BASE));
    cpu.set_jit(true).expect("a code region");
    cpu.set_chaining(chaining).expect("a code region");
    cpu.set_superblocks(false);
    cpu.state.set_x(1, BASE + DATA);
    assert!(matches!(cpu.run(1_000_000), Stop::Hypercall { .. }));
    let translations = cpu.translations;
    cpu.state.set_pc(BASE + COPY);
    ON.with(|on| on.set(true));
    let stop = cpu.run(1_000_000);
    ON.with(|on| on.set(false));
    assert!(matches!(stop, Stop::Hypercall { .. }), "{stop:?}");
    report(
        &format!("translation, chaining {chaining}"),
        cpu.translations - translations,
    );
    if chaining {
        // An epoch: every link goes, and the run links again.
        for round in 0..3 {
            cpu.memory.write(BASE + DATA + 0x800, &[1]).unwrap();
            cpu.state.set_pc(BASE);
            let translations = cpu.translations;
            ON.with(|on| on.set(true));
            let stop = cpu.run(1_000_000);
            ON.with(|on| on.set(false));
            assert!(matches!(stop, Stop::Hypercall { .. }), "{stop:?}");
            report(
                &format!("unlink_all and relink, round {round}, links {}", cpu.jit_links()),
                cpu.translations - translations,
            );
        }
    }
}

#[test]
fn heap_calls_by_caller() {
    std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(|| {
            second_run(false);
            second_run(true);
        })
        .unwrap()
        .join()
        .unwrap();
}
