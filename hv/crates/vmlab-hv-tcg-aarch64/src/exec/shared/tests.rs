//! The rules of the store that the CPUs share, each with its test (macos-m1
//! cards #3124 and #3145).

use super::*;
use crate::oracle::asm;
use crate::shootdown::Shootdown;
use std::collections::BTreeSet;
use std::sync::Barrier;
use std::time::{Duration, Instant};
use vmlab_hv_tcg::FlatMemory;

mod jumps;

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
/// `ldr x3, [x5]`.
const LDR_X3_X5: u32 = 0xf940_00a3;
/// The register of a device, and what it reads as.
const DEVICE: u64 = 0x0900_0000;
const ANSWER: u64 = 0x77;

/// A device that answers when the test lets it.
#[derive(Default)]
struct Device {
    asked: AtomicBool,
    answer: AtomicBool,
}

struct Ram {
    flat: FlatMemory,
    /// The pages that hold code, and those that a write ended, in order.
    code: BTreeSet<u64>,
    ended: Vec<u64>,
    /// Once, after the word at the first address is read: another CPU writes
    /// the words at the second.
    strike: Option<(u64, u64, Vec<u32>)>,
    /// The write of `strike` has only its first half (`Common::put_bytes`).
    half: bool,
    device: Arc<Device>,
    /// Once, when the word at the address is read.
    at_read: Option<(u64, AtRead)>,
}

type AtRead = Box<dyn FnOnce() + Send>;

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
                half: false,
                device: Arc::default(),
                at_read: None,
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

    /// The first half of a write as a CPU of a machine makes it straight into
    /// its RAM: the bytes are there, and the watch word is still odd.
    /// `end_bytes` is the second half, before the next instruction of the CPU
    /// that writes.
    fn put_bytes(&self, address: u64, words: &[u32]) {
        let mut ram = lock(&self.ram);
        let page = ram.flat.host_page(address & !0xfff).unwrap();
        let at = (page.base + (address & 0xfff) as usize) as *mut u8;
        let bytes = asm::bytes(words);
        // SAFETY: the page is of `ram`, whose lock is held, and the bytes stay
        // inside it.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), at, bytes.len()) };
    }

    fn end_bytes(&self, address: u64, words: usize) {
        let mut ram = lock(&self.ram);
        ram.flat.wrote_straight(address, words * 4);
        assert!(ram.code.remove(&(address & !0xfff)), "no code there");
        ram.ended.push(address & !0xfff);
    }
}

impl Memory for Common {
    fn read(&mut self, address: u64, bytes: &mut [u8]) -> vmlab_hv_tcg::Result<()> {
        let at_read = lock(&self.ram).at_read.take_if(|(at, _)| *at == address);
        if let Some((_, run)) = at_read {
            run();
        }
        let strike = {
            let mut ram = lock(&self.ram);
            ram.flat.read(address, bytes)?;
            let strike = ram.strike.take_if(|strike| strike.0 == address);
            strike.map(|strike| (strike, ram.half))
        };
        match strike {
            Some(((_, to, words), false)) => self.put(to, &words),
            Some(((_, to, words), true)) => self.put_bytes(to, &words),
            None => {}
        }
        Ok(())
    }
    fn read_device(
        &mut self,
        address: u64,
        bytes: &mut [u8],
        quiesce: &mut dyn vmlab_hv_tcg::Quiesce,
    ) -> vmlab_hv_tcg::Result<()> {
        if address != DEVICE {
            return self.read(address, bytes);
        }
        let device = lock(&self.ram).device.clone();
        quiesce.leave();
        device.asked.store(true, Ordering::SeqCst);
        until("the device answers", || {
            device.answer.load(Ordering::SeqCst)
        });
        quiesce.enter();
        bytes.copy_from_slice(&ANSWER.to_le_bytes()[..bytes.len()]);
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
        self.watch_new_code(address).map(|(word, _)| word)
    }
    fn watch_new_code(&mut self, address: u64) -> Option<(u32, bool)> {
        let mut ram = lock(&self.ram);
        let word = ram.flat.watch_code(address)?;
        Some((word, ram.code.insert(address & !0xfff)))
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
        let store = SharedCode::new(bytes, cpus, mapping).unwrap();
        // A CPU that runs code of a part that it had to leave dies.
        store.poison_parts();
        store.no_wait.store(without_wait(), Ordering::SeqCst);
        Self {
            memory,
            store,
            shootdown: Arc::new(Shootdown::new(cpus)),
        }
    }

    /// The CPU `id`, which starts at `BASE`.
    fn cpu(&self, id: usize) -> Cpu<Common> {
        self.cpu_of(id, State::reset(BASE))
    }

    /// The CPU `id` with `state`.
    fn cpu_of(&self, id: usize, state: State) -> Cpu<Common> {
        let mut cpu = self.private_cpu(id, state);
        assert!(cpu.share_code(&self.store, id).unwrap());
        cpu
    }

    /// The same with a cache of its own.
    fn private_cpu(&self, id: usize, state: State) -> Cpu<Common> {
        let mut cpu = Cpu::new(self.memory.handle(), state);
        cpu.set_jit(true).unwrap();
        cpu.set_jit_counting(true);
        cpu.set_superblocks(false);
        cpu.set_code_pages(true);
        cpu.shootdown = Some((self.shootdown.clone(), id));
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

/// W2: a CPU that waits for the claim of another is not waited for, so that
/// the one that holds the claim can wait for the others. After the claim it
/// goes on, and has its mail.
#[test]
fn a_cpu_that_waits_for_a_claim_is_not_waited_for() {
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
        let place = &machine.store.cpus[1];
        until("the waiter waits out of its loop", || {
            place.is_busy() && !machine.shootdown.is_running(1)
        });
        for _ in 0..100 {
            machine.shootdown.post(0, Invalidation::CodePage(BASE));
            assert!(!machine.shootdown.outstanding(0));
        }
        assert!(machine.shootdown.has_mail(1));
        assert!(!waiter.is_finished());
        assert_eq!(machine.records(), 0);
        // W3: the claim is given back, and the waiter compiles the block.
        drop(claim);
        let (sum, counts) = waiter.join().unwrap();
        assert_eq!(sum, 2);
        assert!(!machine.shootdown.has_mail(1));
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
    block.part = first.jit.as_mut().unwrap().open_part().unwrap() as u32;
    first.hand_over_parts();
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

/// Stores the value into the flag at its end, also after a panic: no other
/// thread of the test waits for ever.
struct AtEnd<'a>(&'a AtomicBool, bool);

impl Drop for AtEnd<'_> {
    fn drop(&mut self) {
        self.0.store(self.1, Ordering::SeqCst);
    }
}

/// The CPU of a place holds addresses of the store until this is dropped.
struct Busy<'a>(&'a Place);

impl<'a> Busy<'a> {
    fn new(place: &'a Place) -> Self {
        place.passed.store(0, Ordering::SeqCst);
        fence(Ordering::SeqCst);
        Self(place)
    }

    /// A quiet point, as `Cpu::pass_shared`: the CPU holds nothing that it
    /// took before. The mark stays until the next one.
    fn pass(&self, store: &SharedCode) {
        self.0.passed.store(store.drops(), Ordering::SeqCst);
    }
}

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.passed.store(IDLE, Ordering::SeqCst);
    }
}

