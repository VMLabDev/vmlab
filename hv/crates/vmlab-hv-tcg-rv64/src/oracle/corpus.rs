//! The regression corpus of the instruction lockstep (DESIGN.md O1): cases
//! that the Sail C model ran, with the state it ended in, committed as text
//! so that `just ci::check` replays them on this core without the oracle
//! library, as 3d does.
//!
//! One case is four lines, and a fifth when the model wrote memory:
//!
//! ```text
//! case <name> <steps>
//! image <base hex> <hex bytes>
//! start <pc> <x1> ... <x31> <mcycle> <minstret>
//! end <pc> <x1> ... <x31> <mcycle> <minstret>
//! writes <address>:<hex bytes> ...
//! ```
//!
//! A case of the FP group (card C3) has 34 more numbers on its `start` and
//! `end` lines: `f0` to `f31`, `fcsr` and `mstatus`. Its states name
//! `fflags`, `frm`, `fcsr` and `mstatus` as CSRs.
//!
//! A case of the privileged group (card C4) has a size of RAM as a third
//! number on its `case` line, and a line after each of `start` and `end`:
//!
//! ```text
//! start-csrs <privilege> <csr>=<value> ...
//! end-csrs <privilege> <csr>=<value> ...
//! ```
//!
//! naming the privilege and every CSR that the case compares.
//!
//! Every number is hexadecimal. The image is the code and the data: the
//! rest of the RAM (64 KiB unless the `case` line names a size) is zero. `writes` are the physical writes of
//! the model in their order (card C2), which the core must make the same.
//!
//! Sources read: none.

use super::{Rv64, to_lockstep};
use crate::state::{FCSR, FFLAGS, FRM, MCYCLE, MINSTRET, MSTATUS};
use std::fmt::Write;
use vmlab_hv_lockstep::{Memory, MemoryWrite, State, StepCpu};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Case {
    pub name: String,
    pub steps: u64,
    pub memory: Memory,
    pub start: State,
    pub end: State,
    /// The ordered physical writes of the model.
    pub writes: Vec<MemoryWrite>,
}

fn registers(state: &State) -> String {
    let mut line = format!("{:x}", state.pc);
    for x in &state.gpr[1..] {
        write!(line, " {x:x}").expect("String write");
    }
    for csr in [MCYCLE, MINSTRET] {
        write!(line, " {:x}", state.csrs.get(&csr).copied().unwrap_or(0)).expect("String write");
    }
    if let Some(status) = state.csrs.get(&MSTATUS) {
        for f in &state.fpr {
            write!(line, " {f:x}").expect("String write");
        }
        let fcsr = state.csrs.get(&FCSR).copied().unwrap_or(0);
        write!(line, " {fcsr:x} {status:x}").expect("String write");
    }
    line
}

fn parse_registers(text: &str) -> Result<State, String> {
    let numbers = text
        .split_whitespace()
        .map(|n| u64::from_str_radix(n, 16).map_err(|e| format!("{n}: {e}")))
        .collect::<Result<Vec<_>, _>>()?;
    if numbers.len() != 34 && numbers.len() != 68 {
        return Err(format!("{} numbers, want 34 or 68", numbers.len()));
    }
    let mut state = State {
        pc: numbers[0],
        ..State::default()
    };
    state.gpr[1..].copy_from_slice(&numbers[1..32]);
    state.csrs.insert(MCYCLE, numbers[32]);
    state.csrs.insert(MINSTRET, numbers[33]);
    if numbers.len() == 68 {
        state.fpr.copy_from_slice(&numbers[34..66]);
        let fcsr = numbers[66];
        state.csrs.insert(FFLAGS, fcsr & 0x1f);
        state.csrs.insert(FRM, fcsr >> 5 & 7);
        state.csrs.insert(FCSR, fcsr);
        state.csrs.insert(MSTATUS, numbers[67]);
    }
    Ok(state)
}

