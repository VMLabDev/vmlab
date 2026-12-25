//! The rules of the store that the CPUs share, each with its test (macos-m1
//! cards #3124 and #3145).

use super::*;
use crate::oracle::asm;
use crate::shootdown::Shootdown;
use std::collections::BTreeSet;
use std::sync::Barrier;
use std::time::{Duration, Instant};
use vmlab_hv_tcg::FlatMemory;

const BASE: u64 = 0x4000_0000;
const SIZE: usize = 0x4_0000;
/// Pages for a function that changes, for data, and for tables.
const FUNCTION: u64 = BASE + 0x3_0000;
const DATA: u64 = BASE + 0x3_1000;
const ROOT: u64 = BASE + 0x3_2000;
/// `b .+4` and `str w8, [x4]`.
const ONWARD: u32 = 0x1400_0001;
const STR_W8_X4: u32 = 0xb900_0088;
const HVC: u32 = 0xd400_0002;

struct Ram {
    flat: FlatMemory,
    /// The pages that hold code, and those that a write ended, in order.
    code: BTreeSet<u64>,
    ended: Vec<u64>,
    /// Once, after the word at the first address is read: another CPU writes
    /// the word at the second.
    strike: Option<(u64, u64, u32)>,
}

/// The RAM of a machine as one of its CPUs reaches it. It names the pages
/// whose code a write ended.
struct Common {
    ram: Arc<Mutex<Ram>>,
    /// The writes of this CPU that ended code.
    own: u64,
}

impl Common {
    fn new(words: &[u32]) -> Self {
        let mut data = vec![0u8; SIZE];
        data[..words.len() * 4].copy_from_slice(&asm::bytes(words));
        Self {
            ram: Arc::new(Mutex::new(Ram {
                flat: FlatMemory::new(BASE, data),
                code: BTreeSet::new(),
                ended: Vec::new(),
                strike: None,
            })),
            own: 0,
        }
    }

    fn handle(&self) -> Self {
        Self {
            ram: self.ram.clone(),
            own: 0,
        }
    }

    /// A write of a device, or of another CPU.
    fn put(&self, address: u64, words: &[u32]) {
        self.handle().write(address, &asm::bytes(words)).unwrap();
    }

    /// The first half of a write of another CPU into code: the watch word is
    /// even, and the page is not named and no mail is posted yet. `name` is
    /// the second half.
    fn put_unnamed(&self, address: u64, words: &[u32]) {
        let mut ram = lock(&self.ram);
        ram.flat.write(address, &asm::bytes(words)).unwrap();
        assert!(ram.code.remove(&(address & !0xfff)), "no code there");
    }

    fn name(&self, address: u64) {
        lock(&self.ram).ended.push(address & !0xfff);
    }
}

impl Memory for Common {
    fn read(&mut self, address: u64, bytes: &mut [u8]) -> vmlab_hv_tcg::Result<()> {
        let strike = {
            let mut ram = lock(&self.ram);
            ram.flat.read(address, bytes)?;
            ram.strike.take_if(|strike| strike.0 == address)
        };
        if let Some((_, to, word)) = strike {
            self.put(to, &[word]);
        }
        Ok(())
    }
    fn write(&mut self, address: u64, bytes: &[u8]) -> vmlab_hv_tcg::Result<()> {
        let mut ram = lock(&self.ram);
        ram.flat.write(address, bytes)?;
        if ram.code.remove(&(address & !0xfff)) {
            ram.ended.push(address & !0xfff);
            self.own += 1;
        }
        Ok(())
    }
    fn generation(&self) -> u64 {
        lock(&self.ram).flat.generation()
    }
    fn code_stamp(&self, address: u64, len: usize) -> Option<CodeStamp> {
        lock(&self.ram).flat.code_stamp(address, len)
    }
    fn ram_bounds(&self, address: u64) -> Option<(u64, u64)> {
        lock(&self.ram).flat.ram_bounds(address)
    }
    fn load_reserved(&mut self, address: u64, bytes: &mut [u8]) -> vmlab_hv_tcg::Result<u64> {
        lock(&self.ram).flat.load_reserved(address, bytes)
    }
    fn store_conditional(
        &mut self,
        address: u64,
        bytes: &[u8],
        generation: u64,
    ) -> vmlab_hv_tcg::Result<bool> {
        lock(&self.ram)
            .flat
            .store_conditional(address, bytes, generation)
    }
    fn transaction_lock(&self) -> Option<Arc<parking_lot::ReentrantMutex<()>>> {
        lock(&self.ram).flat.transaction_lock()
    }
    fn host_mapping(&self) -> Option<(u64, u64)> {
        lock(&self.ram).flat.host_mapping()
    }
    fn watch_code(&mut self, address: u64) -> Option<u32> {
        let mut ram = lock(&self.ram);
        let word = ram.flat.watch_code(address)?;
        ram.code.insert(address & !0xfff);
        Some(word)
    }
    fn watch_holds(&self, address: u64, word: u32) -> bool {
        lock(&self.ram).flat.watch_holds(address, word)
    }
    fn ended_code(&self) -> u64 {
        self.own
    }
    fn code_ends(&self) -> Option<u64> {
        Some(lock(&self.ram).ended.len() as u64)
    }
    fn code_ended_since(&self, count: u64, pages: &mut Vec<u64>) -> Option<u64> {
        let ram = lock(&self.ram);
        pages.extend(&ram.ended[count as usize..]);
        Some(ram.ended.len() as u64)
    }
    fn holds_code(&self, address: u64) -> Option<bool> {
        Some(lock(&self.ram).code.contains(&(address & !0xfff)))
    }
}

