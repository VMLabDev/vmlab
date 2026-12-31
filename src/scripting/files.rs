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
        if let Some(line) = self.message(path) {
            let _ = writeln!(std::io::stderr(), "{line}");
        }
    }

    pub(crate) fn message(&self, path: &Path) -> Option<String> {
        if legacy(path)
            && self
                .0
                .lock_recover()
                .insert(path.canonicalize().unwrap_or_else(|_| path.to_owned()))
        {
            let line = format!(
                "warning: {path:?} uses a legacy Jarrah extension. Rename it to .jrh and update the script path."
            );
            return Some(crate::cli::text::report(&line).into_owned());
        }
        None
    }
}

#[test]
fn warnings_show_the_client_path() {
    // The served client is set once for the lifetime of a command.
    const CHILD: &str = "VMLAB_TEST_SCRIPT_WARNING_CLIENT";
    if std::env::var_os(CHILD).is_some() {
        let folder = Path::new("/state/clients").join("a".repeat(32));
        let client = crate::client_paths::Client::new(folder);
        let path = client.mount().join("home/me/lab/setup.ws");
        crate::client_paths::serve(client);
        Warnings::default().warn(&path);
        return;
    }
    let (_, module) = module_path!().split_once("::").unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            &format!("{module}::warnings_show_the_client_path"),
            "--nocapture",
        ])
        .env(CHILD, "1")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let warning = String::from_utf8_lossy(&output.stderr);
    assert!(warning.contains("\"/home/me/lab/setup.ws\""), "{warning}");
    assert!(!warning.contains("/state/clients/"), "{warning}");
}