/// F1: while CPUs put blocks into the store and a writer ends them again, a
/// lookup finds a whole record of the key that it asked for, or none.
///
/// The CPUs run the code while it is written, with no synchronisation. The
/// architecture promises nothing for that (B2.2.5 of the Arm ARM, DDI 0487,
/// "Concurrent modification and execution of instructions"; `MOVZ` is not one
/// of the instructions that it excepts): a block can have an old and a new
/// word. Here each word is one that the block had since the last write that
/// was over before the call, and only the block that runs once, and never
/// goes into the store, mixes two (I2). With no write at the same time that
/// leaves one word, the new one: a call starts after an exception.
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
    // The last block: its last write that began, and the last that is over.
    let (began, over) = (AtomicU64::new(0), AtomicU64::new(0));
    // The calls of each CPU, and the records that the readers found.
    let laps: [AtomicU64; 3] = Default::default();
    let found = AtomicU64::new(0);
    let distinct = || machine.store.distinct.load(Ordering::SeqCst);
    let key = {
        let mut cpu = machine.cpu(0);
        cpu.enter_shared();
        let key = cpu.shared.as_ref().unwrap().key(BASE, cpu.state.context);
        cpu.exit_shared();
        key
    };
    std::thread::scope(|scope| {
        let _done = AtEnd(&done, true);
        let mut threads = Vec::new();
        for (id, laps) in laps.iter().enumerate() {
            let (machine, done, began, over) = (&machine, &done, &began, &over);
            threads.push(scope.spawn(move || {
                let mut cpu = machine.cpu(id);
                while !done.load(Ordering::SeqCst) {
                    let raced = cpu.jit_counts().unpublished;
                    let oldest = over.load(Ordering::SeqCst);
                    call(&mut cpu, BASE);
                    let newest = began.load(Ordering::SeqCst);
                    let (first, second) = (cpu.state.x(1), cpu.state.x(2));
                    for word in [first, second] {
                        // The words are the low 16 bits of the counts.
                        let since = u64::from((word as u16).wrapping_sub(oldest as u16));
                        assert!(
                            since <= newest - oldest,
                            "{word} of the writes {oldest} to {newest}"
                        );
                    }
                    if first != second {
                        let raced = cpu.jit_counts().unpublished - raced;
                        assert!(raced > 0, "{first} and {second} in a block of the store");
                    }
                    laps.fetch_add(1, Ordering::SeqCst);
                }
            }));
        }
        for id in 3..6 {
            let (machine, done, found) = (&machine, &done, &found);
            threads.push(scope.spawn(move || {
                // As a CPU does (`Member::enter`): parts are dropped.
                let busy = Busy::new(&machine.store.cpus[id]);
                let mut n = id as u64;
                while !done.load(Ordering::SeqCst) {
                    // A reader that is only idle between two lookups is almost
                    // never seen so, and a CPU that needs a part waits for
                    // that by chance, for longer than `until` does.
                    busy.pass(&machine.store);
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
                    found.fetch_add(1, Ordering::Relaxed);
                }
            }));
        }
        let running = || !threads.iter().any(|thread| thread.is_finished());
        let started = Instant::now();
        let mut n = 0u64;
        // For 2 s, and on a busy host until the store was used enough.
        while running()
            && (started.elapsed() < Duration::from_secs(2)
                || distinct() <= 2 * BLOCKS
                || found.load(Ordering::Relaxed) <= 1000)
            && started.elapsed() < Duration::from_secs(60)
        {
            for _ in 0..16 {
                n += 1;
                let at = n % BLOCKS;
                let last = at == BLOCKS - 1;
                if last {
                    began.store(n, Ordering::SeqCst);
                }
                // Both words of a block in one write.
                machine.memory.put(BASE + 16 * at, &block(n as u16));
                if last {
                    over.store(n, Ordering::SeqCst);
                }
                machine.shootdown.post_code(5);
                std::thread::sleep(Duration::from_micros(200));
            }
            // All blocks are in one page, and a write into it ends each
            // compile of now. Each CPU runs once from start to end without
            // one, so that the blocks come into the store.
            let laps = || laps.each_ref().map(|laps| laps.load(Ordering::SeqCst));
            let before = laps();
            until("each CPU runs the new code", || {
                !running()
                    || before
                        .iter()
                        .zip(laps())
                        .all(|(before, now)| now >= before + 2)
            });
        }
    });
    let found = found.load(Ordering::Relaxed);
    assert!(found > 1000, "{found} records found");
    assert!(distinct() > 2 * BLOCKS, "{} blocks", distinct());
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
    lock(&machine.memory.ram).strike = Some((BASE + 4, BASE, vec![asm::movz(1, 2, 0)]));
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

/// `blr x9 ; add x3, x1, #0 ; add x4, x2, #0 ; isb ; blr x9 ; hvc`, and in the
/// function `movz x1, #1 ; movz x2, #1 ; ret`. The words of the first call are
/// in `x3` and `x4`, those of the second, after the `ISB`, in `x1` and `x2`.
fn two_calls() -> Machine {
    let (first, second) = (asm::add(3, 1, 0), asm::add(4, 2, 0));
    let main = [asm::blr(9), first, second, asm::ISB, asm::blr(9), HVC];
    let machine = Machine::new(2, &main);
    machine.memory.put(FUNCTION, &function(1));
    machine
}

fn function(n: u16) -> [u32; 3] {
    [asm::movz(1, n, 0), asm::movz(2, n, 0), asm::RET]
}

/// What the two calls of `two_calls` gave.
fn both_calls(cpu: &mut Cpu<Common>) -> [u64; 4] {
    cpu.state.set_x(9, FUNCTION);
    call(cpu, BASE);
    [3, 4, 1, 2].map(|register| cpu.state.x(register))
}

/// I2: another CPU writes both words of a block between the two reads of its
/// translation. The mixed block runs once, which the architecture allows
/// (`a_lookup_never_sees_half_a_block`), and no store or cache gets it: after
/// an `ISB` the CPU runs the new code, and so does another CPU. A CPU with a
/// cache of its own does the same.
#[test]
fn a_mixed_block_runs_once_and_the_new_code_after_an_isb() {
    for shared in [true, false] {
        let machine = two_calls();
        let cpu = |id| match shared {
            true => machine.cpu(id),
            false => machine.private_cpu(id, State::reset(BASE)),
        };
        let (mut first, mut second) = (cpu(0), cpu(1));
        lock(&machine.memory.ram).strike = Some((FUNCTION, FUNCTION, function(2).to_vec()));
        assert_eq!(both_calls(&mut first), [1, 2, 2, 2], "shared {shared}");
        assert!(lock(&machine.memory.ram).strike.is_none());
        assert_eq!(first.jit_counts().unpublished, 1, "shared {shared}");
        assert_eq!(both_calls(&mut second), [2; 4], "shared {shared}");
        assert_eq!(both_calls(&mut first), [2; 4], "shared {shared}");
        assert_eq!(second.jit_counts().unpublished, 0, "shared {shared}");
        if shared {
            let key = first.shared.as_ref().unwrap();
            let key = key.key(FUNCTION, first.state.context);
            let block = machine.store.find(&key).unwrap();
            assert_eq!(block.words(), function(2));
            assert_eq!(second.jit_counts().shared.published, 0);
        }
    }
}

/// A CPU of a machine writes the bytes of a store first and makes the watch
/// word even after them, before its next instruction. A block that was
/// translated between the two is in the store, mixed, for that long. The end
/// of the store ends it, so no CPU runs it after the barrier that the writer
/// needs, and nobody has to synchronise with a write that is not over.
#[test]
fn a_mixed_block_of_a_store_that_is_not_over_ends_with_the_store() {
    let machine = two_calls();
    let (mut first, mut second) = (machine.cpu(0), machine.cpu(1));
    {
        let mut ram = lock(&machine.memory.ram);
        ram.strike = Some((FUNCTION, FUNCTION, function(2).to_vec()));
        ram.half = true;
    }
    assert_eq!(both_calls(&mut first), [1, 2, 1, 2]);
    assert_eq!(first.jit_counts().unpublished, 0);
    machine.memory.end_bytes(FUNCTION, 3);
    for cpu in [&mut first, &mut second] {
        assert_eq!(both_calls(cpu), [2; 4]);
    }
    let replaced = |cpu: &Cpu<Common>| cpu.jit_counts().shared.replaced;
    assert_eq!(replaced(&first) + replaced(&second), 1);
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
    turn_mmu_on(&mut cpu);
    cpu
}

