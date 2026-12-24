//! The store of blocks under the requests of eight vCPUs.
//!
//! The forms (`lock=`):
//! - `big`: one lock from the lookup that misses to the last link. A thread
//!   that compiles holds it.
//! - `publish`: a block is compiled with no lock. One lock covers its place
//!   in the region, its entry in the table and its link. Two vCPUs can
//!   compile the same block, and one of them drops its work.
//! - `fine`: the design of the report. A vCPU claims the block in the table
//!   and compiles it with no lock held, and another one that wants it waits
//!   for the claim. Each vCPU writes code into a part of its own. A bucket of
//!   the table and the links to a block have small locks.
//!
//! `stores=` is the count of caches: 1 for all vCPUs, 2 for each cluster of
//! four, 8 for a cache for each vCPU as today, where every request compiles.
//!
//! Every form finds a block with no lock. A part of the region that is
//! dropped is used again when every vCPU passed a quiet point after the drop.
//! Each lookup checks that the code still belongs to its block, and
//! `grace=0` leaves the wait for the quiet points out, so that a run shows
//! that the check sees the defect.

use crate::trace::{Lag, Phase, VCPUS, phase};
use crate::{Random, argument, number, tsc, tsc_per_us};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::*};
use std::sync::{Barrier, Mutex, MutexGuard};

const PART: usize = 4 << 20;
const BUCKETS: usize = 1 << 21;
const SLOTS: usize = 7;
const SHARDS: usize = 1024;
/// Free parts below which the next vCPU that needs one drops an old part.
const RESERVE: usize = 2 * VCPUS;
const COMPILING: u32 = 0;
const READY: u32 = 1;
const GONE: u32 = 2;

#[repr(align(64))]
struct Bucket {
    lock: AtomicU32,
    slots: [AtomicU64; SLOTS],
}

#[repr(align(64))]
struct Record {
    key: AtomicU32,
    state: AtomicU32,
    code: AtomicU64,
    /// The exits that are linked, a bit for each of two.
    linked: AtomicU32,
}

#[repr(align(128))]
struct Quiet(AtomicU64);

#[repr(align(128))]
struct Shard(Mutex<HashMap<u32, Vec<(u64, u64)>>>);

struct Dropped {
    part: usize,
    records: Vec<u32>,
    /// The quiet points after which no vCPU can be in it.
    after: u64,
}

#[derive(Default)]
struct Parts {
    free: Vec<usize>,
    full: VecDeque<(usize, Vec<u32>)>,
    dropped: VecDeque<Dropped>,
    spare: Vec<u32>,
}

struct Store {
    buckets: Box<[Bucket]>,
    records: *mut Record,
    used: AtomicU32,
    big: Mutex<()>,
    shards: Vec<Shard>,
    region: *mut u8,
    generations: Vec<AtomicU64>,
    parts: Mutex<Parts>,
    epoch: AtomicU64,
    quiet: Vec<Quiet>,
    grace: bool,
}

// SAFETY: the records and the region are reached with atomic operations, or
// by the one thread that a claim or a part belongs to.
unsafe impl Sync for Store {}

fn map(bytes: usize) -> *mut u8 {
    // SAFETY: a new private mapping of zeros.
    let at = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            bytes,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE,
            -1,
            0,
        )
    };
    assert_ne!(at, libc::MAP_FAILED);
    // SAFETY: the mapping made above.
    unsafe { libc::madvise(at, bytes, libc::MADV_HUGEPAGE) };
    at.cast()
}

fn mix(key: u32) -> u64 {
    let h = (u64::from(key) + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    h ^ h >> 29
}

/// What the head of the code of a block holds: its name.
fn name(key: u32) -> u64 {
    mix(key) | 1
}

#[derive(Clone, Copy, PartialEq)]
enum Form {
    Big,
    Publish,
    Fine,
}

/// Where a vCPU waited.
#[derive(Clone, Copy)]
enum Place {
    Big,
    Bucket,
    Links,
    Parts,
    Claim,
    Dry,
}
const PLACES: [&str; 6] = ["big", "bucket", "links", "parts", "claim", "no free part"];

#[derive(Default, Clone)]
struct Stats {
    wait: [u64; 6],
    waits: [u64; 6],
    longest: [u64; 6],
    compiled: u64,
    twice: u64,
    hits: u64,
    links: u64,
    cuts: u64,
    drops: u64,
    drop_time: u64,
    drop_longest: u64,
    wrong: u64,
    lookups: u64,
    lookup_time: u64,
    overflow: u64,
    publish_time: u64,
}

impl Stats {
    fn waited(&mut self, place: Place, from: u64) {
        let t = tsc() - from;
        let i = place as usize;
        self.wait[i] += t;
        self.waits[i] += 1;
        self.longest[i] = self.longest[i].max(t);
    }
}

fn lock<'a, T>(mutex: &'a Mutex<T>, place: Place, stats: &mut Stats) -> MutexGuard<'a, T> {
    if let Ok(guard) = mutex.try_lock() {
        return guard;
    }
    let from = tsc();
    let guard = mutex.lock().unwrap();
    stats.waited(place, from);
    guard
}

