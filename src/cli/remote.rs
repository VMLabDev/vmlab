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
use super::usb::UsbCmd;
use super::{
    Cli, ClipboardCmd, Command, ContainerCmd, MachineCmd, PlaybookCmd, SnapshotCmd, VmCmd, accept,
    debug, lab,
};
use crate::client_files::list::{List, Right};
use crate::client_files::served::Served;
use crate::clientd::{self, Want};
use crate::config::validate::is_dns_label;
use crate::known_servers::Servers;
use crate::remote_command::{self, Event, Exit, Here, Lost, Request, Shown, Size, Terminal};
use crate::template::cli::{RegistryCmd, TemplateCmd};

/// Where a command runs when the user has chosen a server (X2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    Server(Rule),
    /// On the machine where it was typed. It never runs over the connection:
    /// `server` could pair another machine, and the daemons are hidden (X3).
    Client,
    /// Nobody has built it for a server yet. The name is for the message.
    NotYet(&'static str),
    /// It will not work with a server.
    Never {
        name: &'static str,
        /// Why, and what to do instead. A whole sentence for the user.
        why: &'static str,
    },
}

impl Place {
    /// The message of a command that does not run on a server.
    pub fn refusal(self) -> Option<String> {
        match self {
            Place::Server(_) => None,
            Place::Client => {
                Some("This command does not run over the connection to a server.".into())
            }
            Place::NotYet(name) => Some(format!("`{name}` does not work with a server yet.")),
            Place::Never { name, why } => {
                Some(format!("`{name}` does not work with a server. {why}"))
            }
        }
    }
}

/// How a command runs on a server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Rule {
    /// For messages.
    pub name: &'static str,
    /// It runs to its end when the client goes away. The others end with it
    /// (W6).
    pub goes_on: bool,
    pub input: Input,
    pub lab: LabOf,
    /// It can need files of the client. So the client serves those of the lab
    /// around the folder first (F9).
    pub files: bool,
}

/// What a command does with its standard input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Input {
    /// Nothing. It must leave it alone, as on this machine: the input can belong
    /// to a loop of the shell.
    None,
    /// It takes each key as it is pressed.
    Keys,
    /// It reads all of it before it does anything. On the server it is a pipe, also
    /// when somebody types it here.
    Text,
}

/// How a command names its lab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LabOf {
    /// It is the one around the present folder.
    Folder,
    /// The words of the command name it, or it needs none.
    Words,
    /// It is the one around the folder when that can be read. The command works
    /// without it too.
    Either,
    /// The same, but a lab file that cannot be read is an error.
    IfAny,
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
        input: Input::None,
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
        input: Input::None,
        lab,
        files: false,
    })
}

/// One that starts machines, or else has to read the lab file and the files that
/// it names.
fn starts(name: &'static str, lab: LabOf) -> Place {
    with_files(changes(name, lab))
}

/// One that reads its input to the end. It must end with the connection: a cut
/// looks like the end of the input, and half of a password or of a text would be
/// taken for all of it.
fn reads(name: &'static str, lab: LabOf) -> Place {
    match shows(name, lab) {
        Place::Server(rule) => Place::Server(Rule {
            input: Input::Text,
            ..rule
        }),
        place => place,
    }
}

