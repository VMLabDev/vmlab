//! The log lines for refusals that somebody can cause again and again. One
//! address gets a line at most once a minute, with a count, so that nobody can
//! fill the log. Without I/O and with the time as a value.

use std::collections::HashMap;
use std::fmt;
use std::time::Instant;

use crate::gate::Source;
use crate::limits;

/// Why a connection was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Why {
    UnknownKey,
    /// Of a pairing: wrong, too old or used, or the message was broken.
    BadCode,
    /// The service is older than the client.
    UnknownPurpose,
    /// The account of a client that is paired has no link daemon.
    NoLinkDaemon,
}

impl fmt::Display for Why {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Why::UnknownKey => "the key is not known",
            Why::BadCode => "pairing with a code that is not valid",
            Why::UnknownPurpose => "it wants something that this service does not know",
            Why::NoLinkDaemon => "the link daemon of the account does not run",
        })
    }
}

/// One line. `source` is `None` for all addresses that got no line of their
/// own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line {
    pub source: Option<Source>,
    pub why: Why,
    pub count: u64,
}

impl fmt::Display for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "refused: {}, from ", self.why)?;
        match &self.source {
            Some(source) => write!(f, "{source}")?,
            None => write!(f, "other addresses")?,
        }
        match self.count {
            1 => Ok(()),
            count => write!(f, ", {count} times"),
        }
    }
}

#[derive(Default)]
pub struct Refusals {
    /// When the last line was written, and what came after it.
    seen: HashMap<(Option<Source>, Why), (Instant, u64)>,
}

impl Refusals {
    /// Counts one. Gives the line when it has to be written now.
    pub fn note(&mut self, source: Source, why: Why, now: Instant) -> Option<Line> {
        let mut key = (Some(source), why);
        if !self.seen.contains_key(&key) && self.seen.len() >= limits::REFUSALS {
            key.0 = None;
        }
        let before = match self.seen.get_mut(&key) {
            Some((last, count)) if now.duration_since(*last) < limits::REFUSALS_WITHIN => {
                *count += 1;
                return None;
            }
            Some((_, count)) => *count,
            None => 0,
        };
        self.seen.insert(key, (now, 0));
        Some(Line {
            source: key.0,
            why,
            count: before + 1,
        })
    }

    /// The lines that are due, also of addresses that do not come again. What
    /// was quiet is forgotten.
    pub fn due(&mut self, now: Instant) -> Vec<Line> {
        let mut lines = Vec::new();
        self.seen.retain(|(source, why), (last, count)| {
            if now.duration_since(*last) < limits::REFUSALS_WITHIN {
                return true;
            }
            if *count == 0 {
                return false;
            }
            lines.push(Line {
                source: *source,
                why: *why,
                count: *count,
            });
            (*last, *count) = (now, 0);
            true
        });
        lines
    }
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr};
    use std::time::Duration;

    use super::*;

    fn address(n: u32) -> Source {
        Source::from(IpAddr::from(Ipv4Addr::from(0x0a00_0000 + n)))
    }

    #[test]
    fn an_address_gets_one_line_in_a_minute_with_the_count() {
        let mut refusals = Refusals::default();
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let line = refusals.note(address(1), Why::UnknownKey, start).unwrap();
        assert_eq!(
            line.to_string(),
            "refused: the key is not known, from 10.0.0.1"
        );
        for n in 1..=30 {
            assert_eq!(refusals.note(address(1), Why::UnknownKey, after(n)), None);
        }
        // Another reason and another address have lines of their own.
        assert!(refusals.note(address(1), Why::BadCode, after(1)).is_some());
        assert!(
            refusals
                .note(address(2), Why::UnknownKey, after(1))
                .is_some()
        );
        assert!(refusals.due(after(59)).is_empty());
        let due = refusals.due(after(60));
        assert_eq!(due.len(), 1);
        assert_eq!(
            due[0].to_string(),
            "refused: the key is not known, from 10.0.0.1, 30 times"
        );
        // And nothing more until the next minute is over.
        assert_eq!(refusals.note(address(1), Why::UnknownKey, after(61)), None);
        let line = refusals
            .note(address(1), Why::UnknownKey, after(120))
            .unwrap();
        assert_eq!(line.count, 2);
        assert!(refusals.due(after(300)).is_empty());
        assert!(refusals.seen.is_empty());
    }

    #[test]
    fn many_addresses_share_one_line() {
        let mut refusals = Refusals::default();
        let start = Instant::now();
        let lines = (0..limits::REFUSALS as u32 + 100)
            .filter_map(|n| refusals.note(address(n), Why::UnknownKey, start))
            .count();
        assert!(lines <= limits::REFUSALS + 1, "{lines}");
        assert!(refusals.seen.len() <= limits::REFUSALS + 1);
        let due = refusals.due(start + limits::REFUSALS_WITHIN);
        let [line] = due[..] else { panic!("{due:?}") };
        assert_eq!((line.source, line.count), (None, 99));
        assert!(line.to_string().contains("from other addresses, 99 times"));
    }
}