/// Turn until `done`, and let another thread run after a while.
fn turn(mut done: impl FnMut() -> bool) {
    let mut n = 0u32;
    while !done() {
        n += 1;
        if n.is_multiple_of(64) {
            std::thread::yield_now();
        } else {
            std::hint::spin_loop();
        }
    }
}

impl Bucket {
    fn lock(&self, stats: &mut Stats) {
        let take = || self.lock.compare_exchange(0, 1, Acquire, Relaxed).is_ok();
        if !take() {
            let from = tsc();
            turn(|| self.lock.load(Relaxed) == 0 && take());
            stats.waited(Place::Bucket, from);
        }
    }
    fn unlock(&self) {
        self.lock.store(0, Release);
    }
}

/// One vCPU: the part that it writes into, and its counts.
struct Cpu {
    id: usize,
    part: Option<usize>,
    end: usize,
    records: Vec<u32>,
    spare: Vec<u32>,
    scratch: Vec<u64>,
    stats: Stats,
    compile: u64,
    bytes: usize,
    /// It passed a quiet point since the last request began: the block that
    /// ran before may be gone, and gets no link.
    passed: bool,
}

impl Store {
    fn new(region: usize, cpus: usize, grace: bool) -> Self {
        let parts = region / PART;
        let mut buckets = Vec::with_capacity(BUCKETS);
        buckets.resize_with(BUCKETS, || Bucket {
            lock: AtomicU32::new(0),
            slots: [const { AtomicU64::new(0) }; SLOTS],
        });
        Self {
            buckets: buckets.into(),
            records: map((1 << 25) * size_of::<Record>()).cast(),
            used: AtomicU32::new(0),
            big: Mutex::new(()),
            shards: (0..SHARDS).map(|_| Shard(Mutex::default())).collect(),
            region: map(region),
            generations: (0..parts).map(|_| AtomicU64::new(1)).collect(),
            parts: Mutex::new(Parts {
                free: (0..parts).rev().collect(),
                ..Parts::default()
            }),
            epoch: AtomicU64::new(1),
            quiet: (0..cpus).map(|_| Quiet(AtomicU64::new(0))).collect(),
            grace,
        }
    }

    fn record(&self, index: u32) -> &Record {
        // SAFETY: an index comes from `used`, which stays below the mapping,
        // and a mapping of zeros is a valid record.
        unsafe { &*self.records.add(index as usize) }
    }

    fn head(&self, code: u64, word: usize) -> &AtomicU64 {
        // SAFETY: `code` is the offset of a block, 16 bytes or more, in the
        // region.
        unsafe { AtomicU64::from_ptr(self.region.add(code as usize).cast::<u64>().add(word)) }
    }

    fn bucket(&self, key: u32) -> (&Bucket, u64) {
        let h = mix(key);
        (&self.buckets[h as usize & (BUCKETS - 1)], h >> 40 << 40)
    }

    /// The record of `key`, with no lock.
    fn find(&self, key: u32) -> Option<u32> {
        let (bucket, tag) = self.bucket(key);
        bucket.slots.iter().find_map(|slot| {
            let word = slot.load(Acquire);
            let index = (word as u32).wrapping_sub(1);
            (word != 0 && word >> 40 << 40 == tag && self.record(index).key.load(Relaxed) == key)
                .then_some(index)
        })
    }

    /// This vCPU holds nothing of the store.
    fn pass(&self, id: usize) {
        self.quiet[id].0.store(self.epoch.load(SeqCst), SeqCst);
    }

    /// Put the index into the bucket, which is locked. `false`: it is full.
    fn insert(&self, bucket: &Bucket, tag: u64, index: u32) -> bool {
        let empty = bucket.slots.iter().find(|slot| slot.load(Relaxed) == 0);
        empty.map(|slot| slot.store(tag | u64::from(index + 1), Release)).is_some()
    }

