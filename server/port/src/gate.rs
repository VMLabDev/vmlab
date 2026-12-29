//! The connections that are not known yet (section 2.7 of the design). Without
//! I/O and with the time as a value.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Instant;

use crate::limits;

/// Where a connection comes from. A home or a company has one /64 of IPv6 and
/// can use each address in it, so all of them count as one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    V4(Ipv4Addr),
    V6([u8; 8]),
}

impl From<IpAddr> for Source {
    fn from(address: IpAddr) -> Self {
        // A socket for both families shows IPv4 as a part of IPv6.
        match address.to_canonical() {
            IpAddr::V4(address) => Source::V4(address),
            IpAddr::V6(address) => {
                let [net @ .., _, _, _, _, _, _, _, _] = address.octets();
                Source::V6(net)
            }
        }
    }
}

/// In the log. An IPv6 net is shown as one.
impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Source::V4(address) => address.fmt(f),
            Source::V6(net) => {
                let mut address = [0; 16];
                address[..8].copy_from_slice(net);
                write!(f, "{}/64", Ipv6Addr::from(address))
            }
        }
    }
}

/// Counts and holds the unknown connections. `C` closes one of them when it is
/// dropped.
pub struct Gate<C> {
    /// By number, so the first one is the oldest.
    places: BTreeMap<u64, (Source, C)>,
    next: u64,
    /// The new connections of the last second.
    recent: VecDeque<(Instant, Source)>,
    counts: HashMap<Source, u32>,
}

impl<C> Default for Gate<C> {
    fn default() -> Self {
        Self {
            places: BTreeMap::new(),
            next: 0,
            recent: VecDeque::new(),
            counts: HashMap::new(),
        }
    }
}

impl<C> Gate<C> {
    /// Gives a new connection a place, and its number. `None`: close it at once.
    /// When all places are taken, the oldest one of the address with the most
    /// has to go.
    pub fn enter(&mut self, source: Source, closer: C, now: Instant) -> Option<u64> {
        if !self.count(source, now) || self.held(source) >= limits::UNKNOWN_FOR_ADDRESS {
            return None;
        }
        if self.places.len() >= limits::UNKNOWN {
            let oldest = self.oldest_of_the_most();
            self.places.remove(&oldest);
        }
        self.next += 1;
        self.places.insert(self.next, (source, closer));
        Some(self.next)
    }

    /// The connection is known now, or it has ended. `false` when it had lost
    /// its place already.
    pub fn leave(&mut self, number: u64) -> bool {
        self.places.remove(&number).is_some()
    }

    fn held(&self, source: Source) -> usize {
        self.places.values().filter(|(s, _)| *s == source).count()
    }

    fn oldest_of_the_most(&self) -> u64 {
        let mut held: HashMap<Source, (usize, u64)> = HashMap::new();
        for (number, (source, _)) in &self.places {
            // The first number of an address is its oldest one.
            held.entry(*source).or_insert((0, *number)).0 += 1;
        }
        held.into_values()
            .max_by_key(|(count, oldest)| (*count, std::cmp::Reverse(*oldest)))
            .map_or(0, |(_, oldest)| oldest)
    }

