//! Card #3124: the locks of one code cache for all vCPUs, measured outside
//! the product. `store` replays the compiles of eight vCPUs against a store
//! of blocks in several forms. `patch` patches jumps of code that other
//! threads run. README.md says how to run both.

mod patch;
mod store;
mod trace;

/// The time stamp counter of the host.
#[inline(always)]
pub fn tsc() -> u64 {
    // SAFETY: every x86-64 host has the instruction.
    unsafe { core::arch::x86_64::_rdtsc() }
}

/// The counts of the time stamp counter in one microsecond.
pub fn tsc_per_us() -> f64 {
    let (at, from) = (std::time::Instant::now(), tsc());
    std::thread::sleep(std::time::Duration::from_millis(200));
    (tsc() - from) as f64 / at.elapsed().as_secs_f64() / 1e6
}

/// xorshift64*, so that a run can be repeated.
pub struct Random(pub u64);

impl Random {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
    pub fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// `name=value` of the arguments, or `default`.
pub fn argument(name: &str, default: &str) -> String {
    std::env::args()
        .find_map(|a| a.strip_prefix(&format!("{name}=")).map(str::to_owned))
        .unwrap_or_else(|| default.to_owned())
}

pub fn number(name: &str, default: f64) -> f64 {
    argument(name, &default.to_string())
        .parse()
        .expect("a number")
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("store") => store::run(),
        Some("patch") => patch::run(),
        _ => eprintln!("sharedcache store|patch [name=value]..."),
    }
}
