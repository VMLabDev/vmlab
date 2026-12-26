//! The store-buffering litmus test (SB) on two CPUs that run on two host
//! threads at once over one RAM that both reach straight (card #1522).
//!
//! Each CPU stores 1 to its own flag of a round, runs a barrier, and loads
//! the flag of the other CPU in the same round. A barrier that orders a
//! store before a later load (`DMB ISH`, `DMB SY`, `DSB ISH`, `DSB SY`, `DSB ISHST`)
//! forbids the outcome where both loads read 0. An x86 host gives that
//! outcome when the barrier is not a fence of the host: each store waits in
//! the store buffer of its host CPU while the load goes ahead.
//!
//! The RAM of the test (`Racy`) hands its data pages out as host pages, as
//! the guest bus of a machine does, so the loads and stores of compiled code
//! and of the interpreter are plain host accesses that race, and no lock
//! orders them. The code page goes through a `SharedMemory`.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use vmlab_hv_tcg::{CodeStamp, FlatMemory, HostPage, Memory, SharedMemory};
use vmlab_hv_tcg_aarch64::oracle::jitdiff::Runner;
use vmlab_hv_tcg_aarch64::{Cpu, Record, State, Stop, decode};

const BASE: u64 = 0x4000_0000;
const PAGE: u64 = 0x1000;
/// The data: the turn words of the two CPUs, then four arrays of a word for
/// each round: the flags of the first CPU and of the second, and what each
/// loaded.
const DATA: u64 = BASE + PAGE;
const TURNS: [u64; 2] = [DATA, DATA + 0x40];
const ROUNDS: u64 = 20_000;
const ARRAY: u64 = ((ROUNDS + 1) * 8).next_multiple_of(PAGE);
const FLAGS: [u64; 2] = [DATA + PAGE, DATA + PAGE + ARRAY];
const LOADED: [u64; 2] = [DATA + PAGE + 2 * ARRAY, DATA + PAGE + 3 * ARRAY];
const DATA_SIZE: u64 = PAGE + 4 * ARRAY;

const DMB_ISH: u32 = 0xd503_3bbf;
const DMB_SY: u32 = 0xd503_3fbf;
const DSB_ISH: u32 = 0xd503_3b9f;
const DSB_SY: u32 = 0xd503_3f9f;
const DSB_ISHST: u32 = 0xd503_3a9f;
const DMB_ISHST: u32 = 0xd503_3abf;
const NOP: u32 = 0xd503_201f;

/// RAM shared by the CPUs of the test, with data pages that a CPU reads and
/// writes straight.
#[derive(Clone)]
struct Racy {
    code: SharedMemory,
    data: Arc<[AtomicU8]>,
    /// One even watch word for every data page: no CPU translates code
    /// there.
    watch: Arc<[AtomicU32]>,
    identity: u64,
}

impl Racy {
    fn new(code: &[u32]) -> Self {
        let mut bytes = vec![0u8; PAGE as usize];
        for (at, word) in code.iter().enumerate() {
            bytes[at * 4..at * 4 + 4].copy_from_slice(&word.to_le_bytes());
        }
        Self {
            code: SharedMemory::new(FlatMemory::new(BASE, bytes)),
            data: (0..DATA_SIZE).map(|_| AtomicU8::new(0)).collect(),
            watch: (0..DATA_SIZE / PAGE).map(|_| AtomicU32::new(0)).collect(),
            identity: vmlab_hv_tcg::next_identity(),
        }
    }

    /// The offset of `len` bytes at `address` in the data.
    fn data_range(&self, address: u64, len: usize) -> Option<usize> {
        let offset = address.checked_sub(DATA)?;
        (offset + len as u64 <= DATA_SIZE).then_some(offset as usize)
    }

    fn word(&self, address: u64) -> u64 {
        let mut bytes = [0; 8];
        self.clone().read(address, &mut bytes).unwrap();
        u64::from_le_bytes(bytes)
    }
}