struct Machine {
    memory: Common,
    store: Arc<SharedCode>,
    shootdown: Arc<Shootdown>,
}

impl Machine {
    fn new(cpus: usize, words: &[u32]) -> Self {
        Self::with_region(16 << 20, cpus, words)
    }

    fn with_region(bytes: usize, cpus: usize, words: &[u32]) -> Self {
        let memory = Common::new(words);
        let mapping = memory.host_mapping().unwrap();
        Self {
            memory,
            store: SharedCode::new(bytes, cpus, mapping).unwrap(),
            shootdown: Arc::new(Shootdown::new(cpus)),
        }
    }

    /// The CPU `id`, which starts at `BASE`.
    fn cpu(&self, id: usize) -> Cpu<Common> {
        self.cpu_of(id, State::reset(BASE))
    }

    /// The CPU `id` with `state`.
    fn cpu_of(&self, id: usize, state: State) -> Cpu<Common> {
        let mut cpu = Cpu::new(self.memory.handle(), state);
        cpu.set_jit(true).unwrap();
        cpu.set_jit_counting(true);
        cpu.set_superblocks(false);
        cpu.set_code_pages(true);
        cpu.shootdown = Some((self.shootdown.clone(), id));
        assert!(cpu.share_code(&self.store, id).unwrap());
        cpu
    }

    fn records(&self) -> usize {
        self.store.entries.load(Ordering::SeqCst)
    }

    /// The slots that are not empty.
    fn slots(&self) -> usize {
        let used = |slot: &&AtomicU64| slot.load(Ordering::SeqCst) != 0;
        let buckets = self.store.buckets().iter();
        buckets
            .flat_map(|bucket| &bucket.slots)
            .filter(used)
            .count()
    }
}

/// Run from `pc` to the next `HVC`.
fn call(cpu: &mut Cpu<Common>, pc: u64) {
    cpu.state.set_pc(pc);
    let stop = cpu.run(1 << 32);
    assert!(matches!(stop, Stop::Hypercall { .. }), "{stop:?}");
}

/// `add x0, x0, #1 ; b .+4`, `blocks` times, and `hvc`.
fn chain(blocks: usize) -> Vec<u32> {
    let mut words = [asm::add(0, 0, 1), ONWARD].repeat(blocks);
    words.push(HVC);
    words
}

/// Wait until `done`, at most 20 s.
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(20), "{what}");
        std::thread::yield_now();
    }
}

/// W1: eight threads want the same blocks at the same time, and each block is
/// compiled once.
#[test]
fn cpus_that_want_one_block_compile_it_once() {
    const BLOCKS: usize = 300;
    let machine = Machine::new(8, &chain(BLOCKS));
    let start = Barrier::new(8);
    let counts: Vec<_> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..8)
            .map(|id| {
                let (machine, start) = (&machine, &start);
                scope.spawn(move || {
                    let mut cpu = machine.cpu(id);
                    start.wait();
                    call(&mut cpu, BASE);
                    assert_eq!(cpu.state.x(0), BLOCKS as u64);
                    cpu.jit_counts()
                })
            })
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    let published: u64 = counts.iter().map(|c| c.shared.published).sum();
    let compiled: u64 = counts.iter().map(|c| c.compiled).sum();
    // The last block is `hvc` alone.
    assert_eq!(published, BLOCKS as u64 + 1);
    assert_eq!(compiled, published);
    assert_eq!(machine.store.distinct.load(Ordering::SeqCst), published);
    assert_eq!(machine.records() as u64, published);
}