/// The line that names the privilege and the CSRs of a privileged case,
/// or `None` for a case of the earlier groups.
fn csr_line(state: &State) -> Option<String> {
    let plain = [FFLAGS, FRM, FCSR, MSTATUS, MCYCLE, MINSTRET];
    if state.privilege == 3 && state.csrs.keys().all(|csr| plain.contains(csr)) {
        return None;
    }
    let mut line = format!("{:x}", state.privilege);
    for (csr, value) in &state.csrs {
        write!(line, " {csr:x}={value:x}").expect("String write");
    }
    Some(line)
}

fn parse_csr_line(text: &str, state: &mut State) -> Result<(), String> {
    let mut words = text.split_whitespace();
    let privilege = words.next().ok_or("a privilege")?;
    state.privilege = u8::from_str_radix(privilege, 16).map_err(|e| e.to_string())?;
    for word in words {
        let (csr, value) = word.split_once('=').ok_or("<csr>=<value>")?;
        state.csrs.insert(
            u16::from_str_radix(csr, 16).map_err(|e| e.to_string())?,
            u64::from_str_radix(value, 16).map_err(|e| e.to_string())?,
        );
    }
    Ok(())
}

/// The text of `cases`. The image of each holds its bytes up to the last
/// that is not zero.
pub fn render(cases: &[Case]) -> String {
    let mut text = String::new();
    for case in cases {
        let bytes = case.memory.bytes();
        let used = bytes.iter().rposition(|b| *b != 0).map_or(0, |n| n + 1);
        if bytes.len() == super::stream::IMAGE {
            writeln!(text, "case {} {:x}", case.name, case.steps).expect("String write");
        } else {
            writeln!(
                text,
                "case {} {:x} {:x}",
                case.name,
                case.steps,
                bytes.len()
            )
            .expect("String write");
        }
        write!(text, "image {:x} ", case.memory.base).expect("String write");
        for byte in &bytes[..used] {
            write!(text, "{byte:02x}").expect("String write");
        }
        text.push('\n');
        writeln!(text, "start {}", registers(&case.start)).expect("String write");
        if let Some(line) = csr_line(&case.start) {
            writeln!(text, "start-csrs {line}").expect("String write");
        }
        writeln!(text, "end {}", registers(&case.end)).expect("String write");
        if let Some(line) = csr_line(&case.end) {
            writeln!(text, "end-csrs {line}").expect("String write");
        }
        if !case.writes.is_empty() {
            text.push_str("writes");
            for write in &case.writes {
                write!(text, " {:x}:", write.address).expect("String write");
                for byte in &write.bytes {
                    write!(text, "{byte:02x}").expect("String write");
                }
            }
            text.push('\n');
        }
    }
    text
}

fn parse_hex(hex: &str) -> Result<Vec<u8>, String> {
    if !hex.len().is_multiple_of(2) {
        return Err(format!("odd hex: {hex:.20}"));
    }
    hex.as_bytes()
        .chunks(2)
        .map(|pair| {
            let pair = std::str::from_utf8(pair).map_err(|e| e.to_string())?;
            u8::from_str_radix(pair, 16).map_err(|e| e.to_string())
        })
        .collect()
}

fn parse_writes(text: &str) -> Result<Vec<MemoryWrite>, String> {
    text.split_whitespace()
        .map(|write| {
            let (address, hex) = write.split_once(':').ok_or("<address>:<bytes>")?;
            Ok(MemoryWrite {
                address: u64::from_str_radix(address, 16).map_err(|e| e.to_string())?,
                bytes: parse_hex(hex)?,
            })
        })
        .collect()
}