fn shell(name: &'static str, machine: &String) -> Place {
    Place::Server(Rule {
        name,
        goes_on: false,
        input: Input::Keys,
        lab: lab_of(Some(machine)),
        files: false,
    })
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
        Command::Shell { vm, .. } => shell("shell", vm),
        Command::Logs { target, .. } => shows(
            "logs",
            match target {
                None => LabOf::Folder,
                Some(target) if target.contains('/') => LabOf::Words,
                Some(_) => LabOf::Either,
            },
        ),
        // This asks the server if there is a console. [`run`] does the rest.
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
            VmCmd::Balloon { vm, .. } => changes("vm balloon", lab_of(Some(vm))),
            VmCmd::Ip { vm, .. } => shows("vm ip", lab_of(Some(vm))),
            VmCmd::Restart { vm, .. } => starts("vm restart", lab_of(Some(vm))),
            // It also works on a lab that is down, as the snapshots do.
            VmCmd::Destroy { vm, .. } => starts("vm destroy", lab_of(Some(vm))),
            VmCmd::Screenshot { vm, .. } => with_files(shows("vm screenshot", lab_of(Some(vm)))),
            VmCmd::Sendkeys { vm, .. } => changes("vm sendkeys", lab_of(Some(vm))),
            VmCmd::MouseMove { vm, .. } => changes("vm mouse-move", lab_of(Some(vm))),
            VmCmd::Click { vm, .. } => changes("vm click", lab_of(Some(vm))),
            VmCmd::Drag { vm, .. } => changes("vm drag", lab_of(Some(vm))),
            VmCmd::Ocr { vm, .. } => shows("vm ocr", lab_of(Some(vm))),
            VmCmd::FindImage { vm, .. } => with_files(shows("vm find-image", lab_of(Some(vm)))),
        },
        Command::Lab { cmd } => match cmd {
            LabCmd::List { .. } => shows("lab list", LabOf::Words),
            LabCmd::Info { .. } => shows("lab info", LabOf::Words),
            LabCmd::Stop { .. } => changes("lab stop", LabOf::Words),
            LabCmd::Destroy { .. } => changes("lab destroy", LabOf::Words),
            LabCmd::Restart { .. } => starts("lab restart", LabOf::Words),
            LabCmd::Move { .. } => Place::Never {
                name: "lab move",
                why: "The disks of a lab on a server belong to its folder on this machine. Run \
                      the lab from that folder, or destroy it there and start it from the new \
                      one.",
            },
        },
        // They also work on a lab that is down. Its daemon starts for them, and reads
        // the lab file.
        Command::Snapshot { cmd } => match cmd {
            SnapshotCmd::Create { vm, .. } => starts("snapshot create", lab_of(vm.as_ref())),
            SnapshotCmd::Restore { vm, .. } => starts("snapshot restore", lab_of(vm.as_ref())),
            SnapshotCmd::Delete { vm, .. } => starts("snapshot delete", lab_of(Some(vm))),
            SnapshotCmd::List { vm } => with_files(shows("snapshot list", lab_of(Some(vm)))),
        },
        Command::Template { cmd } => template(cmd),
        // It checks the machine that runs the lab.
        Command::Doctor => with_files(shows("doctor", LabOf::IfAny)),

        Command::Jrhi { .. }
        | Command::Wscripti { .. }
        | Command::Account { .. }
        | Command::Server { .. }
        | Command::Daemon { .. }
        | Command::Vncbridge { .. }
        | Command::Appsession(_)
        | Command::Supervisord { .. }
        | Command::Labd { .. }
        | Command::Linkd
        | Command::HandedOver
        | Command::Deliver { .. }
        | Command::WslHold { .. }
        | Command::Clientd { .. } => Place::Client,

        Command::Debug(args) => {
            let lab = lab_of(Some(&args.machine));
            match args.effect() {
                debug::Effect::Shows => shows("debug", lab),
                debug::Effect::Changes => changes("debug", lab),
                debug::Effect::Writes(_) => with_files(shows("debug dump", lab)),
                debug::Effect::Listens => Place::Never {
                    name: "debug gdb",
                    why: "It opens a port for the debugger, and the server opens none for a \
                          client. Run it and the debugger on the server.",
                },
            }
        }
        Command::Container { cmd } => match cmd {
            ContainerCmd::Start { container } => starts("container start", lab_of(Some(container))),
            ContainerCmd::Stop { container, .. } => {
                changes("container stop", lab_of(Some(container)))
            }
            ContainerCmd::Restart { container } => {
                starts("container restart", lab_of(Some(container)))
            }
            ContainerCmd::Destroy { container, .. } => {
                starts("container destroy", lab_of(Some(container)))
            }
            ContainerCmd::Exec { container, .. } => {
                shows("container exec", lab_of(Some(container)))
            }
            // The log of a lab that is down can be read too.
            ContainerCmd::Logs { container, .. } => {
                with_files(shows("container logs", lab_of(Some(container))))
            }
            ContainerCmd::Ip { container } => shows("container ip", lab_of(Some(container))),
            ContainerCmd::Shell { container, .. } => shell("container shell", container),
        },
        Command::Machine { cmd } => match cmd {
            // These two read the lab file.
            MachineCmd::InstallDisplay { machine, .. } => {
                starts("machine install-display", lab_of(Some(machine)))
            }
            MachineCmd::InstallWindowDriver { machine, .. } => {
                starts("machine install-window-driver", lab_of(Some(machine)))
            }
            // What the kind of a machine can do is known in a lab that is down.
            MachineCmd::Capabilities { machine, .. } => {
                with_files(shows("machine capabilities", lab_of(Some(machine))))
            }
            MachineCmd::Stats { machine, .. } => shows("machine stats", lab_of(Some(machine))),
            MachineCmd::RepairAgent { machine, .. } => {
                changes("machine repair-agent", lab_of(Some(machine)))
            }
        },
        Command::Clipboard { cmd } => match cmd {
            ClipboardCmd::Get { machine, .. } => shows("clipboard get", lab_of(Some(machine))),
            ClipboardCmd::Set {
                machine,
                text: Some(_),
                ..
            } => changes("clipboard set", lab_of(Some(machine))),
            ClipboardCmd::Set { machine, .. } => reads("clipboard set", lab_of(Some(machine))),
        },
        Command::Usb { cmd } => match cmd {
            UsbCmd::List { .. } => shows("usb list", LabOf::Words),
            UsbCmd::Attach { vm, .. } => changes("usb attach", lab_of(Some(vm))),
            UsbCmd::Detach { vm, .. } => changes("usb detach", lab_of(Some(vm))),
        },
        Command::Record { cmd } => match cmd {
            RecordCmd::Start { vm, .. } => starts("record start", lab_of(Some(vm))),
            RecordCmd::Stop { vm, .. } => changes("record stop", lab_of(Some(vm))),
            RecordCmd::Status { vm, .. } => shows("record status", lab_of(vm.as_ref())),
        },
        Command::Dns { .. } => with_files(shows("dns", LabOf::Folder)),
        Command::Worktree { .. } => Place::NotYet("worktree"),
        Command::Playbook { cmd } => match cmd {
            PlaybookCmd::List => with_files(shows("playbook list", LabOf::Folder)),
            PlaybookCmd::Check { machine, .. } => starts("playbook check", lab_of(Some(machine))),
            PlaybookCmd::Apply { machine, .. } => starts("playbook apply", lab_of(Some(machine))),
        },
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
        Command::Tail { vm, .. } => shows("tail", lab_of(Some(vm))),
        Command::Eventlog { vm, .. } => shows("eventlog", lab_of(Some(vm))),
        Command::Osinfo { vm } => shows("osinfo", lab_of(Some(vm))),
        Command::Fastpath => shows("fastpath", LabOf::Words),
    }
}