/// W2: a CPU that waits for the claim of another takes its mail, so that the
/// one that holds the claim can wait for that. After the claim it goes on.
#[test]
fn a_cpu_that_waits_for_a_claim_takes_its_mail() {
    let machine = Machine::new(2, &chain(2));
    let mut holder = machine.cpu(0);
    holder.join_machine();
    holder.enter_shared();
    let key = holder
        .shared
        .as_ref()
        .unwrap()
        .key(BASE, holder.state.context);
    let Claimed::Mine(claim) = machine.store.claim(0, &key, |_| false) else {
        panic!("the claim of the first CPU");
    };
    std::thread::scope(|scope| {
        let waiter = scope.spawn(|| {
            let mut cpu = machine.cpu(1);
            call(&mut cpu, BASE);
            (cpu.state.x(0), cpu.jit_counts())
        });
        let busy = &machine.store.cpus[1].busy;
        until("the waiter runs", || busy.load(Ordering::SeqCst));
        for _ in 0..100 {
            machine.shootdown.post(0, Invalidation::CodePage(BASE));
            until("the waiter takes its mail", || {
                !machine.shootdown.outstanding(0)
            });
        }
        assert!(!waiter.is_finished());
        assert_eq!(machine.records(), 0);
        // W3: the claim is given back, and the waiter compiles the block.
        drop(claim);
        let (sum, counts) = waiter.join().unwrap();
        assert_eq!(sum, 2);
        assert_eq!(counts.shared.published, 3);
        assert_eq!(counts.shared.claims.count, 1, "{counts:?}");
        assert!(counts.shared.claims.ns > 0);
    });
    holder.exit_shared();
}

/// W3: a compile that ends in a fault of the fetch gives its claim back, and
/// the next CPU gets its own exception.
#[test]
fn a_claim_that_ends_in_a_fault_is_free_again() {
    let machine = Machine::new(2, &[]);
    for id in 0..2 {
        let mut cpu = machine.cpu(id);
        cpu.state.system.regs[reg::VBAR_EL1] = BASE + 0x1000;
        machine.memory.put(BASE + 0x1200, &[HVC]);
        call(&mut cpu, 0x1000);
        assert_eq!(cpu.exceptions, 1, "cpu {id}");
        assert_eq!(cpu.state.system.regs[reg::FAR_EL1], 0x1000, "cpu {id}");
        // The block of the vector alone.
        assert_eq!((machine.records(), machine.slots()), (1, 1), "cpu {id}");
    }
}

/// W3: a block that the emitter refused is in the store without code, and
/// each CPU runs it in the interpreter.
#[test]
fn a_block_without_code_runs_in_the_interpreter_of_each_cpu() {
    let machine = Machine::new(2, &chain(0));
    machine.memory.put(BASE, &[asm::movz(1, 7, 0), HVC]);
    let mut first = machine.cpu(0);
    first.enter_shared();
    let key = first
        .shared
        .as_ref()
        .unwrap()
        .key(BASE, first.state.context);
    let Claimed::Mine(claim) = machine.store.claim(0, &key, |_| false) else {
        panic!("the claim of the first CPU");
    };
    let mut block = first.translate(BASE, false).ok().unwrap();
    block.class = key.class;
    block.refused = true;
    claim.publish(block);
    first.exit_shared();
    for id in 0..2 {
        let mut cpu = machine.cpu(id);
        call(&mut cpu, BASE);
        assert_eq!(cpu.state.x(1), 7);
        let counts = cpu.jit_counts();
        assert_eq!((counts.refused_runs, counts.compiled), (1, 0));
        assert_eq!(counts.interpreted_instructions, 2);
    }
    assert_eq!(machine.records(), 1);
}

