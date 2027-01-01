//! `vmlab account upgrade`: an account of an install in its home turns to the
//! install of the machine (section 10 of `docs/plans/machine-install/DESIGN.md`).
//!
//! It runs as the account and never as root. It can run again at any time, and
//! each step leaves labs that start. Without a terminal it waits for nobody:
//! each answer is no, and the end says what is left to do.

mod daemons;
mod find;
mod hypervisor;
mod shell;

use std::io::{IsTerminal as _, Write as _};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail, ensure};

use self::find::{Old, Places};
use self::shell::Shell;
use super::daemon_unit::{PROGRAM, VERSIONS};
use crate::template::cli::human_size;
use crate::template::place::{Place, SHARED_STORE, Step};
use crate::template::store::TemplateStore;
use crate::template::store::moving::{MovePlan, Moved};

const COMMAND: &str = "vmlab account upgrade";

#[derive(clap::Subcommand)]
pub enum AccountCmd {
    /// Turn from a vmlab in your home to the one of this machine
    ///
    /// Asks whether to move your templates into the store that the accounts of
    /// this machine share, and whether to remove the old programs and guest
    /// files. Your labs, snapshots and settings stay where they are.
    Upgrade(Upgrade),
}

#[derive(clap::Args)]
pub struct Upgrade {
    /// A folder that --bin-dir of install.sh named, if the command does not find
    /// the old vmlab itself. Can be given more than once
    #[arg(long, value_name = "DIR")]
    old_bin_dir: Vec<PathBuf>,
    /// A folder that --guest-dir of install.sh named
    #[arg(long, value_name = "DIR")]
    old_guest_dir: Vec<PathBuf>,
    /// Internal: only say whether the old vmlab is too old for an upgrade
    #[arg(long, hide = true)]
    check: bool,
    /// Internal: take the environment from a login shell, because the one of
    /// the installer is not that of the account
    #[arg(long, hide = true)]
    from_installer: bool,
    /// Internal: print nothing when the account never had another vmlab
    #[arg(long, hide = true)]
    quiet_if_new: bool,
}

pub fn cmd_account(AccountCmd::Upgrade(args): AccountCmd) -> Result<()> {
    ensure!(
        !nix::unistd::Uid::effective().is_root(),
        "{COMMAND} works in a home, so it never runs as root. Run it as the account that has \
         the older vmlab"
    );
    // Found before the environment changes: /proc knows it in any case.
    let shell = Shell::of_login();
    if args.from_installer {
        return run_as_login(&args, &shell);
    }
    let old = Old::find(&Places::new(&args.old_bin_dir, &args.old_guest_dir, &shell));
    if let Some(steps) = old.too_old(&args.old_bin_dir) {
        bail!("{steps}");
    }
    if args.check {
        return Ok(());
    }
    ensure!(
        crate::own_parts::OwnParts::of_this_vmlab().is_of_the_machine(),
        "{COMMAND} is for a vmlab that is installed for the whole machine, and this one is not. \
         Install it first: curl -fsSL https://vmlab.io/install.sh | sh -s -- --pre"
    );
    tokio::runtime::Runtime::new()?.block_on(upgrade(&old, &shell, args.quiet_if_new))
}

/// This command again, with the variables of a login shell of the account.
fn run_as_login(args: &Upgrade, shell: &Shell) -> Result<()> {
    let program = crate::paths::self_exe().context("finding vmlab")?;
    let mut command = std::process::Command::new(program);
    command.args(["account", "upgrade"]);
    for (option, folders) in [
        ("--old-bin-dir", &args.old_bin_dir),
        ("--old-guest-dir", &args.old_guest_dir),
    ] {
        for folder in folders {
            command.arg(option).arg(folder);
        }
    }
    if args.check {
        command.arg("--check");
    } else {
        command.arg("--quiet-if-new");
    }
    command.envs(shell.taken_over());
    Err(command.exec()).context("starting vmlab again")
}

/// Ask on the terminal. Nobody is asked without one, and the answer is no.
fn ask(question: &str) -> Result<bool> {
    if !std::io::stdin().is_terminal() {
        return Ok(false);
    }
    eprint!("{question} [y/N] ");
    std::io::stderr().flush()?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes" | "Yes"))
}

/// What the account can do later, in the order of the steps.
#[derive(Default)]
struct Left(Vec<String>);

impl Left {
    fn add(&mut self, what: impl Into<String>) {
        self.0.push(what.into());
    }