/// The store of the account on the server.
fn template(command: &TemplateCmd) -> Place {
    match command {
        TemplateCmd::Build { file: None, .. } => starts("template build", LabOf::Folder),
        TemplateCmd::Build { file: Some(_), .. } => Place::Never {
            name: "template build --file",
            why: "The server gets only the files that the `vmlab.wcl` of a lab folder names. \
                  Import the file in the `vmlab.wcl` of its folder, and build there without \
                  `--file`.",
        },
        // Without the architecture it looks for the name in the lab file.
        TemplateCmd::Stop { arch: None, .. } => starts("template stop", LabOf::Either),
        TemplateCmd::Stop { arch: Some(_), .. } => changes("template stop", LabOf::Either),
        TemplateCmd::Status { .. } => shows("template status", LabOf::Words),
        TemplateCmd::List { .. } => shows("template list", LabOf::Words),
        TemplateCmd::Search { .. } => shows("template search", LabOf::Words),
        TemplateCmd::Rm { .. } => changes("template rm", LabOf::Words),
        TemplateCmd::Uses { forget: None, .. } => shows("template uses", LabOf::Words),
        TemplateCmd::Uses {
            forget: Some(_), ..
        } => Place::Never {
            name: "template uses --forget",
            why: "It needs the folder of the lab as the server knows it. Run it on the server.",
        },
        TemplateCmd::Clean { .. } => changes("template clean", LabOf::Words),
        TemplateCmd::Export { .. } => with_files(shows("template export", LabOf::Folder)),
        TemplateCmd::Import { .. } => starts("template import", LabOf::Folder),
        // A push is listed with the lab around the folder.
        TemplateCmd::Trust { .. } => changes("template trust", LabOf::Words),
        TemplateCmd::Push { .. } => changes("template push", LabOf::Either),
        TemplateCmd::Pull { .. } => changes("template pull", LabOf::Words),
        TemplateCmd::Login {
            password_stdin: true,
            ..
        } => reads("template login", LabOf::Words),
        TemplateCmd::Login { .. } => changes("template login", LabOf::Words),
        TemplateCmd::Registry { command } => match command {
            RegistryCmd::List { .. } => shows("template registry list", LabOf::Words),
            RegistryCmd::Add { .. } => changes("template registry add", LabOf::Words),
            RegistryCmd::Remove { .. } => changes("template registry remove", LabOf::Words),
        },
    }
}