/// The cases of `text`. Lines that start with `#` are comments.
pub fn parse(text: &str) -> Result<Vec<Case>, String> {
    let mut lines = text
        .lines()
        .filter(|line| !line.starts_with('#') && !line.trim().is_empty())
        .peekable();
    let mut cases = Vec::new();
    while let Some(head) = lines.next() {
        let mut next = |tag: &str| -> Result<&str, String> {
            let line = lines.next().ok_or("a case ends early")?;
            line.strip_prefix(tag)
                .ok_or_else(|| format!("want {tag:?}: {line:.40}"))
        };
        let head = head.strip_prefix("case ").ok_or("want a case line")?;
        let mut words = head.split_whitespace();
        let name = words.next().ok_or("case <name> <steps>")?;
        let steps = words.next().ok_or("case <name> <steps>")?;
        let steps = u64::from_str_radix(steps, 16).map_err(|e| e.to_string())?;
        let size = match words.next() {
            Some(size) => usize::from_str_radix(size, 16).map_err(|e| e.to_string())?,
            None => super::stream::IMAGE,
        };
        let (base, hex) = next("image ")?
            .split_once(' ')
            .ok_or("image <base> <bytes>")?;
        let base = u64::from_str_radix(base, 16).map_err(|e| e.to_string())?;
        let mut bytes = vec![0u8; size];
        if hex.len() % 2 != 0 || hex.len() / 2 > bytes.len() {
            return Err(format!("case {name}: bad image"));
        }
        for (i, pair) in hex.as_bytes().chunks(2).enumerate() {
            let pair = std::str::from_utf8(pair).map_err(|e| e.to_string())?;
            bytes[i] = u8::from_str_radix(pair, 16).map_err(|e| e.to_string())?;
        }
        let mut start = parse_registers(next("start ")?)?;
        if let Some(line) = lines
            .peek()
            .and_then(|line| line.strip_prefix("start-csrs "))
        {
            parse_csr_line(line, &mut start)?;
            lines.next();
        }
        let line = lines.next().ok_or("a case ends early")?;
        let mut end = parse_registers(line.strip_prefix("end ").ok_or("want \"end \"")?)?;
        if let Some(line) = lines.peek().and_then(|line| line.strip_prefix("end-csrs ")) {
            parse_csr_line(line, &mut end)?;
            lines.next();
        }
        let writes = match lines.peek() {
            Some(line) if line.starts_with("writes") => {
                parse_writes(&lines.next().expect("peeked")["writes".len()..])?
            }
            _ => Vec::new(),
        };
        cases.push(Case {
            name: name.to_owned(),
            steps,
            memory: Memory::new(base, bytes).map_err(|e| e.0)?,
            start,
            end,
            writes,
        });
    }
    Ok(cases)
}

/// Run `case` on this core: `Err` with the differences when it does not end
/// in the state that the Sail model ended in.
///
/// Twice: on the interpreter of the block form and on the JIT forms (O2:
/// O1 with the JIT on).
pub fn replay(case: &Case) -> Result<(), String> {
    replay_with(case, false).map_err(|e| format!("interpreter: {e}"))?;
    replay_with(case, true).map_err(|e| format!("jit: {e}"))
}

