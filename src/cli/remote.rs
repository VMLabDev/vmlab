//! Which server a command runs on, and where each command runs (sections 8.1
//! and 8.2 of `docs/plans/server-mode/DESIGN.md`, PRD §23.6). Unfinished.

use std::process::ExitCode;

use anyhow::{Result, bail};

use super::{Cli, Command, lab};
use crate::clientd::{self, Want};
use crate::remote_command::{self, Lost, Request, Shown};

/// Where a command runs when the user has chosen a server (X2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    Server,
    /// On the machine where it was typed. It never runs over the connection:
    /// `server` could pair another machine, and the daemons are hidden (X3).
    Client,
    /// Nobody has built it for a server yet. The name is for the message.
    NotYet(&'static str),
}

/// The place of each command. There is no default branch, so a new command does
/// not compile until somebody has decided about it.
pub(crate) fn place(command: &Command) -> Place {
    match command {
        Command::Status { .. } => Place::Server,

        Command::Validate
        | Command::Doctor
        | Command::Wscripti { .. }
        | Command::Server { .. }
        | Command::Daemon { .. }
        | Command::Vncbridge { .. }
        | Command::Appsession(_)
        | Command::Supervisord
        | Command::Labd { .. }
        | Command::Linkd
        | Command::Clientd { .. } => Place::Client,

        Command::Debug(_) => Place::NotYet("debug"),
        Command::Up { .. } => Place::NotYet("up"),
        Command::Down { .. } => Place::NotYet("down"),
        Command::Pull { .. } => Place::NotYet("pull"),
        Command::Destroy { .. } => Place::NotYet("destroy"),
        Command::Vm { .. } => Place::NotYet("vm"),
        Command::Container { .. } => Place::NotYet("container"),
        Command::Machine { .. } => Place::NotYet("machine"),
        Command::Clipboard { .. } => Place::NotYet("clipboard"),
        Command::Usb { .. } => Place::NotYet("usb"),
        Command::Record { .. } => Place::NotYet("record"),
        Command::Dns { .. } => Place::NotYet("dns"),
        Command::Lab { .. } => Place::NotYet("lab"),
        Command::Snapshot { .. } => Place::NotYet("snapshot"),
        Command::Worktree { .. } => Place::NotYet("worktree"),
        Command::Playbook { .. } => Place::NotYet("playbook"),
        Command::Template { .. } => Place::NotYet("template"),
        Command::Console { .. } => Place::NotYet("console"),
        Command::Script { .. } => Place::NotYet("script"),
        Command::Exec { .. } => Place::NotYet("exec"),
        Command::Shell { .. } => Place::NotYet("shell"),
        Command::App { .. } => Place::NotYet("app"),
        Command::Dev { .. } => Place::NotYet("dev"),
        Command::Cp { .. } => Place::NotYet("cp"),
        Command::Tail { .. } => Place::NotYet("tail"),
        Command::Eventlog { .. } => Place::NotYet("eventlog"),
        Command::Osinfo { .. } => Place::NotYet("osinfo"),
        Command::Port { .. } => Place::NotYet("port"),
        Command::Logs { .. } => Place::NotYet("logs"),
        Command::Fastpath => Place::NotYet("fastpath"),
    }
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
    if let Place::NotYet(name) = place {
        bail!(
            "{} To run it on this machine, add --server=",
            remote_command::not_yet(name)
        );
    }
    let (lab, _) = lab::current_lab()?;
    let request = Request::new(remote_command::own_words()?, Some(lab))?;
    let end = lab::rt()?.block_on(async {
        let mut stream = clientd::call(&server, Want::Command).await?;
        let mut output = Shown::new(std::io::stdout());
        let mut errors = Shown::new(std::io::stderr());
        remote_command::run(&mut stream, &request, &mut output, &mut errors).await
    });
    match end {
        Ok(exit) => Ok(Some(ExitCode::from(exit.code()))),
        Err(error) if error.is::<Lost>() => bail!(
            "The connection to the server \"{server}\" was lost, and the command has ended with \
             it. Run it again."
        ),
        Err(error) => Err(error),
    }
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
}
