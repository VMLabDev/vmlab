//! The guest trace on a made-up guest (card MC6b): a loop, a store of 0
//! into a cell, a load of the cell and a load through the 0 it gave, which
//! takes a data abort at address 0. The interpreter and the JIT give the
//! same trace.

use std::sync::{Arc, RwLock};

use vmlab_hv_tcg::FlatMemory;
use vmlab_hv_tcg::Memory;

use super::{Place, Region, Spec, Trace};
use crate::exec::{Cpu, Stop};
use crate::state::State;
use crate::sysreg::reg;

const BASE: u64 = 0x4000_0000;
const VECTORS: u64 = BASE + 0x1000;
const CELL: u64 = BASE + 0x2000;

const PROGRAM: [u32; 6] = [
    0xd280_0063, // movz x3, #3
    0xf100_0463, // subs x3, x3, #1
    0x54ff_ffe1, // b.ne -4
    0xf900_001f, // str xzr, [x0]
    0xf940_0001, // ldr x1, [x0]
    0xf940_0022, // ldr x2, [x1]
];
const HVC_0: u32 = 0xd400_0002;

fn regions() -> super::Regions {
    Arc::new(RwLock::new(vec![
        Region {
            name: "text".into(),
            start: BASE,
            end: BASE + 0x1000,
        },
        Region {
            name: "data".into(),
            start: CELL,
            end: CELL + 0x1000,
        },
    ]))
}