/// Run `case` on this core with the JIT forms on or off.
pub fn replay_with(case: &Case, jit: bool) -> Result<(), String> {
    let mut cpu = Rv64::new(case.memory.clone()).with_jit(jit);
    cpu.reset(&case.start, &case.memory).map_err(|e| e.0)?;
    let mut writes = Vec::new();
    for step in 0..case.steps {
        writes.extend(
            cpu.step()
                .map_err(|e| format!("case {}: step {}: {}", case.name, step + 1, e.0))?,
        );
    }
    let mut got = to_lockstep(&cpu.cpu().state);
    got.csrs.retain(|csr, _| case.end.csrs.contains_key(csr));
    if got == case.end && writes == case.writes {
        return Ok(());
    }
    let mut differences = String::new();
    if writes != case.writes {
        let first = writes
            .iter()
            .zip(&case.writes)
            .position(|(a, b)| a != b)
            .unwrap_or(writes.len().min(case.writes.len()));
        write!(
            differences,
            " writes: {} want {}, first difference at {first}: {:x?} want {:x?}",
            writes.len(),
            case.writes.len(),
            writes.get(first),
            case.writes.get(first)
        )
        .expect("String write");
    }
    for i in 1..32 {
        if got.gpr[i] != case.end.gpr[i] {
            write!(
                differences,
                " x{i}={:#x} want {:#x}",
                got.gpr[i], case.end.gpr[i]
            )
            .expect("String write");
        }
    }
    for i in 0..32 {
        if got.fpr[i] != case.end.fpr[i] {
            write!(
                differences,
                " f{i}={:#x} want {:#x}",
                got.fpr[i], case.end.fpr[i]
            )
            .expect("String write");
        }
    }
    if got.pc != case.end.pc {
        write!(differences, " pc={:#x} want {:#x}", got.pc, case.end.pc).expect("String write");
    }
    if got.privilege != case.end.privilege {
        write!(
            differences,
            " privilege={} want {}",
            got.privilege, case.end.privilege
        )
        .expect("String write");
    }
    for (csr, want) in &case.end.csrs {
        let have = got.csrs.get(csr).copied().unwrap_or(0);
        if have != *want {
            write!(differences, " csr {csr:#x}={have:#x} want {want:#x}").expect("String write");
        }
    }
    Err(format!("case {}:{differences}", case.name))
}

/// The end state that the Sail C model reached in a probe of the CSR table
/// (`privileged::Probe`), whose program the probe makes again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbeCase {
    pub probe: super::privileged::Probe,
    pub steps: u64,
    pub end: State,
}

/// The text of the probe cases: a line `probe <privilege> <counters>
/// <writes> <steps>`, then the `end` and `end-csrs` lines of a case.
pub fn render_probes(cases: &[ProbeCase]) -> String {
    let mut text = String::new();
    for case in cases {
        let p = case.probe;
        writeln!(
            text,
            "probe {} {} {} {:x}",
            p.privilege,
            u8::from(p.counters),
            u8::from(p.writes),
            case.steps
        )
        .expect("String write");
        writeln!(text, "end {}", registers(&case.end)).expect("String write");
        if let Some(line) = csr_line(&case.end) {
            writeln!(text, "end-csrs {line}").expect("String write");
        }
    }
    text
}

/// The probe cases of `text`.
pub fn parse_probes(text: &str) -> Result<Vec<ProbeCase>, String> {
    let mut lines = text
        .lines()
        .filter(|line| !line.starts_with('#') && !line.trim().is_empty())
        .peekable();
    let mut cases = Vec::new();
    while let Some(head) = lines.next() {
        let words: Vec<&str> = head
            .strip_prefix("probe ")
            .ok_or("want a probe line")?
            .split_whitespace()
            .collect();
        let [privilege, counters, writes, steps] = words[..] else {
            return Err(format!("bad probe line: {head}"));
        };
        let probe = super::privileged::Probe {
            privilege: privilege.parse().map_err(|_| "a privilege")?,
            counters: counters == "1",
            writes: writes == "1",
        };
        let steps = u64::from_str_radix(steps, 16).map_err(|e| e.to_string())?;
        let line = lines.next().ok_or("a probe ends early")?;
        let mut end = parse_registers(line.strip_prefix("end ").ok_or("want \"end \"")?)?;
        if let Some(line) = lines.peek().and_then(|line| line.strip_prefix("end-csrs ")) {
            parse_csr_line(line, &mut end)?;
            lines.next();
        }
        cases.push(ProbeCase { probe, steps, end });
    }
    Ok(cases)
}

/// Run the probe of `case` on this core: `Err` with the differences when it
/// does not end where the Sail model ended.
pub fn replay_probe(case: &ProbeCase) -> Result<(), String> {
    let (memory, start, _) = super::privileged::probe(case.probe);
    replay(&Case {
        name: format!("{:?}", case.probe),
        steps: case.steps,
        memory,
        start,
        end: case.end.clone(),
        writes: Vec::new(),
    })
}

