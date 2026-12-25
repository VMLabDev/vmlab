use std::path::Path;
use std::process::Command;

pub fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        .filter(|s| !s.is_empty())
}

// Let Git resolve worktree-local HEAD and shared refs. Cargo treats a
// missing input as changed on every build.
fn watch(name: &str) -> bool {
    if let Some(path) = git(&["rev-parse", "--git-path", name])
        && Path::new(&path).exists()
    {
        println!("cargo:rerun-if-changed={path}");
        return true;
    }
    false
}

pub fn watch_head() {
    if watch("HEAD")
        && let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"])
        && !watch(&branch)
    {
        // A commit on a packed branch creates a loose ref without
        // touching packed-refs. Prefer this worktree's reflog when enabled.
        watch("packed-refs");
        if !watch("logs/HEAD") {
            watch("refs/heads");
        }
    }
}
