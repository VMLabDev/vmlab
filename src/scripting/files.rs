//! Filename diagnostics for local Jarrah scripts. Embedded scripts have no path.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::sync::LockRecover;

fn legacy(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("ws" | "wscript")
    )
}

pub(crate) fn rename_hint(path: &Path) -> String {
    let new = path.with_extension("jrh");
    if legacy(path) && !path.exists() && new.is_file() {
        format!(" (did you mean {}?)", new.display())
    } else {
        String::new()
    }
}

/// One set per CLI invocation. Daemons never emit migration warnings.
#[derive(Default)]
pub(crate) struct Warnings(Mutex<HashSet<PathBuf>>);

impl Warnings {
    pub(crate) fn warn(&self, path: &Path) {
        if legacy(path)
            && self
                .0
                .lock_recover()
                .insert(path.canonicalize().unwrap_or_else(|_| path.to_owned()))
        {
            let _ = writeln!(
                std::io::stderr(),
                "warning: {path:?} uses a legacy Jarrah extension. Rename it to .jrh and update the script path."
            );
        }
    }
}
