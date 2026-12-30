//! The question for each path outside of the lab folder, before a server gets
//! it (F10 of `docs/plans/server-mode/DESIGN.md`), and `vmlab server accept`.
//! Unfinished.

use std::fmt::Write as _;
use std::io::IsTerminal as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail, ensure};

use super::server_setup::confirm;
use super::text::shown;
use crate::client_files::accepted::Accepted;
use crate::client_files::list::{self, Allowed, List, Right};
use crate::config::LabFile;
use crate::freeze::Family;
use crate::known_servers::Servers;

/// The list of the lab in this folder. The user has accepted all of it when this
/// comes back. A lab that cannot run on a server is refused before the question.
pub(super) fn list_of(lab: &Path) -> Result<List> {
    can_run(lab, &crate::instance::load(lab)?)?;
    let list = list::of_lab(lab)?;
    let servers = Servers::open()?;
    let is_terminal = std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
    let answer = is_terminal.then_some(confirm);
    ask(&servers, &list, answer)?;
    Ok(list)
}

/// Says why this lab cannot run on a server.
fn can_run(lab: &Path, file: &LabFile) -> Result<()> {
    if let Some(Family::Worktree { .. }) = Family::of(lab)? {
        bail!(
            "This lab is in a linked git worktree, and the lab of its main checkout is frozen. Such \
             a lab starts from the frozen disks on this machine, so it cannot run on a server. To \
             run it here, add --server="
        );
    }
    use crate::config::validate::{declared_family, server_refusals};
    let refused = server_refusals(file, declared_family);
    if !refused.is_empty() {
        let refused: Vec<_> = refused.into_iter().map(|it| it.message).collect();
        bail!("Nothing was started.\n{}", refused.join("\n"));
    }
    Ok(())
}

/// Asks for each path that is open, and stores each yes before the next
/// question. Without somebody to ask it names the paths. Gives how many were
/// accepted.
fn ask(
    servers: &Servers,
    list: &List,
    answer: Option<impl Fn(&str) -> Result<bool>>,
) -> Result<usize> {
    let accepted = Accepted::load(servers)?;
    let open = accepted.open(list);
    if open.is_empty() {
        return Ok(0);
    }
    let table = table(&open);
    let Some(answer) = answer else {
        bail!(
            "The lab file names paths outside of its folder, and you have not accepted that a \
             server uses them:\n{table}Nothing was started. Run `vmlab server accept` in the lab \
             folder on a terminal, or name the paths there:\n{}",
            commands(&open)
        );
    };
    eprint!(
        "The lab file names paths outside of its folder. The server of this lab can use them \
         only when you accept it:\n{table}"
    );
    for (path, allowed) in &open {
        let what = match allowed.right {
            Right::Read => "read",
            Right::Write => "read and change",
        };
        let question = format!("May the server {what} {}?", name(path));
        if !answer(&question)? {
            bail!(
                "Nothing was started, because {} was not accepted.",
                name(path)
            );
        }
        Accepted::accept(servers, &list.lab, path, allowed.right)?;
    }
    Ok(open.len())
}

/// `vmlab server accept`. With paths it asks nothing: the user has named each
/// one, so a path that comes into the lab file later is not accepted with them.
pub(super) fn accept(paths: &[PathBuf], write: bool) -> Result<()> {
    let folder = std::env::current_dir().context("finding the present folder")?;
    let lab = crate::paths::find_lab_root(&folder)?;
    let list = list::of_lab(&lab)?;
    let servers = Servers::open()?;
    let count = if paths.is_empty() {
        let is_terminal = std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
        ask(&servers, &list, is_terminal.then_some(confirm))?
    } else {
        accept_named(&servers, &list, paths, write)?
    };
    for path in &list.missing {
        println!(
            "{} is not there, so there is nothing to accept yet.",
            name(path)
        );
    }
    match count {
        0 => println!("No path of this lab waits for a yes."),
        count => println!("Accepted: {count}."),
    }
    Ok(())
}

fn accept_named(servers: &Servers, list: &List, paths: &[PathBuf], write: bool) -> Result<usize> {
    let accepted = Accepted::load(servers)?;
    let open = accepted.open(list);
    // All of them are looked at before the first one is stored.
    for path in paths {
        let Some((_, named)) = list.outside().find(|(named, _)| *named == path) else {
            bail!(
                "The lab file names no path {} outside of its folder. Paths that wait for a \
                 yes:\n{}",
                name(path),
                table(&open)
            );
        };
        ensure!(
            write || named.right == Right::Read,
            "The lab file lets the server change {} and not only read it. Add --write to accept \
             that.",
            name(path)
        );
    }
    let open = open.into_iter().filter(|(path, _)| paths.contains(path));
    let mut count = 0;
    for (path, allowed) in open {
        Accepted::accept(servers, &list.lab, path, allowed.right)?;
        count += 1;
    }
    Ok(count)
}