/// Translate through the tables at `ROOT`: 39 bits of address in pages of 4K.
fn turn_mmu_on(cpu: &mut Cpu<Common>) {
    let regs = &mut cpu.state.system.regs;
    regs[reg::VBAR_EL1] = BASE + 0x1000;
    regs[reg::TTBR0_EL1] = ROOT;
    regs[reg::TTBR1_EL1] = ROOT;
    regs[reg::TCR_EL1] = 25 | 25 << 16 | 2 << 30 | 2 << 32;
    regs[reg::MAIR_EL1] = 0xff;
    regs[reg::SCTLR_EL1] |= sctlr::M;
    cpu.state.refresh();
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
/// without links, a return to the loop would lift the block again
/// each time. It leaves in the context of its block, and the end of this one
/// in another. With links it goes through a jump that is linked.
#[test]
fn a_side_exit_goes_on_through_the_jump_cache() {
    for links in [false, true] {
        side_exits(links);
    }
}

fn side_exits(links: bool) {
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
    cpu.chaining.sites = links;
    cpu.state.slots[slot::SP_EL0] = 0x1000;
    cpu.state.slots[slot::SP_EL1] = 0x2_0000;
    // A round of 8, and one of 5 that takes the side exit, 200 times.
    assert_eq!(cpu.run(200 * 13), Stop::Budget);
    assert_eq!(cpu.state.slots[slot::SP_EL0], 0x1000 + 16 * 200);
    assert_eq!(cpu.state.slots[slot::SP_EL1], 0x2_0000 + 32 * 400);
    assert_eq!((cpu.state.x(5), cpu.state.pc()), (400, BASE));
    let counts = cpu.jit_counts();
    assert!(counts.side_exits > 0, "no superblock");
    assert_eq!(counts.links > 0, links);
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
    let other = Busy::new(&machine.store.cpus[1]);
    cpus[0].replace_state(State::reset(BASE));
    assert_eq!(machine.records(), 4);
    drop(other);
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

/// Set in the child process of `fails_without_the_wait`: a dropped part is
/// used again at once.
const NO_WAIT: &str = "VMLAB_TEST_PARTS_WITHOUT_WAIT";

fn without_wait() -> bool {
    std::env::var_os(NO_WAIT).is_some()
}

/// Run the test `name` of this file in a process of its own, with the wait for
/// the CPUs turned off. It must not pass: a CPU then runs the bytes that
/// follow in a part that it did not leave, and dies or gives a wrong result.
fn fails_without_the_wait(name: &str) {
    if without_wait() {
        return;
    }
    let mut child = std::process::Command::new("sh")
        // No core file of a death that is wanted.
        .args(["-c", "ulimit -c 0; exec \"$0\" \"$@\""])
        .arg(std::env::current_exe().unwrap())
        .arg(format!("exec::shared::tests::{name}"))
        .args(["--exact", "--test-threads=1"])
        .env(NO_WAIT, "1")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if started.elapsed() > Duration::from_secs(60) {
            // A CPU that is lost in other code can also run for ever.
            child.kill().unwrap();
            child.wait().unwrap();
            break None;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(
        status.is_none_or(|status| !status.success()),
        "the test does not see a part that is used too early"
    );
}

/// What holds in a store that no CPU uses now: each record of the table is in
/// the list of its part, the counts are right, and each bucket counts the keys
/// that are in one after it.
fn check_table(store: &SharedCode) {
    let buckets = store.buckets();
    let mut over = vec![0; buckets.len()];
    let mut listed = BTreeSet::new();
    let mut bytes = 0;
    let dropped: Vec<_> = lock(&store.parts).dropped.iter().map(|d| d.0).collect();
    for (part, records) in store.records.iter().enumerate() {
        for record in lock(records).iter() {
            assert_eq!(record.part as usize, part);
            if !dropped.contains(&part) {
                listed.insert(&raw const **record as u64);
                bytes += record.heap_bytes();
            }
        }
    }
    let mut entries = 0;
    for (at, bucket) in buckets.iter().enumerate() {
        for slot in &bucket.slots {
            let value = slot.load(Ordering::SeqCst);
            if value == 0 {
                continue;
            }
            entries += 1;
            assert_eq!(value & CLAIM, 0, "a claim is left");
            assert!(listed.contains(&(value & ADDRESS)), "a record of no part");
            // SAFETY: the record is in the list of its part.
            let block = unsafe { &*((value & ADDRESS) as *const Compiled) };
            let mut home = Key::of(block).hash() as usize & (buckets.len() - 1);
            while home != at {
                over[home] += 1;
                home = (home + 1) & (buckets.len() - 1);
            }
        }
    }
    assert_eq!(store.entries.load(Ordering::SeqCst), entries);
    assert_eq!(store.bytes.load(Ordering::SeqCst), bytes);
    for (bucket, over) in buckets.iter().zip(over) {
        assert_eq!(bucket.word.load(Ordering::SeqCst), over * OVER);
    }
    check_links(store, &dropped);
}

/// Each link of a store that no CPU uses now is a jump of a block that is not
/// dropped to the first byte of another one, which every CPU may run.
fn check_links(store: &SharedCode, dropped: &[usize]) {
    let mut codes = std::collections::BTreeMap::new();
    for (part, records) in store.records.iter().enumerate() {
        if dropped.contains(&part) {
            continue;
        }
        for record in lock(records).iter() {
            if let Some(code) = record.code {
                codes.insert(code.address, (u64::from(code.bytes), record.epoch));
            }
        }
    }
    let synced = store.synced.load(Ordering::SeqCst);
    for (jump, target) in store.code.linked() {
        let (start, (bytes, _)) = codes.range(..=jump).next_back().expect("a jump of a block");
        assert!(jump + 5 <= start + bytes, "a jump of no block");
        let (_, number) = codes.get(&target).expect("a link to a block");
        assert!(*number <= synced, "a link to bytes that a CPU can have old");
    }
}

/// D1: a CPU runs more blocks than the store holds. The blocks that go are
/// those of the parts written longest ago, and all others stay.
#[test]
fn a_full_part_drops_only_the_part_written_longest_ago() {
    const BLOCKS: u64 = 4000;
    let machine = Machine::with_region(1 << 20, 1, &chain(BLOCKS as usize));
    let mut cpu = machine.cpu(0);
    for pass in 1..=3 {
        call(&mut cpu, BASE);
        assert_eq!(cpu.state.x(0), pass * BLOCKS);
        let key = cpu.shared.as_ref().unwrap().key(BASE, cpu.state.context);
        let there: Vec<bool> = (0..BLOCKS)
            .map(|at| Key {
                phys: BASE + 8 * at,
                ..key
            })
            .map(|key| machine.store.find(&key).is_some())
            .collect();
        let first = there.iter().position(|there| *there).unwrap();
        assert!(there[first..].iter().all(|there| *there), "pass {pass}");
        let left = there.len() - first;
        assert!(
            (1000..=machine.store.most_entries).contains(&left),
            "{left}"
        );
        check_table(&machine.store);
    }
    let counts = cpu.jit_counts().shared;
    assert!(counts.dropped > 6, "{counts:?}");
    assert_eq!(counts.cuts.count, counts.dropped);
    // Nobody waited, and nothing was emptied.
    assert_eq!((counts.stops.count, counts.emptied), (0, 0), "{counts:?}");
}

/// D1 to D3, on real code: four CPUs run more blocks than the region holds,
/// again and again, and each dropped part is overwritten before it is used
/// again. Four others run a loop that calls a function: their code is soon in
/// the oldest part, and they run it through their jump caches when that part
/// goes. All results are right. A ninth CPU is halted all the time.
#[test]
fn a_dropped_part_is_reused_after_every_cpu_left_it() {
    const BLOCKS: u64 = 4000;
    const LOOP: u64 = BASE + 0x8000;
    const TURNS: u64 = 20_000;
    fails_without_the_wait("a_dropped_part_is_reused_after_every_cpu_left_it");
    let machine = Machine::with_region(1 << 20, 9, &chain(BLOCKS as usize));
    // blr x2 ; add x0, x0, #1 ; sub x9, x9, #1 ; cbnz x9, -3 ; hvc
    let turn = [asm::blr(2), asm::add(0, 0, 1), 0xd100_0529];
    machine.memory.put(LOOP, &turn);
    machine
        .memory
        .put(LOOP + 12, &[asm::cbnz(9, -3) | 1 << 31, HVC]);
    machine.memory.put(FUNCTION, &[asm::add(1, 1, 1), asm::RET]);
    let mut halted = machine.cpu(8);
    call(&mut halted, BASE + 8 * (BLOCKS - 2));
    assert_eq!(halted.state.x(0), 2);
    let start = Barrier::new(8);
    let filling = AtomicUsize::new(4);
    let counts: Vec<_> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..8)
            .map(|id| {
                let (machine, start, filling) = (&machine, &start, &filling);
                scope.spawn(move || {
                    let mut cpu = machine.cpu(id);
                    start.wait();
                    if id < 4 {
                        for _ in 0..8 {
                            // Each at another place of the chain.
                            let from = id as u64 * BLOCKS / 4;
                            cpu.state.set_x(0, from);
                            call(&mut cpu, BASE + 8 * from);
                            assert_eq!(cpu.state.x(0), BLOCKS);
                        }
                        filling.fetch_sub(1, Ordering::SeqCst);
                    }
                    let started = Instant::now();
                    while id >= 4
                        && filling.load(Ordering::SeqCst) > 0
                        && started.elapsed() < Duration::from_secs(20)
                    {
                        for (register, value) in [(0, 0), (1, 0), (2, FUNCTION), (9, TURNS)] {
                            cpu.state.set_x(register, value);
                        }
                        call(&mut cpu, LOOP);
                        assert_eq!([cpu.state.x(0), cpu.state.x(1)], [TURNS; 2]);
                        // A part that a CPU writes into is not dropped, and
                        // this one compiles too little to fill one.
                        cpu.jit.as_mut().unwrap().close_part();
                        cpu.hand_over_parts();
                    }
                    cpu.jit_counts()
                })
            })
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    let dropped = machine.store.drops();
    let parts = machine.store.code.parts() as u64;
    assert!(dropped > 2 * parts, "{dropped} of {parts} parts dropped");
    assert_eq!(counts.iter().map(|c| c.refused).sum::<u64>(), 0);
    assert_eq!(counts.iter().map(|c| c.shared.emptied).max(), Some(0));
    halted.state.set_x(0, 0);
    call(&mut halted, BASE);
    assert_eq!(halted.state.x(0), BLOCKS);
    check_table(&machine.store);
}

/// D3: a CPU that is halted is out of its loop. The parts with the blocks that
/// it ran are dropped and used again without it, and it holds nothing of them
/// when it runs again: the same address has a function with another result.
#[test]
fn a_halted_cpu_does_not_hold_a_part() {
    const BLOCKS: u64 = 4000;
    const FILL: u64 = BASE + 0x1000;
    let machine = Machine::with_region(1 << 20, 2, &[asm::blr(2), HVC]);
    machine.memory.put(FILL, &chain(BLOCKS as usize));
    machine.memory.put(FUNCTION, &[asm::add(1, 1, 1), asm::RET]);
    let mut halted = machine.cpu(0);
    halted.state.set_x(2, FUNCTION);
    call(&mut halted, BASE);
    assert_eq!(halted.state.x(1), 1);
    halted.jit.as_mut().unwrap().close_part();
    halted.hand_over_parts();
    let mut other = machine.cpu(1);
    for pass in 1..=3 {
        call(&mut other, FILL);
        assert_eq!(other.state.x(0), pass * BLOCKS);
    }
    let store = &machine.store;
    assert!(store.drops() > store.code.parts() as u64, "too few drops");
    store.reclaim();
    assert!(lock(&store.parts).dropped.is_empty(), "a part waits");
    assert_eq!(other.jit_counts().shared.stops.count, 0);
    machine.memory.put(FUNCTION, &[asm::add(1, 1, 5), asm::RET]);
    call(&mut halted, BASE);
    assert_eq!(halted.state.x(1), 6);
    check_table(store);
}

/// D4: a CPU waits for a device inside a block, while another one runs through
/// the whole region again and again. Only the part of that block waits for
/// it. When the device answers, the rest of the block runs, and then a call
/// of a function that was in the jump cache and whose part has other code
/// now.
#[test]
fn a_cpu_in_a_device_access_keeps_its_part() {
    const BLOCKS: usize = 4000;
    const FILL: u64 = BASE + 0x1000;
    fails_without_the_wait("a_cpu_in_a_device_access_keeps_its_part");
    // blr x2 ; ldr x3, [x5] ; add x0, x0, #1 ; blr x2 ; hvc
    let main = [asm::blr(2), LDR_X3_X5, asm::add(0, 0, 1), asm::blr(2), HVC];
    let machine = Machine::with_region(1 << 20, 2, &main);
    machine.memory.put(BASE + 0x100, &[asm::blr(2), HVC]);
    machine.memory.put(FILL, &chain(BLOCKS));
    machine.memory.put(FUNCTION, &[asm::add(1, 1, 1), asm::RET]);
    let mut cpu = machine.cpu(0);
    cpu.state.set_x(2, FUNCTION);
    cpu.state.set_x(5, DATA);
    // The function goes into another part than the block with the load.
    // This CPU writes into neither any more, so both can be dropped.
    for from in [BASE + 0x100, BASE] {
        call(&mut cpu, from);
        cpu.jit.as_mut().unwrap().close_part();
        cpu.hand_over_parts();
    }
    call(&mut cpu, BASE);
    assert_eq!((cpu.state.x(0), cpu.state.x(1)), (2, 5));
    let key = cpu.shared.as_ref().unwrap().key(BASE, cpu.state.context);
    let part = |phys: u64| {
        let block = machine.store.find(&Key { phys, ..key }).unwrap();
        block.part as usize
    };
    let (own, function) = (part(BASE + 4), part(FUNCTION));
    assert_ne!(own, function);
    cpu.state.set_x(5, DEVICE);
    let device = lock(&machine.memory.ram).device.clone();
    std::thread::scope(|scope| {
        let _answer = AtEnd(&device.answer, true);
        let waiting = scope.spawn(|| {
            call(&mut cpu, BASE);
            [0, 1, 3].map(|register| cpu.state.x(register))
        });
        until("the CPU is at the device", || {
            device.asked.load(Ordering::SeqCst)
        });
        let mut filler = machine.cpu(1);
        let parts = machine.store.code.parts() as u64;
        while machine.store.drops() < 3 * parts {
            filler.state.set_x(0, 0);
            call(&mut filler, FILL);
            assert_eq!(filler.state.x(0), BLOCKS as u64);
        }
        let stops = filler.jit_counts().shared.stops;
        if !without_wait() {
            let held: Vec<_> = lock(&machine.store.parts).dropped.clone();
            assert!(held.iter().any(|(part, _)| *part == own), "{held:?}");
            assert!(held.iter().all(|(part, _)| *part != function), "{held:?}");
            assert_eq!(stops.count, 0, "{stops:?}");
        }
        device.answer.store(true, Ordering::SeqCst);
        assert_eq!(waiting.join().unwrap(), [3, 7, ANSWER]);
    });
    machine.store.reclaim();
    assert_eq!(lock(&machine.store.parts).dropped.len(), 0);
    check_table(&machine.store);
}

/// D4: a CPU whose store ends code of another one waits inside its block until
/// that one took its mail. It names its part for that time and not longer.
#[test]
fn a_cpu_that_waits_for_mail_keeps_its_part() {
    let machine = with_function();
    let mut cpu = caller(&machine, 0);
    let mut other = caller(&machine, 1);
    other.join_machine();
    machine.shootdown.set_running(1, true);
    let place = &machine.store.cpus[0];
    let key = cpu.shared.as_ref().unwrap().key(BASE, cpu.state.context);
    let own = u64::from(machine.store.find(&key).unwrap().part) + 1;
    std::thread::scope(|scope| {
        let writer = scope.spawn(|| {
            cpu.state.set_x(4, FUNCTION);
            cpu.state.set_x(8, asm::movz(1, 2, 0).into());
            call(&mut cpu, BASE);
            cpu.state.x(1)
        });
        until("the CPU waits", || place.kept.load(Ordering::SeqCst) == own);
        assert!(place.is_busy());
        machine.shootdown.set_running(1, false);
        assert_eq!(writer.join().unwrap(), 2);
    });
    assert_eq!(place.kept.load(Ordering::SeqCst), 0);
}

/// D5: a CPU runs a serializing instruction before it runs a block that
/// another one wrote where other code was, once for all blocks that are
/// written then. It runs none for code in new parts.
#[test]
fn a_cpu_serializes_before_it_runs_new_code_in_a_used_part() {
    const FILL: u64 = BASE + 0x1000;
    let machine = Machine::with_region(1 << 20, 2, &chain(20));
    machine.memory.put(FILL, &chain(4000));
    let mut cpus = [machine.cpu(0), machine.cpu(1)];
    for cpu in &mut cpus {
        call(cpu, BASE);
    }
    let serialized = |cpu: &Cpu<Common>| cpu.jit_counts().shared.serialized;
    assert_eq!(cpus.each_ref().map(serialized), [0, 0]);
    while machine.store.renewed.load(Ordering::SeqCst) < 1000 {
        call(&mut cpus[0], FILL);
    }
    for round in 1..=3 {
        machine.memory.put(BASE, &chain(20));
        call(&mut cpus[0], BASE);
        for _ in 0..2 {
            call(&mut cpus[1], BASE);
            assert_eq!(serialized(&cpus[1]), round);
        }
    }
    assert_eq!(cpus[1].jit_counts().shared.published, 0);
}

/// I8: eight CPUs compile in a page that has no code yet. One of them tells
/// the others to drop their write entries. After a write the page is new
/// again.
#[test]
fn a_new_page_with_code_is_posted_once_for_the_machine() {
    let machine = Machine::new(8, &chain(300));
    for round in 1..=3 {
        let start = Barrier::new(8);
        let posted: u64 = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..8)
                .map(|id| {
                    let (machine, start) = (&machine, &start);
                    scope.spawn(move || {
                        let mut cpu = machine.cpu(id);
                        start.wait();
                        // Each compiles a block of its own first: one that
                        // takes a block of another knows the page.
                        let from = id as u64 * 37;
                        call(&mut cpu, BASE + 8 * from);
                        assert_eq!(cpu.state.x(0), 300 - from);
                        cpu.jit_counts().machine.code_pages
                    })
                })
                .collect();
            threads.into_iter().map(|t| t.join().unwrap()).sum()
        });
        assert_eq!(posted, 1, "round {round}");
        machine.memory.put(BASE, &chain(1)[..1]);
    }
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
            machine.store.signals.generation.load(Ordering::SeqCst)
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