impl Memory for Racy {
    fn ram_bounds(&self, address: u64) -> Option<(u64, u64)> {
        match self.data_range(address, 1) {
            Some(_) => Some((DATA, DATA + DATA_SIZE - 1)),
            None => self.code.ram_bounds(address),
        }
    }
    fn read(&mut self, address: u64, bytes: &mut [u8]) -> vmlab_hv_tcg::Result<()> {
        match self.data_range(address, bytes.len()) {
            Some(offset) => {
                for (byte, cell) in bytes.iter_mut().zip(&self.data[offset..]) {
                    *byte = cell.load(Ordering::Relaxed);
                }
                Ok(())
            }
            None => self.code.read(address, bytes),
        }
    }
    fn write(&mut self, address: u64, bytes: &[u8]) -> vmlab_hv_tcg::Result<()> {
        match self.data_range(address, bytes.len()) {
            Some(offset) => {
                for (byte, cell) in bytes.iter().zip(&self.data[offset..]) {
                    cell.store(*byte, Ordering::Relaxed);
                }
                Ok(())
            }
            None => self.code.write(address, bytes),
        }
    }
    fn generation(&self) -> u64 {
        self.code.generation()
    }
    fn load_reserved(&mut self, address: u64, bytes: &mut [u8]) -> vmlab_hv_tcg::Result<u64> {
        self.code.load_reserved(address, bytes)
    }
    fn store_conditional(
        &mut self,
        address: u64,
        bytes: &[u8],
        generation: u64,
    ) -> vmlab_hv_tcg::Result<bool> {
        self.code.store_conditional(address, bytes, generation)
    }
    fn transaction_lock(&self) -> Option<Arc<parking_lot::ReentrantMutex<()>>> {
        None
    }
    fn host_page(&mut self, page: u64) -> Option<HostPage> {
        let offset = self.data_range(page, PAGE as usize)?;
        Some(HostPage {
            base: self.data[offset..].as_ptr() as usize,
            watch: &self.watch[offset / PAGE as usize] as *const AtomicU32 as usize,
        })
    }
    fn host_mapping(&self) -> Option<(u64, u64)> {
        Some((self.identity, DATA))
    }
    fn watch_code(&mut self, address: u64) -> Option<u32> {
        self.code.watch_code(address)
    }
    fn watch_holds(&self, address: u64, word: u32) -> bool {
        self.code.watch_holds(address, word)
    }
    fn ended_code(&self) -> u64 {
        self.code.ended_code()
    }
    fn code_stamp(&self, address: u64, len: usize) -> Option<CodeStamp> {
        self.code.code_stamp(address, len)
    }
    fn code_bytes(&self, address: u64, bytes: &mut [u8]) -> bool {
        self.code.code_bytes(address, bytes)
    }
}

/// The program of one CPU, with `barrier` between its store and its load.
/// X0 is its own flags, X1 the flags of the other CPU, X2 its loaded
/// values, X3 the count of rounds, X4 its turn word, X5 that of the other.
///
/// ```text
///  0: add  x6, x6, #1          // the round
///  4: str  x6, [x4]            // my turn
///  8: ldr  x7, [x5]            // wait for the other CPU's turn
///  c: cmp  x7, x6
/// 10: b.lo 8
/// 14: movz x8, #1
/// 18: str  x8, [x0, x6, lsl #3]
/// 1c: <barrier>
/// 20: ldr  x9, [x1, x6, lsl #3]
/// 24: str  x9, [x2, x6, lsl #3]
/// 28: cmp  x6, x3
/// 2c: b.ne 0
/// 30: hvc  #0
/// ```
fn program(barrier: u32) -> Vec<u32> {
    let words = vec![
        0x9100_04c6,
        0xf900_0086,
        0xf940_00a7,
        0xeb06_00ff,
        0x54ff_ffc3,
        0xd280_0028,
        0xf826_7808,
        barrier,
        0xf866_7829,
        0xf826_7849,
        0xeb03_00df,
        0x54ff_fea1,
        0xd400_0002,
    ];
    let expected = [
        Record::ADDXri,
        Record::STRXui,
        Record::LDRXui,
        Record::SUBSXrs,
        Record::Bcc,
        Record::MOVZXi,
        Record::STRXroX,
        Record::LDRXroX,
        Record::STRXroX,
        Record::SUBSXrs,
        Record::Bcc,
        Record::HVC,
    ];
    let decoded: Vec<_> = words
        .iter()
        .enumerate()
        .filter(|(at, _)| *at != 7)
        .map(|(_, word)| decode(*word).map(|decoded| decoded.record))
        .collect();
    assert_eq!(decoded, expected.map(Some));
    words
}