    fn take_part(&self, cpu: &mut Cpu) {
        if let Some(part) = cpu.part.take() {
            let records = std::mem::take(&mut cpu.records);
            lock(&self.parts, Place::Parts, &mut cpu.stats).full.push_back((part, records));
        }
        let mut from = None;
        loop {
            let mut parts = lock(&self.parts, Place::Parts, &mut cpu.stats);
            self.reap(&mut parts);
            let victim = (parts.free.len() + parts.dropped.len() < RESERVE)
                .then(|| parts.full.pop_front())
                .flatten();
            let part = parts.free.pop();
            if cpu.spare.is_empty() {
                let left = parts.spare.len().saturating_sub(8192);
                cpu.spare = parts.spare.split_off(left);
            }
            drop(parts);
            if let Some((old, records)) = victim {
                self.drop_part(cpu, old, records);
            }
            if let Some(part) = part {
                if let Some(from) = from {
                    cpu.stats.waited(Place::Dry, from);
                }
                cpu.part = Some(part);
                cpu.end = part * PART;
                return;
            }
            from.get_or_insert_with(tsc);
            self.pass(cpu.id);
            cpu.passed = true;
            std::thread::yield_now();
        }
    }

    /// Free the dropped parts that no vCPU can be in.
    fn reap(&self, parts: &mut Parts) {
        let least = self.quiet.iter().map(|q| q.0.load(SeqCst)).min().unwrap_or(0);
        while parts.dropped.front().is_some_and(|d| d.after <= least || !self.grace) {
            let done = parts.dropped.pop_front().unwrap();
            // Code that still runs there would trap.
            // SAFETY: the part is of the region, and nothing refers to it.
            unsafe { std::ptr::write_bytes(self.region.add(done.part * PART), 0xcc, PART) };
            parts.free.push(done.part);
            parts.spare.extend(done.records);
        }
    }

    /// Make the code of a part unreachable: its entries go, and the jumps
    /// that other blocks have into it.
    fn drop_part(&self, cpu: &mut Cpu, part: usize, records: Vec<u32>) {
        let from = tsc();
        self.generations[part].fetch_add(1, SeqCst);
        for &index in &records {
            let record = self.record(index);
            let (bucket, _) = self.bucket(record.key.load(Relaxed));
            bucket.lock(&mut cpu.stats);
            for slot in &bucket.slots {
                if slot.load(Relaxed) as u32 == index + 1 {
                    slot.store(0, Release);
                }
            }
            bucket.unlock();
            let shard = &self.shards[index as usize % SHARDS];
            let mut links = lock(&shard.0, Place::Links, &mut cpu.stats);
            record.state.store(GONE, Release);
            for (jump, generation) in links.remove(&index).into_iter().flatten() {
                if self.generations[jump as usize / PART].load(SeqCst) == generation {
                    self.head(jump, 1).store(0, Release);
                    cpu.stats.cuts += 1;
                }
            }
        }
        let after = self.epoch.fetch_add(1, SeqCst) + 1;
        let dropped = Dropped { part, records, after };
        let mut parts = lock(&self.parts, Place::Parts, &mut cpu.stats);
        parts.dropped.push_back(dropped);
        if !self.grace {
            self.reap(&mut parts);
        }
        drop(parts);
        let time = tsc() - from;
        cpu.stats.drops += 1;
        cpu.stats.drop_time += time;
        cpu.stats.drop_longest = cpu.stats.drop_longest.max(time);
    }

    /// Room for a block, and its code there.
    fn place(&self, cpu: &mut Cpu, key: u32) -> u64 {
        let bytes = cpu.bytes.next_multiple_of(16);
        if cpu.part.is_none_or(|part| cpu.end + bytes > (part + 1) * PART) {
            self.take_part(cpu);
        }
        let at = cpu.end as u64;
        cpu.end += bytes;
        // SAFETY: the bytes are in the part of this vCPU, past every block.
        unsafe {
            let from = cpu.scratch.as_ptr().cast::<u8>();
            std::ptr::copy_nonoverlapping(from, self.region.add(at as usize + 16), bytes - 16);
        }
        self.head(at, 1).store(0, Relaxed);
        self.head(at, 0).store(name(key), Release);
        at
    }

    fn new_record(&self, cpu: &mut Cpu, key: u32) -> u32 {
        let index = cpu.spare.pop().unwrap_or_else(|| self.used.fetch_add(1, Relaxed));
        assert!(index < 1 << 25);
        let record = self.record(index);
        record.key.store(key, Relaxed);
        record.state.store(COMPILING, Relaxed);
        record.linked.store(0, Relaxed);
        index
    }