    fn say(&self) {
        if self.0.is_empty() {
            println!("\nNothing is left to do.");
            return;
        }
        println!("\nLeft as it is:");
        for what in &self.0 {
            println!("  - {}", what.replace('\n', "\n    "));
        }
    }
}

async fn upgrade(old: &Old, shell: &Shell, quiet_if_new: bool) -> Result<()> {
    let mut left = Left::default();
    let mut failed = Vec::new();
    let is_new = quiet_if_new && old.is_empty();
    if !is_new {
        for line in old.said() {
            println!("{line}");
        }
    }

    // Both questions come before anything happens (V2).
    // An account that cannot open the store cannot use the new vmlab, so it is
    // not asked to give the old one away.
    let moving = plan_move(&mut left).context("nothing was changed for your account")?;
    let moving = match moving {
        Some((store, plan)) => ask_to_move(&plan, &mut left)?.then_some((store, plan)),
        None => None,
    };
    let removing = ask_to_remove(old, &mut left)?;

    let folders = daemons::folders();
    let running = daemons::look(&folders).await;
    let needs_stop = moving.is_some() || removing || running.is_of_other_build();
    let is_stopped = if running.is_empty() {
        true
    } else if !needs_stop {
        false
    } else if running.has_no_work() || running.ask_to_stop()? {
        daemons::stop(&folders, &running).await?;
        true
    } else {
        false
    };
    if needs_stop && !is_stopped {
        let mut what = running.in_words();
        what.push_str("\nTo stop it, which also stops its labs: vmlab daemon stop");
        if moving.is_some() || removing {
            what.push_str(&format!(
                "\nNothing was moved or removed while it runs. Then run again: {COMMAND}"
            ));
        }
        left.add(what);
    }

    if is_stopped && let Some((store, plan)) = &moving {
        move_templates(store, plan, &mut left, &mut failed);
    }
    // After the stop, so that no old link daemon starts an old supervisor again,
    // and before the old programs go, which the old units name (V9).
    let environment = super::server_setup::environment_lines(|name| std::env::var(name).ok())?;
    for line in super::server_setup::upgrade_units(&environment, is_stopped) {
        left.add(line);
    }
    if is_stopped && removing {
        old.remove(&mut |what| left.add(what));
    }
    hypervisor::settings(&mut left)?;
    if let Some(program) = shell.find("vmlab-hv").filter(|path| !is_of_machine(path)) {
        left.add(format!(
            "{} is a vmlab-hv that you installed yourself. vmlab uses its own one now. You can \
             delete the folder of the other one",
            program.display()
        ));
    }
    let program = first_program(shell, old, &mut left);
    if !is_new || !left.0.is_empty() {
        println!("\n{program} A shell that is open can know the old place still. Open a new one.");
        left.say();
    }
    ensure!(failed.is_empty(), "{}", failed.join("\n"));
    Ok(())
}

/// Whether this is in the install of the machine, or is one of its links.
fn is_of_machine(path: &Path) -> bool {
    path.canonicalize()
        .is_ok_and(|real| real.starts_with(VERSIONS))
}

/// What can move, when the account uses a shared store.
fn plan_move(left: &mut Left) -> Result<Option<(TemplateStore, MovePlan)>> {
    let host = crate::config::host::HostConfig::load_default()?;
    let place = Place::find(host.template_store.as_deref());
    let store = place.open()?;
    if store.is_shared() {
        return Ok(store.move_plan()?.map(|plan| (store, plan)));
    }
    if Path::new(SHARED_STORE).exists() {
        left.0.extend(own_place(&place));
    }
    Ok(None)
}

/// N1 and S1: the account chose a place of its own, so its templates stay.
fn own_place(place: &Place) -> Option<String> {
    own_has_templates(&place.root).then(|| {
        let (why, how) = match place.step {
            Step::Setting => (
                "template_store in your host configuration names this folder",
                "remove template_store from ~/.config/vmlab/config.wcl",
            ),
            _ => (
                "your account sets XDG_DATA_HOME",
                "set template_store in ~/.config/vmlab/config.wcl to the shared store, or unset \
                 XDG_DATA_HOME",
            ),
        };
        format!(
            "Your templates stay in {}, because {why}. To move them later, {how}, and run again: \
             {COMMAND}",
            place.root.display()
        )
    })
}