/// Which machine a command means that shows its devices or tools. The user can sit
/// at another one than the server.
fn about_host(command: &Command, server: &str) -> Option<String> {
    let here = "To ask this machine, add --server=";
    match command {
        Command::Doctor => Some(format!("This checks the server \"{server}\". {here}")),
        Command::Fastpath => Some(format!("This is about the server \"{server}\". {here}")),
        Command::Usb {
            cmd: UsbCmd::List { .. },
        } => Some(format!(
            "These USB devices are plugged into the server \"{server}\". {here}"
        )),
        Command::Usb {
            cmd: UsbCmd::Attach { selector, .. },
        } if super::usb::typec_port(selector).is_none() => Some(format!(
            "The USB device is one of the server \"{server}\", and not of this machine."
        )),
        _ => None,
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
        Command::Vm { cmd } => match cmd {
            VmCmd::Balloon { vm, .. }
            | VmCmd::Start { vm, .. }
            | VmCmd::Ip { vm, .. }
            | VmCmd::Stop { vm, .. }
            | VmCmd::Restart { vm, .. }
            | VmCmd::Destroy { vm, .. }
            | VmCmd::Screenshot { vm, .. }
            | VmCmd::Sendkeys { vm, .. }
            | VmCmd::MouseMove { vm, .. }
            | VmCmd::Click { vm, .. }
            | VmCmd::Drag { vm, .. }
            | VmCmd::Ocr { vm, .. }
            | VmCmd::FindImage { vm, .. } => vec![vm.as_str()],
        },
        Command::Container { cmd } => match cmd {
            ContainerCmd::Start { container }
            | ContainerCmd::Stop { container, .. }
            | ContainerCmd::Restart { container }
            | ContainerCmd::Destroy { container, .. }
            | ContainerCmd::Exec { container, .. }
            | ContainerCmd::Logs { container, .. }
            | ContainerCmd::Ip { container }
            | ContainerCmd::Shell { container, .. } => vec![container.as_str()],
        },
        Command::Machine { cmd } => match cmd {
            MachineCmd::InstallDisplay { machine, .. }
            | MachineCmd::InstallWindowDriver { machine, .. }
            | MachineCmd::Capabilities { machine, .. }
            | MachineCmd::Stats { machine, .. }
            | MachineCmd::RepairAgent { machine, .. } => vec![machine.as_str()],
        },
        Command::Clipboard { cmd } => match cmd {
            ClipboardCmd::Get { machine, .. } | ClipboardCmd::Set { machine, .. } => {
                vec![machine.as_str()]
            }
        },
        Command::Usb { cmd } => match cmd {
            UsbCmd::List { .. } => Vec::new(),
            UsbCmd::Attach { vm, .. } | UsbCmd::Detach { vm, .. } => vec![vm.as_str()],
        },
        Command::Playbook { cmd } => match cmd {
            PlaybookCmd::List => Vec::new(),
            PlaybookCmd::Check { machine, .. } | PlaybookCmd::Apply { machine, .. } => {
                vec![machine.as_str()]
            }
        },
        Command::Tail { vm, .. } | Command::Eventlog { vm, .. } | Command::Osinfo { vm } => {
            vec![vm.as_str()]
        }
        Command::Debug(args) => vec![args.machine.as_str()],
        Command::Cp { src, dest } => guest(src, dest).into_iter().collect(),
        Command::Record { cmd } => match cmd {
            RecordCmd::Start { vm, .. } | RecordCmd::Stop { vm, .. } => vec![vm.as_str()],
            RecordCmd::Status { vm, .. } => vm.iter().map(String::as_str).collect(),
        },
        Command::Port { machine, .. } => vec![machine.as_str()],
        Command::Logs { target, .. } => target.iter().map(String::as_str).collect(),
        Command::Lab {
            cmd:
                LabCmd::Info { lab, .. }
                | LabCmd::Stop { lab, .. }
                | LabCmd::Restart { lab, .. }
                | LabCmd::Destroy { lab, .. },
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
        Command::Template {
            cmd: TemplateCmd::Import { archive, .. },
        } => files.check_operand(&cwd.join(archive), Right::Read)?,
        Command::Machine {
            cmd:
                MachineCmd::InstallDisplay {
                    package: Some(package),
                    ..
                }
                | MachineCmd::InstallWindowDriver {
                    package: Some(package),
                    ..
                },
        } => files.check_operand(&cwd.join(package), Right::Read)?,
        Command::Debug(args) => {
            if let debug::Effect::Writes(path) = args.effect() {
                write(path)?;
            }
        }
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
                cmd:
                    TemplateCmd::Export { out: path, .. } | TemplateCmd::Import { archive: path, .. },
            }
            | Command::Machine {
                cmd:
                    MachineCmd::InstallDisplay {
                        package: Some(path),
                        ..
                    }
                    | MachineCmd::InstallWindowDriver {
                        package: Some(path),
                        ..
                    },
            } => *path = resolve(path)?,
            Command::Debug(args) => {
                if let Some(path) = args.output_mut() {
                    *path = resolve(path)?;
                }
            }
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
        place => bail!(
            "{} To run it on this machine, add --server=",
            place.refusal().unwrap_or_default()
        ),
    };
    let prepare = || {
        let lab = match rule.lab {
            LabOf::Folder => Some(lab::current_lab()?),
            LabOf::Either => lab::current_lab().ok(),
            LabOf::IfAny => match lab::lab_root_here() {
                Ok(_) => Some(lab::current_lab()?),
                Err(_) => None,
            },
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
        anyhow::Ok((lab, files))
    };
    let (lab, files, failed_lab) = match prepare() {
        Ok((lab, files)) => (lab, files, false),
        Err(error) if matches!(cli.command, Command::Doctor) => {
            let why = format!("{error:#}").replace(['\r', '\n'], " ");
            println!("missing: lab configuration — {why}");
            (None, None, true)
        }
        Err(error) => return Err(error),
    };
    let opens_ports = matches!(
        cli.command,
        Command::Up { .. }
            | Command::Vm {
                cmd: VmCmd::Start { .. }
            }
            | Command::Container {
                cmd: ContainerCmd::Start { .. }
            }
    );
    let terminal = terminal(rule.input);
    let keys = terminal.is_some_and(|terminal| terminal.keys);
    let name = lab.as_ref().map(|(name, _)| name.clone());
    let mut words = remote_command::own_words()?;
    if let Command::Template {
        cmd: TemplateCmd::Push { source: None, .. },
    } = &cli.command
        && let Some(source) = crate::template::cli::detect_git_source()
    {
        // Only this machine has the repository.
        remote_command::add_option(&mut words, format!("--source={source}"));
    }
    let reads = rule.input != Input::None;
    let request = Request::new(words, lab, reads, terminal)?;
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
        if let Some(note) = about_host(&cli.command, &server) {
            eprintln!("{note}");
        }
        // The terminal of the server does the rest from here on.
        let raw = keys.then(RawTerminal::new).transpose()?;
        let here = Here {
            input: reads.then(|| read_input(std::io::stdin())),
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
        Ok(Exit::Code(0)) if failed_lab => Ok(Some(ExitCode::FAILURE)),
        Ok(exit) => {
            if let (Exit::Code(0), Command::Console { vm, tcp, clipboard }) = (exit, &cli.command) {
                let (lab, vm) = lab::split_vm_ref(vm)?;
                let lab = lab.or(name).context("the command names no lab")?;
                super::console::open_from_server(&server, &lab, &vm, *tcp, clipboard.as_deref())?;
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
    let reference = *references(command).first()?;
    let name = reference.split('/').next()?;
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
    if let Command::Exec { timeout, .. }
    | Command::Container {
        cmd: ContainerCmd::Exec { timeout, .. },
    } = command
    {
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
fn terminal(input: Input) -> Option<Terminal> {
    let terminal = Terminal {
        input: input != Input::Text && std::io::stdin().is_terminal(),
        output: std::io::stdout().is_terminal(),
        errors: std::io::stderr().is_terminal(),
        keys: input == Input::Keys && std::io::stdin().is_terminal(),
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
            &["template", "import", "../out"],
            &["machine", "install-display", "a", "--package", "../out"],
            &[
                "machine",
                "install-window-driver",
                "a",
                "--package",
                "/lab/out",
            ],
            &["debug", "a", "dump", "0", "1", "../out"],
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
                Command::Debug(mut args) => args.output_mut().unwrap().clone(),
                Command::Machine {
                    cmd:
                        MachineCmd::InstallDisplay { package, .. }
                        | MachineCmd::InstallWindowDriver { package, .. },
                } => package.unwrap(),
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
                    cmd: TemplateCmd::Export { out, .. } | TemplateCmd::Import { archive: out, .. },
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
            &["template", "import", "../outside/secret"],
            &[
                "machine",
                "install-display",
                "a",
                "--package",
                "../outside/secret",
            ],
            &["debug", "a", "dump", "0", "1", "../outside/secret"],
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
    fn the_other_commands_are_local_or_say_why_they_are_refused() {
        for args in [
            &["jrhi", "out"][..],
            &["wscripti", "out"],
            &["server", "accept", "out"],
        ] {
            assert_eq!(place(&command(args)), Place::Client);
        }
        for (args, name, why) in [
            (
                &["lab", "move", "lab", "--from", "in"][..],
                "lab move",
                "belong to its folder",
            ),
            (&["debug", "a", "gdb"], "debug gdb", "on the server"),
            (
                &["template", "build", "--file", "in"],
                "template build --file",
                "Import the file in the `vmlab.wcl`",
            ),
            (
                &["template", "uses", "--forget", "lab"],
                "template uses --forget",
                "Run it on the server",
            ),
        ] {
            let place = place(&command(args));
            assert!(
                matches!(place, Place::Never { name: it, .. } if it == name),
                "{args:?}"
            );
            let text = place.refusal().unwrap();
            assert!(
                text.starts_with(&format!("`{name}` does not work with a server. ")),
                "{text}"
            );
            assert!(text.contains(why) && !text.contains("yet"), "{text}");
        }
        for args in [
            &["worktree", "import", "in"][..],
            &["worktree", "export", "out"],
            &["app", "run", "a", "--", "x"],
            &["dev", "sync", "diff", "in"],
            &["dev", "sync", "resolve", "in", "--host"],
        ] {
            let place = place(&command(args));
            assert!(
                matches!(place, Place::NotYet(name) if name.starts_with(args[0])),
                "{args:?}"
            );
            assert!(place.refusal().unwrap().ends_with("yet."));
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
            (&["container", "exec", "a", "--", "id"], LabOf::Folder),
            (&["container", "restart", "web/a"], LabOf::Words),
            (&["playbook", "list"], LabOf::Folder),
            (&["playbook", "check", "web/a"], LabOf::Words),
            (&["usb", "list"], LabOf::Words),
            (&["usb", "detach", "a", "--all"], LabOf::Folder),
            (&["debug", "web/a", "status"], LabOf::Words),
            (&["doctor"], LabOf::IfAny),
            (&["lab", "restart", "web"], LabOf::Words),
            (&["template", "list"], LabOf::Words),
            (&["template", "push", "x86_64/a"], LabOf::Either),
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
            &["template", "stop", "a"],
            &["vm", "destroy", "a"],
            &["container", "start", "a"],
            &["container", "logs", "a"],
            &["playbook", "apply", "web/a"],
            &["lab", "restart", "web"],
            &["doctor"],
            &["debug", "a", "dump", "0", "1", "out"],
        ] {
            assert!(files(words), "{words:?}");
        }
        for words in [
            &["status"][..],
            &["exec", "a", "--", "id"],
            &["down"],
            &["vm", "sendkeys", "a", "ret"],
            &["container", "stop", "a"],
            &["container", "shell", "a"],
            &["tail", "a", "/x"],
            &["osinfo", "a"],
            &["debug", "a", "status"],
            &["usb", "attach", "a", "1d6b:0002"],
            &["template", "stop", "a", "--arch", "x86_64"],
        ] {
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
            &["vm", "click", "../a"],
            &["container", "logs", "../../a"],
            &["machine", "stats", "/a"],
            &["clipboard", "get", "a/b/c"],
            &["usb", "detach", "../a", "--all"],
            &["playbook", "apply", "a b"],
            &["tail", "../a", "/x"],
            &["osinfo", ".."],
            &["debug", "../a", "status"],
            &["lab", "restart", "../a"],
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
    fn a_command_about_the_host_says_which_machine_it_means() {
        for words in [
            &["doctor"][..],
            &["fastpath"],
            &["usb", "list", "--json"],
            &["usb", "attach", "a", "1d6b:0002"],
        ] {
            let note = about_host(&command(words), "home").unwrap();
            assert!(note.contains("the server \"home\""), "{note}");
            assert!(note.contains("this machine"), "{note}");
        }
        for words in [
            &["status"][..],
            // An adapter of the machine and no device of a host.
            &["usb", "attach", "a", "typec0"],
            &["usb", "detach", "a", "--all"],
        ] {
            assert_eq!(about_host(&command(words), "home"), None, "{words:?}");
        }
    }

    #[test]
    fn only_a_command_that_reads_its_input_gets_it() {
        let input = |words: &[&str]| match place(&command(words)) {
            Place::Server(rule) => (rule.input, rule.goes_on),
            _ => panic!("{words:?} has no way to the server"),
        };
        for words in [
            &["template", "login", "r", "-u", "u", "--password-stdin"][..],
            &["clipboard", "set", "a"],
        ] {
            assert_eq!(input(words), (Input::Text, false), "{words:?}");
        }
        for words in [&["shell", "a"][..], &["container", "shell", "a"]] {
            assert_eq!(input(words), (Input::Keys, false), "{words:?}");
        }
        for words in [
            &["template", "login", "r", "-u", "u", "-p", "p"][..],
            &["clipboard", "set", "a", "text"],
            &["exec", "a", "--", "cat"],
            &["container", "exec", "a", "--", "cat"],
        ] {
            assert_eq!(input(words).0, Input::None, "{words:?}");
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
        for (started, container) in [(true, false), (false, false), (true, true)] {
            let words = ["container", "exec", "a", "--timeout", "30", "--", "id"];
            let text = message(&words[usize::from(!container)..], started);
            assert!(text.contains("may go on in the guest"), "{text}");
            assert!(text.contains("the 30 seconds of `--timeout`"), "{text}");
            assert!(text.contains("before you run it again"), "{text}");
            assert!(!text.contains("Run it again"), "{text}");
        }
    }
}
