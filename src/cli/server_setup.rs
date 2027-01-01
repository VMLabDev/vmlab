//! Server mode starts with the machine (section 10 of
//! `docs/plans/server-mode/DESIGN.md`, PRD §23.6): `vmlab server install` and
//! `uninstall` for the administrator, and the units of each account. Unfinished.

use std::fmt::Write as _;
use std::fs::Permissions;
use std::io::{IsTerminal as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail, ensure};
use nix::unistd::{Uid, User};
use vmlab_link::accounts::{Caller, FOLDER};
use vmlab_link::pairing::ServerAddress;

use super::daemon_unit;
use crate::linkd::UNIT as LINK_UNIT;
use crate::version::BUILD;

/// The port when nobody names another one.
pub(super) const PORT: u16 = 8655;

const PORT_PROGRAM: &str = "vmlab-port";
/// Root owns it, because `vmlab` itself is in the home of a user (B1).
const PROGRAM: &str = "/usr/local/libexec/vmlab-port";
const PORT_UNIT: &str = "vmlab-port.service";
const PORT_UNIT_FILE: &str = "/etc/systemd/system/vmlab-port.service";
const STATE: &str = "/var/lib/vmlab-port";
const ACCOUNT: &str = "vmlab-port";
/// How an account that vmlab made is told from another one of this name.
const ACCOUNT_COMMENT: &str = "vmlab port service";
/// The first line of each unit that vmlab writes. Others are not touched.
pub(super) const MARK: &str = "# Written by `vmlab server`, which replaces it. Unfinished.";

/// Time for the port service to answer after its start.
const START: Duration = Duration::from_secs(15);

/// What the administrator can choose. The unit keeps it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Choice {
    pub port: Option<u16>,
    pub address: Option<String>,
}

/// One thing that `install` does. All of them are known before the first one is
/// done.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    Account,
    Program,
    Unit(String),
    Start,
}

pub(super) fn has_systemd() -> bool {
    Path::new("/run/systemd/system").is_dir()
}

fn is_root() -> bool {
    nix::unistd::geteuid().is_root()
}

/// How to run this program as root: it is not in the path of root.
fn as_root(words: &str) -> String {
    let program = crate::paths::vmlab_exe().unwrap_or_else(|_| "vmlab".into());
    let program = daemon_unit::lasting_program(&program).display();
    format!("sudo {program} server {words}")
}

/// Runs a program of the system. Its own words are the reason when it fails.
fn run(command: &mut Command) -> Result<String> {
    let name = command.get_program().to_string_lossy().into_owned();
    let output = command
        .stdin(std::process::Stdio::null())
        .output()
        .with_context(|| format!("running {name}"))?;
    if !output.status.success() {
        let words: Vec<_> = command
            .get_args()
            .map(|word| word.to_string_lossy())
            .collect();
        let why = String::from_utf8_lossy(&output.stderr);
        bail!("`{name} {}` failed: {}", words.join(" "), why.trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn system(program: &str, words: &[&str]) -> Result<String> {
    run(Command::new(program).args(words))
}

/// `systemctl --user`. A shell of `su` or `sudo` does not know the runtime
/// folder of the account, which is there when the account has a session.
pub(super) fn user_units(words: &[&str]) -> Result<String> {
    let mut command = Command::new("systemctl");
    command.arg("--user").args(words);
    if std::env::var_os("XDG_RUNTIME_DIR").is_none_or(|folder| folder.is_empty()) {
        command.env("XDG_RUNTIME_DIR", format!("/run/user/{}", Uid::effective()));
    }
    run(&mut command)
}

/// Asks on the terminal. Without one, only `--yes` answers.
pub(crate) fn confirm(question: &str) -> Result<bool> {
    ensure!(
        std::io::stdin().is_terminal(),
        "nobody can answer here. Run it on a terminal, or add --yes"
    );
    eprint!("{question} [y/N] ");
    std::io::stderr().flush()?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes"))
}

pub(super) fn read_if_there(path: &Path) -> Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("reading {}", path.display())),
    }
}

/// The unit at this path, when vmlab wrote it.
fn own_unit(path: &Path) -> Result<Option<String>> {
    let text = read_if_there(path)?;
    if let Some(text) = &text {
        ensure!(
            text.starts_with(MARK),
            "{} is there and vmlab did not write it, so it stays as it is. Move it away first",
            path.display()
        );
    }
    Ok(text)
}

/// Writes a file in one step, so nobody ever sees a part of it.
pub(super) fn place(path: &Path, content: &[u8], mode: u32) -> Result<()> {
    let folder = path.parent().context("a file has a folder")?;
    let write = || -> std::io::Result<()> {
        let mut file = tempfile::Builder::new()
            .permissions(Permissions::from_mode(0o600))
            .tempfile_in(folder)?;
        file.write_all(content)?;
        // The umask has no say here.
        file.as_file()
            .set_permissions(Permissions::from_mode(mode))?;
        file.as_file().sync_all()?;
        file.persist(path).map_err(|error| error.error)?;
        std::fs::File::open(folder)?.sync_all()
    };
    write().with_context(|| format!("writing {}", path.display()))
}