    /// `false` when too many came within the last second.
    fn count(&mut self, source: Source, now: Instant) -> bool {
        while let Some((when, old)) = self.recent.front().copied() {
            if now.duration_since(when) < limits::NEW_WITHIN {
                break;
            }
            self.recent.pop_front();
            if let Some(count) = self.counts.get_mut(&old) {
                *count -= 1;
                if *count == 0 {
                    self.counts.remove(&old);
                }
            }
        }
        if self.recent.len() >= limits::NEW {
            return false;
        }
        let count = self.counts.entry(source).or_insert(0);
        if *count >= limits::NEW_FOR_ADDRESS {
            return false;
        }
        *count += 1;
        self.recent.push_back((now, source));
        true
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;
    use std::time::Duration;

    use super::*;

    fn address(n: u32) -> Source {
        Source::from(IpAddr::from(Ipv4Addr::from(0x0a00_0000 + n)))
    }

    #[test]
    fn an_address_is_one_of_ipv4_or_a_net_of_ipv6() {
        let source = |text: &str| Source::from(text.parse::<IpAddr>().unwrap());
        assert_eq!(source("192.0.2.1"), source("::ffff:192.0.2.1"));
        assert_ne!(source("192.0.2.1"), source("192.0.2.2"));
        assert_eq!(source("2001:db8:0:1::1"), source("2001:db8:0:1:ffff::9"));
        assert_ne!(source("2001:db8:0:1::1"), source("2001:db8:0:2::1"));
        assert_eq!(source("::ffff:192.0.2.1").to_string(), "192.0.2.1");
        assert_eq!(source("2001:db8:0:1::9").to_string(), "2001:db8:0:1::/64");
    }

    #[test]
    fn an_address_has_eight_places() {
        let mut gate = Gate::default();
        let now = Instant::now();
        let numbers: Vec<_> = (0..limits::UNKNOWN_FOR_ADDRESS)
            .map(|_| gate.enter(address(1), (), now).unwrap())
            .collect();
        assert_eq!(gate.enter(address(1), (), now), None);
        // Others still get in, and a place that is free again can be used.
        assert!(gate.enter(address(2), (), now).is_some());
        assert!(gate.leave(numbers[3]));
        assert!(!gate.leave(numbers[3]));
        assert!(gate.enter(address(1), (), now).is_some());
        assert_eq!(gate.enter(address(1), (), now), None);
    }

    #[test]
    fn a_full_gate_closes_the_oldest_of_the_address_with_the_most() {
        let mut gate = Gate::default();
        let now = Instant::now();
        let mut enter = |n: u32| {
            let closer = Rc::new(());
            let seen = Rc::downgrade(&closer);
            (gate.enter(address(n), closer, now).unwrap(), seen)
        };
        let first = enter(0);
        let many: Vec<_> = (0..3).map(|_| enter(1)).collect();
        let others: Vec<_> = (4..limits::UNKNOWN as u32).map(|n| enter(n + 10)).collect();
        // Full. The first one of the address with three has to go.
        let new = enter(500);
        assert!(many[0].1.upgrade().is_none());
        assert!(many[1].1.upgrade().is_some());
        // The next one is of the same address, which still has the most.
        enter(501);
        assert!(many[1].1.upgrade().is_none());
        // Then all have one, and the oldest of all has to go.
        enter(502);
        assert!(first.1.upgrade().is_none());
        assert!(many[2].1.upgrade().is_some());
        assert!(others.iter().all(|(_, seen)| seen.upgrade().is_some()));
        assert!(!gate.leave(first.0));
        assert!(gate.leave(new.0));
    }

    #[test]
    fn an_address_gets_twenty_new_connections_in_a_second() {
        let mut gate = Gate::default();
        let start = Instant::now();
        let come = |gate: &mut Gate<()>, n, now| {
            let number = gate.enter(address(n), (), now);
            number.is_some_and(|number| gate.leave(number))
        };
        for i in 0..limits::NEW_FOR_ADDRESS {
            assert!(come(&mut gate, 1, start + Duration::from_millis(i.into())));
        }
        let late = start + Duration::from_millis(999);
        assert!(!come(&mut gate, 1, late));
        assert!(come(&mut gate, 2, late));
        // The first one was a second ago, and the refused ones do not count.
        assert!(come(&mut gate, 1, start + limits::NEW_WITHIN));
        assert!(!come(&mut gate, 1, start + limits::NEW_WITHIN));
    }

    #[test]
    fn the_counts_of_all_addresses_have_a_limit_and_are_forgotten() {
        let mut gate = Gate::default();
        let now = Instant::now();
        for n in 0..limits::NEW as u32 {
            let number = gate.enter(address(n), (), now).unwrap();
            gate.leave(number);
        }
        assert_eq!(gate.enter(address(9999), (), now), None);
        let later = now + limits::NEW_WITHIN;
        assert!(gate.enter(address(9999), (), later).is_some());
        assert_eq!((gate.recent.len(), gate.counts.len()), (1, 1));
    }
}
