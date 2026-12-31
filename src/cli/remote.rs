//! Which server a command runs on, and where each command runs (sections 8.1
//! and 8.2 of `docs/plans/server-mode/DESIGN.md`, PRD §23.6). Unfinished.

use std::io::{IsTerminal as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context as _, Result, bail};
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::mpsc;

use super::lab::LabCmd;
use super::record::RecordCmd;
use super::tty_attach::{RawTerminal, read_input};
use super::{Cli, Command, SnapshotCmd, VmCmd, accept, lab};
use crate::client_files::list::{List, Right};
use crate::client_files::served::Served;
use crate::clientd::{self, Want};
use crate::config::validate::is_dns_label;
use crate::known_servers::Servers;
use crate::remote_command::{self, Event, Exit, Here, Lost, Request, Shown, Size, Terminal};
use crate::template::cli::TemplateCmd;

/// Where a command runs when the user has chosen a server (X2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    Server(Rule),
    /// On the machine where it was typed. It never runs over the connection:
    /// `server` could pair another machine, and the daemons are hidden (X3).
    Client,
    /// Nobody has built it for a server yet. The name is for the message.
    NotYet(&'static str),
}

/// How a command runs on a server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Rule {
    /// For messages.
    pub name: &'static str,
    /// It runs to its end when the client goes away. The others end with it
    /// (W6).
    pub goes_on: bool,
    /// It reads its standard input. One that does not must leave it alone, as
    /// on this machine: the input can belong to a loop of the shell.
    pub input: bool,
    pub lab: LabOf,
    /// It can need files of the client. So the client serves those of the lab
    /// around the folder first (F9).
    pub files: bool,
}

/// How a command names its lab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LabOf {
    /// It is the one around the present folder.
    Folder,
    /// The words of the command name it, or it needs none.
    Words,
    /// A word is a machine of the lab around the folder, or a lab.
    Either,
}

/// The lab of a `[lab/]machine`. Without one it is the lab of the folder.
fn lab_of(reference: Option<&String>) -> LabOf {
    match reference {
        Some(reference) if reference.contains('/') => LabOf::Words,
        _ => LabOf::Folder,
    }
}

/// A command that shows something and ends with the connection.
fn shows(name: &'static str, lab: LabOf) -> Place {
    Place::Server(Rule {
        name,
        goes_on: false,
        input: false,
        lab,
        files: false,
    })
}

/// A command that changes something. Half of it would be worse than all of it,
/// so it goes on without the connection.
fn changes(name: &'static str, lab: LabOf) -> Place {
    Place::Server(Rule {
        name,
        goes_on: true,
        input: false,
        lab,
        files: false,
    })
}

/// One that starts machines, or else has to read the lab file and the files that
/// it names.
fn starts(name: &'static str, lab: LabOf) -> Place {
    with_files(changes(name, lab))
}

fn with_files(place: Place) -> Place {
    match place {
        Place::Server(rule) => Place::Server(Rule {
            files: true,
            ..rule
        }),
        place => place,
    }
}

