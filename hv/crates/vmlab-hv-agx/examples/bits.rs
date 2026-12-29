//! The bits of a program that the decoder takes unread (card #3680).
//!
//! `bits dis FILE...` prints each instruction of a program, with those bits.
//! `bits count FOLDER...` counts them over all programs of some folders.
//! `hv/scripts/macos-m1-bits` uses the first to find an instruction.

use std::collections::BTreeMap;

use vmlab_hv_agx::isa::{Op, decode_one, unread_bits};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.split_first() {
        Some((what, files)) if what == "dis" => files.iter().for_each(|f| dis(f)),
        Some((what, folders)) if what == "count" => count(folders),
        _ => eprintln!("bits dis FILE... | bits count FOLDER..."),
    }
}

fn dis(file: &str) {
    println!("== {file}");
    let code = std::fs::read(file).unwrap();
    let mut at = 0;
    while at < code.len() {
        match decode_one(&code, at) {
            Ok(ins) => {
                let unread = unread_bits(&ins);
                let unread = match unread.is_empty() {
                    true => String::new(),
                    false => format!("   UNREAD {unread:?}"),
                };
                println!("{}{unread}", ins.disasm(at));
                at += ins.len();
                // A program without a part of its own that runs first.
                if ins.op == Op::Stop && code[at..].iter().all(|b| *b == 0) {
                    break;
                }
            }
            Err(e) => {
                println!("ERR {e}");
                at += 2;
            }
        }
    }
}

fn count(folders: &[String]) {
    let mut ops: BTreeMap<String, u64> = BTreeMap::new();
    // Instructions with the bit, and programs with one.
    let mut bits: BTreeMap<(String, String), [u64; 2]> = BTreeMap::new();
    let (mut programs, mut cut) = (0, 0);
    for folder in folders {
        for file in std::fs::read_dir(folder).unwrap() {
            let code = std::fs::read(file.unwrap().path()).unwrap();
            programs += 1;
            let mut here: BTreeMap<(String, String), u64> = BTreeMap::new();
            let mut at = 0;
            while at < code.len() {
                let Ok(ins) = decode_one(&code, at) else {
                    cut += 1;
                    break;
                };
                at += ins.len();
                let op = format!("{:?}", ins.op);
                *ops.entry(op.clone()).or_default() += 1;
                let unread = unread_bits(&ins).into_iter().map(|b| format!("bit {b}"));
                let flags = ["kill", "elide", "fwd", "pow", "quotient"]
                    .into_iter()
                    .filter(|f| ins.modifier(f) == Some(1))
                    .map(str::to_owned);
                let clamps = ins.srcs.iter().filter(|s| s.sat).map(|_| "clamp".into());
                for what in unread.chain(flags).chain(clamps) {
                    *here.entry((op.clone(), what)).or_default() += 1;
                }
            }
            for (key, n) in here {
                let total = bits.entry(key).or_default();
                *total = [total[0] + n, total[1] + 1];
            }
        }
    }
    println!("{programs} programs, {cut} not decoded to the end");
    for ((op, what), [n, programs]) in bits {
        println!(
            "{op:12} {what:9} {n:7} of {:7}, in {programs:5} programs",
            ops[&op]
        );
    }
}
