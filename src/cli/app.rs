//! `vmlab app` (PRD §20): one guest program's windows on the host desktop.
//!
//! The verb is a thin shell over [`crate::appshare`]: it finds the machine's
//! guest family in the lab file, reads the host session from its own
//! environment, picks the protocol, and drives the session in this process —
//! the only one with the user's desktop session — or hands it to a detached
//! helper with `--detach`.

use std::path::PathBuf;

use anyhow::{Context, Result, anyhow, bail};

use super::As;
use super::lab::{
    current_lab, effective_profile_name, lab_client_for, registry_labs, root_for, rt, split_vm_ref,
};
use crate::appshare::{self, GuestFamily, HostEnv, Mode};

/// The hidden verb `--detach` re-executes as.
pub const HELPER_VERB: &str = "__appsession";

/// `vmlab app run`'s arguments, shared with the hidden helper `--detach`
/// re-executes.
#[derive(clap::Args, Clone, Debug, PartialEq, Eq)]
pub struct RunArgs {
    /// Machine ([lab/]name)
    pub machine: String,
    /// The window protocol, instead of the one chosen from the guest family
    /// and this desktop session
    #[arg(long, value_enum)]
    pub via: Option<Mode>,
    /// Start a background helper and print where it will log errors
    #[arg(long)]
    pub detach: bool,
    /// Show the window protocol clients' diagnostic output
    #[arg(long)]
    pub verbose: bool,
    /// Share this desktop's clipboard with the guest, both ways, for a
    /// console session; without it the guest neither reads nor sets it.
    /// The other protocols ignore it
    #[arg(long)]
    pub clipboard: bool,
    /// Guest working directory for the program
    #[arg(long, value_name = "DIR")]
    pub cwd: Option<String>,
    #[command(flatten)]
    pub run_as: As,
    /// Command and arguments (after --)
    #[arg(last = true)]
    pub cmd: Vec<String>,
}

/// The flag that tells the hidden helper its password is on stdin.
const PASSWORD_STDIN: &str = "--password-stdin";

impl RunArgs {
    /// The arguments the detached helper is re-executed with: these, less
    /// `--detach`, and less the password. A command line is readable by
    /// every local user for as long as the helper lives, so the password
    /// travels on the helper's stdin ([`RunArgs::helper_stdin`]) and the
    /// argv only says that it is there.
    fn helper_args(&self) -> Vec<String> {
        let mut out = vec![self.machine.clone()];
        if let Some(via) = self.via {
            out.extend(["--via".into(), via.as_str().into()]);
        }
        if self.verbose {
            out.push("--verbose".into());
        }
        if self.clipboard {
            out.push("--clipboard".into());
        }
        if let Some(cwd) = &self.cwd {
            out.extend(["--cwd".into(), cwd.clone()]);
        }
        if let Some(user) = &self.run_as.user {
            out.extend(["--user".into(), user.clone()]);
        }
        if self.run_as.password.is_some() {
            out.push(PASSWORD_STDIN.into());
        }
        out.push("--".into());
        out.extend(self.cmd.iter().cloned());
        out
    }

    /// What the detached helper is handed on stdin: the password, exactly,
    /// when there is one.
    fn helper_stdin(&self) -> Option<&str> {
        self.run_as.password.as_deref()
    }
}

/// The hidden helper's arguments: `vmlab app run`'s, with the password on
/// stdin instead of the command line.
#[derive(clap::Args, Clone, Debug, PartialEq, Eq)]
pub struct HelperArgs {
    #[command(flatten)]
    pub run: RunArgs,
    /// The password is the whole of stdin
    #[arg(long, requires = "user", conflicts_with = "password")]
    pub password_stdin: bool,
    /// Where to report a refusal after the parent has returned
    #[arg(long)]
    pub error_log: Option<PathBuf>,
}

impl HelperArgs {
    /// The request the helper runs: its arguments, with the password read
    /// from `stdin` (to its end, byte for byte) when the argv says so.
    fn resolve(self, mut stdin: impl std::io::Read) -> Result<RunArgs> {
        let mut run = self.run;
        if self.password_stdin {
            let mut password = String::new();
            stdin
                .read_to_string(&mut password)
                .context("reading the password from stdin")?;
            run.run_as.password = Some(password);
        }
        Ok(run)
    }
}

/// The hidden helper verb: `vmlab app run` with the password taken off
/// stdin.
pub fn cmd_app_session(mut args: HelperArgs) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    // Save only the final error. Redirecting stderr would also record the
    // guest program's entire output for the lifetime of the session.
    let log = args.error_log.take();
    let result = args.resolve(std::io::stdin().lock()).and_then(cmd_app_run);
    if let (Some(path), Err(err)) = (log, &result) {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        writeln!(file, "{err:#}")?;
    }
    result
}

