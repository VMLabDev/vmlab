//! Tests of GD25 (GZ17d): where the barriers of a SIMD group's order go.
//! That a kernel computes with them what its SIMD group computes is the
//! harness of `tests/libagx.rs` (`decompress`).

use super::*;

fn ins(op: Op, offset: usize) -> Instr {
    Instr {
        op,
        offset,
        bytes: Vec::new(),
        dests: Vec::new(),
        srcs: Vec::new(),
        imms: Vec::new(),
        mods: Vec::new(),
    }
}

/// A part of the instructions `ops`, four bytes apart; a `JmpAny` jumps
/// back to the first instruction.
fn program(ops: &[Op]) -> Program {
    let main = ops
        .iter()
        .enumerate()
        .map(|(n, op)| {
            let mut i = ins(*op, 4 * n);
            if *op == Op::JmpAny {
                i.imms.push(("offset", (-(4 * n as i64)) as u64));
            }
            i
        })
        .collect();
    Program {
        preamble: None,
        main,
    }
}

fn bindings(threads: u32) -> Bindings {
    Bindings {
        local_size: [threads, 1, 1],
        ..Bindings::default()
    }
}

/// The indices of the instructions a barrier comes before.
fn points(ops: &[Op], threads: u32) -> Vec<usize> {
    let p = program(ops);
    let order = order(&p, Stage::Kernel, &bindings(threads)).unwrap();
    (0..ops.len())
        .filter(|n| order.before(false, &p.main[*n]))
        .collect()
}

#[test]
fn a_barrier_comes_where_a_write_meets_another_access() {
    use Op::{Load, Stop, Store};
    let ops = [Load, Load, Store, Load, Store, Store, Stop];
    // Two reads need nothing; a write after a read, a read after a write
    // and a write after a write each take one.
    assert_eq!(points(&ops, 32), [2, 3, 4, 5]);
    // The first access needs nothing.
    assert_eq!(points(&[Store, Stop], 32), Vec::<usize>::new());
    assert_eq!(points(&[Op::Atomic, Op::Atomic, Stop], 2), [1]);
}

#[test]
fn a_group_of_two_to_thirty_two_threads_or_a_wider_one_with_an_exchange_takes_the_order() {
    use Op::{Load, Stop, Store};
    let ops = [Load, Store, Stop];
    assert_eq!(points(&ops, 2), [1]);
    assert!(points(&ops, 1).is_empty());
    assert!(points(&ops, 33).is_empty());
    // GZ33g: a wider group takes it where the program has an exchange.
    use Op::{Ballot, Lload, Lstore};
    assert_eq!(points(&[Ballot, Lstore, Lload, Stop], 961), [2]);
    assert_eq!(points(&[Ballot, Load, Store, Stop], 64), [2]);
    assert!(points(&[Lstore, Lload, Stop], 961).is_empty());
    let p = program(&ops);
    let probe = Bindings {
        computed: Computed::Probe,
        ..bindings(32)
    };
    assert!(order(&p, Stage::Kernel, &probe).unwrap().is_empty());
    assert!(
        order(&p, Stage::Fragment, &bindings(32))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_barrier_of_the_kernel_starts_again_and_an_exchange_only_for_local_memory() {
    use Op::{Ballot, Barrier, Lload, Load, Lstore, Stop, Store};
    assert!(points(&[Load, Barrier, Store, Stop], 32).is_empty());
    // The two memories are apart.
    assert!(points(&[Lload, Store, Stop], 32).is_empty());
    assert_eq!(points(&[Lstore, Lload, Stop], 32), [1]);
    // An exchange orders work group memory only.
    assert!(points(&[Lstore, Ballot, Lload, Stop], 32).is_empty());
    assert_eq!(points(&[Store, Ballot, Load, Stop], 32), [2]);
}

#[test]
fn a_loop_enters_with_what_its_body_accesses() {
    use Op::{JmpAny, Load, Stop, Store};
    // The store of one pass meets the load of the next.
    let ops = [Load, Store, JmpAny, Stop];
    assert_eq!(points(&ops, 32), [0, 1]);
    let p = program(&ops);
    let order = order(&p, Stage::Kernel, &bindings(32)).unwrap();
    let nodes = flow::structure(&p.main, "main").unwrap();
    assert!(order.holds(false, &nodes));
    // A loop that only reads needs nothing.
    assert!(points(&[Load, Load, JmpAny, Stop], 32).is_empty());
}

/// G71 (card #2944): a sample is late when its thread can write an image
/// before it: after the write in the part, or in a loop with the write, but
/// not ahead of every write.
#[test]
fn a_sample_is_late_after_a_write_and_in_a_loop_with_one() {
    use Op::{Imgw, Imgwblk, JmpAny, Smpf, Stop};
    let late = |ops: &[Op]| {
        let mut at: Vec<_> = flow::late_samples(&program(ops)).into_iter().collect();
        at.sort_unstable();
        at
    };
    assert_eq!(late(&[Smpf, Smpf, Imgwblk, Stop]), []);
    assert_eq!(late(&[Smpf, Imgw, Smpf, Stop]), [(false, 8)]);
    assert_eq!(late(&[Smpf, Imgwblk, JmpAny, Stop]), [(false, 0)]);
    assert_eq!(late(&[Smpf, JmpAny, Imgwblk, Stop]), []);
    let mut p = program(&[Smpf, Stop]);
    p.preamble = Some(program(&[Imgw, Stop]).main);
    assert!(flow::late_samples(&p).contains(&(false, 0)));
}