    /// Link an exit of `from` to the block `to`.
    fn link(&self, cpu: &mut Cpu, from: u32, to: u32, big: bool) {
        let source = self.record(from);
        let site = to & 1;
        if source.linked.load(Relaxed) >> site & 1 != 0 || from == to {
            return;
        }
        let mut links = if big {
            self.shards[to as usize % SHARDS].0.lock().unwrap()
        } else {
            lock(&self.shards[to as usize % SHARDS].0, Place::Links, &mut cpu.stats)
        };
        if self.record(to).state.load(Acquire) != READY || source.state.load(Acquire) != READY {
            return;
        }
        if source.linked.fetch_or(1 << site, AcqRel) >> site & 1 != 0 {
            return;
        }
        let jump = source.code.load(Relaxed);
        let generation = self.generations[jump as usize / PART].load(SeqCst);
        links.entry(to).or_default().push((jump, generation));
        self.head(jump, 1).store(self.record(to).code.load(Relaxed), Release);
        cpu.stats.links += 1;
    }

    /// The compile: the time of the translator and the emitter, on memory of
    /// the vCPU.
    fn compile(&self, cpu: &mut Cpu, key: u32) {
        let from = tsc();
        let mut at = key as usize;
        while tsc() - from < cpu.compile {
            for _ in 0..16 {
                at = (at + 9) % cpu.scratch.len();
                cpu.scratch[at] = cpu.scratch[at].wrapping_mul(31).wrapping_add(at as u64);
            }
        }
        cpu.stats.compiled += 1;
    }

    /// Finish a block that is compiled: its code, then its record.
    fn finish(&self, cpu: &mut Cpu, index: u32, key: u32) {
        let code = self.place(cpu, key);
        let record = self.record(index);
        record.code.store(code, Relaxed);
        cpu.records.push(index);
        record.state.store(READY, Release);
    }

    /// The block of `key`, compiled when the store does not have it.
    fn get(&self, cpu: &mut Cpu, key: u32, form: Form, before: Option<u32>) -> Option<u32> {
        let index = loop {
            if let Some(index) = self.find(key) {
                match self.record(index).state.load(Acquire) {
                    READY => {
                        cpu.stats.hits += 1;
                        break index;
                    }
                    // Another vCPU compiles it.
                    COMPILING => {
                        let from = tsc();
                        // It holds nothing while it waits: the vCPU that
                        // compiles can need the parts of a drop.
                        cpu.passed = true;
                        turn(|| {
                            self.pass(cpu.id);
                            self.record(index).state.load(Acquire) != COMPILING
                                || self.find(key) != Some(index)
                        });
                        cpu.stats.waited(Place::Claim, from);
                    }
                    _ => std::hint::spin_loop(),
                }
                continue;
            }
            let (bucket, tag) = self.bucket(key);
            match form {
                Form::Fine => {
                    let index = self.new_record(cpu, key);
                    bucket.lock(&mut cpu.stats);
                    let had = self.find(key).is_some();
                    let put = !had && self.insert(bucket, tag, index);
                    bucket.unlock();
                    if had {
                        cpu.spare.push(index);
                        continue;
                    }
                    self.compile(cpu, key);
                    let from = tsc();
                    self.finish(cpu, index, key);
                    cpu.stats.publish_time += tsc() - from;
                    cpu.stats.overflow += u64::from(!put);
                    break index;
                }
                Form::Publish | Form::Big => {
                    if form == Form::Publish {
                        self.compile(cpu, key);
                    }
                    let mut stats = std::mem::take(&mut cpu.stats);
                    let _all = lock(&self.big, Place::Big, &mut stats);
                    cpu.stats = stats;
                    if self.find(key).is_some() {
                        cpu.stats.twice += u64::from(form == Form::Publish);
                        continue;
                    }
                    if form == Form::Big {
                        self.compile(cpu, key);
                    }
                    let from = tsc();
                    let index = self.new_record(cpu, key);
                    self.finish(cpu, index, key);
                    if !self.insert(bucket, tag, index) {
                        cpu.stats.overflow += 1;
                    }
                    if let Some(before) = before.filter(|_| !cpu.passed) {
                        self.link(cpu, before, index, true);
                    }
                    cpu.stats.publish_time += tsc() - from;
                    return Some(index);
                }
            }
        };
        if let Some(before) = before.filter(|_| !cpu.passed) {
            if form == Form::Fine {
                self.link(cpu, before, index, false);
            } else if self.record(before).linked.load(Relaxed) >> (index & 1) & 1 == 0 {
                let mut stats = std::mem::take(&mut cpu.stats);
                let _all = lock(&self.big, Place::Big, &mut stats);
                cpu.stats = stats;
                self.link(cpu, before, index, true);
            }
        }
        Some(index)
    }