/// A machine with a small region, whose CPU 1 compiles `used` blocks or more,
/// and what makes it compile about 100 more. CPU 0 runs `chain(3)` at `BASE`.
fn filling() -> (Machine, impl FnMut(&mut Cpu<Common>)) {
    const AT: u64 = BASE + 0x1000;
    const STEP: u64 = 0x400;
    const PROGRAMS: u64 = 180;
    let machine = Machine::with_region(1 << 20, 2, &chain(3));
    for program in 0..PROGRAMS {
        machine.memory.put(AT + program * STEP, &chain(100));
    }
    let mut next = 0;
    let fill = move |cpu: &mut Cpu<Common>| {
        cpu.state.set_x(0, 0);
        call(cpu, AT + next * STEP);
        assert_eq!(cpu.state.x(0), 100);
        next = (next + 1) % PROGRAMS;
    };
    (machine, fill)
}

/// L3: a CPU left a block through a jump that is not linked, and is about to
/// link it to the next block. It comes to quiet points, and the part with the
/// jump is dropped and used again. `keep`: the CPU keeps the link that it was
/// about to make, by the address of the jump. Whether it wrote into the code
/// that is there now.
fn pending_link_writes(keep: bool) -> bool {
    let (machine, mut fill) = filling();
    let store = machine.store.clone();
    store.keep_pending.store(keep, Ordering::SeqCst);
    let (mut cpu, mut filler) = (machine.cpu(0), machine.cpu(1));
    cpu.join_machine();
    cpu.enter_shared();
    cpu.check_generation();
    let (count, halt) = cpu.run_block_within(false, 1000, None).ok().unwrap();
    assert!(count == 2 && halt.is_none());
    let marks = cpu.chaining.links.marks();
    let pending = cpu.chaining.links.take();
    let Some(Pending::Site { from, site, .. }) = pending else {
        panic!("no link to make: {pending:?}");
    };
    cpu.chaining.links.leave(pending, marks);
    let jump = from.address + u64::from(from.sites[site].0);
    // This CPU writes into the part no more, so it can be dropped.
    cpu.jit.as_mut().unwrap().close_part();
    cpu.hand_over_parts();
    while store.drops() < 3 * store.code.parts() as u64 {
        fill(&mut filler);
        cpu.stop_shared();
    }
    assert_ne!(store.code.generation_of(jump), Some(from.generation));
    let bytes = || {
        // SAFETY: the jump is inside the readable executable view.
        unsafe { std::ptr::read_unaligned((jump + 1) as *const [u8; 4]) }
    };
    let before = bytes();
    assert_ne!(before, [0xcc; 4], "no code there");
    // The next block may be linked to at once (`SYNC_EVERY`).
    lock(&store.syncing).0 = None;
    let pending = cpu.chaining.links.take();
    assert_eq!(pending.is_some(), keep);
    let made = cpu.jit_counts().links;
    let (count, _) = cpu.run_block_within(false, 1000, pending).ok().unwrap();
    assert_eq!((count, cpu.state.x(0)), (2, 2));
    assert_eq!(cpu.jit_counts().links - made, u64::from(keep));
    cpu.exit_shared();
    bytes() != before
}