/// F1: while CPUs put blocks into the store and a writer ends them again, a
/// lookup finds a whole record of the key that it asked for, or none.
#[test]
fn a_lookup_never_sees_half_a_block() {
    // `movz x1, #n ; movz x2, #n ; b .+4`, with one `n` for a block.
    const BLOCKS: u64 = 64;
    let block = |n: u16| [asm::movz(1, n, 0), asm::movz(2, n, 0)];
    let mut words = Vec::new();
    for _ in 0..BLOCKS {
        words.extend(block(0));
        words.extend([ONWARD, asm::NOP]);
    }
    // Each block goes over its `nop`.
    for word in words.iter_mut().filter(|word| **word == ONWARD) {
        *word = 0x1400_0002;
    }
    words.push(HVC);
    let machine = Machine::new(6, &words);
    let done = AtomicBool::new(false);
    let key = {
        let mut cpu = machine.cpu(0);
        cpu.enter_shared();
        let key = cpu.shared.as_ref().unwrap().key(BASE, cpu.state.context);
        cpu.exit_shared();
        key
    };
    let found: u64 = std::thread::scope(|scope| {
        for id in 0..3 {
            let (machine, done) = (&machine, &done);
            scope.spawn(move || {
                let mut cpu = machine.cpu(id);
                while !done.load(Ordering::SeqCst) {
                    call(&mut cpu, BASE);
                    assert_eq!(cpu.state.x(1), cpu.state.x(2));
                }
            });
        }
        let readers: Vec<_> = (3..6)
            .map(|id| {
                let (machine, done) = (&machine, &done);
                scope.spawn(move || {
                    // Nothing empties the store here: the place says only
                    // that the thread reads it.
                    machine.store.cpus[id].busy.store(true, Ordering::SeqCst);
                    let mut found = 0u64;
                    let mut n = id as u64;
                    while !done.load(Ordering::SeqCst) {
                        n = n.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
                        let at = (n >> 33) % BLOCKS;
                        let key = Key {
                            phys: BASE + 16 * at,
                            ..key
                        };
                        let Some(block) = machine.store.find(&key) else {
                            continue;
                        };
                        assert_eq!(Key::of(block), key);
                        let words = block.words();
                        assert_eq!(words.len(), 3, "{words:x?}");
                        assert_eq!(words[0] + 1, words[1], "{words:x?}");
                        assert!(block.code.is_some_and(|code| code.bytes > 0));
                        assert_eq!(block.instructions, 3);
                        found += 1;
                    }
                    machine.store.cpus[id].busy.store(false, Ordering::SeqCst);
                    found
                })
            })
            .collect();
        let started = Instant::now();
        let mut n = 0u16;
        while started.elapsed() < Duration::from_secs(2) {
            n = n.wrapping_add(1);
            let at = u64::from(n) % BLOCKS;
            // Both words of a block in one write.
            machine.memory.put(BASE + 16 * at, &block(n));
            machine.shootdown.post_code(5);
            std::thread::sleep(Duration::from_micros(200));
        }
        done.store(true, Ordering::SeqCst);
        readers.into_iter().map(|t| t.join().unwrap()).sum()
    });
    assert!(found > 1000, "{found} records found");
    let distinct = machine.store.distinct.load(Ordering::SeqCst);
    assert!(distinct > 2 * BLOCKS, "{distinct} blocks");
}

/// The parts of a record that a CPU with its own cache changes stay as they
/// are in the store: K3 checks a block on two CPUs, each run by run, and
/// plain runs, a fault and a run that the budget stops follow.
#[test]
fn no_run_changes_a_record_of_the_store() {
    // ldr x3, [x5] ; add x0, x0, #1 ; hvc
    let machine = Machine::new(2, &[0xf940_00a3, asm::add(0, 0, 1), HVC]);
    let marks = |block: &Compiled| {
        assert!(block.kept.is_none());
        (
            (block.epoch, block.checks, block.refused),
            (
                block.watch,
                block.class,
                block.code.map(|code| code.address),
            ),
        )
    };
    let mut cpus = [machine.cpu(0), machine.cpu(1)];
    let mut before = None;
    for (id, cpu) in cpus.iter_mut().enumerate() {
        cpu.set_jit_check(true).unwrap();
        cpu.set_jit_check_runs(3);
        cpu.state.set_x(5, DATA);
        cpu.state.system.regs[reg::VBAR_EL1] = BASE + 0x1000;
        machine.memory.put(BASE + 0x1200, &[HVC]);
        for run in 1..=5 {
            call(cpu, BASE);
            assert_eq!(cpu.state.x(0), run);
            let key = cpu.shared.as_ref().unwrap().key(BASE, cpu.state.context);
            let now = marks(machine.store.find(&key).unwrap());
            assert_eq!(*before.get_or_insert(now), now, "cpu {id}, run {run}");
        }
        let counts = cpu.jit_counts();
        assert_eq!((counts.checked_runs, counts.compiled_runs), (3, 2));
        // The load leaves the block through a fault.
        cpu.state.set_x(5, 0x1000);
        call(cpu, BASE);
        assert_eq!((cpu.exceptions, cpu.state.x(0)), (1, 5));
        let key = cpu.shared.as_ref().unwrap().key(BASE, cpu.state.context);
        assert_eq!(marks(machine.store.find(&key).unwrap()), before.unwrap());
    }
}