/// A case of the privileged group (card C4): a stream that the generator
/// makes again from its seed and its count of items (its image is 128 KiB,
/// too large to keep as text), with the end state and the ordered writes of
/// the Sail C model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeedCase {
    pub seed: u64,
    pub items: usize,
    pub steps: u64,
    pub end: State,
    pub writes: Vec<MemoryWrite>,
}

/// The text of the seed cases: `stream <seed> <items> <steps>`, then the
/// `end`, `end-csrs` and `writes` lines of a case.
pub fn render_seeds(cases: &[SeedCase]) -> String {
    let mut text = String::new();
    for case in cases {
        writeln!(
            text,
            "stream {:x} {:x} {:x}",
            case.seed, case.items, case.steps
        )
        .expect("String write");
        writeln!(text, "end {}", registers(&case.end)).expect("String write");
        if let Some(line) = csr_line(&case.end) {
            writeln!(text, "end-csrs {line}").expect("String write");
        }
        if !case.writes.is_empty() {
            text.push_str("writes");
            for write in &case.writes {
                write!(text, " {:x}:", write.address).expect("String write");
                for byte in &write.bytes {
                    write!(text, "{byte:02x}").expect("String write");
                }
            }
            text.push('\n');
        }
    }
    text
}

/// The seed cases of `text`.
pub fn parse_seeds(text: &str) -> Result<Vec<SeedCase>, String> {
    let mut lines = text
        .lines()
        .filter(|line| !line.starts_with('#') && !line.trim().is_empty())
        .peekable();
    let mut cases = Vec::new();
    while let Some(head) = lines.next() {
        let numbers = head
            .strip_prefix("stream ")
            .ok_or("want a stream line")?
            .split_whitespace()
            .map(|n| u64::from_str_radix(n, 16).map_err(|e| e.to_string()))
            .collect::<Result<Vec<_>, _>>()?;
        let [seed, items, steps] = numbers[..] else {
            return Err(format!("bad stream line: {head}"));
        };
        let line = lines.next().ok_or("a stream ends early")?;
        let mut end = parse_registers(line.strip_prefix("end ").ok_or("want \"end \"")?)?;
        if let Some(line) = lines.peek().and_then(|line| line.strip_prefix("end-csrs ")) {
            parse_csr_line(line, &mut end)?;
            lines.next();
        }
        let writes = match lines.peek() {
            Some(line) if line.starts_with("writes") => {
                parse_writes(&lines.next().expect("peeked")["writes".len()..])?
            }
            _ => Vec::new(),
        };
        cases.push(SeedCase {
            seed,
            items: items as usize,
            steps,
            end,
            writes,
        });
    }
    Ok(cases)
}

/// Run the stream of `case` on this core.
pub fn replay_seed(case: &SeedCase) -> Result<(), String> {
    let stream = super::privileged::stream(case.seed, case.items);
    replay(&Case {
        name: format!("privileged-{}", case.seed),
        steps: case.steps,
        memory: stream.memory,
        start: stream.initial,
        end: case.end.clone(),
        writes: case.writes.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_and_parse_are_inverse() {
        let stream = super::super::stream::stream(super::super::stream::Group::Integer, 3, 50);
        let case = Case {
            name: "s3".into(),
            steps: 10,
            memory: stream.memory.clone(),
            start: stream.initial.clone(),
            end: stream.initial.clone(),
            writes: vec![
                MemoryWrite {
                    address: 0x8000_0100,
                    bytes: vec![1, 2, 3],
                },
                MemoryWrite {
                    address: 0x8000_0104,
                    bytes: vec![0xff; 8],
                },
            ],
        };
        let text = render(std::slice::from_ref(&case));
        assert_eq!(parse(&text).unwrap(), vec![case]);
    }
}