#[test]
fn a_pending_link_ends_at_a_quiet_point() {
    assert!(!pending_link_writes(false));
    assert!(
        pending_link_writes(true),
        "the test does not see the defect"
    );
}

/// D5 for links: a block in a part that was used before gets a link when every
/// thread ran a serializing instruction since the block was written, and not
/// before. The blocks run also while that is owed.
#[test]
fn a_block_in_a_used_part_gets_a_link_after_every_cpu_serialized() {
    let (machine, mut fill) = filling();
    let store = &machine.store;
    assert!(store.syncs, "the host has membarrier with SYNC_CORE");
    let (mut cpu, mut filler) = (machine.cpu(0), machine.cpu(1));
    while store.renewed.load(Ordering::SeqCst) < 1000 {
        fill(&mut filler);
    }
    // The last call was just now, for the time of the test.
    let later = Instant::now() + Duration::from_secs(1000);
    lock(&store.syncing).0 = Some(later);
    let before = cpu.jit_counts().links;
    for run in 1..=3 {
        call(&mut cpu, BASE);
        assert_eq!(cpu.state.x(0), 3 * run);
        let counts = cpu.jit_counts();
        assert_eq!(counts.links, before);
        assert_eq!(counts.shared.links_put_off, 3 * run);
    }
    lock(&store.syncing).0 = None;
    let calls = cpu.jit_counts().shared.synced;
    call(&mut cpu, BASE);
    let counts = cpu.jit_counts();
    assert_eq!(
        (counts.links - before, counts.shared.synced),
        (3, calls + 1)
    );
    assert_eq!(counts.shared.links_put_off, 9);
    check_table(store);
    // Every CPU has the links.
    let mut other = filler;
    let runs = other.jit_counts().compiled_runs;
    other.state.set_x(0, 0);
    call(&mut other, BASE);
    assert_eq!(other.state.x(0), 3);
    assert_eq!(other.jit_counts().compiled_runs - runs, 1);
}