/// I2: another CPU writes into the page of a block while this one reads its
/// code. The block runs once, and never goes into the store.
#[test]
fn a_block_whose_page_was_written_during_its_compile_is_never_published() {
    // movz x1, #1 ; add x0, x0, #1 ; hvc
    let machine = Machine::new(2, &[asm::movz(1, 1, 0), asm::add(0, 0, 1), HVC]);
    let mut cpu = machine.cpu(0);
    lock(&machine.memory.ram).strike = Some((BASE + 4, BASE, asm::movz(1, 2, 0)));
    call(&mut cpu, BASE);
    assert!(lock(&machine.memory.ram).strike.is_none());
    assert_eq!(cpu.state.x(1), 1, "the block of the old code");
    assert_eq!(cpu.jit_counts().unpublished, 1);
    assert_eq!((machine.records(), machine.slots()), (0, 0));
    // The new code runs on both, compiled once.
    let mut other = machine.cpu(1);
    for cpu in [&mut cpu, &mut other] {
        call(cpu, BASE);
        assert_eq!(cpu.state.x(1), 2);
    }
    assert_eq!(machine.records(), 1);
    assert_eq!(other.jit_counts().shared.published, 0);
}

/// I1, I3: a CPU stores into the block that it runs, which another CPU
/// compiled. The rest of the block is the new code, and the other CPU runs
/// it too.
#[test]
fn a_store_into_the_block_that_runs_ends_it_when_another_cpu_compiled_it() {
    // str w8, [x4] ; movz x1, #1 ; hvc
    let machine = Machine::new(2, &[STR_W8_X4, asm::movz(1, 1, 0), HVC]);
    let mut first = machine.cpu(0);
    first.state.set_x(4, DATA);
    call(&mut first, BASE);
    assert_eq!(first.state.x(1), 1);
    let mut second = machine.cpu(1);
    second.state.set_x(4, DATA);
    call(&mut second, BASE);
    assert_eq!(second.jit_counts().shared.published, 0);
    second.state.set_x(4, BASE + 4);
    second.state.set_x(8, asm::movz(1, 2, 0).into());
    call(&mut second, BASE);
    assert_eq!(second.state.x(1), 2, "old code after the store");
    assert!(second.jit_counts().machine.code_mails > 0);
    call(&mut first, BASE);
    assert_eq!(first.state.x(1), 2, "old code on the other CPU");
}

/// The program of the two tests below: `str w8, [x4] ; b .+4 ; blr x2 ; hvc`,
/// with `movz x1, #1 ; ret` in the function that it calls.
fn caller(machine: &Machine, id: usize) -> Cpu<Common> {
    let mut cpu = machine.cpu(id);
    cpu.state.set_x(2, FUNCTION);
    cpu.state.set_x(4, DATA);
    for _ in 0..3 {
        call(&mut cpu, BASE);
        assert_eq!(cpu.state.x(1), 1);
    }
    cpu
}

fn with_function() -> Machine {
    let machine = Machine::new(2, &[STR_W8_X4, ONWARD, asm::blr(2), HVC]);
    machine
        .memory
        .put(FUNCTION, &[asm::movz(1, 1, 0), asm::RET]);
    machine
}

/// I4: a device writes into the code of a function that both CPUs have in
/// their jump caches. Each runs the new code at its next run.
#[test]
fn a_device_write_ends_the_block_on_every_cpu() {
    let machine = with_function();
    let mut cpus = [caller(&machine, 0), caller(&machine, 1)];
    let hits = cpus[1].jit_counts().jump_hits;
    assert!(hits > 0, "the function is not in the jump cache");
    machine.memory.put(FUNCTION, &[asm::movz(1, 2, 0)]);
    for cpu in &mut cpus {
        let whole = cpu.jit_counts().epochs_whole;
        call(cpu, BASE);
        assert_eq!(cpu.state.x(1), 2);
        assert_eq!(cpu.jit_counts().epochs_whole, whole);
    }
    let replaced: u64 = cpus.iter().map(|c| c.jit_counts().shared.replaced).sum();
    assert_eq!(replaced, 1, "the function is compiled once more");
}