    /// A lookup of the run loop or of a miss of the jump cache: the code.
    fn look(&self, cpu: &mut Cpu, key: u32) -> Option<u64> {
        cpu.stats.lookups += 1;
        let record = self.record(self.find(key)?);
        (record.state.load(Acquire) == READY).then(|| record.code.load(Relaxed))
    }

    /// The runs of the blocks `keys`, whose code `look` gave: the bytes are
    /// theirs until the vCPU passes a quiet point.
    fn ran(&self, cpu: &mut Cpu, keys: &[u32], codes: &[Option<u64>]) {
        for (key, code) in keys.iter().zip(codes) {
            if code.is_some_and(|code| self.head(code, 0).load(Acquire) != name(*key)) {
                cpu.stats.wrong += 1;
            }
        }
    }
}

fn load() -> String {
    let text = std::fs::read_to_string("/proc/loadavg").unwrap_or_default();
    text.split(' ').next().unwrap_or("?").to_owned()
}

pub fn run() {
    let login = argument("phase", "login") == "login";
    // Run a2 of card #3111 (seconds, compiles, CPUs that were busy, lookups)
    // and the shares of run b1 (first on any vCPU, first on this vCPU).
    let (seconds, total, busy, looks, new, first) = if login {
        (139.0, 10.56e6, 7.2, 5.65e8, 0.072, 0.27)
    } else {
        (85.0, 4.27e6, 5.4, 3.30e8, 0.195, 0.84)
    };
    let speed = number("speed", 1.0);
    // A shorter run at the same rates: the curves with fewer points in time.
    let part = number("part", 1.0);
    let new = number("new", new);
    let first = number("first", first).max(new);
    let form = match argument("lock", "fine").as_str() {
        "big" => Form::Big,
        "publish" => Form::Publish,
        "fine" => Form::Fine,
        other => panic!("lock={other}"),
    };
    let stores = number("stores", 1.0) as usize;
    let lag = if argument("lag", "spread") == "storm" {
        Lag::Storm
    } else {
        Lag::Spread
    };
    let compile_us = number("compile", if login { 18.0 } else { 17.2 });
    let region = (number("region", 4096.0) as usize) << 20;
    let bytes = number("bytes", 1080.0) as usize;
    let grace = number("grace", 1.0) != 0.0;
    // Microseconds that one run of blocks in 1,024 takes.
    let hold = number("hold", 200.0);
    let name = if login { "login" } else { "boot" };
    let rates = argument("rates", "rates-b1.txt");
    let Phase { seconds, requests, distinct } =
        phase(&rates, name, seconds * part / speed, total * part, new, first, lag);
    let look_rate = looks * speed / if login { 139.0 } else { 85.0 } / VCPUS as f64;
    let per_us = tsc_per_us();
    let each = VCPUS / stores;
    let all: Vec<Store> = (0..stores).map(|_| Store::new(region / stores, each, grace)).collect();
    let barrier = Barrier::new(VCPUS);
    let before = load();
    let results: Vec<(Stats, f64)> = std::thread::scope(|scope| {
        let threads: Vec<_> = requests
            .iter()
            .enumerate()
            .map(|(v, requests)| {
                let (store, barrier) = (&all[v / each], &barrier);
                scope.spawn(move || {
                    let mut cpu = Cpu {
                        id: v % each,
                        part: None,
                        end: 0,
                        records: Vec::new(),
                        spare: Vec::new(),
                        scratch: vec![1; 8192],
                        stats: Stats::default(),
                        compile: (compile_us * per_us) as u64,
                        bytes,
                        passed: false,
                    };
                    let mut random = Random(v as u64 + 77);
                    barrier.wait();
                    let start = tsc();
                    let step = (1e6 * per_us * 16.0 / look_rate) as u64;
                    let mut next_look = start;
                    let mut before = None;
                    for (n, request) in requests.iter().enumerate() {
                        let due = start + (request.at * 1e6 * per_us) as u64;
                        // A quiet point at least every 8 requests. The block
                        // that ran before is forgotten there.
                        cpu.passed = false;
                        if n % 8 == 0 {
                            store.pass(cpu.id);
                            before = None;
                        }
                        while tsc() < due {
                            if n > 0 && tsc() >= next_look {
                                let keys: [u32; 16] = std::array::from_fn(|_| {
                                    let back = (random.unit().powi(2) * n as f64) as usize;
                                    requests[n - 1 - back.min(n - 1)].key
                                });
                                let from = tsc();
                                let codes = keys.map(|key| store.look(&mut cpu, key));
                                cpu.stats.lookup_time += tsc() - from;
                                // Some runs are long: a slow helper.
                                if random.below(1024) == 0 {
                                    let until = tsc() + (hold * per_us) as u64;
                                    while tsc() < until {
                                        std::hint::spin_loop();
                                    }
                                }
                                store.ran(&mut cpu, &keys, &codes);
                                next_look = next_look.max(from.saturating_sub(64 * step)) + step;
                                store.pass(cpu.id);
                                before = None;
                            } else {
                                std::hint::spin_loop();
                            }
                        }
                        if stores == VCPUS {
                            // Today: each request compiles, also of a block
                            // that the vCPU had before.
                            let compiled = cpu.stats.compiled;
                            before = store.get(&mut cpu, request.key, form, before);
                            if cpu.stats.compiled == compiled {
                                store.compile(&mut cpu, request.key);
                            }
                        } else {
                            before = store.get(&mut cpu, request.key, form, before);
                        }
                    }
                    let end = (tsc() - start) as f64 / per_us / 1e6;
                    store.quiet[cpu.id].0.store(u64::MAX, SeqCst);
                    (cpu.stats, end)
                })
            })
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    let sum = |f: &dyn Fn(&Stats) -> u64| results.iter().map(|r| f(&r.0)).sum::<u64>();
    let secs = |t: u64| t as f64 / per_us / 1e6;
    let end = results.iter().map(|r| r.1).fold(0.0, f64::max);
    let cpu_seconds = seconds * busy;
    let asked: usize = requests.iter().map(Vec::len).sum();
    let compiled = sum(&|s| s.compiled);
    let wait: u64 = sum(&|s| s.wait.iter().sum());
    println!(
        "{name} lock={} stores={stores} lag={} speed={speed} part={part} region={}M grace={}: load {before} to {}",
        argument("lock", "fine"),
        argument("lag", "spread"),
        region >> 20,
        u8::from(grace),
        load()
    );
    println!(
        "  asked {:.2} M in {seconds:.1} s (ended at {end:.1} s), distinct {:.2} M, compiled {:.2} M ({} twice), hits {:.2} M, {:.1} CPU s of compiling",
        asked as f64 / 1e6,
        distinct as f64 / 1e6,
        compiled as f64 / 1e6,
        sum(&|s| s.twice),
        sum(&|s| s.hits) as f64 / 1e6,
        compiled as f64 * compile_us / 1e6
    );
    println!(
        "  waited {:.3} CPU s of {cpu_seconds:.0} = {:.4} %",
        secs(wait),
        100.0 * secs(wait) / cpu_seconds
    );
    for (i, place) in PLACES.iter().enumerate() {
        let (time, count) = (sum(&|s| s.wait[i]), sum(&|s| s.waits[i]));
        if count > 0 {
            let longest = results.iter().map(|r| r.0.longest[i]).max().unwrap_or(0);
            println!(
                "    {place}: {count} waits, {:.4} s, mean {:.2} us, longest {:.0} us",
                secs(time),
                time as f64 / count as f64 / per_us,
                longest as f64 / per_us
            );
        }
    }
    let looked = sum(&|s| s.lookups).max(1);
    println!(
        "  lookups {:.1} M, {:.0} ns each; publish {:.2} us a block; links {:.2} M, cut {}; parts dropped {}, {:.2} ms each, longest {:.1} ms; bucket full {}; WRONG {}",
        looked as f64 / 1e6,
        sum(&|s| s.lookup_time) as f64 / looked as f64 / per_us * 1e3,
        sum(&|s| s.publish_time) as f64 / compiled.max(1) as f64 / per_us,
        sum(&|s| s.links) as f64 / 1e6,
        sum(&|s| s.cuts),
        sum(&|s| s.drops),
        secs(sum(&|s| s.drop_time)) * 1e3 / sum(&|s| s.drops).max(1) as f64,
        results.iter().map(|r| r.0.drop_longest).max().unwrap_or(0) as f64 / per_us / 1e3,
        sum(&|s| s.overflow),
        sum(&|s| s.wrong)
    );
}