pub(super) fn remove_file(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(error).with_context(|| format!("deleting {}", path.display()))
        }
        _ => Ok(()),
    }
}

/// Refuses a folder in which somebody else than `owner` can change files, here
/// or further up (B1). Folders that are missing are made.
fn check_place(folder: &Path, owner: u32) -> Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o755)
        .create(folder)
        .with_context(|| format!("creating {}", folder.display()))?;
    let real = folder
        .canonicalize()
        .with_context(|| format!("reading {}", folder.display()))?;
    for folder in real.ancestors() {
        let meta = std::fs::symlink_metadata(folder)
            .with_context(|| format!("reading {}", folder.display()))?;
        ensure!(
            meta.uid() == owner && meta.mode() & 0o022 == 0,
            "others than root can change files in {}. A system service must not run a program \
             from there",
            folder.display()
        );
    }
    Ok(())
}

/// A word for `ExecStart` or `Environment`, as systemd reads it.
pub(super) fn quoted(word: &str, is_command: bool) -> Result<String> {
    ensure!(
        !word.chars().any(char::is_control),
        "a control character cannot be in a unit"
    );
    let mut out = String::from("\"");
    for c in word.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '%' => out.push_str("%%"),
            '$' if is_command => out.push_str("$$"),
            c => out.push(c),
        }
    }
    out.push('"');
    Ok(out)
}

/// The system unit (B2).
fn port_unit(choice: &Choice) -> Result<String> {
    let mut start = format!("{PROGRAM} --port {}", choice.port.unwrap_or(PORT));
    if let Some(address) = &choice.address {
        let _ = write!(start, " --address {}", quoted(address, true)?);
    }
    Ok(format!(
        "{MARK}
[Unit]
Description=The network port of vmlab's server mode
After=network.target
StartLimitIntervalSec=0

[Service]
ExecStart={start}
User={ACCOUNT}
Group={ACCOUNT}
Restart=always
RestartSec=5
StateDirectory=vmlab-port
StateDirectoryMode=0700
RuntimeDirectory=vmlab-port
RuntimeDirectoryMode=0755
NoNewPrivileges=yes
CapabilityBoundingSet=
AmbientCapabilities=
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectProc=invisible
ProtectClock=yes
ProtectControlGroups=yes
ProtectHostname=yes
ProtectKernelLogs=yes
ProtectKernelModules=yes
ProtectKernelTunables=yes
RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX
RestrictNamespaces=yes
RestrictRealtime=yes
RestrictSUIDSGID=yes
LockPersonality=yes
MemoryDenyWriteExecute=yes
SystemCallArchitectures=native
SystemCallFilter=@system-service
SystemCallFilter=~@privileged @resources
SystemCallErrorNumber=EPERM
LimitCORE=0
MemoryMax=256M
LimitNOFILE=65536

[Install]
WantedBy=multi-user.target
"
    ))
}

/// What the unit from before was told, so that a second `install` keeps it.
fn choice_in(unit: &str) -> Choice {
    let mut choice = Choice::default();
    let start = unit
        .lines()
        .find_map(|line| line.strip_prefix("ExecStart="));
    let mut words = start.unwrap_or_default().split(' ');
    while let Some(word) = words.next() {
        match word {
            "--port" => choice.port = words.next().and_then(|port| port.parse().ok()),
            "--address" => {
                let address = words
                    .next()
                    .map(|word| word.trim_matches('"').replace("%%", "%"));
                choice.address = address.filter(|address| check_address(address).is_ok());
            }
            _ => {}
        }
    }
    choice
}

fn check_address(address: &str) -> Result<()> {
    ServerAddress::read(address, PORT).context("--address")?;
    Ok(())
}

/// The account of the service. `false` when it is not there yet.
fn check_account() -> Result<bool> {
    let Some(user) = User::from_name(ACCOUNT).context("reading the accounts")? else {
        return Ok(false);
    };
    ensure!(
        user.gecos.to_string_lossy() == ACCOUNT_COMMENT && !user.uid.is_root(),
        "there is an account {ACCOUNT} that vmlab did not make. The port service needs one of its \
         own with this name"
    );
    Ok(true)
}

fn in_path(program: &str) -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain(["/usr/bin".into(), "/bin".into()])
        .any(|folder| folder.join(program).is_file())
}

/// The port service that came with this vmlab.
fn shipped() -> Result<(PathBuf, Vec<u8>)> {
    let path = crate::paths::vmlab_exe()
        .context("finding vmlab")?
        .with_file_name(PORT_PROGRAM);
    let program = std::fs::read(&path).with_context(|| {
        format!(
            "reading {}, the port service. It comes with vmlab and must be beside it",
            path.display()
        )
    })?;
    Ok((path, program))
}