/// L2 and D1 on real code: eight CPUs run loops whose blocks are linked, and
/// more blocks than the region holds, all of them at the same time. A part goes
/// while blocks of other parts are linked into it, and each is overwritten
/// before it is used again. All results are right, and at the end every link
/// leads to a block that is there.
#[test]
fn eight_cpus_link_and_drop_at_the_same_time() {
    const BLOCKS: u64 = 4000;
    const LOOPS: u64 = BASE + 0x8000;
    const TURNS: u64 = 300;
    let machine = Machine::with_region(1 << 20, 8, &chain(BLOCKS as usize));
    // add x0, x0, #1 ; b .+4 ; sub x9, x9, #1 ; cbnz x9, -3 ; hvc
    let turn = [
        asm::add(0, 0, 1),
        ONWARD,
        0xd100_0529,
        asm::cbnz(9, -3) | 1 << 31,
        HVC,
    ];
    for at in 0..200 {
        machine.memory.put(LOOPS + 0x20 * at, &turn);
    }
    let start = Barrier::new(8);
    let counts: Vec<_> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..8u64)
            .map(|id| {
                let (machine, start) = (&machine, &start);
                scope.spawn(move || {
                    let mut cpu = machine.cpu(id as usize);
                    start.wait();
                    for round in 0..12 {
                        // Each at another place of the chain.
                        let from = (id * 5 + round) % 8 * BLOCKS / 8;
                        cpu.state.set_x(0, from);
                        call(&mut cpu, BASE + 8 * from);
                        assert_eq!(cpu.state.x(0), BLOCKS);
                        for at in 0..200 {
                            cpu.state.set_x(0, 0);
                            cpu.state.set_x(9, TURNS);
                            call(&mut cpu, LOOPS + 0x20 * at);
                            assert_eq!(cpu.state.x(0), TURNS);
                        }
                    }
                    cpu.jit_counts()
                })
            })
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    let links: u64 = counts.iter().map(|c| c.links).sum();
    let cut = machine.store.code.links_cut();
    let dropped = machine.store.drops();
    let parts = machine.store.code.parts() as u64;
    assert!(dropped > 2 * parts, "{dropped} of {parts} parts dropped");
    assert!(links > 5000 && cut > 50, "{links} links, {cut} cut");
    assert_eq!(counts.iter().map(|c| c.refused).sum::<u64>(), 0);
    check_table(&machine.store);
}

/// L4: the switch turns the links off, and the jump cache, and the results
/// stay.
#[test]
fn the_switch_turns_the_links_of_a_shared_store_off_and_the_result_stays() {
    // add x0, x0, #1 ; subs x1, x1, #1 ; b.ne -8 ; hvc
    let program = [0x9100_0400, 0xf100_0421, 0x54ff_ffc1, HVC];
    let results = [true, false].map(|on| {
        let machine = Machine::new(2, &program);
        let cpus = [0, 1].map(|id| {
            let mut cpu = machine.private_cpu(id, State::reset(BASE));
            cpu.set_chaining(on).unwrap();
            assert!(cpu.share_code(&machine.store, id).unwrap());
            cpu.state.set_x(1, 5000);
            call(&mut cpu, BASE);
            let counts = cpu.jit_counts();
            if on {
                // The second CPU runs through the links of the first.
                assert_eq!(counts.links > 0, id == 0, "{counts:?}");
                assert!(counts.compiled_runs < 10, "{counts:?}");
            } else {
                let through = (counts.chained, counts.jump_hits, counts.links, counts.fills);
                assert_eq!(through, (0, 0, 0, 0), "{counts:?}");
                assert!(counts.compiled_runs > 4000, "{counts:?}");
            }
            (cpu.state.slots, cpu.instructions)
        });
        assert_eq!(machine.store.code.linked().is_empty(), !on);
        cpus
    });
    assert_eq!(results[0], results[1]);
}

/// How a CPU of the tests below runs its code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Runs {
    Interpreter,
    OwnBlocks,
    SharedBlocks,
}

/// A page that is mapped to `BEFORE`, and by the descriptor in x3 to `AFTER`.
const VIEW: u64 = 3 << 30;
const BEFORE: u64 = BASE + 0x3_6000;
const AFTER: u64 = BASE + 0x3_7000;
const LDR_X4_X1: u32 = 0xf940_0024;
const LDR_X5_X1: u32 = 0xf940_0025;
const STR_X3_X0: u32 = 0xf900_0003;
const STR_W8_X6: u32 = 0xb900_00c8;

/// CPU 0 of a machine of three, with `first` and `second` as its program. It
/// ran `first`, which loads through `VIEW` and then moves `VIEW` to `AFTER`
/// with no `TLBI`: its TLB still leads to `BEFORE`. Its PC is at `second`.
/// `BEFORE` and `AFTER` hold `words`.
fn with_an_old_translation(
    how: Runs,
    second: &[u32],
    words: [[u32; 2]; 2],
) -> (Machine, Cpu<Common>) {
    const PAGE: u64 = 3 | 1 << 10;
    let mut program = vec![LDR_X4_X1, STR_X3_X0, HVC];
    program.extend(second);
    let machine = Machine::new(3, &program);
    let mut memory = machine.memory.handle();
    let (level2, level3) = (ROOT + 0x1000, ROOT + 0x2000);
    for (at, descriptor) in [
        (ROOT + 8, BASE | 1 | 1 << 10),
        (ROOT + 3 * 8, level2 | 3),
        (level2, level3 | 3),
        (level3, BEFORE | PAGE),
    ] {
        memory.write(at, &descriptor.to_le_bytes()).unwrap();
    }
    machine.memory.put(BEFORE, &words[0]);
    machine.memory.put(AFTER, &words[1]);
    let state = State::reset(BASE);
    let mut cpu = match how {
        Runs::SharedBlocks => machine.cpu_of(0, state),
        _ => machine.private_cpu(0, state),
    };
    if how == Runs::Interpreter {
        cpu.set_jit(false).unwrap();
    }
    turn_mmu_on(&mut cpu);
    for (register, value) in [
        (0, level3),
        (1, VIEW),
        (3, AFTER | PAGE),
        (6, FUNCTION),
        // Another page, for a `TLBI` that says nothing of `VIEW`.
        (9, DATA >> 12),
    ] {
        cpu.state.set_x(register, value);
    }
    call(&mut cpu, BASE);
    cpu.state.set_pc(BASE + 3 * 4);
    (machine, cpu)
}

/// The `TLBI` of `VIEW`, as another CPU posts it.
const OF_VIEW: Invalidation = Invalidation::Page {
    argument: VIEW >> 12,
    asid: None,
    regime: crate::mmu::Regime::El10,
};

/// Run `cpu`, the CPU 0 of `machine`, to its next `HVC`. It posts and waits
/// for CPU 1, which is in a block and takes no mail yet. Meanwhile CPU 2
/// invalidates `VIEW`: it has nobody to wait for but CPU 1, and CPU 0 has not
/// taken the mail. Then CPU 1 takes its own.
fn invalidate_while_it_waits(machine: &Machine, cpu: &mut Cpu<Common>, name: &str) {
    let shootdown = &machine.shootdown;
    // The code pages of `first`.
    shootdown.take(1);
    shootdown.set_running(1, true);
    let (left, untaken) = std::thread::scope(|scope| {
        let others = scope.spawn(|| {
            let soon = |done: &dyn Fn() -> bool| {
                let started = Instant::now();
                while !done() && started.elapsed() < Duration::from_secs(5) {
                    std::thread::yield_now();
                }
                done()
            };
            let left = soon(&|| shootdown.has_mail(1) && !shootdown.is_running(0));
            shootdown.post(2, OF_VIEW);
            let untaken = shootdown.has_mail(0) && !shootdown.is_running(0);
            // In all cases, so that CPU 0 comes to its end.
            shootdown.set_running(1, false);
            (left, untaken)
        });
        let stop = cpu.run(1 << 20);
        assert!(matches!(stop, Stop::Hypercall { .. }), "{name}: {stop:?}");
        others.join().unwrap()
    });
    assert!(left, "{name}: the CPU holds the others up while it waits");
    assert!(untaken, "{name}: the mail came while the CPU waited");
}

/// Card #3672: no CPU waits for one that waits itself, for a `TLBI` or for a
/// store into code, and that one takes the invalidation of its wait before it
/// loads again.
#[test]
fn a_cpu_that_waits_for_the_others_is_not_waited_for_and_takes_its_mail_after() {
    for how in [Runs::Interpreter, Runs::OwnBlocks, Runs::SharedBlocks] {
        // `TLBI VAE1IS, x9`, and a store into code of another CPU.
        for post in [asm::sys(0x0419, 9), STR_W8_X6] {
            let name = format!("{how:?}, {post:#x}");
            let words = [[1, 0], [2, 0]];
            let (machine, mut cpu) = with_an_old_translation(how, &[post, LDR_X5_X1, HVC], words);
            assert_eq!(cpu.state.x(4), 1, "{name}");
            assert!(machine.memory.handle().watch_code(FUNCTION).is_some());
            invalidate_while_it_waits(&machine, &mut cpu, &name);
            assert_eq!(cpu.state.x(5), 2, "{name}: a load through what is gone");
        }
    }
}

