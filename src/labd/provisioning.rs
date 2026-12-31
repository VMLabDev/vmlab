//! The pieces `up`'s parallel provisioning (§7.2) runs on that are not the
//! lab runtime's: each machine's output led by its name, and the one error a
//! step stopped by someone else's failure carries.
//!
//! Machines provision in parallel, so their lines interleave on the one
//! stream `up` prints. [`OutputLines`] buffers a step's output to whole lines
//! and leads each with `<machine>: `, leaving alone a line that already does
//! (the runtime's own `"vm01": waiting for …` and a script's `vm01: …`).

use std::sync::{Arc, Mutex};

use crate::scripting::{OutputSink, ScriptCancelled};
use crate::sync::LockRecover;

/// A step that did not finish because another machine's step failed first
/// (§7.2: the first failed step fails `up` and cancels the rest). It is never
/// the error `up` reports while the failure that caused it is known.
#[derive(Debug)]
pub struct ProvisionCancelled;

impl std::fmt::Display for ProvisionCancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("cancelled: another machine's provisioning failed")
    }
}

impl std::error::Error for ProvisionCancelled {}

/// Whether `e` is a cancellation rather than a failure of its own — a
/// provision script stopped at a host call, or a wait or playbook abandoned.
pub fn is_cancelled(e: &anyhow::Error) -> bool {
    e.chain()
        .any(|c| c.is::<ProvisionCancelled>() || c.is::<ScriptCancelled>())
}

/// Of a failure already in hand and another, the one `up` should report: the
/// first real failure, never a cancellation it caused.
pub fn first_failure(held: anyhow::Error, next: anyhow::Error) -> anyhow::Error {
    if is_cancelled(&held) && !is_cancelled(&next) {
        next
    } else {
        held
    }
}

/// Whether `line` already leads with `machine`'s name.
fn names_machine(line: &str, machine: &str) -> bool {
    let bare = line
        .strip_prefix(machine)
        .is_some_and(|rest| rest.starts_with(": "));
    let quoted = line
        .strip_prefix('"')
        .and_then(|l| l.strip_prefix(machine))
        .is_some_and(|rest| rest.starts_with("\": "));
    bare || quoted
}

/// `line` led by `machine`'s name, unless it already is.
pub fn lead(machine: &str, line: &str) -> String {
    if names_machine(line, machine) {
        line.to_string()
    } else {
        format!("{machine}: {line}")
    }
}

/// Split very long lines too, so a script cannot grow the buffer indefinitely.
const MAX_LINE: usize = 16 * 1024;

pub struct OutputLines {
    sink: OutputSink,
    partial: Mutex<String>,
}

impl OutputLines {
    pub fn new(sink: OutputSink) -> Arc<Self> {
        Arc::new(Self {
            sink,
            partial: Mutex::new(String::new()),
        })
    }

    pub fn prefixed(machine: &str, sink: OutputSink) -> Arc<Self> {
        let machine = machine.to_string();
        Self::new(Arc::new(move |line| sink(lead(&machine, &line))))
    }

    pub fn sink(self: &Arc<Self>) -> OutputSink {
        let me = Arc::clone(self);
        Arc::new(move |chunk: String| me.write(&chunk))
    }

    fn write(&self, chunk: &str) {
        for part in chunk.split_inclusive('\n') {
            let mut text = part.strip_suffix('\n').unwrap_or(part);
            let mut partial = self.partial.lock_recover();
            while partial.len() + text.len() > MAX_LINE {
                let end = text.floor_char_boundary(MAX_LINE - partial.len());
                partial.push_str(&text[..end]);
                text = &text[end..];
                self.emit(&mut partial);
            }
            partial.push_str(text);
            if part.ends_with('\n') {
                self.emit(&mut partial);
            }
        }
    }

    fn emit(&self, partial: &mut String) {
        partial.push('\n');
        (self.sink)(std::mem::take(partial));
    }

    pub fn flush(&self) {
        let mut rest = self.partial.lock_recover();
        if !rest.is_empty() {
            self.emit(&mut rest);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn capture() -> (OutputSink, Arc<Mutex<Vec<String>>>) {
        let got: Arc<Mutex<Vec<String>>> = Arc::default();
        let into = Arc::clone(&got);
        (Arc::new(move |s: String| into.lock().unwrap().push(s)), got)
    }

    #[test]
    fn every_line_is_led_by_the_machine() {
        let (sink, got) = capture();
        let p = OutputLines::prefixed("vm01", sink);
        let out = p.sink();
        out("one\ntw".into());
        out("o\n".into());
        out("three".into());
        p.flush();
        assert_eq!(
            *got.lock().unwrap(),
            vec!["vm01: one\n", "vm01: two\n", "vm01: three\n"]
        );
    }

    #[test]
    fn handler_prints_join_per_run_and_flush_the_last_fragment_once() {
        let (sink, got) = capture();
        let lines = OutputLines::new(sink);
        let out = lines.sink();
        out("part".into());
        assert!(got.lock().unwrap().is_empty());
        out("ial\nnext\ntail".into());
        lines.flush();
        lines.flush();
        assert_eq!(*got.lock().unwrap(), ["partial\n", "next\n", "tail\n"]);
    }

    #[test]
    fn long_unterminated_output_splits_at_a_character_boundary() {
        let (sink, got) = capture();
        let lines = OutputLines::prefixed("db", sink);
        let prefix = "x".repeat(MAX_LINE - 1);
        lines.write(&prefix);
        lines.write("é");
        assert_eq!(*got.lock().unwrap(), [format!("db: {prefix}\n")]);
        lines.flush();
        assert_eq!(got.lock().unwrap()[1], "db: é\n");
    }

    #[test]
    fn a_line_that_already_names_the_machine_is_left_alone() {
        assert_eq!(lead("vm01", "vm01: ready\n"), "vm01: ready\n");
        assert_eq!(
            lead("vm01", "\"vm01\": waiting for its shares\n"),
            "\"vm01\": waiting for its shares\n"
        );
        assert_eq!(
            lead("vm01", "vm011: someone else\n"),
            "vm01: vm011: someone else\n",
            "a longer name sharing the prefix is not this machine"
        );
        assert_eq!(
            lead("vm01", "e2e-provision done on vm01\n"),
            "vm01: e2e-provision done on vm01\n"
        );
    }

    #[test]
    fn a_failure_outranks_the_cancellations_it_caused() {
        let real = anyhow::anyhow!("provision a.jrh: boom");
        let cancelled = anyhow::Error::new(ProvisionCancelled);
        let script = anyhow::Error::new(ScriptCancelled).context("provision b.jrh");
        assert!(is_cancelled(&cancelled) && is_cancelled(&script));
        assert!(!is_cancelled(&real));
        let held = first_failure(cancelled, real);
        assert_eq!(held.to_string(), "provision a.jrh: boom");
        let held = first_failure(held, script);
        assert_eq!(held.to_string(), "provision a.jrh: boom");
    }
}