/// The place of each command. There is no default branch, so a new command does
/// not compile until somebody has decided about it.
pub(crate) fn place(command: &Command) -> Place {
    match command {
        Command::Status { .. } => shows("status", LabOf::Folder),
        Command::Exec { vm, .. } => shows("exec", lab_of(Some(vm))),
        Command::Shell { vm, .. } => Place::Server(Rule {
            name: "shell",
            goes_on: false,
            input: true,
            lab: lab_of(Some(vm)),
            files: false,
        }),
        Command::Logs { target, .. } => shows(
            "logs",
            match target {
                None => LabOf::Folder,
                Some(target) if target.contains('/') => LabOf::Words,
                Some(_) => LabOf::Either,
            },
        ),
        // This asks the server if there is a console. [`run`] does the rest.
        Command::Console {
            clipboard: Some(_), ..
        } => Place::NotYet("console --clipboard"),
        Command::Console { vm, .. } => shows("console", lab_of(Some(vm))),
        Command::Port { machine, .. } => shows("port", lab_of(Some(machine))),
        Command::Validate => with_files(shows("validate", LabOf::Folder)),
        Command::Up { .. } => starts("up", LabOf::Folder),
        Command::Down { .. } => changes("down", LabOf::Folder),
        Command::Destroy { .. } => changes("destroy", LabOf::Folder),
        Command::Pull { .. } => starts("pull", LabOf::Folder),
        Command::Vm { cmd } => match cmd {
            VmCmd::Start { vm, .. } => starts("vm start", lab_of(Some(vm))),
            VmCmd::Stop { vm, .. } => changes("vm stop", lab_of(Some(vm))),
            VmCmd::Balloon { .. } => Place::NotYet("vm balloon"),
            VmCmd::Ip { .. } => Place::NotYet("vm ip"),
            VmCmd::Restart { vm, .. } => starts("vm restart", lab_of(Some(vm))),
            VmCmd::Destroy { .. } => Place::NotYet("vm destroy"),
            VmCmd::Screenshot { vm, .. } => with_files(shows("vm screenshot", lab_of(Some(vm)))),
            VmCmd::Sendkeys { .. } => Place::NotYet("vm sendkeys"),
            VmCmd::MouseMove { .. } => Place::NotYet("vm mouse-move"),
            VmCmd::Click { .. } => Place::NotYet("vm click"),
            VmCmd::Drag { .. } => Place::NotYet("vm drag"),
            VmCmd::Ocr { .. } => Place::NotYet("vm ocr"),
            VmCmd::FindImage { vm, .. } => with_files(shows("vm find-image", lab_of(Some(vm)))),
        },
        Command::Lab { cmd } => match cmd {
            LabCmd::List { .. } => shows("lab list", LabOf::Words),
            LabCmd::Info { .. } => shows("lab info", LabOf::Words),
            LabCmd::Stop { .. } => changes("lab stop", LabOf::Words),
            LabCmd::Destroy { .. } => changes("lab destroy", LabOf::Words),
            LabCmd::Restart { .. } => Place::NotYet("lab restart"),
            LabCmd::Move { .. } => Place::NotYet("lab move"),
        },
        // They also work on a lab that is down. Its daemon starts for them, and reads
        // the lab file.
        Command::Snapshot { cmd } => match cmd {
            SnapshotCmd::Create { vm, .. } => starts("snapshot create", lab_of(vm.as_ref())),
            SnapshotCmd::Restore { vm, .. } => starts("snapshot restore", lab_of(vm.as_ref())),
            SnapshotCmd::Delete { vm, .. } => starts("snapshot delete", lab_of(Some(vm))),
            SnapshotCmd::List { vm } => with_files(shows("snapshot list", lab_of(Some(vm)))),
        },
        Command::Template {
            cmd: TemplateCmd::Build { file: None, .. },
        } => starts("template build", LabOf::Folder),
        Command::Template {
            cmd: TemplateCmd::Export { .. },
        } => with_files(shows("template export", LabOf::Folder)),

        Command::Doctor
        | Command::Jrhi { .. }
        | Command::Wscripti { .. }
        | Command::Server { .. }
        | Command::Daemon { .. }
        | Command::Vncbridge { .. }
        | Command::Appsession(_)
        | Command::Supervisord
        | Command::Labd { .. }
        | Command::Linkd
        | Command::HandedOver
        | Command::Deliver { .. }
        | Command::Clientd { .. } => Place::Client,

        Command::Debug(_) => Place::NotYet("debug"),
        Command::Container { .. } => Place::NotYet("container"),
        Command::Machine { .. } => Place::NotYet("machine"),
        Command::Clipboard { .. } => Place::NotYet("clipboard"),
        Command::Usb { .. } => Place::NotYet("usb"),
        Command::Record { cmd } => match cmd {
            RecordCmd::Start { vm, .. } => starts("record start", lab_of(Some(vm))),
            RecordCmd::Stop { vm, .. } => changes("record stop", lab_of(Some(vm))),
            RecordCmd::Status { vm, .. } => shows("record status", lab_of(vm.as_ref())),
        },
        Command::Dns { .. } => Place::NotYet("dns"),
        Command::Worktree { .. } => Place::NotYet("worktree"),
        Command::Playbook { .. } => Place::NotYet("playbook"),
        Command::Template { .. } => Place::NotYet("template"),
        Command::Script { .. } => with_files(shows("script", LabOf::Folder)),
        Command::App { .. } => Place::NotYet("app"),
        Command::Dev { .. } => Place::NotYet("dev"),
        Command::Cp { src, dest } => {
            let lab = match guest(src, dest) {
                Some(vm) if vm.contains('/') => LabOf::Words,
                _ => LabOf::Folder,
            };
            with_files(shows("cp", lab))
        }
        Command::Tail { .. } => Place::NotYet("tail"),
        Command::Eventlog { .. } => Place::NotYet("eventlog"),
        Command::Osinfo { .. } => Place::NotYet("osinfo"),
        Command::Fastpath => Place::NotYet("fastpath"),
    }
}