/// Card #3672: a CPU that translates a block tells the others of its page and
/// waits for them. When its own fetch address is invalidated meanwhile, it
/// runs nothing of the page that it came from.
#[test]
fn a_block_whose_address_is_invalidated_while_its_cpu_waits_does_not_run() {
    for how in [Runs::Interpreter, Runs::OwnBlocks, Runs::SharedBlocks] {
        let name = format!("{how:?}");
        let words = [1, 2].map(|value| [asm::movz(5, value, 0), asm::RET]);
        let (machine, mut cpu) = with_an_old_translation(how, &[asm::blr(1), HVC], words);
        invalidate_while_it_waits(&machine, &mut cpu, &name);
        assert_eq!(cpu.state.x(5), 2, "{name}: code of the page before");
    }
}

/// Card #3672: no CPU waits for one that translates a block. When the fetch
/// address of the block is invalidated meanwhile, nothing of it runs.
#[test]
fn a_cpu_that_translates_is_not_waited_for_and_runs_no_block_of_an_address_that_went() {
    for how in [Runs::Interpreter, Runs::OwnBlocks, Runs::SharedBlocks] {
        let words = [1, 2].map(|value| [asm::movz(5, value, 0), asm::RET]);
        let (machine, mut cpu) = with_an_old_translation(how, &[asm::blr(1), HVC], words);
        let held_up = Arc::new(Mutex::new(None));
        let (shootdown, held) = (machine.shootdown.clone(), held_up.clone());
        // CPU 2 posts when CPU 0 reads the first word of the block.
        let post = move || {
            shootdown.post(2, OF_VIEW);
            *lock(&held) = Some(shootdown.outstanding(2));
        };
        lock(&machine.memory.ram).at_read = Some((BEFORE, Box::new(post)));
        assert!(matches!(cpu.run(1 << 20), Stop::Hypercall { .. }));
        assert_eq!(*lock(&held_up), Some(false), "{how:?}: CPU 2 waits");
        assert_eq!(cpu.state.x(5), 2, "{how:?}: code of the page before");
    }
}

/// Card #3672: a CPU that translates a block is not waited for when another
/// one writes into code that it has in its jump cache. The new block does not
/// go through that entry.
#[test]
fn a_cpu_that_translates_while_code_changes_runs_none_of_the_old_code_after() {
    const FRESH: u64 = BASE + 0x2000;
    for how in [Runs::Interpreter, Runs::OwnBlocks, Runs::SharedBlocks] {
        let machine = with_function();
        machine.memory.put(FRESH, &[asm::blr(2), HVC]);
        let state = State::reset(BASE);
        let mut cpu = match how {
            Runs::SharedBlocks => machine.cpu_of(0, state),
            _ => machine.private_cpu(0, state),
        };
        cpu.set_chaining(true).unwrap();
        if how == Runs::Interpreter {
            cpu.set_jit(false).unwrap();
        }
        cpu.state.set_x(2, FUNCTION);
        cpu.state.set_x(4, DATA);
        for _ in 0..3 {
            call(&mut cpu, BASE);
            assert_eq!(cpu.state.x(1), 1, "{how:?}");
        }
        assert_eq!(cpu.jit_counts().jump_hits > 0, how != Runs::Interpreter);
        let (memory, shootdown) = (machine.memory.handle(), machine.shootdown.clone());
        let write = move || {
            memory.put(FUNCTION, &[asm::movz(1, 2, 0)]);
            shootdown.post_code(1);
            assert!(!shootdown.outstanding(1), "CPU 1 waits");
        };
        lock(&machine.memory.ram).at_read = Some((FRESH, Box::new(write)));
        call(&mut cpu, FRESH);
        assert_eq!(cpu.state.x(1), 2, "{how:?}: the code of before");
    }
}

/// The own table of a CPU (`near`, macos-m1 card #3783): the code that it
/// names for `phys`.
fn near_code(cpu: &Cpu<Common>, phys: u64) -> Option<u64> {
    let near = &cpu.shared.as_ref().unwrap().near;
    let code = near.code(cpu.jit.as_ref().unwrap());
    code.iter()
        .find(|(at, _)| *at == phys)
        .map(|(_, code)| *code)
}

/// Empty the jump cache and run `caller`'s program: the call of the function
/// goes through the own table, without a lookup in the table of all CPUs.
fn call_through_the_own_table(cpu: &mut Cpu<Common>) {
    let near = cpu.jit_counts().shared.near;
    assert!(near_code(cpu, FUNCTION).is_some());
    cpu.jit.as_mut().unwrap().clear_jumps();
    call(cpu, BASE);
    assert!(
        cpu.jit_counts().shared.near > near,
        "the own table has no hit"
    );
}

/// A miss of the jump cache is answered by the own table. The block is one
/// that another CPU compiled.
#[test]
fn a_miss_of_the_jump_cache_is_answered_by_the_own_table() {
    let machine = with_function();
    drop(caller(&machine, 0));
    let mut cpu = caller(&machine, 1);
    for _ in 0..5 {
        call_through_the_own_table(&mut cpu);
        assert_eq!(cpu.state.x(1), 1);
    }
    let lookups = cpu.jit_counts().shared.lookups;
    call_through_the_own_table(&mut cpu);
    let more = cpu.jit_counts().shared.lookups - lookups;
    cpu.shared.as_ref().unwrap().near.clear();
    cpu.jit.as_mut().unwrap().clear_jumps();
    call(&mut cpu, BASE);
    // Without it the function, and what follows the call, are looked up.
    let without = cpu.jit_counts().shared.lookups - lookups - more;
    assert!(without >= more + 2, "{without} lookups against {more}");
}

/// A page with code is written, by a device, by another CPU and by the CPU
/// itself. No block of it runs out of the own table after that, and the blocks
/// of other pages stay there.
#[test]
fn a_written_page_leaves_the_own_table() {
    for writer in ["device", "other", "own"] {
        let machine = with_function();
        let mut cpu = caller(&machine, 0);
        let mut other = caller(&machine, 1);
        call_through_the_own_table(&mut cpu);
        let onward = near_code(&cpu, BASE + 8);
        assert!(onward.is_some());
        let new = asm::movz(1, 2, 0);
        let store = |cpu: &mut Cpu<Common>| {
            cpu.state.set_x(4, FUNCTION);
            cpu.state.set_x(8, new.into());
            call(cpu, BASE);
            assert_eq!(cpu.state.x(1), 2, "{writer}: its own store");
            cpu.state.set_x(4, DATA);
        };
        match writer {
            "device" => machine.memory.put(FUNCTION, &[new]),
            "other" => store(&mut other),
            _ => store(&mut cpu),
        }
        for cpu in [&mut cpu, &mut other] {
            call(cpu, BASE);
            assert_eq!(cpu.state.x(1), 2, "{writer}: old code");
            call_through_the_own_table(cpu);
            assert_eq!(cpu.state.x(1), 2, "{writer}: old code");
        }
        assert_eq!(near_code(&cpu, BASE + 8), onward, "{writer}");
    }
}

/// The parts of the region are dropped by another CPU, and other code is
/// written into them. The own table names no code of a dropped part when the
/// CPU runs again.
#[test]
fn a_dropped_part_leaves_the_own_table() {
    const FILL: u64 = BASE + 0x1000;
    let machine = Machine::with_region(1 << 20, 2, &[asm::blr(2), HVC]);
    machine.memory.put(FILL, &chain(4000));
    machine.memory.put(FUNCTION, &[asm::add(1, 1, 1), asm::RET]);
    let mut cpu = machine.cpu(0);
    cpu.state.set_x(2, FUNCTION);
    for _ in 0..3 {
        call(&mut cpu, BASE);
    }
    call_through_the_own_table(&mut cpu);
    let before = near_code(&cpu, FUNCTION).unwrap();
    let generation = cpu.jit.as_ref().unwrap().generation_of(before);
    cpu.jit.as_mut().unwrap().close_part();
    cpu.hand_over_parts();
    let mut other = machine.cpu(1);
    while machine.store.drops() < 2 * machine.store.code.parts() as u64 {
        call(&mut other, FILL);
    }
    let jit = cpu.jit.as_ref().unwrap();
    assert_ne!(jit.generation_of(before), generation, "the part stayed");
    // Without a jump cache to help: the table alone.
    cpu.enter_shared();
    assert_eq!(near_code(&cpu, FUNCTION), None);
    cpu.exit_shared();
    call(&mut cpu, BASE);
    assert_eq!(cpu.state.x(1), 5);
    let member = cpu.shared.as_ref().unwrap();
    let key = |phys| member.key(phys, cpu.state.context);
    for (phys, code) in member.near.code(cpu.jit.as_ref().unwrap()) {
        let block = machine.store.find(&key(phys)).unwrap();
        assert_eq!(block.code.unwrap().address, code);
    }
}