/// A path of the lab file, on the terminal.
fn name(path: &Path) -> String {
    shown(&path.to_string_lossy(), &[]).into_owned()
}

fn table(open: &[(&PathBuf, &Allowed)]) -> String {
    let mut out = String::new();
    for (path, allowed) in open {
        let right = match allowed.right {
            Right::Read => "read ",
            Right::Write => "write",
        };
        let _ = writeln!(
            out,
            "  {right}  {}  ({})",
            name(path),
            shown(&allowed.by, &[])
        );
    }
    out
}

/// The commands that accept these paths. The lab file can come from somebody
/// else, so the words are quoted for the shell.
fn commands(open: &[(&PathBuf, &Allowed)]) -> String {
    let mut out = String::new();
    for (path, allowed) in open {
        let option = match allowed.right {
            Right::Read => "",
            Right::Write => " --write",
        };
        let plain = path.to_string_lossy();
        // A path with characters that steer the terminal is not typed again.
        if name(path) == plain
            && let Ok(word) = shlex::try_quote(&plain)
        {
            let _ = writeln!(out, "  vmlab server accept{option} -- {word}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;

    fn servers(folder: &Path) -> Servers {
        Servers::at(folder.join("servers")).unwrap()
    }

    fn list(paths: &[(&str, Right)]) -> List {
        let entry = |(path, right): &(&str, Right)| {
            let by = "vm \"a\": share".to_owned();
            (PathBuf::from(path), Allowed { right: *right, by })
        };
        List {
            lab: "/lab".into(),
            name: "demo".into(),
            home: "/home/ann".into(),
            paths: paths.iter().map(entry).collect(),
            links: BTreeMap::new(),
            missing: BTreeSet::new(),
            hidden: BTreeSet::new(),
            held: BTreeSet::new(),
        }
    }

    #[test]
    fn a_lab_that_cannot_run_on_a_server_is_refused_with_the_reason() {
        let folder = tempfile::tempdir().unwrap();
        let refusal = |lab: &Path, fields: &str| {
            let text = format!("import <vmlab.wcl>\nlab \"demo\" {{ {fields} }}\n");
            let file = crate::config::load_lab_source(&text, "<test>", lab).unwrap();
            can_run(lab, &file).map_err(|error| error.to_string())
        };
        let vm = |fields: &str| {
            format!(r#"vm "a" {{ template = "x86_64/a" nic {{ nat = true }} {fields} }}"#)
        };
        let lab = folder.path();
        assert_eq!(refusal(lab, &vm(r#"cdrom = "a.iso""#)), Ok(()));
        let share = r#"share { host = "." guest = "/s" }"#;
        assert_eq!(refusal(lab, &vm(share)), Ok(()));
        let linux = format!("profile = \"linux-modern\" {share}");
        assert_eq!(refusal(lab, &vm(&linux)), Ok(()));
        for (fields, what) in [
            (
                vm(&format!("profile = \"windows-11\" {share}")),
                "vm \"a\" has a shared folder (`share`) and a Windows guest",
            ),
            (
                vm(&format!("profile = \"macos\" {share}")),
                "vm \"a\" has a shared folder (`share`) and a macOS guest",
            ),
            (
                r#"container "c" { image = "x" volume { host = "data" target = "/d" } }"#.into(),
                "container \"c\" has a volume in a folder of the host",
            ),
            (
                format!(r#"@dev(workspace = "src") {}"#, vm("")),
                "vm \"a\" has a workspace",
            ),
        ] {
            let text = refusal(lab, &fields).unwrap_err();
            assert!(text.contains(what), "{text}");
            assert!(text.contains("does not work with a server yet"), "{text}");
        }
        let named = r#"container "c" { image = "x" volume { name = "kept" target = "/k" } }"#;
        assert_eq!(refusal(lab, named), Ok(()));

        // O5, as `git worktree add` and `vmlab worktree freeze` leave it.
        let (main, linked) = (lab.join("main"), lab.join("linked"));
        let git = main.join(".git/worktrees/linked");
        std::fs::create_dir_all(&git).unwrap();
        std::fs::create_dir_all(&linked).unwrap();
        std::fs::write(linked.join(".git"), format!("gitdir: {}\n", git.display())).unwrap();
        std::fs::write(git.join("commondir"), "../..\n").unwrap();
        let back = format!("{}\n", linked.join(".git").display());
        std::fs::write(git.join("gitdir"), back).unwrap();
        assert_eq!(refusal(&linked, &vm("")), Ok(()));
        let local = crate::paths::lab_local_dir(&main.canonicalize().unwrap());
        std::fs::create_dir_all(&local).unwrap();
        let frozen = crate::freeze::WorktreeConfig {
            generation: 1,
            snapshot: "base".into(),
            imported: false,
        };
        frozen.save(&local).unwrap();
        let text = refusal(&linked, &vm("")).unwrap_err();
        assert!(text.contains("linked git worktree"), "{text}");
        assert!(text.contains("cannot run on a server"), "{text}");
        assert_eq!(refusal(&main, &vm("")), Ok(()));
    }

    type Nobody = fn(&str) -> Result<bool>;

    #[test]
    fn f10_a_yes_is_asked_for_once_and_again_when_the_right_grows() {
        let folder = tempfile::tempdir().unwrap();
        let servers = servers(folder.path());
        let asked = RefCell::new(Vec::new());
        let yes = |question: &str| {
            asked.borrow_mut().push(question.to_owned());
            Ok(true)
        };
        let reads = list(&[("/lab", Right::Write), ("/srv/a", Right::Read)]);
        assert_eq!(ask(&servers, &reads, Some(yes)).unwrap(), 1);
        assert_eq!(asked.take(), ["May the server read /srv/a?"]);
        // The answer is on the disk, for any later program.
        assert_eq!(ask(&servers, &reads, Some(yes)).unwrap(), 0);
        let writes = list(&[("/srv/a", Right::Write)]);
        assert_eq!(ask(&servers, &writes, Some(yes)).unwrap(), 1);
        assert_eq!(asked.take(), ["May the server read and change /srv/a?"]);
        assert_eq!(ask(&servers, &reads, Some(yes)).unwrap(), 0);
        // Another lab has its own answers.
        let other = List {
            lab: "/other".into(),
            ..list(&[("/srv/a", Right::Read)])
        };
        assert_eq!(ask(&servers, &other, Some(yes)).unwrap(), 1);
    }

    #[test]
    fn f10_a_no_stores_nothing_and_the_next_command_asks_again() {
        let folder = tempfile::tempdir().unwrap();
        let servers = servers(folder.path());
        let list = list(&[("/srv/a", Right::Read)]);
        for _ in 0..2 {
            let error = ask(&servers, &list, Some(|_: &str| Ok(false))).unwrap_err();
            assert!(error.to_string().contains("was not accepted"), "{error}");
            assert_eq!(Accepted::load(&servers).unwrap(), Accepted::default());
        }
        // As a Ctrl-C or the end of the input.
        ask(&servers, &list, Some(|_: &str| bail!("gone"))).unwrap_err();
        assert_eq!(Accepted::load(&servers).unwrap(), Accepted::default());
    }

    #[test]
    fn f10_without_a_terminal_the_command_stops_and_names_the_paths() {
        let folder = tempfile::tempdir().unwrap();
        let servers = servers(folder.path());
        let list = list(&[
            ("/srv/it's $(id)", Right::Write),
            ("/srv/b", Right::Read),
            ("/srv/\u{1b}[2J", Right::Read),
        ]);
        let error = ask(&servers, &list, None::<Nobody>)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("write  /srv/it's $(id)  (vm \"a\": share)"),
            "{error}"
        );
        assert!(error.contains("vmlab server accept -- /srv/b\n"), "{error}");
        assert!(!error.contains('\u{1b}'), "{error}");
        let command = error.lines().find(|line| line.contains("--write")).unwrap();
        let words = shlex::split(command).unwrap();
        assert_eq!(words[4..], ["--", "/srv/it's $(id)"]);
        assert_eq!(Accepted::load(&servers).unwrap(), Accepted::default());
    }

    #[test]
    fn f10_named_paths_are_accepted_without_a_terminal_and_no_others() {
        let folder = tempfile::tempdir().unwrap();
        let servers = servers(folder.path());
        let list = list(&[
            ("/lab", Right::Write),
            ("/srv/a", Right::Read),
            ("/srv/b", Right::Write),
            ("/srv/c", Right::Read),
        ]);
        let accept = |paths: &[&str], write| {
            let paths: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
            accept_named(&servers, &list, &paths, write)
        };
        let open = || {
            let accepted = Accepted::load(&servers).unwrap();
            accepted.open(&list).len()
        };
        for path in ["/srv", "/srv/x", "/lab", "/srv/a/"] {
            // The last one is the same path.
            assert_eq!(accept(&["/srv/a", path], false).is_ok(), path == "/srv/a/");
        }
        assert_eq!(open(), 2);
        let error = accept(&["/srv/b"], false).unwrap_err().to_string();
        assert!(error.contains("--write"), "{error}");
        assert_eq!(open(), 2);
        assert_eq!(accept(&["/srv/b"], true).unwrap(), 1);
        assert_eq!(open(), 1);
    }
}