/// `vmlab app run` — show a guest program's windows on this desktop, and exit
/// with the program's code.
pub fn cmd_app_run(args: RunArgs) -> Result<()> {
    if args.cmd.is_empty() {
        bail!("nothing to run — usage: vmlab app run [lab/]machine -- <cmd> [args...]");
    }
    let (lab, machine) = split_vm_ref(&args.machine)?;
    let rt = rt()?;
    let (family, console) = rt.block_on(guest_family(lab.as_deref(), &machine))?;
    let host = HostEnv::detect();
    let selected = appshare::select_mode(&machine, family, console, args.via, &host)
        .map_err(|msg| anyhow!(msg))?;
    if args.detach {
        let log = spawn_helper(&args)?;
        println!(
            "started background helper for {machine} (errors at {})",
            log.display()
        );
        return Ok(());
    }
    if let Some(notice) = &selected.notice {
        eprintln!("{notice}");
    }
    let mut req = appshare::Request {
        machine,
        argv: args.cmd,
        cwd: args.cwd,
        user: args.run_as.user,
        password: args.run_as.password,
        verbose: args.verbose,
        clipboard: args.clipboard,
        lab_socket: None,
    };
    let code = rt.block_on(async {
        let (name, client) = lab_client_for(lab.clone()).await?;
        req.lab_socket = Some(crate::paths::lab_socket(&name));
        match appshare::run(&client, &req, selected.mode, args.via, &host).await {
            // The first `app run` of a machine without the IVSHMEM driver
            // installs it, then opens again (apps console U4). Only for a
            // machine of the lab here, where the installer runs.
            Err(e)
                if selected.mode == Mode::Console
                    && lab.is_none()
                    && appshare::wants_window_driver(&e) =>
            {
                eprintln!(
                    "{}: the IVSHMEM driver of the window device is not installed; installing it",
                    req.machine
                );
                super::display_install::install_driver(&client, &req.machine, None).await?;
                appshare::run(&client, &req, selected.mode, args.via, &host).await
            }
            other => other,
        }
    })?;
    // Everything the session held — the host client, the private directory —
    // is gone by now, so exiting directly loses nothing.
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

/// The machine's guest family, from its effective profile in the lab file:
/// the cwd's lab, or the root the supervisor registered for a `lab/machine`
/// reference to another one. With it, whether the machine can serve the mode
/// `console`: a VM with the window device, declared or by default (apps
/// console B1, AC11).
async fn guest_family(lab: Option<&str>, machine: &str) -> Result<(GuestFamily, bool)> {
    let root = match lab {
        None => current_lab()?.1,
        Some(name) => match current_lab() {
            Ok((cwd_lab, root)) if cwd_lab == name => root,
            _ => root_for(&registry_labs().await?, name)
                .ok_or_else(|| anyhow!("lab \"{name}\" is not running"))?,
        },
    };
    let file = crate::instance::load(&root)?;
    let cfg = file
        .lab
        .machine(machine)
        .ok_or_else(|| anyhow!("lab \"{}\" has no machine `{machine}`", file.lab.name))?;
    let profile = effective_profile_name(cfg);
    match cfg {
        crate::config::model::MachineCfg::Vm(vm) => {
            let profiles = crate::profiles::ProfileSet::load_default()?;
            let family = profile
                .as_deref()
                .and_then(|name| profiles.get(name))
                .and_then(crate::profiles::Profile::guest_os)
                .unwrap_or(GuestFamily::Linux);
            Ok((family, window_device_declared(vm, profile.as_deref())))
        }
        crate::config::model::MachineCfg::Container(_) => Ok((GuestFamily::Linux, false)),
    }
}

/// Whether the lab file gives `vm` the window device (apps console AC11):
/// `window_device` when it says, else the default of its profile unless the
/// vm block turns Secure Boot on. A template or a variable store that keeps
/// Secure Boot on leaves the device off at the lab daemon, which then refuses
/// the console open by name.
fn window_device_declared(vm: &crate::config::model::Vm, profile: Option<&str>) -> bool {
    vm.window_device.unwrap_or_else(|| {
        crate::qemu::resolve::window_device_by_default(profile) && vm.secure_boot != Some(true)
    })
}

/// Re-execute this binary as the hidden helper, in its own session with
/// null stdio, the way the VNC bridge detaches (`viewer::spawn_detached_bridge`).
fn spawn_helper(args: &RunArgs) -> Result<PathBuf> {
    use std::process::{Command, Stdio};

    let exe = std::env::current_exe().context("locating vmlab binary")?;
    let dir = crate::paths::runtime_dir();
    crate::paths::ensure_private_dir(&dir)?;
    let log = dir.join(format!("app-{:016x}.log", rand::random::<u64>()));
    // `setsid` puts the helper in its own session so closing the terminal
    // doesn't SIGHUP it; fall back to a plain spawn if it isn't installed.
    let mut cmd = match which_setsid() {
        Some(setsid) => {
            let mut c = Command::new(setsid);
            c.arg(&exe);
            c
        }
        None => Command::new(&exe),
    };
    // The password goes down a pipe the helper reads to its end; with none,
    // stdin is null as it always was.
    let secret = args.helper_stdin();
    let mut child = cmd
        .arg(HELPER_VERB)
        .arg("--error-log")
        .arg(&log)
        .args(args.helper_args())
        .stdin(if secret.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("spawning the background app session")?;
    if let Some(secret) = secret {
        use std::io::Write;
        // Dropping the handle closes the pipe, which is the helper's end of
        // input.
        let mut stdin = child.stdin.take().context("the helper's stdin pipe")?;
        stdin
            .write_all(secret.as_bytes())
            .context("handing the password to the background app session")?;
    }
    Ok(log)
}

fn which_setsid() -> Option<std::path::PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .map(|dir| dir.join("setsid"))
        .find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Helper {
        #[command(subcommand)]
        verb: Verb,
    }

    #[derive(clap::Subcommand)]
    enum Verb {
        #[command(name = "__appsession")]
        Session(HelperArgs),
    }

    fn typed(password: Option<&str>) -> RunArgs {
        RunArgs {
            machine: "lab/web".into(),
            via: Some(Mode::X11),
            detach: true,
            verbose: true,
            clipboard: true,
            cwd: Some("/srv".into()),
            run_as: As {
                user: Some("dev".into()),
                password: password.map(str::to_string),
            },
            cmd: vec!["foot".into(), "--hold".into(), "-e".into(), "top".into()],
        }
    }

    fn reparsed(typed: &RunArgs) -> RunArgs {
        let argv = ["vmlab".to_string(), HELPER_VERB.to_string()]
            .into_iter()
            .chain(typed.helper_args());
        let Verb::Session(parsed) = Helper::parse_from(argv).verb;
        parsed
            .resolve(typed.helper_stdin().unwrap_or("").as_bytes())
            .unwrap()
    }

    /// The detached helper is re-executed with everything the user typed but
    /// `--detach`, and — with what it reads from stdin — comes back to the
    /// same request.
    #[test]
    fn the_detached_helper_gets_the_same_arguments_less_detach() {
        // A password that a line-based or trimming reader would damage.
        for password in [Some("pw"), Some(" p w\n"), Some(""), None] {
            let typed = typed(password);
            assert_eq!(
                reparsed(&typed),
                RunArgs {
                    detach: false,
                    ..typed
                }
            );
        }
    }

    /// Review appshare-media F8: every local user can read the helper's
    /// command line for as long as the shared app lives, so the password
    /// must not be in it.
    #[test]
    fn the_detached_helper_argv_holds_no_password() {
        let typed = typed(Some("s3cret-pw"));
        let argv = typed.helper_args();
        assert!(
            !argv.iter().any(|a| a.contains("s3cret-pw")),
            "the helper argv holds the password: {argv:?}"
        );
        assert!(!argv.iter().any(|a| a == "--password"), "{argv:?}");
        assert_eq!(typed.helper_stdin(), Some("s3cret-pw"));
    }

    /// With no password the helper is told of none and handed none.
    #[test]
    fn a_helper_without_a_password_reads_no_stdin() {
        let typed = typed(None);
        assert!(!typed.helper_args().iter().any(|a| a == PASSWORD_STDIN));
        assert_eq!(typed.helper_stdin(), None);
    }

    #[test]
    fn detached_refusal_is_saved_in_a_private_log() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("app.log");
        let Verb::Session(args) = Helper::parse_from([
            "vmlab",
            HELPER_VERB,
            "--error-log",
            log.to_str().unwrap(),
            "lab/",
            "--",
            "foot",
        ])
        .verb;
        assert!(cmd_app_session(args).is_err());
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(text.contains("malformed reference"), "{text}");
        assert_eq!(log.metadata().unwrap().permissions().mode() & 0o077, 0);
    }
}