/// The function of `caller` is at one virtual address, and the page there
/// changes: by a descriptor and a `TLBI` of the CPU or of another one, and by
/// another table with another ASID. The own table is named by the physical
/// address: the call runs the code of the page that is there now, and the
/// blocks of the other page stay in it.
#[test]
fn a_change_of_the_translation_never_runs_the_block_of_the_page_before() {
    const TABLES: u64 = BASE + 0x3_4000;
    const SECOND: u64 = BASE + 0x3_8000;
    const TWIN: u64 = BASE + 0x3_a000;
    const AT: u64 = BASE + ALIAS;
    // Normal memory, accessed, of one ASID.
    const PAGE: u64 = 3 | 1 << 10 | 1 << 11;
    // tlbi vmalle1is
    let tlbi = asm::sys(0x0418, 31);
    let machine = Machine::new(2, &[STR_W8_X4, ONWARD, asm::blr(2), HVC]);
    for (page, result) in [(FUNCTION, 1), (SECOND, 2)] {
        machine
            .memory
            .put(page, &[asm::movz(1, result, 0), asm::RET]);
    }
    machine.memory.put(BASE + 0x100, &[tlbi, asm::ISB, HVC]);
    let word = |at: u64, value: u64| {
        machine
            .memory
            .handle()
            .write(at, &value.to_le_bytes())
            .unwrap();
    };
    // Two roots, each with the RAM at its address and a page of its own at
    // `AT`.
    let set = |root: u64, page: u64| {
        word(root + 8, BASE | 1 | 1 << 10);
        word(root + 16, (root + 0x1000) | 3);
        word(root + 0x1000, (root + 0x2000) | 3);
        word(root + 0x2000, page | PAGE);
    };
    set(TABLES, FUNCTION);
    let cpu = |id| {
        let mut cpu = machine.cpu(id);
        turn_mmu_on(&mut cpu);
        cpu.state.system.regs[reg::TTBR0_EL1] = TABLES;
        cpu.state.system.regs[reg::TTBR1_EL1] = TABLES;
        cpu.state.refresh();
        cpu.state.set_x(2, AT);
        cpu.state.set_x(4, DATA);
        cpu
    };
    let (mut cpu, mut other) = (cpu(0), cpu(1));
    let near = |cpu: &mut Cpu<Common>, result: u64| {
        for _ in 0..3 {
            call(cpu, BASE);
            assert_eq!(cpu.state.x(1), result);
        }
        let hits = cpu.jit_counts().shared.near;
        cpu.jit.as_mut().unwrap().clear_jumps();
        call(cpu, BASE);
        assert_eq!(cpu.state.x(1), result);
        assert!(cpu.jit_counts().shared.near > hits);
    };
    near(&mut cpu, 1);
    for (page, by_other, result) in [(SECOND, false, 2), (FUNCTION, true, 1), (SECOND, true, 2)] {
        word(TABLES + 0x2000, page | PAGE);
        call(if by_other { &mut other } else { &mut cpu }, BASE + 0x100);
        near(&mut cpu, result);
        assert!(near_code(&cpu, FUNCTION).is_some(), "it went for nothing");
    }
    // Back and forth between two address spaces.
    set(TWIN, FUNCTION);
    for (root, asid, result) in [(TWIN, 7, 1), (TABLES, 0, 2), (TWIN, 7, 1)] {
        cpu.state.system.regs[reg::TTBR0_EL1] = root | asid << 48;
        cpu.state.refresh();
        near(&mut cpu, result);
    }
}

/// The CPU gets another state of a snapshot, with other bytes at the address
/// of the function behind the back of the watch words: the store is emptied,
/// and neither CPU runs what its own table named. A new class of blocks empties
/// it too.
#[test]
fn an_emptied_store_and_a_new_class_empty_the_own_table() {
    let machine = with_function();
    let mut cpus = [caller(&machine, 0), caller(&machine, 1)];
    machine
        .memory
        .put_bytes(FUNCTION, &[asm::movz(1, 2, 0), asm::RET]);
    let state = cpus[0].state.clone();
    cpus[0].replace_state(state);
    assert_eq!(cpus[0].jit_counts().shared.emptied, 1);
    for cpu in &mut cpus {
        call(cpu, BASE);
        assert_eq!(cpu.state.x(1), 2);
        call_through_the_own_table(cpu);
        assert_eq!(cpu.state.x(1), 2);
    }
    let old = near_code(&cpus[1], FUNCTION);
    cpus[1].set_superblocks(true);
    call(&mut cpus[1], BASE);
    assert!(near_code(&cpus[1], FUNCTION).is_some());
    assert_ne!(near_code(&cpus[1], FUNCTION), old);
}

/// The guest switches a CPU on again (`Cpu::start`) after a write into code
/// that the CPU had. The store that the CPUs share stays, and the CPU no longer
/// knows which pages it holds code of, so no ended page would drop an entry of
/// its own table: the start empties it.
#[test]
fn a_started_cpu_has_an_empty_own_table() {
    let machine = with_function();
    let mut cpu = caller(&machine, 0);
    call_through_the_own_table(&mut cpu);
    machine.memory.put(FUNCTION, &[asm::movz(1, 2, 0)]);
    let state = cpu.state.clone();
    cpu.start(state);
    assert_eq!(cpu.jit_counts().shared.emptied, 0, "the store stays");
    for _ in 0..3 {
        call(&mut cpu, BASE);
        assert_eq!(cpu.state.x(1), 2, "old code");
    }
}

/// The next block is in a page that the TLB does not hold, 500 times: the
/// thunk walks the tables for it, and the run goes on without a return to the
/// loop (macos-m1 card #3783).
#[test]
fn a_block_in_a_page_without_an_entry_of_the_tlb_is_served_without_the_loop() {
    // tlbi vmalle1 ; blr x2 ; sub x9, x9, #1 ; cbnz x9, -3 ; hvc
    let turn = [asm::sys(0x0438, 31), asm::blr(2), 0xd100_0529];
    let machine = Machine::new(1, &turn);
    machine
        .memory
        .put(BASE + 12, &[asm::cbnz(9, -3) | 1 << 31, HVC]);
    machine.memory.put(FUNCTION, &[asm::add(1, 1, 1), asm::RET]);
    let mut cpu = mapped(&machine, 0);
    cpu.state.set_x(2, FUNCTION + ALIAS);
    cpu.state.set_x(9, 500);
    call(&mut cpu, BASE);
    assert_eq!((cpu.state.x(1), cpu.state.x(9)), (500, 0));
    let counts = cpu.jit_counts();
    assert!(counts.compiled_runs < 50, "{} runs", counts.compiled_runs);
}

/// A call of an address without a translation: the thunk finds none, and the
/// loop takes the instruction abort at that address, once.
#[test]
fn a_call_of_an_address_without_a_translation_faults_there() {
    const NOWHERE: u64 = 8 << 30;
    let machine = Machine::new(1, &[asm::blr(2), HVC]);
    machine.memory.put(BASE + 0x1200, &[HVC]);
    machine.memory.put(FUNCTION, &[asm::RET]);
    let mut cpu = mapped(&machine, 0);
    cpu.state.set_x(2, FUNCTION);
    call(&mut cpu, BASE);
    call(&mut cpu, BASE);
    assert_eq!(cpu.exceptions, 0);
    cpu.state.set_x(2, NOWHERE);
    call(&mut cpu, BASE);
    let regs = &cpu.state.system.regs;
    assert_eq!(cpu.exceptions, 1);
    assert_eq!(regs[reg::FAR_EL1], NOWHERE);
    assert_eq!(regs[reg::ELR_EL1], NOWHERE);
    assert_eq!(cpu.state.x(30), BASE + 4);
}