/// D2 of card #3131: a write of another CPU has made the watch word of a page
/// even, and has not named the page or posted its mail yet. A CPU that took a
/// block of the page from the store, and compiled none there, stores into it
/// and calls it. It must run its own store. The watch word says no more that
/// the store hits code, and the block is in the jump cache.
#[test]
fn a_store_after_an_unnamed_write_ends_a_block_that_another_cpu_compiled() {
    let machine = with_function();
    drop(caller(&machine, 0));
    let mut cpu = caller(&machine, 1);
    assert_eq!(cpu.jit_counts().shared.published, 0);
    machine.memory.put_unnamed(FUNCTION, &[asm::movz(1, 2, 0)]);
    assert_eq!(machine.memory.holds_code(FUNCTION), Some(false));
    cpu.state.set_x(4, FUNCTION);
    cpu.state.set_x(8, asm::movz(1, 3, 0).into());
    call(&mut cpu, BASE);
    assert_eq!(cpu.state.x(1), 3, "code from before its own store");
    machine.memory.name(FUNCTION);
    call(&mut cpu, BASE);
    assert_eq!(cpu.state.x(1), 3);
}

/// Two mappings of the RAM, a gigabyte each: at its own address and one
/// gigabyte above.
const ALIAS: u64 = 1 << 30;

fn mapped(machine: &Machine, id: usize) -> Cpu<Common> {
    const BLOCK: u64 = 1 | 1 << 10;
    let mut memory = machine.memory.handle();
    for (index, descriptor) in [(1, BASE | BLOCK), (2, BASE | BLOCK)] {
        memory
            .write(ROOT + index * 8, &descriptor.to_le_bytes())
            .unwrap();
    }
    let mut cpu = machine.cpu(id);
    let regs = &mut cpu.state.system.regs;
    regs[reg::VBAR_EL1] = BASE + 0x1000;
    regs[reg::TTBR0_EL1] = ROOT;
    regs[reg::TTBR1_EL1] = ROOT;
    regs[reg::TCR_EL1] = 25 | 25 << 16 | 2 << 30 | 2 << 32;
    regs[reg::MAIR_EL1] = 0xff;
    regs[reg::SCTLR_EL1] |= sctlr::M;
    cpu.state.refresh();
    cpu
}

/// I6: one block runs at two virtual addresses. A `TLBI` of one CPU leaves
/// it in the store, and the other CPU goes on without a compile.
#[test]
fn one_block_runs_at_two_addresses_and_a_tlbi_of_one_cpu_leaves_the_other() {
    let machine = Machine::new(2, &chain(3));
    let mut cpus = [mapped(&machine, 0), mapped(&machine, 1)];
    call(&mut cpus[0], BASE);
    let blocks = machine.records();
    call(&mut cpus[0], BASE + ALIAS);
    call(&mut cpus[1], BASE + ALIAS);
    call(&mut cpus[1], BASE);
    assert_eq!(machine.records(), blocks);
    // tlbi vmalle1 ; hvc
    machine.memory.put(DATA, &[asm::sys(0x0438, 31), HVC]);
    call(&mut cpus[0], DATA);
    let blocks = machine.records();
    for cpu in &mut cpus {
        call(cpu, BASE);
        call(cpu, BASE + ALIAS);
    }
    assert_eq!(cpus.each_ref().map(|cpu| cpu.state.x(0)), [12, 12]);
    assert_eq!(machine.records(), blocks);
    let published = cpus.each_ref().map(|c| c.jit_counts().shared.published);
    assert_eq!(published, [blocks as u64, 0]);
}

/// A side exit of a superblock goes to the next block through the jump cache:
/// no jump is linked, and a return to the loop would lift the block again
/// each time. It leaves in the context of its block, and the end of this one
/// in another.
#[test]
fn a_side_exit_goes_on_through_the_jump_cache() {
    let machine = Machine::new(
        1,
        &[
            0x9100_04a5, // add x5, x5, #1
            0x3600_0085, // tbz w5, #0, +16: past the first msr
            0xd500_40bf, // msr spsel, #0
            0x9100_43ff, // add sp, sp, #16: SP_EL0
            0xd500_41bf, // msr spsel, #1
            0x9100_83ff, // add sp, sp, #32: SP_EL1
            0xd538_4202, // mrs x2, spsel
            0x17ff_fff9, // b -28
        ],
    );
    let mut cpu = machine.cpu(0);
    cpu.set_superblocks(true);
    cpu.state.slots[slot::SP_EL0] = 0x1000;
    cpu.state.slots[slot::SP_EL1] = 0x2_0000;
    // A round of 8, and one of 5 that takes the side exit, 200 times.
    assert_eq!(cpu.run(200 * 13), Stop::Budget);
    assert_eq!(cpu.state.slots[slot::SP_EL0], 0x1000 + 16 * 200);
    assert_eq!(cpu.state.slots[slot::SP_EL1], 0x2_0000 + 32 * 400);
    assert_eq!((cpu.state.x(5), cpu.state.pc()), (400, BASE));
    let counts = cpu.jit_counts();
    assert!(counts.side_exits > 0, "no superblock");
    assert_eq!(counts.lifted_again, 0);
    assert!(counts.compiled_runs < 50, "{} runs", counts.compiled_runs);
}

