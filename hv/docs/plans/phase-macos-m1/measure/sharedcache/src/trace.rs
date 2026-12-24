//! The requests of the vCPUs: when each one asks for a block that its own
//! cache does not have, and which block it is.
//!
//! The times come from `rates-b1.txt`: the count of compiles of each vCPU
//! over time in run b1 of card #3111. The overlap is a model that keeps the
//! shares that the report gives (F3): `new` of the requests are for a block
//! that no vCPU had, `first` for one that this vCPU never had, the rest for
//! one that its own cache lost. How long after the first vCPU another one
//! asks for the same block was not recorded: `lag` picks it.

use crate::Random;

pub const VCPUS: usize = 8;

#[derive(Clone, Copy)]
pub struct Request {
    /// Seconds from the start of the phase.
    pub at: f64,
    pub key: u32,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Lag {
    /// From 10 us to 10 s, each power of ten as often.
    Spread,
    /// The newest block that this vCPU does not have: all vCPUs run into the
    /// same new code at the same time. The worst case.
    Storm,
}

pub struct Phase {
    pub seconds: f64,
    pub requests: Vec<Vec<Request>>,
    pub distinct: usize,
}

/// The phase `name` of the file, with `total` requests in `seconds`.
pub fn phase(path: &str, name: &str, seconds: f64, total: f64, new: f64, first: f64, lag: Lag) -> Phase {
    let text = std::fs::read_to_string(path).expect("the rates");
    let (mut from, mut to) = (0.0, 0.0);
    let mut curves: Vec<Vec<(f64, f64)>> = Vec::new();
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let mut words = line.split_whitespace();
        match words.next() {
            Some("P") => {
                if words.next() == Some(name) {
                    from = words.next().unwrap().parse().unwrap();
                    to = words.next().unwrap().parse().unwrap();
                }
            }
            Some("F") => {
                let n: Vec<f64> = words.map(|w| w.parse().unwrap()).collect();
                curves.push(n.chunks(2).map(|p| (p[0], p[1])).collect());
            }
            _ => {}
        }
    }
    assert!(curves.len() == VCPUS && to > from, "the phase {name}");
    let count = |curve: &[(f64, f64)], t: f64| {
        let i = curve.partition_point(|p| p.0 < t).clamp(1, curve.len() - 1);
        let (a, b) = (curve[i - 1], curve[i]);
        a.1 + (b.1 - a.1) * ((t - a.0) / (b.0 - a.0)).clamp(0.0, 1.0)
    };
    let all: f64 = curves.iter().map(|c| count(c, to) - count(c, from)).sum();
    let (scale, squeeze) = (total / all, seconds / (to - from));
    let mut random = Random(0x3124_3124_3124_3124);
    let mut order: Vec<(f64, u8)> = Vec::new();
    for (vcpu, curve) in curves.iter().enumerate() {
        const STEP: f64 = 0.25;
        let (mut t, mut owed) = (from, 0.0);
        while t < to {
            owed += (count(curve, (t + STEP).min(to)) - count(curve, t)) * scale;
            // New code comes in runs of blocks: 8 in a row on average.
            while owed >= 1.0 {
                let at = (t - from + random.unit() * STEP) * squeeze;
                let burst = (1 + random.below(15)).min(owed as usize);
                order.extend((0..burst).map(|n| (at + n as f64 * 1e-7, vcpu as u8)));
                owed -= burst as f64;
            }
            t += STEP;
        }
    }
    order.sort_by(|a, b| a.0.total_cmp(&b.0));
    // The block of each request, in the order of time.
    let mut born: Vec<f64> = Vec::new();
    let mut holders: Vec<u8> = Vec::new();
    let mut held: Vec<Vec<u32>> = vec![Vec::new(); VCPUS];
    let mut requests = vec![Vec::new(); VCPUS];
    for (at, vcpu) in order {
        let v = usize::from(vcpu);
        let draw = random.unit();
        let mut key = None;
        if draw >= first && !held[v].is_empty() {
            // One that it had: the recent ones more often.
            let back = (random.unit().powi(2) * held[v].len() as f64) as usize;
            key = Some(held[v][held[v].len() - 1 - back.min(held[v].len() - 1)]);
        } else if draw >= new && !born.is_empty() {
            let last = match lag {
                Lag::Storm => born.len(),
                Lag::Spread => {
                    let lag = 1e-5 * 10f64.powf(6.0 * random.unit());
                    born.partition_point(|b| *b <= at - lag)
                }
            };
            key = (last.saturating_sub(4096)..last)
                .rev()
                .find(|k| holders[*k] >> v & 1 == 0)
                .map(|k| k as u32);
        }
        let key = key.unwrap_or_else(|| {
            born.push(at);
            holders.push(0);
            born.len() as u32 - 1
        });
        if holders[key as usize] >> v & 1 == 0 {
            holders[key as usize] |= 1 << v;
            held[v].push(key);
        }
        requests[v].push(Request { at, key });
    }
    Phase {
        seconds,
        requests,
        distinct: born.len(),
    }
}