fn own_has_templates(root: &Path) -> bool {
    std::fs::read_dir(root).is_ok_and(|entries| {
        entries
            .flatten()
            .any(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
    })
}

fn ask_to_move(plan: &MovePlan, left: &mut Left) -> Result<bool> {
    for staying in &plan.staying {
        left.add(format!(
            "The template {} stays in {}, where your labs go on using it: {}",
            staying.version,
            plan.from.display(),
            staying.why
        ));
    }
    if plan.versions.is_empty() {
        return Ok(false);
    }
    let size: u64 = plan.versions.iter().map(|one| one.size).sum();
    let copied: u64 = plan
        .versions
        .iter()
        .filter(|one| one.is_copy)
        .map(|one| one.size)
        .sum();
    println!(
        "\nYour templates are in {} ({}, {}):",
        plan.from.display(),
        count(plan.versions.len(), "version"),
        human_size(size)
    );
    for one in &plan.versions {
        println!("  {}  {}", one.version, human_size(one.size));
    }
    println!(
        "The shared store is {}. Each member of the group vmlab can read, change and delete what \
         is there.",
        plan.to.display()
    );
    if copied > 0 {
        println!(
            "It is on another file system: {} are copied, and {} are free there.",
            human_size(copied),
            human_size(plan.free)
        );
    }
    println!("Your labs and snapshots go on working: each version leaves a link at its old place.");
    let is_moving = ask("Move your templates into the shared store?")?;
    if !is_moving {
        left.add(format!(
            "Not moved: {} in {}. Your labs go on using what is there. To move: {COMMAND}",
            count(plan.versions.len(), "template"),
            plan.from.display()
        ));
    }
    Ok(is_moving)
}

fn count(number: usize, what: &str) -> String {
    format!("{number} {what}{}", if number == 1 { "" } else { "s" })
}

fn move_templates(
    store: &TemplateStore,
    plan: &MovePlan,
    left: &mut Left,
    failed: &mut Vec<String>,
) {
    println!();
    let mut moved = 0;
    for one in &plan.versions {
        match store.move_version(&one.version) {
            Ok(Moved::Moved) => println!("moved {}", one.version),
            Ok(Moved::Linked) => println!(
                "{}: the shared store has the same one already, which your labs use now",
                one.version
            ),
            Ok(Moved::Stays(why)) => {
                left.add(format!(
                    "The template {} stays in {}: {why}",
                    one.version,
                    plan.from.display()
                ));
                continue;
            }
            Err(error) => {
                failed.push(format!("{} was not moved: {error:#}", one.version));
                continue;
            }
        }
        moved += 1;
    }
    if moved > 0 {
        left.add(
            "vmlab keeps the moved templates from removal by other accounts, because it does not \
             know all your labs from before. To let it find them: vmlab template uses --scan \
             <folder with your labs>",
        );
    }
}

fn ask_to_remove(old: &Old, left: &mut Left) -> Result<bool> {
    let files = old.removable();
    if files.is_empty() {
        return Ok(false);
    }
    println!("\nThe older vmlab has these programs and guest files:");
    for file in &files {
        println!("  {}", file.display());
    }
    let is_removing = ask("Remove them?")?;
    if !is_removing {
        let files: Vec<_> = files
            .iter()
            .map(|file| file.display().to_string())
            .collect();
        left.add(format!(
            "The older vmlab stays: {}. To remove it: {COMMAND}",
            files.join(", ")
        ));
    }
    Ok(is_removing)
}

/// V10: which vmlab a new login shell runs, and in `left` how to get the new one.
fn first_program(shell: &Shell, old: &Old, left: &mut Left) -> String {
    let said = match shell.find("vmlab") {
        Some(program) if is_of_machine(&program) => {
            format!("A new login shell runs {}.", program.display())
        }
        Some(program) => {
            let program = program.display();
            left.add(path_line(shell, &format!("{program} runs first")));
            format!("A new login shell still runs {program}, and not {PROGRAM}.")
        }
        None => {
            left.add(path_line(shell, "/usr/local/bin is not in your PATH"));
            "A new login shell finds no vmlab.".to_owned()
        }
    };
    if let Some(folder) = old.named_by_variable() {
        left.add(format!(
            "The variable VMLAB_GUEST_ASSET_DIR of your shell names {}. vmlab then uses the guest \
             files there and not its own. Remove the line that sets it",
            folder.display()
        ));
    }
    said
}

fn path_line(shell: &Shell, why: &str) -> String {
    let (file, line) = shell.path_line();
    format!("To run the new vmlab, because {why}, put this line at the end of {file}:\n{line}")
}

#[cfg(test)]
mod tests;
