//! Print one decoded Sail value per distinct shape, and the time of a
//! decode of the 3a interpreter (development aid for the decoder test).
use std::collections::BTreeMap;
use std::time::Instant;
use vmlab_hv_tcg::{FlatMemory, Riscv64, Value};

fn shape(v: &Value) -> String {
    match v {
        Value::Union(tag, inner) => format!("{tag}({})", shape(inner)),
        Value::Struct(fields) => fields
            .iter()
            .map(|(k, v)| format!("{k}:{}", shape(v)))
            .collect::<Vec<_>>()
            .join(","),
        Value::Enum(e) => e.clone(),
        Value::Bits { width, .. } => format!("b{width}"),
        Value::Bool(b) => format!("{b}"),
        other => format!("{other:?}"),
    }
}

fn main() {
    let mut cpu = Riscv64::new(FlatMemory::new(0x8000_0000, vec![0; 4096])).unwrap();
    let status = cpu.read_csr(0x300).unwrap();
    cpu.write_csr(0x300, status | 0x2000 | 0x200).unwrap();
    let mut seen: BTreeMap<String, (u32, Value)> = BTreeMap::new();
    let started = Instant::now();
    let mut count = 0u64;
    for word in 0..=0xffffu32 {
        if word & 3 == 3 {
            continue;
        }
        cpu.interpreter.arm_operation_budget(10_000_000);
        let v = cpu
            .interpreter
            .call("zext_decode_compressed", vec![Value::bits(16, word)])
            .unwrap();
        count += 1;
        seen.entry(format!("C {}", shape(&v))).or_insert((word, v));
    }
    eprintln!("16-bit: {count} decodes in {:?}", started.elapsed());
    let started = Instant::now();
    let mut count = 0u64;
    for opcode in 0..32u32 {
        for funct3 in 0..8u32 {
            for funct7 in 0..128u32 {
                for rs2 in [0u32, 1, 2, 3, 4, 5, 6, 8, 16, 24, 31] {
                    let word = (funct7 << 25)
                        | (rs2 << 20)
                        | (5 << 15)
                        | (funct3 << 12)
                        | (1 << 7)
                        | (opcode << 2)
                        | 3;
                    cpu.interpreter.arm_operation_budget(10_000_000);
                    let v = cpu
                        .interpreter
                        .call("zext_decode", vec![Value::bits(32, word)])
                        .unwrap();
                    count += 1;
                    seen.entry(shape(&v)).or_insert((word, v));
                }
            }
        }
    }
    eprintln!("32-bit: {count} decodes in {:?}", started.elapsed());
    for (k, (w, v)) in &seen {
        println!("{w:08x} {k}\n    {v:?}");
    }
    eprintln!("{} shapes", seen.len());
}