/// I7: a page loses its right to execute at one address. The CPU that sees
/// it takes the fault, and the blocks stay for the address that has it.
#[test]
fn a_page_that_loses_execute_faults_on_its_cpu_and_the_blocks_stay() {
    let machine = Machine::new(1, &chain(3));
    machine.memory.put(BASE + 0x1200, &[HVC]);
    machine.memory.put(DATA, &[asm::sys(0x0438, 31), HVC]);
    let mut cpu = mapped(&machine, 0);
    call(&mut cpu, BASE + ALIAS);
    call(&mut cpu, BASE + ALIAS);
    let descriptor = BASE | 1 | 1 << 10 | 1 << 53;
    cpu.memory
        .write(ROOT + 2 * 8, &descriptor.to_le_bytes())
        .unwrap();
    call(&mut cpu, DATA);
    let compiled = cpu.jit_counts().shared.published;
    assert_eq!(cpu.exceptions, 0);
    call(&mut cpu, BASE + ALIAS);
    assert_eq!(cpu.exceptions, 1, "it ran without the right");
    assert_eq!(cpu.state.system.regs[reg::FAR_EL1], BASE + ALIAS);
    cpu.state.system.regs[reg::ESR_EL1] = 0;
    call(&mut cpu, BASE);
    assert_eq!(cpu.state.x(0), 9);
    // The block of the vector is new, and no other.
    assert_eq!(cpu.jit_counts().shared.published, compiled + 1);
}

/// I9: a CPU gets another state. While no CPU runs, that empties the store,
/// as a restore needs it. While another one runs, the store stays.
#[test]
fn another_state_empties_the_store_of_a_paused_machine() {
    let machine = Machine::new(2, &chain(3));
    let mut cpus = [machine.cpu(0), machine.cpu(1)];
    for cpu in &mut cpus {
        call(cpu, BASE);
    }
    // PSCI `CPU_ON` of another CPU leaves the blocks.
    cpus[0].start(State::reset(BASE));
    assert_eq!(machine.records(), 4);
    let other = &machine.store.cpus[1].busy;
    other.store(true, Ordering::SeqCst);
    cpus[0].replace_state(State::reset(BASE));
    assert_eq!(machine.records(), 4);
    other.store(false, Ordering::SeqCst);
    // The memory of the snapshot, behind the back of the watch words.
    cpus[0].replace_state(State::reset(BASE));
    assert_eq!((machine.records(), machine.slots()), (0, 0));
    for cpu in &mut cpus {
        cpu.state.set_x(0, 0);
        call(cpu, BASE);
        assert_eq!(cpu.state.x(0), 3);
    }
    assert_eq!(cpus[1].jit_counts().shared.published, 0);
    assert_eq!(cpus[0].jit_counts().shared.emptied, 1);
}

/// The region and the store are full, again and again, while eight CPUs run:
/// one stops the others, empties both, and all go on with the right results.
/// A ninth CPU is halted all the time. Nobody waits for it, and it holds
/// nothing of before when it runs again.
#[test]
fn eight_cpus_go_on_when_the_region_is_full() {
    const BLOCKS: usize = 4000;
    const PASSES: u64 = 4;
    let machine = Machine::with_region(1 << 20, 9, &chain(BLOCKS));
    let mut halted = machine.cpu(8);
    call(&mut halted, BASE + 8 * (BLOCKS as u64 - 2));
    assert_eq!(halted.state.x(0), 2);
    let start = Barrier::new(8);
    let counts: Vec<_> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..8)
            .map(|id| {
                let (machine, start) = (&machine, &start);
                scope.spawn(move || {
                    let mut cpu = machine.cpu(id);
                    start.wait();
                    for pass in 1..=PASSES {
                        call(&mut cpu, BASE);
                        assert_eq!(cpu.state.x(0), pass * BLOCKS as u64);
                    }
                    cpu.jit_counts()
                })
            })
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    let emptied = counts.iter().map(|c| c.shared.emptied).max().unwrap();
    assert!(emptied >= 2, "{emptied} times emptied");
    let stops: u64 = counts.iter().map(|c| c.shared.stops.count).sum();
    assert!(stops >= emptied);
    assert_eq!(counts.iter().map(|c| c.refused).sum::<u64>(), 0);
    halted.state.set_x(0, 0);
    call(&mut halted, BASE);
    assert_eq!(halted.state.x(0), BLOCKS as u64);
}

