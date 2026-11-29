//! The block differential of the JIT forms at scale (DESIGN.md O2, card
//! C8): the streams of every group on the JIT forms and on the interpreter
//! of the block form, compared after every run, until the JIT compiled the
//! count of blocks that the argument names. `tests/jit.rs` runs a part of
//! it in `just ci::check`.
//!
//! Usage: `rv64_differential BLOCKS [FIRST_SEED]`. It prints a line of JSON
//! for each group and one for the total, and stops at the first
//! difference, which it prints with its group, seed and step.

use vmlab_hv_tcg_rv64::oracle::differential::{Differential, differential};
use vmlab_hv_tcg_rv64::oracle::stream::Group;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let blocks: u64 = arguments
        .first()
        .ok_or("usage: rv64_differential BLOCKS [FIRST_SEED]")?
        .parse()?;
    let first: u64 = arguments
        .get(1)
        .map_or(Ok(0x0c8d_0000), |seed| seed.parse())?;
    // Each group takes a quarter of the blocks; the stream sizes of
    // `tests/jit.rs`.
    let plan = [
        (Group::Integer, 120),
        (Group::Memory, 80),
        (Group::Fp, 120),
        (Group::Privileged, 60),
    ];
    let start = std::time::Instant::now();
    let mut total = Differential::default();
    let mut streams = 0;
    for (group, count) in plan {
        let mut sum = Differential::default();
        let mut seed = first;
        while sum.blocks < blocks / plan.len() as u64 {
            sum += differential(group, seed, count, count as u64 * 6)?;
            seed += 1;
        }
        streams += seed - first;
        println!(
            "{{\"group\": \"{group:?}\", \"seeds\": [{first}, {}], \"blocks\": {}, \"runs\": {}, \"steps\": {}, \"inline\": {}}}",
            seed - 1,
            sum.blocks,
            sum.runs,
            sum.steps,
            sum.inline
        );
        total += sum;
    }
    println!(
        "{{\"total\": true, \"streams\": {streams}, \"blocks\": {}, \"runs\": {}, \"steps\": {}, \"seconds\": {:.1}}}",
        total.blocks,
        total.runs,
        total.steps,
        start.elapsed().as_secs_f64()
    );
    Ok(())
}
