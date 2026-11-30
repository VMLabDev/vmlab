//! Which windows the capture helper serves, as a value (DESIGN.md H5, H6, B4):
//! the helper lists the top-level windows of the desktop on every tick and
//! hands the list here, and the tracker says which windows of which app
//! session opened, changed and closed since the last list, and which session
//! has shown no window in time. Testable on any host: the Windows calls that
//! fill the list stay in the helper.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// How long a session may show no window before the helper reports it (B4,
/// R5: a program that hands its work to a process outside the job).
pub const NO_WINDOW_AFTER: Duration = Duration::from_secs(30);

/// One top-level window as the helper found it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    pub hwnd: u64,
    pub pid: u32,
    /// The app session whose job holds the process, if any.
    pub session: Option<u32>,
    pub title: String,
    /// The window's visible bounds on the guest desktop.
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    /// The hwnd of its owner window, 0 for none.
    pub owner: u64,
    pub minimized: bool,
    pub focused: bool,
    pub resizable: bool,
    /// The window's DPI: it changes when the window moves to a monitor of
    /// another scale (AC10).
    pub dpi: u32,
    /// Shown, not cloaked, not a tool window, with an area.
    pub eligible: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Opened {
        hwnd: u64,
        session: u32,
    },
    /// The title, the minimized or the focused state, or the DPI changed.
    Changed {
        hwnd: u64,
        session: u32,
    },
    Closed {
        hwnd: u64,
        session: u32,
    },
    /// The session has shown no window for [`NO_WINDOW_AFTER`].
    NoWindow {
        session: u32,
    },
}

struct Session {
    since: Instant,
    shown: bool,
    reported: bool,
}

#[derive(Default)]
pub struct Tracker {
    sessions: BTreeMap<u32, Session>,
    /// The served windows, by hwnd, as last seen.
    windows: BTreeMap<u64, Seen>,
}

impl Tracker {
    pub fn watch(&mut self, session: u32, now: Instant) {
        self.sessions.insert(
            session,
            Session {
                since: now,
                shown: false,
                reported: false,
            },
        );
    }

    /// Ends a session: its windows close.
    pub fn unwatch(&mut self, session: u32) -> Vec<Change> {
        self.sessions.remove(&session);
        let gone: Vec<u64> = self
            .windows
            .iter()
            .filter(|(_, w)| w.session == Some(session))
            .map(|(&hwnd, _)| hwnd)
            .collect();
        gone.into_iter()
            .map(|hwnd| {
                self.windows.remove(&hwnd);
                Change::Closed { hwnd, session }
            })
            .collect()
    }

    pub fn watching(&self, session: u32) -> bool {
        self.sessions.contains_key(&session)
    }

    pub fn sessions(&self) -> impl Iterator<Item = u32> + '_ {
        self.sessions.keys().copied()
    }

    /// A served window as last seen.
    pub fn get(&self, hwnd: u64) -> Option<&Seen> {
        self.windows.get(&hwnd)
    }

    pub fn windows(&self) -> impl Iterator<Item = &Seen> {
        self.windows.values()
    }

    /// Takes the whole list of top-level windows and returns what changed.
    /// Closes come first, so a slot is free before an open needs it.
    pub fn update(&mut self, list: Vec<Seen>, now: Instant) -> Vec<Change> {
        let mut current: BTreeMap<u64, Seen> = BTreeMap::new();
        for seen in list {
            if !seen.eligible {
                continue;
            }
            if let Some(session) = seen.session
                && self.sessions.contains_key(&session)
            {
                current.insert(seen.hwnd, seen);
            }
        }
        let mut changes = Vec::new();
        let gone: Vec<(u64, u32)> = self
            .windows
            .iter()
            .filter(|(hwnd, old)| {
                current
                    .get(hwnd)
                    .is_none_or(|new| new.session != old.session)
            })
            .map(|(&hwnd, old)| (hwnd, old.session.expect("served windows have a session")))
            .collect();
        for (hwnd, session) in gone {
            self.windows.remove(&hwnd);
            changes.push(Change::Closed { hwnd, session });
        }
        for (hwnd, new) in current {
            let session = new.session.expect("filtered above");
            if let Some(s) = self.sessions.get_mut(&session) {
                s.shown = true;
            }
            match self.windows.get(&hwnd) {
                None => changes.push(Change::Opened { hwnd, session }),
                Some(old)
                    if old.title != new.title
                        || old.minimized != new.minimized
                        || old.focused != new.focused
                        || old.dpi != new.dpi =>
                {
                    changes.push(Change::Changed { hwnd, session });
                }
                Some(_) => {}
            }
            self.windows.insert(hwnd, new);
        }
        for (&session, s) in self.sessions.iter_mut() {
            if !s.shown && !s.reported && now.saturating_duration_since(s.since) >= NO_WINDOW_AFTER
            {
                s.reported = true;
                changes.push(Change::NoWindow { session });
            }
        }
        changes
    }

    /// Forgets a window, so that the next list opens it again: the helper
    /// retries a refused window this way once another window frees room.
    pub fn forget(&mut self, hwnd: u64) {
        self.windows.remove(&hwnd);
    }
}