/// The labs and machines that a command of [`Place::Server`] names, each as the
/// user wrote it.
fn references(command: &Command) -> Vec<&str> {
    match command {
        Command::Up { vms, .. } | Command::Down { vms, .. } | Command::Pull { vms } => {
            vms.iter().map(String::as_str).collect()
        }
        Command::Exec { vm, .. } | Command::Shell { vm, .. } | Command::Console { vm, .. } => {
            vec![vm.as_str()]
        }
        Command::Vm {
            cmd:
                VmCmd::Start { vm, .. }
                | VmCmd::Restart { vm, .. }
                | VmCmd::Screenshot { vm, .. }
                | VmCmd::FindImage { vm, .. }
                | VmCmd::Stop { vm, .. },
        } => vec![vm.as_str()],
        Command::Cp { src, dest } => guest(src, dest).into_iter().collect(),
        Command::Record { cmd } => match cmd {
            RecordCmd::Start { vm, .. } | RecordCmd::Stop { vm, .. } => vec![vm.as_str()],
            RecordCmd::Status { vm, .. } => vm.iter().map(String::as_str).collect(),
        },
        Command::Port { machine, .. } => vec![machine.as_str()],
        Command::Logs { target, .. } => target.iter().map(String::as_str).collect(),
        Command::Lab {
            cmd: LabCmd::Info { lab, .. } | LabCmd::Stop { lab, .. } | LabCmd::Destroy { lab, .. },
        } => vec![lab.as_str()],
        Command::Snapshot { cmd } => match cmd {
            SnapshotCmd::Create { vm, .. } | SnapshotCmd::Restore { vm, .. } => {
                vm.iter().map(String::as_str).collect()
            }
            SnapshotCmd::List { vm } | SnapshotCmd::Delete { vm, .. } => vec![vm.as_str()],
        },
        _ => Vec::new(),
    }
}

fn guest<'a>(src: &'a str, dest: &'a str) -> Option<&'a str> {
    [dest, src].into_iter().find_map(|word| {
        let (vm, path) = word.split_once(':')?;
        (!vm.is_empty() && !path.is_empty()).then_some(vm)
    })
}