/// Whether it runs now and starts with the machine.
fn is_started(unit: &str) -> bool {
    ["is-active", "is-enabled"]
        .iter()
        .all(|question| system("systemctl", &[question, "--quiet", unit]).is_ok())
}

pub(super) async fn install(asked: Choice, yes: bool) -> Result<()> {
    ensure!(
        is_root(),
        "This is for the administrator of this machine. Run it as root: {}",
        as_root("install")
    );
    ensure!(
        has_systemd(),
        "the server needs systemd, and it does not run here"
    );
    ensure!(
        Path::new("/dev/fuse").exists() && in_path("fusermount3"),
        "the server needs /dev/fuse and `fusermount3`. Install the package fuse3 first"
    );
    if let Some(address) = &asked.address {
        check_address(address)?;
    }
    let has_account = check_account()?;
    let old = own_unit(Path::new(PORT_UNIT_FILE))?;
    let kept = old.as_deref().map(choice_in).unwrap_or_default();
    let choice = Choice {
        port: Some(asked.port.or(kept.port).unwrap_or(PORT)),
        address: asked.address.or(kept.address),
    };
    let (from, program) = shipped()?;
    let unit = port_unit(&choice)?;

    let mut steps = Vec::new();
    if !has_account {
        steps.push(Step::Account);
    }
    if !is_installed(Path::new(PROGRAM), 0, &program)? {
        steps.push(Step::Program);
    }
    if old.as_deref() != Some(&unit) {
        steps.push(Step::Unit(unit));
    }
    if !steps.is_empty() || !is_started(PORT_UNIT) {
        steps.push(Step::Start);
    }
    if steps.is_empty() {
        println!("Everything is in place already.");
        next_steps(&choice);
        return Ok(());
    }

    println!("`vmlab server install` will:");
    for step in &steps {
        println!("  - {}", step.describe(&from, old.is_some()));
    }
    println!("It changes no firewall. `vmlab server uninstall` takes all of it back.");
    if !yes && !confirm("Go on?")? {
        bail!("Nothing was changed.");
    }
    for step in &steps {
        step.execute(&program)?;
    }
    wait_for_service().await?;
    println!("The port service runs.");
    next_steps(&choice);
    Ok(())
}

impl Step {
    fn describe(&self, from: &Path, again: bool) -> String {
        match self {
            Step::Account => {
                format!("make the system account {ACCOUNT}, which cannot log in, for the service")
            }
            Step::Program => format!("copy {} to {PROGRAM}, owned by root", from.display()),
            Step::Unit(_) if again => format!("change the system unit {PORT_UNIT_FILE}"),
            Step::Unit(_) => format!("write the system unit {PORT_UNIT_FILE}"),
            Step::Start if again => format!("start {PORT_UNIT} again, which cuts its connections"),
            Step::Start => format!(
                "start {PORT_UNIT} now and with the machine. It keeps its key and the list of \
                 clients in {STATE}"
            ),
        }
    }

    fn execute(&self, program: &[u8]) -> Result<()> {
        match self {
            Step::Account => {
                let shell = ["/usr/sbin/nologin", "/usr/bin/nologin", "/sbin/nologin"]
                    .into_iter()
                    .find(|shell| Path::new(shell).exists())
                    .unwrap_or("/bin/false");
                let words = [
                    "--system",
                    "--user-group",
                    "--no-create-home",
                    "--home-dir",
                    STATE,
                    "--shell",
                    shell,
                    "--comment",
                    ACCOUNT_COMMENT,
                    ACCOUNT,
                ];
                system("useradd", &words)?;
            }
            Step::Program => {
                let path = Path::new(PROGRAM);
                check_place(path.parent().context("it has a folder")?, 0)?;
                place(path, program, 0o755)?;
            }
            Step::Unit(text) => place(Path::new(PORT_UNIT_FILE), text.as_bytes(), 0o644)?,
            Step::Start => {
                system("systemctl", &["daemon-reload"])?;
                system("systemctl", &["enable", PORT_UNIT])?;
                system("systemctl", &["restart", PORT_UNIT])?;
            }
        }
        Ok(())
    }
}

/// Whether the installed copy at `path` is this program, and safe.
fn is_installed(path: &Path, owner: u32, program: &[u8]) -> Result<bool> {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return Ok(false);
    };
    ensure!(!meta.is_dir(), "{} is a folder", path.display());
    // Who can write into the folder can put another program there (B1).
    check_place(path.parent().context("it has a folder")?, owner)?;
    let is_safe = meta.is_file() && meta.uid() == owner && meta.mode() & 0o7777 == 0o755;
    Ok(is_safe && std::fs::read(path).is_ok_and(|installed| installed == program))
}

fn next_steps(choice: &Choice) {
    println!(
        "\nTo do by hand:\n  \
         - Open TCP port {} in the firewall, only for the network of the clients.\n  \
         - For each user: {}\n\
         Then the user runs `vmlab server pair`.",
        choice.port.unwrap_or(PORT),
        as_root("allow <user>")
    );
}