/// Rule 6 of the card: a CPU that keeps its accesses, as one in lockstep
/// does, has a cache of its own, from the start or from when it begins to.
/// The others go on with the store.
#[test]
fn a_cpu_that_keeps_its_accesses_has_a_cache_of_its_own() {
    let machine = Machine::new(3, &[STR_W8_X4, asm::add(0, 0, 1), HVC]);
    let mut cpus = [machine.cpu(0), machine.cpu(1)];
    for cpu in &mut cpus {
        cpu.state.set_x(4, DATA);
        call(cpu, BASE);
    }
    cpus[1].log_accesses(true);
    call(&mut cpus[1], BASE);
    assert!(cpus[0].shares_code() && !cpus[1].shares_code());
    assert_eq!(cpus[1].take_accesses().len(), 1);
    assert_eq!(cpus[1].state.x(0), 2);
    assert!(cpus[1].blocks.entries.iter().flatten().count() > 0);
    let mut late = machine.cpu(2);
    late.set_jit(false).unwrap();
    late.set_jit(true).unwrap();
    late.log_accesses(true);
    assert!(!late.share_code(&machine.store, 2).unwrap());
    call(&mut cpus[0], BASE);
    assert_eq!(cpus[0].state.x(0), 2);
    assert_eq!(
        (
            machine.records(),
            machine.store.generation.load(Ordering::SeqCst)
        ),
        (1, 1)
    );
}

/// CPUs whose blocks are compiled in another way do not run each other's.
#[test]
fn cpus_of_two_classes_have_blocks_of_their_own() {
    let machine = Machine::new(2, &chain(3));
    let mut cpus = [machine.cpu(0), machine.cpu(1)];
    cpus[1].set_superblocks(true);
    for cpu in &mut cpus {
        call(cpu, BASE);
        assert_eq!(cpu.state.x(0), 3);
    }
    // Four blocks, and one that joins all of them.
    assert_eq!(machine.records(), 5);
    assert_eq!(cpus[1].jit_counts().shared.published, 1);
}

/// Card #3170: a pointer is signed and checked by a call that names no block
/// and no CPU, so the code that one CPU compiled gives another one the same,
/// with a key of its own.
#[test]
fn a_cpu_signs_and_checks_with_the_code_that_another_compiled() {
    use crate::helpers::pauth::{self, Key, Operation};
    use crate::sysreg::{self, APPLE_M1_ICESTORM, reg};
    const POINTER: u64 = 0x0000_7000_1234_5678;
    // pacia x16, x17 ; mov x1, x16 ; autia x16, x17 ; b .
    let machine = Machine::new(2, &[0xdac1_0230, 0xaa10_03e1, 0xdac1_1230, 0x1400_0000]);
    let mut published = Vec::new();
    for id in 0..2 {
        let mut cpu = machine.cpu_of(id, State::reset_as(BASE, &APPLE_M1_ICESTORM));
        let regs = &mut cpu.state.system.regs;
        regs[sysreg::index("APIAKeyLo_EL1")] = 0x1111 << (8 * id);
        regs[sysreg::index("APIAKeyHi_EL1")] = 0x2222;
        regs[reg::SCTLR_EL1] |= 1 << 31;
        regs[reg::TCR_EL1] = 16 | 16 << 16;
        cpu.state.refresh();
        cpu.state.set_x(16, POINTER);
        cpu.state.set_x(17, 0x77);
        let (signed, _) = pauth::run(&cpu.state, Operation::Add, Key::Ia, POINTER, 0x77);
        assert_ne!(signed, POINTER);
        let stop = cpu.run(100);
        assert!(matches!(stop, Stop::Budget), "{stop:?}");
        assert_eq!(cpu.state.pc(), BASE + 12);
        assert_eq!((cpu.state.x(1), cpu.state.x(16)), (signed, POINTER), "{id}");
        let counts = cpu.jit_counts();
        assert!(counts.compiled_runs > 0 && counts.refused == 0, "{id}");
        published.push(counts.shared.published);
    }
    assert!(published[0] > 0 && published[1] == 0, "{published:?}");
}