/// Run the SB test with `barrier` on two CPUs that run their blocks as
/// `runner` says, on two threads. The count of rounds where both loads
/// read 0.
fn both_read_zero(barrier: u32, runner: Runner) -> u64 {
    let memory = Racy::new(&program(barrier));
    let start = Arc::new(std::sync::Barrier::new(2));
    let threads: Vec<_> = [0, 1]
        .into_iter()
        .map(|me| {
            let other = 1 - me;
            let mut cpu = Cpu::new(memory.clone(), State::reset(BASE));
            runner.apply(&mut cpu);
            for (register, value) in [
                (0, FLAGS[me]),
                (1, FLAGS[other]),
                (2, LOADED[me]),
                (3, ROUNDS),
                (4, TURNS[me]),
                (5, TURNS[other]),
            ] {
                cpu.state.set_x(register, value);
            }
            let start = start.clone();
            std::thread::spawn(move || {
                start.wait();
                let stop = cpu.run(u64::MAX);
                // A CPU that stopped anywhere else lets the other one run
                // to its end: its turn is past every round.
                cpu.memory
                    .write(TURNS[me], &u64::MAX.to_le_bytes())
                    .unwrap();
                (stop, cpu.state.x(6), cpu.taken.is_some())
            })
        })
        .collect();
    for thread in threads {
        let (stop, round, taken) = thread.join().unwrap();
        assert!(
            matches!(stop, Stop::Hypercall { pc, .. } if pc == BASE + 0x30) && !taken,
            "{stop:?}"
        );
        assert_eq!(round, ROUNDS);
    }
    let mut zero = 0;
    for round in 1..=ROUNDS {
        let loaded = [0, 1].map(|cpu| memory.word(LOADED[cpu] + round * 8));
        assert!(loaded.iter().all(|value| *value <= 1), "{loaded:?}");
        assert_eq!(memory.word(FLAGS[0] + round * 8), 1);
        assert_eq!(memory.word(FLAGS[1] + round * 8), 1);
        zero += u64::from(loaded == [0, 0]);
    }
    zero
}

#[test]
fn a_barrier_of_stores_before_loads_forbids_both_loads_reading_zero() {
    for runner in [Runner::Interpreter, Runner::Jit] {
        for (name, barrier) in [
            ("dmb ish", DMB_ISH),
            ("dmb sy", DMB_SY),
            ("dsb ish", DSB_ISH),
            ("dsb sy", DSB_SY),
            ("dsb ishst", DSB_ISHST),
        ] {
            assert_eq!(both_read_zero(barrier, runner), 0, "{name} on {runner:?}");
        }
    }
}

/// The other half of the proof, kept out of the merge bar because it rests
/// on the store buffer of the host: without a fence (`nop`, and `dmb
/// ishst`, which orders stores only) an x86 host gives the forbidden
/// outcome. `cargo test --release --test litmus -- --ignored --nocapture`.
#[test]
#[ignore = "shows the store buffer of an x86 host, which a test may not count on"]
fn without_a_fence_an_x86_host_lets_both_loads_read_zero() {
    for runner in [Runner::Interpreter, Runner::Jit] {
        for (name, barrier) in [("nop", NOP), ("dmb ishst", DMB_ISHST), ("dmb ish", DMB_ISH)] {
            let zero = both_read_zero(barrier, runner);
            println!("{name} on {runner:?}: {zero} of {ROUNDS} rounds read 0 twice");
        }
    }
    assert!(both_read_zero(NOP, Runner::Jit) > 0);
}