async fn wait_for_service() -> Result<()> {
    let end = Instant::now() + START;
    loop {
        let error = match Caller::connect(Path::new(FOLDER), BUILD).await {
            Ok(_) => return Ok(()),
            Err(error) => error,
        };
        if Instant::now() > end {
            let words = ["-u", PORT_UNIT, "-n", "5", "--no-pager", "-o", "cat"];
            let log = system("journalctl", &words).unwrap_or_default();
            bail!(
                "The port service did not start: {error}. The end of its log:\n{}",
                super::text::report(log.trim_end())
            );
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// `all` deletes the key and the list of clients too.
pub(super) fn uninstall(yes: bool, all: bool) -> Result<()> {
    if !is_root() {
        ensure!(
            !all,
            "--all is for the administrator. Run it as root: {}",
            as_root("uninstall --all")
        );
        return uninstall_for_user(yes);
    }
    let has_unit = own_unit(Path::new(PORT_UNIT_FILE))?.is_some();
    let has_program = Path::new(PROGRAM).exists();
    let has_state = Path::new(STATE).exists();
    let has_account = User::from_name(ACCOUNT)
        .context("reading the accounts")?
        .is_some_and(|user| user.gecos.to_string_lossy() == ACCOUNT_COMMENT);
    if !(has_unit || has_program || has_state || has_account) {
        println!("Nothing of server mode is installed on this machine.");
        return Ok(());
    }
    let accounts = allowed_accounts();
    println!("`vmlab server uninstall` will:");
    if has_unit {
        println!("  - stop {PORT_UNIT}, which cuts all clients, and delete {PORT_UNIT_FILE}");
    }
    if has_program {
        println!("  - delete {PROGRAM}");
    }
    if has_state {
        let what = format!("the key of this server and the list of clients in {STATE}");
        match (all, yes) {
            (true, _) => println!("  - delete {what}. Every client must then pair again"),
            (false, true) => println!("  - keep {what}"),
            (false, false) => println!("  - ask whether to delete {what}"),
        }
    }
    println!("Labs and running machines stay.");
    if !yes && !confirm("Go on?")? {
        bail!("Nothing was changed.");
    }
    let delete_state = has_state
        && (all
            || (!yes
                && confirm(&format!(
                    "Delete the key of this server and the list of clients in {STATE} too? \
                     Then every client must pair again."
                ))?));

    if has_unit {
        if has_systemd() {
            system("systemctl", &["disable", "--now", PORT_UNIT])?;
        }
        remove_file(Path::new(PORT_UNIT_FILE))?;
        if has_systemd() {
            system("systemctl", &["daemon-reload"])?;
        }
    }
    remove_file(Path::new(PROGRAM))?;
    if delete_state {
        std::fs::remove_dir_all(STATE).with_context(|| format!("deleting {STATE}"))?;
    }
    if has_state && !delete_state {
        // Another account could get its uid, and the key with it.
        println!("{STATE} stays, and the account {ACCOUNT} that owns it.");
    } else if has_account {
        system("userdel", &[ACCOUNT])?;
    }
    println!("Server mode is off on this machine.");
    let lingering: Vec<&String> = accounts.iter().filter(|name| lingers(name)).collect();
    if !lingering.is_empty() {
        println!(
            "\nThese accounts still start without a login. vmlab leaves this, because others may \
             use it. To take it back:"
        );
        for name in lingering {
            println!(
                "  loginctl disable-linger {}",
                super::text::shown(name, &[])
            );
        }
    }
    Ok(())
}

/// More than the list of the port service has.
const LIST_LIMIT: u64 = 8 * 1024 * 1024;

/// Reads a file that the port service owns, as root. The service may be broken
/// (H10), so root follows no link there, waits for no pipe and reads no more than
/// `most`.
fn read_of_service(path: &Path, most: u64) -> Option<Vec<u8>> {
    use std::io::Read as _;
    use std::os::unix::fs::OpenOptionsExt as _;

    let flags = nix::fcntl::OFlag::O_NOFOLLOW | nix::fcntl::OFlag::O_NONBLOCK;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits())
        .open(path)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut content = Vec::new();
    file.take(most + 1).read_to_end(&mut content).ok()?;
    (content.len() as u64 <= most).then_some(content)
}

/// The accounts in the list of the port service, to name them only.
fn allowed_accounts() -> Vec<String> {
    let names = || -> Option<Vec<String>> {
        let text = read_of_service(&Path::new(STATE).join("clients.json"), LIST_LIMIT)?;
        let list: serde_json::Value = serde_json::from_slice(&text).ok()?;
        let names = list.get("accounts")?.as_array()?.iter();
        Some(
            names
                .filter_map(|account| Some(account.get("name")?.as_str()?.to_owned()))
                .collect(),
        )
    };
    names().unwrap_or_default()
}

/// Whether an account starts with the machine (B5).
pub(super) fn lingers(account: &str) -> bool {
    !account.contains('/') && Path::new("/var/lib/systemd/linger").join(account).exists()
}

/// After `vmlab server allow`: the account starts without a login.
pub(super) fn start_without_login(account: &str) {
    if lingers(account) {
        return;
    }
    let result = match has_systemd() {
        true => system("loginctl", &["enable-linger", "--", account]).map(|_| ()),
        false => Err(anyhow::anyhow!("systemd does not run here")),
    };
    match result {
        Ok(()) => println!("It starts with the machine now, without a login."),
        Err(error) => eprintln!(
            "It does not start with the machine, so its clients reach it only while it is logged \
             in: {error:#}"
        ),
    }
}

/// After `vmlab server disallow`.
pub(super) fn say_that_it_lingers(account: &str) {
    if lingers(account) {
        println!(
            "The account still starts without a login. vmlab leaves this, because others may use \
             it. To take it back: loginctl disable-linger {}",
            super::text::shown(account, &[])
        );
    }
}

/// The variables that say where vmlab has its files. A unit does not get those
/// of the shell.
const VARIABLES: [&str; 5] = [
    "PATH",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "VMLAB_WORK_DIR",
];

/// The `Environment=` lines for the units of an account (B3).
pub(super) fn environment_lines(variable: impl Fn(&str) -> Option<String>) -> Result<String> {
    let mut environment = String::new();
    for name in VARIABLES {
        if let Some(value) = variable(name).filter(|value| !value.is_empty()) {
            let line = quoted(&format!("{name}={value}"), false)?;
            let _ = writeln!(environment, "Environment={line}");
        }
    }
    Ok(environment)
}

/// The unit of the link daemon of an account (B3).
fn link_unit(program: &str, environment: &str) -> Result<String> {
    let program = quoted(program, true)?;
    // None of the hardening of the port service: it would hide the mount of
    // the files from the labs, and break `fusermount3`.
    let link = format!(
        "{MARK}
[Unit]
Description=The clients of this account in vmlab's server mode
StartLimitIntervalSec=0

[Service]
ExecStart={program} __linkd
{environment}Restart=always
RestartSec=10

[Install]
WantedBy=default.target
"
    );
    Ok(link)
}

/// Where the systemd of the account looks for its units.
pub(super) fn user_unit_folder() -> PathBuf {
    let of_shell = crate::paths::config_dir().with_file_name("systemd/user");
    let home = std::env::var_os("HOME").filter(|home| !home.is_empty());
    let Some(home) = home else { return of_shell };
    let usual = Path::new(&home).join(".config/systemd/user");
    if of_shell == usual {
        return usual;
    }
    let looked = user_units(&["show", "--property=UnitPath", "--value"]).unwrap_or_default();
    pick_unit_folder(of_shell, usual, &looked)
}

/// `XDG_CONFIG_HOME` may be set in the shell alone. Then systemd, which looks in
/// the folders `looked`, does not know the folder that the shell names.
fn pick_unit_folder(of_shell: PathBuf, usual: PathBuf, looked: &str) -> PathBuf {
    let is_known = of_shell
        .to_str()
        .is_some_and(|folder| format!(" {} ", looked.trim()).contains(&format!(" {folder} ")));
    if is_known { of_shell } else { usual }
}

/// Whether two units differ in more than the environment. The shell of each
/// `pair` can have another `PATH`, and a restart of the link daemon ends what
/// the clients do (W8).
pub(super) fn is_other_unit(old: &str, new: &str) -> bool {
    let rest = |unit: &str| -> Vec<String> {
        let lines = unit
            .lines()
            .filter(|line| !line.starts_with("Environment="));
        lines.map(str::to_owned).collect()
    };
    rest(old) != rest(new)
}

/// Writes and starts the units of this account. It does nothing when they are
/// in place and run.
fn start_user_units() -> Result<()> {
    ensure!(has_systemd(), "systemd does not run here");
    let program = crate::paths::vmlab_exe().context("finding vmlab")?;
    let program = daemon_unit::lasting_program(&program)
        .to_str()
        .context("the path of vmlab is no text")?;
    let environment = environment_lines(|name| std::env::var(name).ok())?;
    let folder = user_unit_folder();
    let path = folder.join(LINK_UNIT);
    let text = link_unit(program, &environment)?;
    let changed = own_unit(&path)?.is_none_or(|old| is_other_unit(&old, &text));
    if changed {
        crate::durable_json::ensure_directory(&folder)?;
        place(&path, text.as_bytes(), 0o644)?;
        println!("Written: {}", path.display());
        user_units(&["daemon-reload"])?;
    }
    user_units(&["enable", LINK_UNIT])?;
    daemon_unit::set_up(program, &environment)?;
    let in_use = if changed {
        labs_of_clients(&crate::supervisor::registry::Registry::load()?)
    } else {
        Vec::new()
    };
    if in_use.is_empty() {
        let start = if changed { "restart" } else { "start" };
        user_units(&[start, LINK_UNIT])?;
        return Ok(());
    }
    // A restart makes a new mount, and a guest with a shared folder in the old one
    // gets errors until it is started again (W8).
    user_units(&["start", LINK_UNIT])?;
    println!(
        "The link daemon still runs as before, because labs of clients use it: {}. To restart it, \
         stop these labs first, and then: systemctl --user restart {LINK_UNIT}",
        in_use.join(", ")
    );
    Ok(())
}

/// Turn the units of this account to the program of the machine (V9). `is_stopped`
/// says that no older daemon runs. Answers with what is left to do.
pub(super) fn upgrade_units(environment: &str, is_stopped: bool) -> Vec<String> {
    if !has_systemd() {
        return Vec::new();
    }
    let mut left = Vec::new();
    for done in [
        upgrade_link_unit(&user_unit_folder(), is_stopped),
        upgrade_daemon_unit(environment, is_stopped),
    ] {
        match done {
            Ok(None) => {}
            Ok(Some(what)) => left.push(what),
            Err(error) => left.push(format!(
                "The unit of your account was not changed: {error:#}. Run this again after a new \
                 login"
            )),
        }
    }
    left
}

fn upgrade_daemon_unit(environment: &str, is_stopped: bool) -> Result<Option<String>> {
    let of_home = daemon_unit::environment_of_home()?;
    if of_home.is_none() && !daemon_unit::is_of_machine() {
        return Ok(None);
    }
    let environment = of_home.as_deref().unwrap_or(environment);
    if daemon_unit::put_in_place(daemon_unit::PROGRAM, environment)? && is_stopped {
        daemon_unit::start()?;
    }
    Ok(None)
}

fn upgrade_link_unit(folder: &Path, is_stopped: bool) -> Result<Option<String>> {
    let path = folder.join(LINK_UNIT);
    let Some(old) = read_if_there(&path)? else {
        return Ok(None);
    };
    let Some(new) = with_program_of_machine(&old)? else {
        return Ok(Some(format!(
            "{} is there and vmlab did not write it, so it stays as it is. It decides which \
             vmlab answers your clients",
            path.display()
        )));
    };
    if new == old {
        return Ok(None);
    }
    place(&path, new.as_bytes(), 0o644)?;
    println!("Written: {}", path.display());
    user_units(&["daemon-reload"])?;
    let in_use = labs_of_clients(&crate::supervisor::registry::Registry::load()?);
    if is_stopped && in_use.is_empty() {
        // Not when it is off: the account turned it off.
        user_units(&["try-restart", LINK_UNIT])?;
        return Ok(None);
    }
    Ok(Some(format!(
        "The link daemon of the older vmlab still runs. After the labs are stopped, restart it: \
         systemctl --user restart {LINK_UNIT}"
    )))
}

/// The unit of the link daemon with the program of the machine in it. The rest
/// stays. `None` when vmlab did not write it.
fn with_program_of_machine(unit: &str) -> Result<Option<String>> {
    if !unit.starts_with(MARK) {
        return Ok(None);
    }
    let start = format!(
        "ExecStart={} __linkd\n",
        quoted(daemon_unit::PROGRAM, true)?
    );
    let lines = unit.split_inclusive('\n');
    Ok(Some(
        lines
            .map(|line| match line.starts_with("ExecStart=") {
                true => start.as_str(),
                false => line,
            })
            .collect(),
    ))
}

/// The labs of clients that have a daemon on this server.
fn labs_of_clients(registry: &crate::supervisor::registry::Registry) -> Vec<String> {
    let labs = registry.labs().iter();
    labs.filter(|lab| crate::client_paths::Client::of(&lab.root).is_some())
        .map(|lab| lab.name.clone())
        .collect()
}

/// For `vmlab server pair`. A pairing works without the units, so a failure
/// here only says what is missing.
pub(super) fn start_for_user() {
    if let Err(error) = start_user_units() {
        eprintln!(
            "The daemon of your account could not be started, and clients cannot reach you \
             without it: {error:#}"
        );
        return;
    }
    if let Some(name) = own_account()
        && !lingers(&name)
    {
        eprintln!(
            "Your account does not start with this machine: clients reach you only while you are \
             logged in here. An administrator can change that: sudo loginctl enable-linger {name}"
        );
    }
}

fn own_account() -> Option<String> {
    Some(User::from_uid(Uid::effective()).ok()??.name)
}

fn uninstall_for_user(yes: bool) -> Result<()> {
    let folder = user_unit_folder();
    let mut files = daemon_unit::own_files(&folder)?;
    let has_daemon = files.contains(&folder.join(daemon_unit::UNIT));
    let has_link = own_unit(&folder.join(LINK_UNIT))?.is_some();
    if has_link {
        files.insert(0, folder.join(LINK_UNIT));
    }
    if files.is_empty() {
        println!(
            "Your account has no units of server mode. For the port service of this machine, run: \
             {}",
            as_root("uninstall")
        );
        return Ok(());
    }
    println!("`vmlab server uninstall` will stop these units of your account and delete them:");
    for file in &files {
        println!("  - {}", file.display());
    }
    println!("Labs and running machines stay. The clients stay in the list of the port service.");
    if !yes && !confirm("Go on?")? {
        bail!("Nothing was changed.");
    }
    for (unit, is_there) in [(LINK_UNIT, has_link), (daemon_unit::UNIT, has_daemon)] {
        if is_there {
            user_units(&["disable", "--now", unit])?;
        }
    }
    for file in &files {
        remove_file(file)?;
        // Left empty by a drop-in. Other folders have more in them.
        let _ = file.parent().map(std::fs::remove_dir);
    }
    user_units(&["daemon-reload"])?;
    if daemon_unit::is_of_machine() {
        println!("The unit of this machine still starts vmlabd for your account.");
    }
    println!("No client reaches your account any more. `vmlab server pair` turns it on again.");
    Ok(())
}

/// The server half of `vmlab server status`: one line for each part.
pub(super) async fn state() -> Vec<(&'static str, String)> {
    let has_unit = Path::new(PORT_UNIT_FILE).exists();
    let service = Caller::connect(Path::new(FOLDER), BUILD).await;
    if !has_unit && matches!(service, Err(vmlab_link::accounts::Unavailable::NotRunning)) {
        return vec![("Port service", "not installed".into())];
    }
    let mut lines = vec![(
        "Port service",
        match &service {
            Ok(_) => "runs".to_owned(),
            // The service itself has answered.
            Err(vmlab_link::accounts::Unavailable::Refused { text, .. }) => {
                format!("runs. {text}")
            }
            Err(error) => error.to_string(),
        },
    )];
    if let Ok((_, program)) = shipped()
        && let Ok(installed) = std::fs::read(PROGRAM)
        && installed != program
    {
        let update = as_root("install");
        lines.push((
            "Its program",
            format!("not the one of this vmlab. An administrator can replace it: {update}"),
        ));
    }
    if service.is_ok() && !is_root() {
        let daemon = match user_units(&["is-active", "--quiet", LINK_UNIT]) {
            Ok(_) => "runs".to_owned(),
            Err(_) if user_unit_folder().join(LINK_UNIT).exists() => {
                format!("does not run. Start it: systemctl --user start {LINK_UNIT}")
            }
            Err(_) => "not set up. `vmlab server pair` does it".to_owned(),
        };
        lines.push(("Your daemon", daemon));
        let start = own_account().is_some_and(|name| lingers(&name));
        let start = if start {
            "yes"
        } else {
            "no, only while you are logged in"
        };
        lines.push(("Starts with the machine", start.to_owned()));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    /// V9: the program changes, and what the account has in the unit stays.
    #[test]
    fn v9_the_link_unit_turns_to_the_program_of_the_machine() {
        let environment = "Environment=\"VMLAB_WORK_DIR=/big\"\nEnvironment=EDITOR=vi\n";
        let old = link_unit("/home/ann/.local/bin/vmlab", environment).unwrap();
        let new = link_unit(daemon_unit::PROGRAM, environment).unwrap();
        assert_eq!(with_program_of_machine(&old).unwrap(), Some(new.clone()));
        assert_eq!(with_program_of_machine(&new).unwrap(), Some(new));
        let other = "[Service]\nExecStart=/opt/vmlab __linkd\n";
        assert_eq!(with_program_of_machine(other).unwrap(), None);

        let folder = tempfile::tempdir().unwrap();
        assert_eq!(upgrade_link_unit(folder.path(), true).unwrap(), None);
        std::fs::write(folder.path().join(LINK_UNIT), other).unwrap();
        let said = upgrade_link_unit(folder.path(), true).unwrap().unwrap();
        assert!(said.contains("stays as it is"), "{said}");
        let now = std::fs::read_to_string(folder.path().join(LINK_UNIT)).unwrap();
        assert_eq!(now, other);
    }

    #[test]
    fn a_second_install_keeps_the_choices() {
        for choice in [
            (8655, None),
            (9000, Some("lab.example")),
            (9001, Some("[2001:db8::1]:9100")),
        ] {
            let choice = Choice {
                port: Some(choice.0),
                address: choice.1.map(str::to_owned),
            };
            let unit = port_unit(&choice).unwrap();
            assert_eq!(choice_in(&unit), choice, "{unit}");
        }
        assert_eq!(choice_in(MARK), Choice::default());
    }

    #[test]
    fn a_unit_is_only_replaced_when_vmlab_wrote_it() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.service");
        assert_eq!(own_unit(&path).unwrap(), None);
        std::fs::write(&path, "[Unit]\n").unwrap();
        assert!(own_unit(&path).is_err());
        let unit = port_unit(&Choice::default()).unwrap();
        place(&path, unit.as_bytes(), 0o644).unwrap();
        assert_eq!(own_unit(&path).unwrap(), Some(unit));
        assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o644);
    }

    #[test]
    fn a_program_goes_only_where_nobody_else_can_write() {
        let own = nix::unistd::geteuid().as_raw();
        let folder = tempfile::tempdir().unwrap();
        // The folder for temporary files is open to all.
        let place = folder.path().join("libexec");
        assert!(check_place(&place, own).is_err());
        assert!(place.is_dir());
        // The same for a copy that is there already, also when it is the same
        // program.
        let path = place.join("vmlab-port");
        assert!(!is_installed(&path, own, b"program").unwrap());
        super::place(&path, b"program", 0o755).unwrap();
        let error = is_installed(&path, own, b"program").unwrap_err();
        assert!(error.to_string().contains("others than root"), "{error}");
    }

    #[test]
    fn the_port_service_has_few_rights() {
        let unit = port_unit(&Choice::default()).unwrap();
        // What a program that broke the service must not get back (B2, H10).
        for line in [
            "User=vmlab-port",
            "NoNewPrivileges=yes",
            "CapabilityBoundingSet=",
            "ProtectSystem=strict",
            "ProtectHome=yes",
            "ProtectProc=invisible",
            "RestrictNamespaces=yes",
            "MemoryDenyWriteExecute=yes",
            // Without it the filter says nothing about the calls of 32-bit
            // programs.
            "SystemCallArchitectures=native",
            "SystemCallFilter=@system-service",
            // The key and the traffic of all users would be in it.
            "LimitCORE=0",
        ] {
            assert!(unit.lines().any(|found| found == line), "{line}: {unit}");
        }
    }

    #[test]
    fn root_reads_only_a_plain_file_of_the_service() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("clients.json");
        assert_eq!(read_of_service(&path, 4), None);
        std::fs::write(&path, "1234").unwrap();
        assert_eq!(read_of_service(&path, 4).as_deref(), Some(&b"1234"[..]));
        assert_eq!(read_of_service(&path, 3), None);
        let link = folder.path().join("link");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert_eq!(read_of_service(&link, 4), None);
        let pipe = folder.path().join("pipe");
        nix::unistd::mkfifo(&pipe, nix::sys::stat::Mode::S_IRUSR).unwrap();
        assert_eq!(read_of_service(&pipe, 4), None);
    }

    #[test]
    fn w8_a_lab_of_a_client_keeps_the_link_daemon() {
        let place = |root: &str| {
            let labs = serde_json::json!({ "labs": [{
                "name": "web", "root": root, "pid": 1, "state": "running"
            }]});
            labs_of_clients(&serde_json::from_value(labs).unwrap())
        };
        assert!(place("/home/ann/web").is_empty());
        let number = "0".repeat(32);
        assert_eq!(place(&format!("/s/clients/{number}/root/web")), ["web"]);
    }

    #[test]
    fn units_go_where_systemd_looks_for_them() {
        let pick = |looked: &str| {
            let folder =
                pick_unit_folder("/x/systemd/user".into(), "/h/systemd/user".into(), looked);
            folder.to_str().unwrap().to_owned()
        };
        assert_eq!(
            pick("/etc/systemd/user /x/systemd/user\n"),
            "/x/systemd/user"
        );
        assert_eq!(
            pick("/etc/systemd/user /h/systemd/user\n"),
            "/h/systemd/user"
        );
        assert_eq!(pick("/x/systemd/user.control"), "/h/systemd/user");
        assert_eq!(pick(""), "/h/systemd/user");
    }

    #[test]
    fn values_stay_whole_in_a_unit() {
        let variable = |name: &str| (name == "PATH").then(|| "/a b:/$c:/100%:/q\"\\".to_owned());
        let lines = environment_lines(variable).unwrap();
        let link = link_unit("/home/a b/$x/vmlab", &lines).unwrap();
        let daemon = daemon_unit::text_for_home("/home/a b/$x/vmlab", &lines).unwrap();
        for unit in [&link, &daemon] {
            assert!(
                unit.contains("ExecStart=\"/home/a b/$$x/vmlab\" "),
                "{unit}"
            );
            let line = r#"Environment="PATH=/a b:/$c:/100%%:/q\"\\""#;
            assert!(unit.lines().any(|found| found == line), "{unit}");
        }
        // The shell of a later `pair` changes nothing, another vmlab does.
        let other_path = link_unit("/home/a b/$x/vmlab", "").unwrap();
        assert!(link != other_path && !is_other_unit(&link, &other_path));
        let other_vmlab = link_unit("/b/vmlab", &lines).unwrap();
        assert!(is_other_unit(&link, &other_vmlab));
        assert!(link_unit("/a\nExecStartPre=/b", "").is_err());
        assert!(daemon_unit::text_for_home("/a\nExecStartPre=/b", "").is_err());
        // The rules of the port service would break this one (B3).
        assert!(!link.contains("NoNewPrivileges") && !link.contains("Protect"));
    }
}