/// Check the client's own list after acceptance, before sending any words.
fn check_operands(command: &Command, files: &List, cwd: &Path) -> Result<()> {
    let read = |path: &str| files.check_operand(&cwd.join(path), Right::Read);
    let write = |path: &Path| files.check_operand(&cwd.join(path), Right::Write);
    let video = |path: &Path, timeline: bool| -> Result<()> {
        write(path)?;
        if timeline {
            write(&crate::record::timeline_path(path))?;
        }
        Ok(())
    };
    match command {
        Command::Cp { src, dest } if guest("", dest).is_some() => read(src)?,
        Command::Cp { dest, .. } => write(Path::new(dest))?,
        Command::Vm {
            cmd: VmCmd::FindImage { image, .. },
        } => read(image)?,
        Command::Vm {
            cmd: VmCmd::Screenshot { path, .. },
        } => write(Path::new(path))?,
        Command::Template {
            cmd: TemplateCmd::Export { out, .. },
        } => write(out)?,
        Command::Record {
            cmd: RecordCmd::Start {
                output, options, ..
            },
        } => match output {
            Some(path) => video(path, options.timeline)?,
            None => write(&files.lab.join("vmlab-results/recordings"))?,
        },
        Command::Up { record, .. }
        | Command::Script { record, .. }
        | Command::Vm {
            cmd: VmCmd::Start { record, .. } | VmCmd::Restart { record, .. },
        } => {
            if let Command::Script { script, .. } = command {
                files.check_operand(&files.lab.join(script), Right::Read)?;
            }
            for target in &record.record {
                video(&target.path, record.options.timeline)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Map only the host operands. The daemon resolves the script itself from
/// the lab root, and the guest can have its own drive letters and colons.
impl Cli {
    pub(crate) fn mount_paths(
        &mut self,
        client: &crate::client_paths::Client,
        folder: &std::path::Path,
        has_files: bool,
    ) -> Result<()> {
        let resolve = |path: &std::path::Path| -> Result<PathBuf> {
            anyhow::ensure!(has_files, "this command needs a lab served by this client");
            anyhow::ensure!(!path.as_os_str().is_empty(), "empty client path");
            Ok(client.resolve(&folder.join(path)))
        };
        match &mut self.command {
            Command::Cp { src, dest } if guest("", dest).is_some() => {
                *src = resolve(src.as_ref())?.display().to_string();
            }
            Command::Cp { dest, .. } => {
                *dest = resolve(dest.as_ref())?.display().to_string();
                // cmd_cp parses its operands again after resolution.
                anyhow::ensure!(
                    !dest.contains(':'),
                    "a cp destination on the client cannot contain ':'"
                );
            }
            Command::Vm {
                cmd: VmCmd::Screenshot { path, .. } | VmCmd::FindImage { image: path, .. },
            } => *path = resolve(path.as_ref())?.display().to_string(),
            Command::Template {
                cmd: TemplateCmd::Export { out, .. },
            } => *out = resolve(out)?,
            Command::Record {
                cmd: RecordCmd::Start { output, .. },
            } => {
                anyhow::ensure!(has_files, "recording needs a lab served by this client");
                if let Some(path) = output {
                    *path = resolve(path)?;
                }
            }
            Command::Up { record, .. }
            | Command::Script { record, .. }
            | Command::Vm {
                cmd: VmCmd::Start { record, .. } | VmCmd::Restart { record, .. },
            } => {
                for target in &mut record.record {
                    anyhow::ensure!(is_dns_label(&target.machine), "invalid recording machine");
                    target.path = resolve(&target.path)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

/// A word that can name neither a lab nor a machine. Names become parts of paths
/// on the server, so the link daemon lets no other word through.
pub(crate) fn bad_reference(command: &Command) -> Option<&str> {
    let is_good = |reference: &str| {
        let parts: Vec<_> = reference.split('/').collect();
        parts.len() <= 2 && parts.into_iter().all(is_dns_label)
    };
    references(command)
        .into_iter()
        .find(|reference| !is_good(reference))
}

/// The server of this command, first match wins (X1). An empty name means this
/// machine.
fn server_of(
    option: Option<&str>,
    variable: Option<String>,
    chosen: impl FnOnce() -> Result<Option<String>>,
) -> Result<Option<String>> {
    let server = match option.map(str::to_owned).or(variable) {
        Some(server) => Some(server),
        None => chosen()?,
    };
    Ok(server.filter(|server| !server.is_empty()))
}

/// Runs the command on its server. `None` when it runs on this machine.
pub(super) fn run(cli: &Cli) -> Result<Option<ExitCode>> {
    let place = place(&cli.command);
    if place == Place::Client {
        return Ok(None);
    }
    let variable = std::env::var("VMLAB_SERVER").ok();
    let Some(server) = server_of(cli.server(), variable, crate::known_servers::chosen_here)? else {
        return Ok(None);
    };
    let rule = match place {
        Place::Server(rule) => rule,
        Place::NotYet(name) => bail!(
            "{} To run it on this machine, add --server=",
            remote_command::not_yet(name)
        ),
        Place::Client => return Ok(None),
    };
    let lab = match rule.lab {
        LabOf::Folder => Some(lab::current_lab()?),
        LabOf::Either => lab::current_lab().ok(),
        LabOf::Words if rule.files => named_lab(&server, &cli.command),
        LabOf::Words => None,
    };
    let lab = match lab {
        // The server knows the lab by its real path.
        Some((name, root)) => Some((name, root.canonicalize()?)),
        None => None,
    };
    let files = match &lab {
        Some((_, folder)) if rule.files => {
            let files = accept::list_of(folder)?;
            check_operands(&cli.command, &files, &std::env::current_dir()?)?;
            Some(files)
        }
        _ => None,
    };
    let opens_ports = matches!(
        cli.command,
        Command::Up { .. }
            | Command::Vm {
                cmd: VmCmd::Start { .. }
            }
    );
    let terminal = terminal(rule.input);
    let keys = terminal.is_some_and(|terminal| terminal.keys);
    let name = lab.as_ref().map(|(name, _)| name.clone());
    let request = Request::new(remote_command::own_words()?, lab, rule.input, terminal)?;
    let end = lab::rt()?.block_on(async {
        if let Some(files) = files {
            let taken = clientd::serve_files(&server, files).await?;
            if opens_ports {
                for why in taken {
                    eprintln!(
                        "warning: on this machine {why}. The lab starts, and its forward opens \
                         as soon as it can."
                    );
                }
            }
        }
        let mut stream = clientd::call(&server, Want::Command).await?;
        // The terminal of the server does the rest from here on.
        let raw = keys.then(RawTerminal::new).transpose()?;
        let here = Here {
            input: rule.input.then(|| read_input(std::io::stdin())),
            events: events()?,
        };
        let mut output = Shown::new(std::io::stdout(), !keys);
        let mut errors = Shown::new(std::io::stderr(), !keys);
        let end = remote_command::run(&mut stream, &request, here, &mut output, &mut errors).await;
        output.finish()?;
        errors.finish()?;
        drop(raw);
        end
    });
    match end {
        Ok(exit) => {
            if let (Exit::Code(0), Command::Console { vm, tcp, .. }) = (exit, &cli.command) {
                let (lab, vm) = lab::split_vm_ref(vm)?;
                let lab = lab.or(name).context("the command names no lab")?;
                super::console::open_from_server(&server, &lab, &vm, *tcp)?;
            }
            Ok(Some(ExitCode::from(exit.code())))
        }
        Err(error) => match error.downcast_ref::<Lost>() {
            Some(lost) => {
                // The terminal can be in the middle of a line of the guest.
                if keys {
                    std::io::stderr().write_all(b"\n")?;
                }
                bail!(lost_message(&server, rule, &cli.command, lost.started))
            }
            None => Err(error),
        },
    }
}

/// The lab that a word of the command names, when its folder is known: that of the
/// present folder, or of a lab of this machine that runs on this server. The
/// command works without it too, for a lab that somebody else has started.
fn named_lab(server: &str, command: &Command) -> Option<(String, PathBuf)> {
    let (name, _) = references(command).first()?.split_once('/')?;
    if let Ok(here) = lab::current_lab()
        && here.0 == name
    {
        return Some(here);
    }
    let folder = Servers::open().and_then(|servers| folder_of(&servers, server, name));
    Some((name.to_owned(), folder.ok()??))
}

/// The folder of the lab with this name that runs on this server.
fn folder_of(servers: &Servers, server: &str, name: &str) -> Result<Option<PathBuf>> {
    let folder = Served::open(servers, server)?.folder_of(name);
    // The lab file can have another name now, or be gone.
    Ok(folder
        .filter(|folder| crate::instance::load(folder).is_ok_and(|file| file.lab.name == name)))
}

/// What the user reads when the connection went away before the end of the
/// command (W6).
fn lost_message(server: &str, rule: Rule, command: &Command, started: bool) -> String {
    let Rule { name, goes_on, .. } = rule;
    let see = match (rule.lab, references(command).first()) {
        (LabOf::Words, Some(reference)) => {
            let lab = reference.split('/').next().unwrap_or_default();
            format!("vmlab --server {server} lab info {lab}")
        }
        _ => format!("vmlab --server {server} status"),
    };
    let lost = format!("The connection to the server \"{server}\" was lost");
    // The lab daemon does not end the program with the command that asked for it,
    // as after Ctrl-C on one machine.
    if let Command::Exec { timeout, .. } = command {
        return format!(
            "{lost}, and `{name}` has ended without its result. Its program may go on in the \
             guest until it ends, at most for the {timeout} seconds of `--timeout`. Look there \
             before you run it again. Running machines go on."
        );
    }
    match (goes_on, started) {
        (true, true) => format!("{lost}. `{name}` goes on there. See it with `{see}`."),
        (true, false) => format!(
            "{lost} before the server said that it has started `{name}`. It may run there. Look \
             with `{see}` before you run it again."
        ),
        (false, _) => {
            format!("{lost}, and `{name}` has ended with it. Running machines go on. Run it again.")
        }
    }
}

fn size() -> Option<Size> {
    let size = rustix::termios::tcgetwinsize(std::io::stdout())
        .or_else(|_| rustix::termios::tcgetwinsize(std::io::stderr()))
        .or_else(|_| rustix::termios::tcgetwinsize(std::io::stdin()));
    size.ok().map(|size| Size {
        columns: size.ws_col,
        rows: size.ws_row,
    })
}

/// The terminal of this process. `None` when it has none.
fn terminal(reads_input: bool) -> Option<Terminal> {
    let terminal = Terminal {
        input: std::io::stdin().is_terminal(),
        output: std::io::stdout().is_terminal(),
        errors: std::io::stderr().is_terminal(),
        keys: reads_input && std::io::stdin().is_terminal(),
        size: size().unwrap_or_default(),
    };
    (terminal.input || terminal.output || terminal.errors).then_some(terminal)
}

/// Ctrl-C and new sizes of the window, from now on. Ctrl-C does not end this
/// process any more: the command on the server gets it and ends as it does here.
fn events() -> Result<mpsc::Receiver<Event>> {
    let (send, events) = mpsc::channel(16);
    let mut interrupts = signal(SignalKind::interrupt())?;
    let mut sizes = signal(SignalKind::window_change())?;
    tokio::spawn(async move {
        loop {
            let event = tokio::select! {
                Some(()) = interrupts.recv() => Some(Event::Interrupt),
                Some(()) = sizes.recv() => size().map(Event::Size),
                else => return,
            };
            if let Some(event) = event
                && send.send(event).await.is_err()
            {
                return;
            }
        }
    });
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_choice_of_a_server_wins() {
        let chosen = || Ok(Some("lab".to_owned()));
        let of = |option, variable: Option<&str>| {
            server_of(option, variable.map(str::to_owned), chosen).unwrap()
        };
        assert_eq!(of(Some("a"), Some("b")).as_deref(), Some("a"));
        assert_eq!(of(None, Some("b")).as_deref(), Some("b"));
        assert_eq!(of(None, None).as_deref(), Some("lab"));
        // This machine, whatever was chosen before.
        assert_eq!(of(Some(""), Some("b")), None);
        assert_eq!(of(None, Some("")), None);
        assert_eq!(server_of(None, None, || Ok(None)).unwrap(), None);
    }

    fn command(words: &[&str]) -> Command {
        use clap::Parser as _;

        let words = std::iter::once("vmlab").chain(words.iter().copied());
        Cli::try_parse_from(words).unwrap().command
    }

    #[test]
    fn host_operands_are_in_the_callers_mount() {
        use clap::Parser as _;
        use std::path::Path;

        let state = tempfile::tempdir().unwrap();
        let client = crate::client_paths::Client::new(state.path().join("client"));
        let cwd = Path::new("/lab/sub");
        let path = client.mount().join("lab/out");
        for args in [
            &["cp", "../out", "web/a:C:/guest"][..],
            &["cp", "web/a:C:/guest", "/lab/out"],
            &["vm", "screenshot", "a", "../out"],
            &["vm", "find-image", "a", "/lab/out"],
            &["template", "export", "x86_64/demo", "../out"],
            &["record", "start", "a", "-o", "../out"],
            &["script", "run.jrh", "--record", "a=../out"],
            &["up", "--record", "a=/lab/out"],
            &["vm", "start", "a", "--record", "a=../out"],
            &["vm", "restart", "a", "--record", "a=../out"],
        ] {
            let mut cli =
                Cli::try_parse_from(std::iter::once("vmlab").chain(args.iter().copied())).unwrap();
            assert!(matches!(place(&cli.command), Place::Server(rule) if rule.files));
            assert!(cli.mount_paths(&client, cwd, false).is_err());
            cli.mount_paths(&client, cwd, true).unwrap();
            let got = match cli.command {
                Command::Cp { src, dest } => {
                    if src == "web/a:C:/guest" {
                        PathBuf::from(dest)
                    } else {
                        assert_eq!(dest, "web/a:C:/guest");
                        PathBuf::from(src)
                    }
                }
                Command::Vm {
                    cmd: VmCmd::Screenshot { path, .. } | VmCmd::FindImage { image: path, .. },
                } => path.into(),
                Command::Template {
                    cmd: TemplateCmd::Export { out, .. },
                } => out,
                Command::Record {
                    cmd: RecordCmd::Start { output, .. },
                } => output.unwrap(),
                Command::Script { record, .. }
                | Command::Up { record, .. }
                | Command::Vm {
                    cmd: VmCmd::Start { record, .. } | VmCmd::Restart { record, .. },
                } => record.record[0].path.clone(),
                _ => panic!("{args:?}"),
            };
            assert_eq!(got, path, "{args:?}");
        }
        for args in [
            &["cp", "a", "../vm:/x"][..],
            &["cp", "../../vm:/x", "a"],
            &["record", "stop", "../vm"],
            &["vm", "screenshot", "../vm", "a"],
        ] {
            assert!(bad_reference(&command(args)).is_some());
        }
    }

    #[test]
    fn unserved_inputs_and_outputs_name_the_path_and_the_remedy() {
        let world = crate::client_files::fuzzing::World::new();
        let lab = world.path("lab");
        let check = |words: &[&str]| check_operands(&command(words), &world.list, &lab);
        for words in [
            &["cp", "../outside/secret", "a:/in"][..],
            &["cp", "a:/out", "../outside/secret"],
            &["vm", "find-image", "a", "../outside/secret"],
            &["vm", "screenshot", "a", "../outside/secret"],
            &["template", "export", "x86_64/demo", "../outside/secret"],
            &["script", "../outside/secret"],
            &["record", "start", "a", "-o", "../outside/secret.mp4"],
            &["up", "--record", "a=../outside/secret.mp4"],
            &["vm", "start", "a", "--record", "a=../outside/secret.mp4"],
            &["vm", "restart", "a", "--record", "a=../outside/secret.mp4"],
            &["script", "run.jrh", "--record", "a=../outside/secret.mp4"],
        ] {
            let error = check(words).unwrap_err().to_string();
            assert!(error.contains("outside/secret"), "{error}");
            assert!(
                error.contains("Only the lab folder and accepted paths are served"),
                "{error}"
            );
            assert!(error.contains("Choose a path"), "{error}");
        }
        check(&["cp", "../iso/win.iso", "a:/in"]).unwrap();
        check(&["cp", "a:/out", "new"]).unwrap();
        check(&["cp", "src/a.txt", "a:/in"]).unwrap();
        assert!(check(&["cp", "out/secret", "a:/in"]).is_err());
        assert!(check(&["cp", "a:/out", ".vmlab/new"]).is_err());
        assert!(
            check(&["cp", "a:/out", "ro/new"])
                .unwrap_err()
                .to_string()
                .contains("read-only")
        );
    }

    #[test]
    fn other_path_commands_are_local_or_explicitly_refused() {
        for args in [
            &["jrhi", "out"][..],
            &["wscripti", "out"],
            &["server", "accept", "out"],
        ] {
            assert_eq!(place(&command(args)), Place::Client);
        }
        for args in [
            &["worktree", "import", "in"][..],
            &["worktree", "export", "out"],
            &["template", "import", "in"],
            &["template", "build", "--file", "in"],
            &["lab", "move", "lab", "--from", "in"],
            &["machine", "install-display", "a", "--package", "in"],
            &["machine", "install-window-driver", "a", "--package", "in"],
            &["playbook", "check", "a", "--playbook", "in"],
            &["playbook", "apply", "a", "--playbook", "in"],
            &["debug", "a", "dump", "0", "1", "out"],
            &["dev", "sync", "diff", "in"],
            &["dev", "sync", "resolve", "in", "--host"],
        ] {
            let Place::NotYet(name) = place(&command(args)) else {
                panic!("{args:?}");
            };
            assert!(remote_command::not_yet(name).contains(args[0]));
        }
    }

    #[test]
    fn a_command_of_this_folder_and_one_that_names_its_lab_are_told_apart() {
        for (words, lab) in [
            (&["status"][..], LabOf::Folder),
            (&["cp", "a:/guest", "out"], LabOf::Folder),
            (&["cp", "in", "web/a:/guest"], LabOf::Words),
            (&["record", "start", "a"], LabOf::Folder),
            (&["record", "stop", "web/a"], LabOf::Words),
            (&["record", "status"], LabOf::Folder),
            (&["script", "run.jrh"], LabOf::Folder),
            (&["up", "a"], LabOf::Folder),
            (&["validate"], LabOf::Folder),
            (&["exec", "a", "--", "id"], LabOf::Folder),
            (&["exec", "web/a", "--", "x/y"], LabOf::Words),
            (&["shell", "web/a"], LabOf::Words),
            (&["console", "a", "--tcp"], LabOf::Folder),
            (&["console", "web/a"], LabOf::Words),
            (&["snapshot", "create", "s"], LabOf::Folder),
            (&["snapshot", "restore", "s", "--vm", "web/a"], LabOf::Words),
            (&["snapshot", "list", "a"], LabOf::Folder),
            (&["vm", "stop", "web/a"], LabOf::Words),
            (&["lab", "stop", "web"], LabOf::Words),
            (&["logs"], LabOf::Folder),
            (&["logs", "web"], LabOf::Either),
            (&["logs", "web/a"], LabOf::Words),
        ] {
            let Place::Server(rule) = place(&command(words)) else {
                panic!("{words:?} has no way to the server");
            };
            assert_eq!(rule.lab, lab, "{words:?}");
        }
    }

    #[test]
    fn f9_a_command_that_starts_a_machine_brings_the_files_first() {
        let files = |words: &[&str]| match place(&command(words)) {
            Place::Server(rule) => rule.files,
            _ => panic!("{words:?} has no way to the server"),
        };
        for words in [
            &["up"][..],
            &["validate"],
            &["pull"],
            &["vm", "start", "a"],
            &["vm", "start", "web/a"],
            &["snapshot", "create", "s"],
            &["template", "build"],
        ] {
            assert!(files(words), "{words:?}");
        }
        for words in [&["status"][..], &["exec", "a", "--", "id"], &["down"]] {
            assert!(!files(words), "{words:?}");
        }
    }

    #[test]
    fn f9_a_lab_that_is_named_is_served_from_its_own_folder() {
        let world = crate::client_files::fuzzing::World::new();
        let folder = |name| folder_of(&world.servers, "lab", name).unwrap();
        assert_eq!(folder("demo"), Some(world.path("lab")));
        assert_eq!(folder("other"), None);
        // The lab file has another name now, so that lab is not here.
        let file = world.path("lab/vmlab.wcl");
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, text.replace("\"demo\"", "\"other\"")).unwrap();
        assert_eq!(folder("demo"), None);
    }

    #[test]
    fn a_reference_that_is_a_path_is_found() {
        for words in [
            &["exec", "../a", "--", "id"][..],
            &["shell", "web/../../a"],
            &["console", "../../a"],
            &["logs", "../../../etc"],
            &["logs", "web/a/b"],
            &["down", "a", "../b"],
            &["pull", "/a"],
            &["lab", "info", ".."],
            &["lab", "destroy", "a b"],
            &["vm", "start", "web/"],
            &["snapshot", "create", "s", "--vm", "$(id)"],
            &["snapshot", "delete", "a;id", "s"],
        ] {
            assert!(bad_reference(&command(words)).is_some(), "{words:?}");
        }
        for words in [
            &["exec", "web/a-1", "--", "../x; $(id)"][..],
            &["down"],
            &["down", "a", "b"],
            &["logs", "web"],
            &["snapshot", "create", "any name"],
        ] {
            assert_eq!(bad_reference(&command(words)), None, "{words:?}");
        }
    }

    #[test]
    fn a_lost_connection_says_what_goes_on_at_the_server() {
        let message = |words: &[&str], started| {
            let command = command(words);
            let Place::Server(rule) = place(&command) else {
                panic!("{words:?} has no way to the server");
            };
            lost_message("home", rule, &command, started)
        };
        let down = message(&["down"], true);
        assert!(down.contains("`down` goes on there"), "{down}");
        assert!(down.contains("`vmlab --server home status`"), "{down}");
        let start = message(&["vm", "start", "web/a"], true);
        assert!(start.contains("`vm start` goes on there"), "{start}");
        assert!(start.contains("--server home lab info web`"), "{start}");
        let early = message(&["lab", "stop", "web"], false);
        assert!(early.contains("It may run there"), "{early}");
        for words in [&["status"][..], &["logs", "-f"], &["shell", "a"]] {
            let text = message(words, true);
            assert!(text.contains("has ended with it"), "{text}");
            assert!(text.contains("Running machines go on"), "{text}");
        }
        // To run it again at once could make two of its program.
        for started in [true, false] {
            let text = message(&["exec", "a", "--timeout", "30", "--", "id"], started);
            assert!(text.contains("may go on in the guest"), "{text}");
            assert!(text.contains("the 30 seconds of `--timeout`"), "{text}");
            assert!(text.contains("before you run it again"), "{text}");
            assert!(!text.contains("Run it again"), "{text}");
        }
    }
}