fn guest(jit: bool, spec: &str) -> Cpu<FlatMemory> {
    let mut data = vec![0u8; 0x3000];
    for (index, word) in PROGRAM.iter().enumerate() {
        data[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    data[0x1200..0x1204].copy_from_slice(&HVC_0.to_le_bytes());
    // The cell holds a pointer before the store of 0.
    data[0x2000..0x2008].copy_from_slice(&(BASE + 0x10).to_le_bytes());
    let mut cpu = Cpu::new(FlatMemory::new(BASE, data), State::reset(BASE));
    cpu.state.system.regs[reg::VBAR_EL1] = VECTORS;
    cpu.state.set_x(0, CELL);
    cpu.set_jit(jit).unwrap();
    let spec: Spec = spec.parse().unwrap();
    cpu.set_trace(Some(Trace::new(spec, regions()))).unwrap();
    cpu
}

const SPEC: &str = "blocks=8,loads=4,stores=4,class=0x25,far=0,pc=text+0x14,watch=data+0x0";

#[test]
fn a_data_abort_at_zero_writes_the_blocks_and_loads_before_it() {
    let mut reports = Vec::new();
    for jit in [false, true] {
        let mut cpu = guest(jit, SPEC);
        let stop = cpu.run(1000);
        assert!(
            matches!(stop, Stop::Hypercall { .. }),
            "jit {jit}: {stop:?}"
        );
        assert_eq!(cpu.state.system.regs[reg::FAR_EL1], 0, "jit {jit}");
        assert_eq!(cpu.state.system.regs[reg::ESR_EL1] >> 26, 0x25, "jit {jit}");
        let trace = cpu.trace().unwrap();
        // Each start of the loop's block is a block of its own; the
        // vector's block comes after the exception.
        assert_eq!(
            trace.blocks().collect::<Vec<_>>(),
            vec![BASE, BASE + 4, BASE + 4, BASE + 0xc, VECTORS + 0x200],
            "jit {jit}"
        );
        let loads: Vec<_> = trace
            .loads()
            .map(|kept| (kept.block, kept.access))
            .collect();
        assert_eq!(loads.len(), 1, "jit {jit}: {loads:?}");
        assert_eq!(loads[0].0, 4);
        assert_eq!(
            (loads[0].1.address, loads[0].1.bytes, loads[0].1.value),
            (CELL, 8, 0)
        );
        let stores: Vec<_> = trace
            .stores()
            .map(|kept| (kept.block, kept.access))
            .collect();
        assert_eq!(stores.len(), 1, "jit {jit}");
        assert_eq!((stores[0].1.address, stores[0].1.value), (CELL, 0));
        assert!(cpu.jit_enabled() == jit);
        reports.push(cpu.take_trace_reports());
    }
    let report = &reports[0];
    assert_eq!(reports[0], reports[1], "the JIT and the interpreter differ");
    assert_eq!(
        report[0],
        "watch: block #4 at text+0xc stores 8 bytes 0x0 at data+0x0"
    );
    assert_eq!(
        report[1],
        "trace 1 of 1: exception class 0x25 (ESR 0x96000010) at text+0x14 from EL1 to EL1, FAR 0x0, in block #4 at text+0xc"
    );
    assert!(report[2].starts_with("registers: x0 0x40002000 (data+0x0) x1 0x0 x2 0x0 x3 0x0"));
    let rest: Vec<&str> = report[10..].iter().map(String::as_str).collect();
    assert_eq!(
        rest,
        [
            "the last 4 blocks, oldest first",
            "block #1 at text+0x0",
            "block #2 at text+0x4",
            "block #3 at text+0x4",
            "block #4 at text+0xc",
            "the last 1 loads, oldest first",
            "load block #4 [data+0x0] 8 bytes 0x0",
            "the last 1 stores, oldest first",
            "store block #4 [data+0x0] 8 bytes 0x0",
            "end of the trace",
        ]
    );
}

#[test]
fn a_trigger_that_does_not_match_writes_nothing() {
    for spec in [
        "class=0x24",
        "far=8",
        "far_below=0",
        "pc=text+0x10",
        "pc=nowhere+0x14",
        "count=0",
    ] {
        for jit in [false, true] {
            let mut cpu = guest(jit, spec);
            assert!(matches!(cpu.run(1000), Stop::Hypercall { .. }));
            assert!(cpu.take_trace_reports().is_empty(), "{spec}, jit {jit}");
        }
    }
    // A bound of FAR above the fault's address matches (card #2723).
    let mut cpu = guest(false, "class=0x25,far_below=0x4000");
    cpu.run(1000);
    assert!(
        cpu.take_trace_reports()
            .iter()
            .any(|line| line.starts_with("trace 1 of 1: exception class 0x25")),
    );
    // Without a trigger, the first exception writes the rings.
    let mut cpu = guest(false, "");
    cpu.run(1000);
    assert_eq!(
        cpu.take_trace_reports()
            .iter()
            .filter(|line| line.starts_with("trace "))
            .count(),
        1
    );
}

#[test]
fn a_block_that_starts_at_a_place_writes_the_rings_without_an_exception() {
    let mut reports = Vec::new();
    // The place itself, and a place 4 bytes past the block's start with a
    // span that reaches it.
    for spec in ["at=text+0xc,blocks=8", "at=text+0x10,span=4,blocks=8"] {
        for jit in [false, true] {
            let mut cpu = guest(jit, spec);
            assert!(matches!(cpu.run(1000), Stop::Hypercall { .. }));
            reports.push(cpu.take_trace_reports());
        }
    }
    for report in &reports {
        assert_eq!(report, &reports[0]);
    }
    let report = &reports[0];
    assert_eq!(
        report[0],
        "trace 1 of 1: block #4 starts at text+0xc at EL1"
    );
    // The block has not run yet: the loop's blocks, no access, and no
    // lines for the data abort that follows.
    let rest: Vec<&str> = report[9..].iter().map(String::as_str).collect();
    assert_eq!(
        rest,
        [
            "the last 4 blocks, oldest first",
            "block #1 at text+0x0",
            "block #2 at text+0x4",
            "block #3 at text+0x4",
            "block #4 at text+0xc",
            "the last 0 loads, oldest first",
            "the last 0 stores, oldest first",
            "end of the trace",
        ]
    );
    // A place inside a block that no block starts at, with no span, and a
    // place in an unknown region: nothing. With a part of the exception
    // trigger beside it, the exception writes.
    for (spec, lines) in [
        ("at=text+0x10", 0),
        ("at=nowhere+0xc", 0),
        ("at=text+0x10,class=0x25", 1),
        ("at=text+0xc,class=0x25,count=2", 2),
    ] {
        for jit in [false, true] {
            let mut cpu = guest(jit, spec);
            assert!(matches!(cpu.run(1000), Stop::Hypercall { .. }));
            let heads = cpu
                .take_trace_reports()
                .iter()
                .filter(|line| line.starts_with("trace "))
                .count();
            assert_eq!(heads, lines, "{spec}, jit {jit}");
        }
    }
}

#[test]
fn a_load_of_a_place_writes_the_rings_at_the_next_block() {
    let mut reports = Vec::new();
    // The cell itself, and a byte inside the 8 that the load covers.
    for spec in ["read=data+0x0,blocks=8", "read=data+0x7,blocks=8"] {
        for jit in [false, true] {
            let mut cpu = guest(jit, spec);
            assert!(matches!(cpu.run(1000), Stop::Hypercall { .. }));
            reports.push(cpu.take_trace_reports());
        }
    }
    for report in &reports {
        assert_eq!(report, &reports[0]);
    }
    let report = &reports[0];
    assert_eq!(
        report[0],
        "trace 1 of 1: block #4 at text+0xc loads 8 bytes at data+0x0, written before block #5 at 0x40001200"
    );
    let rest: Vec<&str> = report[9..].iter().map(String::as_str).collect();
    assert_eq!(
        rest,
        [
            "the last 5 blocks, oldest first",
            "block #1 at text+0x0",
            "block #2 at text+0x4",
            "block #3 at text+0x4",
            "block #4 at text+0xc",
            "block #5 at 0x40001200",
            "the last 1 loads, oldest first",
            "load block #4 [data+0x0] 8 bytes 0x0",
            "the last 1 stores, oldest first",
            "store block #4 [data+0x0] 8 bytes 0x0",
            "end of the trace",
        ]
    );
    // A place that no load covers, and a place in an unknown region:
    // nothing, and the data abort writes nothing either, because the spec
    // has a trigger of its own and no part of the exception trigger.
    for spec in ["read=data+0x8", "read=nowhere+0x0"] {
        for jit in [false, true] {
            let mut cpu = guest(jit, spec);
            assert!(matches!(cpu.run(1000), Stop::Hypercall { .. }));
            assert!(cpu.take_trace_reports().is_empty(), "{spec}, jit {jit}");
        }
    }
}

#[test]
fn after_delays_the_rings_by_blocks() {
    let mut reports = Vec::new();
    for jit in [false, true] {
        let mut cpu = guest(jit, "at=text+0x4,after=2,blocks=8");
        assert!(matches!(cpu.run(1000), Stop::Hypercall { .. }));
        reports.push(cpu.take_trace_reports());
    }
    assert_eq!(reports[0], reports[1]);
    let report = &reports[0];
    assert_eq!(
        report[0],
        "trace 1 of 1: block #2 starts at text+0x4 at EL1, written before block #4 at text+0xc"
    );
    let rest: Vec<&str> = report[9..].iter().map(String::as_str).collect();
    assert_eq!(
        rest,
        [
            "the last 4 blocks, oldest first",
            "block #1 at text+0x0",
            "block #2 at text+0x4",
            "block #3 at text+0x4",
            "block #4 at text+0xc",
            "the last 0 loads, oldest first",
            "the last 0 stores, oldest first",
            "end of the trace",
        ]
    );
    // A delay that the run does not reach writes nothing.
    let mut cpu = guest(true, "at=text+0x4,after=100");
    assert!(matches!(cpu.run(1000), Stop::Hypercall { .. }));
    assert!(cpu.take_trace_reports().is_empty());
}

#[test]
fn the_rings_keep_the_last_of_each_kind() {
    let mut cpu = guest(true, "blocks=2,loads=0,stores=1");
    cpu.run(1000);
    let trace = cpu.trace().unwrap();
    assert_eq!(
        trace.blocks().collect::<Vec<_>>(),
        vec![BASE + 0xc, VECTORS + 0x200]
    );
    assert_eq!(trace.loads().count(), 0);
    assert_eq!(trace.stores().count(), 1);
}

#[test]
fn off_the_cpu_keeps_no_accesses_and_its_switches_come_back() {
    let mut cpu = guest(true, "");
    assert!(!cpu.chaining_enabled());
    assert!(!cpu.superblocks_enabled());
    cpu.set_trace(None).unwrap();
    assert!(cpu.trace().is_none());
    assert!(cpu.take_accesses().is_empty());
    assert!(cpu.superblocks_enabled() == crate::exec::superblocks_from_environment());
    assert!(cpu.chaining_enabled() == crate::exec::chaining_from_environment().0);
    // The guest runs to the same end without it.
    assert!(matches!(cpu.run(1000), Stop::Hypercall { .. }));
    assert_eq!(cpu.state.system.regs[reg::FAR_EL1], 0);
    assert!(cpu.take_trace_reports().is_empty());
    let _ = cpu.memory.generation();
}

#[test]
fn the_spec_parses_its_keys_and_refuses_others() {
    let spec: Spec = "blocks=16, loads=0x20,class=0x25,far=0,pc=__TEXT_EXEC+0x719f8c,count=2,watch=__DATA+0x10,watch=0x1000"
        .parse()
        .unwrap();
    assert_eq!(spec.blocks, 16);
    assert_eq!(spec.loads, 32);
    assert_eq!(spec.stores, Spec::default().stores);
    assert_eq!(spec.class, Some(0x25));
    assert_eq!(spec.far, Some(Place::At(0)));
    assert_eq!(spec.far_below, None);
    let bound: Spec = "far_below=0x4000".parse().unwrap();
    assert_eq!(bound.far_below, Some(0x4000));
    assert_eq!(spec.pc, Some(Place::In("__TEXT_EXEC".into(), 0x719f8c)));
    assert_eq!(spec.count, 2);
    assert_eq!((spec.read.clone(), spec.after), (None, 0));
    let later: Spec = "read=__TEXT+0x20,after=0x10".parse().unwrap();
    assert_eq!(later.read, Some(Place::In("__TEXT".into(), 0x20)));
    assert_eq!(later.after, 16);
    assert_eq!(
        spec.watch,
        vec![Place::In("__DATA".into(), 0x10), Place::At(0x1000)]
    );
    for bad in [
        "blocks",
        "class=0x40",
        "speed=1",
        "far=zero",
        "far_below=low",
        "pc=a+b",
    ] {
        assert!(bad.parse::<Spec>().is_err(), "{bad}");
    }
}
