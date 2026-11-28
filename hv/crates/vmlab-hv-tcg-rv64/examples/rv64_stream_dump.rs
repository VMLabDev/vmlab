//! Print the instructions of a privileged stream around an address: a tool
//! for a stream that the lockstep reports (`--seed`, `--items`, `--at`).
use vmlab_hv_lockstep::StepCpu;
use vmlab_hv_tcg_rv64::decode::decode;
use vmlab_hv_tcg_rv64::oracle::Rv64;
use vmlab_hv_tcg_rv64::oracle::privileged::stream;

fn main() {
    let mut args = std::env::args().skip(1);
    let seed: u64 = args.next().expect("seed").parse().expect("a seed");
    let items: usize = args.next().expect("items").parse().expect("a count");
    let at = u64::from_str_radix(args.next().expect("address").trim_start_matches("0x"), 16)
        .expect("an address");
    let s = stream(seed, items);
    println!("end {:#x}", s.end);
    // Every write that touches the address, with the step that made it.
    let mut core = Rv64::new(s.memory.clone());
    core.reset(&s.initial, &s.memory).unwrap();
    for step in 0..200_000u64 {
        let before = core.cpu().state.clone();
        let Ok(writes) = core.step() else { break };
        for w in writes {
            if w.address <= at + 8 && at < w.address + w.bytes.len() as u64 {
                println!(
                    "step {step}: pc {:#x} {:?} mstatus {:#x} satp {:#x} writes {:#x} {:x?}",
                    before.pc,
                    before.privilege,
                    before.mstatus,
                    before.csr.satp,
                    w.address,
                    w.bytes
                );
            }
        }
    }
    let bytes = s.memory.bytes();
    let mut pc = at.saturating_sub(0x60) & !1;
    while pc < at + 0x40 {
        let i = (pc - s.memory.base) as usize;
        let low = u16::from_le_bytes([bytes[i], bytes[i + 1]]);
        let high = u16::from_le_bytes([bytes[i + 2], bytes[i + 3]]);
        let insn = decode(low, high);
        println!(
            "{pc:#x}: {:08x} {:?} rd={} rs1={} rs2={} imm={} extra={:#x}",
            u32::from(low) | u32::from(high) << 16,
            insn.mnemonic,
            insn.rd,
            insn.rs1,
            insn.rs2,
            insn.imm,
            insn.extra
        );
        pc += u64::from(insn.len);
    }
}
