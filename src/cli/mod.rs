//! CLI surface (PRD §12). The same binary also hosts the supervisor and lab
//! daemons via hidden subcommands, re-exec'd from the CLI as needed.

mod accept;
pub mod account;
pub mod app;
mod broken_pipe;
pub mod console;
pub mod daemon;
mod daemon_unit;
pub mod debug;
pub mod dev;
mod display_install;
mod doctor;
pub mod lab;
mod lab_move;
pub mod machine;
pub mod port;
pub mod record;
mod remote;
pub mod server;
mod server_setup;
pub(crate) mod text;
pub mod tty_attach;
pub mod usb;
pub mod validate;
pub mod worktree;
mod wsl_warnings;

pub(crate) use remote::{LabOf, Place, bad_reference, place};
pub(crate) use server_setup::confirm;

use anyhow::Result;
use clap::{Parser, Subcommand, ValueEnum};
use serde_json::Value;
use std::process::ExitCode;

/// Print a daemon payload the way `--json` asks for: pretty, so a human
/// reading a piped file can still follow it.
pub(crate) fn print_json(payload: &Value) -> Result<()> {
    println!("{}", text::json(&serde_json::to_string_pretty(payload)?));
    Ok(())
}

/// Answer a verb the two ways every verb answers: the daemon's payload
/// verbatim under `--json`, or `render`'s reading of it.
///
/// The convention is `vmlab lab list --json`'s, applied uniformly rather than
/// decided per verb — `vmlab osinfo` prints JSON unconditionally and predates
/// it, which is its own compatibility question.
pub(crate) fn emit(
    json: bool,
    payload: &Value,
    render: impl FnOnce(&Value) -> String,
) -> Result<()> {
    if json {
        return print_json(payload);
    }
    print!("{}", text::report(&render(payload)));
    Ok(())
}

/// A boolean as a person reads it, for the reports that tabulate flags.
pub(crate) fn yes_no(flag: bool) -> &'static str {
    if flag { "yes" } else { "no" }
}

/// How `vmlab logs` renders its output.
#[derive(ValueEnum, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LogFormat {
    /// Human-readable, terminal-rendered (colorized on a TTY)
    #[default]
    Pretty,
    /// Raw JSON-lines, one event per line
    Jsonl,
}

#[derive(Parser)]
#[command(name = "vmlab", version, about = "Single-host VM lab orchestrator")]
pub struct Cli {
    /// Run this directory's lab as instance ID, named `<lab>-<ID>`, so two
    /// directories with the same lab file (two git worktrees) can run at
    /// once. Default: `$VMLAB_INSTANCE`, else the linked git worktree's
    /// name; an empty ID runs the lab under its declared name.
    #[arg(long, global = true, value_name = "ID")]
    instance: Option<String>,
    /// Unfinished: run the command on this server, by its name in `vmlab server
    /// list`. Default: `$VMLAB_SERVER`, else the choice of `vmlab server use`
    /// for this lab; an empty NAME runs it on this machine.
    #[arg(long = "server", id = "on_server", global = true, value_name = "NAME")]
    on_server: Option<String>,
    #[command(subcommand)]
    command: Command,
}

impl Cli {
    pub(crate) fn command(&self) -> &Command {
        &self.command
    }

    /// The value of `--server`.
    pub(crate) fn server(&self) -> Option<&str> {
        self.on_server.as_deref()
    }
}

#[derive(Subcommand)]
pub enum Command {
    /// Whole-VM debugger for x86 KVM machines on vmlab-hv.
    Debug(debug::DebugArgs),
    /// Create/start the lab (or a subset of VMs), run provision scripts
    Up {
        /// VMs to bring up (default: all)
        vms: Vec<String>,
        /// Return only once every machine brought up is ready (its agent
        /// answers), not only those a provision or a dependent waits on
        #[arg(long)]
        wait: bool,
        #[command(flatten)]
        record: record::RecordFlags,
    },
    /// Graceful stop; clones retained
    Down {
        /// VMs to stop (default: all)
        vms: Vec<String>,
        /// Hard kill instead of the graceful ladder
        #[arg(long)]
        force: bool,
    },
    /// Download missing registry templates/images without starting anything
    Pull {
        /// Machines to pull for (default: all)
        vms: Vec<String>,
    },
    /// Stop the lab and delete clones, lab-local state, dynamic net config
    ///
    /// A dev machine's guest working copy goes with its clone, so this refuses
    /// while a workspace holds guest work the host has not taken (§19.6).
    Destroy {
        /// Destroy even where a dev machine's workspace holds guest work the host has not taken
        #[arg(long)]
        discard_guest_changes: bool,
    },
    /// Machine and segment status: what each machine is doing, and its IP
    Status {
        /// Add the raw power state, readiness, and each machine's
        /// kind-specific detail (template/hardware, image/health/last exit)
        #[arg(short, long)]
        verbose: bool,
        /// Print the lab daemon's status projection as JSON
        #[arg(long)]
        json: bool,
    },
    /// Validate the lab file with no side effects
    Validate,
    /// Check host and local lab prerequisites and suggest fixes
    Doctor,
    /// Per-VM power control and interaction: start/stop, screenshot, input, OCR
    Vm {
        #[command(subcommand)]
        cmd: VmCmd,
    },
    /// Per-container lifecycle and interaction: start/stop, exec, logs, IP
    Container {
        #[command(subcommand)]
        cmd: ContainerCmd,
    },
    /// Ask a machine — VM or container — what it can do and how it is doing
    Machine {
        #[command(subcommand)]
        cmd: MachineCmd,
    },
    /// Read or write a guest's clipboard
    Clipboard {
        #[command(subcommand)]
        cmd: ClipboardCmd,
    },
    /// Pass host USB devices through to running VMs: list / attach / detach
    Usb {
        #[command(subcommand)]
        cmd: usb::UsbCmd,
    },
    /// Record a VM's console to video: start / stop / status
    Record {
        #[command(subcommand)]
        cmd: record::RecordCmd,
    },
    /// Print the DNS zones this lab's segments serve
    Dns {
        /// Emit the raw JSON instead of a table
        #[arg(long)]
        json: bool,
    },
    /// Manage running labs host-wide: list / info / stop / restart / destroy
    Lab {
        #[command(subcommand)]
        cmd: lab::LabCmd,
    },
    /// Take, restore, list, and delete VM/lab snapshots
    Snapshot {
        #[command(subcommand)]
        cmd: SnapshotCmd,
    },
    /// Freeze, thaw, export, import or inspect a worktree base (PRD §21)
    Worktree {
        #[command(subcommand)]
        cmd: worktree::WorktreeCmd,
    },
    /// Run config-weave playbooks against lab machines
    Playbook {
        #[command(subcommand)]
        cmd: PlaybookCmd,
    },
    /// Manage the template store and OCI distribution
    Template {
        #[command(subcommand)]
        cmd: crate::template::cli::TemplateCmd,
    },
    /// Attach a console viewer to a VM
    Console {
        vm: String,
        /// Forward the VNC display over TCP instead of launching a viewer
        #[arg(long)]
        tcp: bool,
        /// Share text while focused. The default direction sends current host text on focus.
        #[arg(long, conflicts_with = "tcp", num_args = 0..=1, require_equals = true,
              default_missing_value = "both", value_parser = ["both", "host-to-guest", "guest-to-host"])]
        clipboard: Option<String>,
    },
    /// Run a Jarrah script against the current lab
    Script {
        /// Script path, relative to the lab root
        script: String,
        #[command(flatten)]
        record: record::RecordFlags,
    },
    /// Write the Jarrah interface file for lab scripts
    Jrhi {
        /// Output path
        #[arg(default_value = "vmlab.jrhi")]
        out: std::path::PathBuf,
    },
    #[command(hide = true)]
    Wscripti {
        /// Output path
        #[arg(default_value = "vmlab.wscripti")]
        out: std::path::PathBuf,
    },
    /// Run a command in the guest via the agent
    ///
    /// On a machine that declares a `login {}` this stops being SYSTEM/root:
    /// it runs as that login, so writing into `C:\Windows\System32` starts
    /// failing where it used to work. `--user SYSTEM` (or `root`) is the old
    /// behaviour, spelled out (PRD §19.2).
    Exec {
        vm: String,
        /// Seconds to wait for the command to finish
        #[arg(long, value_name = "SECS", default_value_t = 120)]
        timeout: u64,
        #[command(flatten)]
        run_as: As,
        /// Command and arguments (after --)
        #[arg(last = true)]
        cmd: Vec<String>,
    },
    /// Attach an interactive shell inside a VM (the machine's default login,
    /// else SYSTEM/root — over virtio-serial, so it works with no guest
    /// network; Ctrl-] detaches)
    Shell {
        vm: String,
        #[command(flatten)]
        run_as: As,
    },
    /// Shared apps: a guest program's windows on this desktop (PRD §20)
    App {
        #[command(subcommand)]
        cmd: AppCmd,
    },
    /// Dev machines: the workspace syncer and its halts (PRD §19.6, §19.7)
    Dev {
        #[command(subcommand)]
        cmd: DevCmd,
    },
    /// Copy files between host and guest (either side may be <vm>:<path>;
    /// parent directories are created)
    ///
    /// Still the agent identity (SYSTEM/root) even on a machine that
    /// declares a `login {}`, unlike `exec` and `shell`: transfers move onto
    /// the agent's file vocabulary before they can carry a login (PRD
    /// §19.5). Until then a pushed file is owned by SYSTEM/root, not by the
    /// machine's login.
    Cp {
        /// Source: a host path, or <vm>:<path> to pull from the guest
        src: String,
        /// Destination: <vm>:<path> to push, or a host path when pulling
        dest: String,
    },
    /// Follow a file inside a guest (tail -F over the agent channel)
    Tail {
        vm: String,
        /// Guest file path
        path: String,
    },
    /// Follow the Windows event log of a guest
    Eventlog {
        vm: String,
        /// XPath filter (default: everything on the System channel)
        #[arg(long)]
        filter: Option<String>,
    },
    /// Print guest OS information, as reported by the guest agent, as JSON
    Osinfo { vm: String },
    /// Print the host port a running machine's forward to a guest port is
    /// bound on, and nothing else
    ///
    /// The bound port is what scripts need under a frozen family, where a
    /// worktree lab's fixed ports are shifted, and for an automatic port
    /// (PRD §21.7). `both` forwards match either protocol.
    Port {
        /// The machine, as `[lab/]machine`
        machine: String,
        /// `<guest-port>[/tcp|/udp]`; the suffix picks between a tcp and a
        /// udp forward bound on different host ports
        #[arg(value_name = "GUEST-PORT")]
        guest_port: String,
        /// Print the forward's status entry as JSON
        #[arg(long)]
        json: bool,
    },
    /// Tail or dump JSON-line logs for the lab or one VM
    Logs {
        /// [lab/][vm] (default: the cwd's lab)
        target: Option<String>,
        /// Keep following
        #[arg(short, long)]
        follow: bool,
        /// Lines of history to show
        #[arg(short = 'n', long, default_value_t = 100)]
        lines: usize,
        /// Output format
        #[arg(short = 'o', long = "output", value_enum, default_value_t = LogFormat::Pretty)]
        output: LogFormat,
    },
    /// Show which network fast-path tier is active (and why others are not)
    Fastpath,
    /// Your account on this machine
    Account {
        #[command(subcommand)]
        cmd: account::AccountCmd,
    },
    /// Unfinished, do not use yet: labs on a server (PRD §23)
    Server {
        #[command(subcommand)]
        cmd: server::ServerCmd,
    },
    /// Supervisor control (normally automatic)
    #[command(hide = true)]
    Daemon {
        #[command(subcommand)]
        cmd: daemon::DaemonCmd,
    },
    /// Internal: hold a backgrounded console's VNC bridge + viewer
    #[command(name = "__vncbridge", hide = true)]
    Vncbridge {
        #[arg(long)]
        lab: String,
        #[arg(long)]
        vm: String,
        /// The native viewer and no bridge, for a machine on a server
        #[arg(long, requires = "server")]
        native: bool,
        /// Share text in this direction, as in `console --clipboard`
        #[arg(long, requires = "native")]
        clipboard: Option<String>,
    },
    /// Internal: hold a detached `app run` session
    #[command(name = "__appsession", hide = true)]
    Appsession(app::HelperArgs),
    /// Internal: run the supervisor daemon in the foreground
    #[command(name = "__supervisord", hide = true)]
    Supervisord {
        /// The systemd unit of the account starts it, and not a command
        #[arg(long)]
        by_unit: bool,
        /// Keep the sockets below /tmp, where the starter waits
        #[arg(long)]
        below_tmp: bool,
    },
    /// Internal: run a lab daemon in the foreground
    #[command(name = "__labd", hide = true)]
    Labd {
        /// Lab name
        #[arg(long)]
        lab: String,
        /// Directory containing vmlab.wcl
        #[arg(long)]
        root: std::path::PathBuf,
    },
    /// Internal: run the link daemon of server mode in the foreground
    #[command(name = "__linkd", hide = true)]
    Linkd,
    /// Internal: a command of a client of server mode, which the link daemon
    /// hands over on the standard input
    #[command(name = "__command", hide = true)]
    HandedOver,
    /// Internal: retry completed recordings for one client of the link daemon.
    #[command(name = "__deliver", hide = true)]
    Deliver { client: std::path::PathBuf },
    /// Internal: keep WSL running as long as the supervisor at this socket wants
    #[command(name = "__wsl-hold", hide = true)]
    WslHold {
        /// Its path in hexadecimal digits
        socket: String,
    },
    /// Internal: run the client program of server mode in the foreground
    #[command(name = "__clientd", hide = true)]
    Clientd {
        /// The environment, when the way it is started does not keep it
        #[arg(long)]
        environment: Option<String>,
    },
}

/// The dev-machine verbs (PRD §19.7).
#[derive(Subcommand)]
pub enum DevCmd {
    /// The workspace syncer: what it is doing, and what to do about a halt
    /// (PRD §19.6)
    Sync {
        #[command(subcommand)]
        cmd: DevSyncCmd,
    },
}

/// `vmlab dev sync` (PRD §19.6) — reading a workspace syncer, and resolving a
/// halt.
///
/// **Resolution is host-side, necessarily.** ADR-0013's invariant is that the
/// host opens channels and the guest answers, so there is no guest→host control
/// path at all: a `vmlab` inside the dev machine could not call back even if one
/// were shipped. That is why these are typed in the lab directory rather than
/// in a shell on the dev machine.
#[derive(Subcommand)]
pub enum DevSyncCmd {
    /// What the syncer last decided: halted paths, warnings, and what it
    /// skipped by name
    Status {
        /// Which dev machine (default: $VMLAB_DEV_MACHINE, then the lab's
        /// default `@dev` machine)
        machine: Option<String>,
    },
    /// Run a sync pass now and wait for it, rather than for the next edit
    Flush { machine: Option<String> },
    /// Show the guest's copy of a path beside the host's
    ///
    /// The host copy is a directory on this workstation; only the guest's is
    /// behind the seam, which is what this brings across. With no path it
    /// takes every halted one.
    Diff {
        /// Workspace-relative paths (default: every halted path)
        paths: Vec<String>,
        #[arg(long)]
        machine: Option<String>,
    },
    /// Pick which side wins at a halted path, and carry it out
    ///
    /// The copy that loses is overwritten and is not recoverable from vmlab.
    /// Making both sides identical by hand is a third route needing no verb:
    /// the next pass adopts them as agreed.
    Resolve {
        /// Workspace-relative paths (omit with `--all`)
        paths: Vec<String>,
        /// The canonical host copy wins: carry it into the guest
        #[arg(long, conflicts_with = "guest")]
        host: bool,
        /// The guest's working copy wins: carry it onto the canonical copy
        #[arg(long)]
        guest: bool,
        /// Confirm the whole halt, including paths omitted from the preview (type yes on stdin)
        #[arg(long, conflicts_with = "paths")]
        all: bool,
        #[arg(long)]
        machine: Option<String>,
    },
}

/// Shared apps (PRD §20).
#[derive(Subcommand)]
pub enum AppCmd {
    /// Run a guest program and show its windows on this desktop
    ///
    /// The protocol follows the guest and this session: waypipe for a Linux
    /// guest on Wayland (X11 through Xwayland when either side lacks
    /// waypipe), X11 on an X11 desktop, and for a Windows guest the console
    /// path: its windows captured in the console session and shown by
    /// `vmlab-hv-viewer`, which needs the window device. Exits with the
    /// program's code. Ctrl-C ends the session and the program with it.
    Run(app::RunArgs),
}

fn balloon_mib(size: &str) -> Result<u64, String> {
    let (number, scale) = match size.strip_suffix("GiB") {
        Some(n) => (n, 1024),
        None => (size.strip_suffix("MiB").unwrap_or(size), 1),
    };
    number
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(scale))
        .filter(|&n| n > 0 && n <= u64::MAX >> 20)
        .ok_or_else(|| "expected positive RAM to keep, e.g. 768MiB or 2GiB".into())
}

/// Per-VM power control and interaction (PRD §12, §10.3).
#[derive(Subcommand)]
pub enum VmCmd {
    /// Ask a running VM to keep SIZE of RAM (MiB by default, or e.g. 2GiB)
    Balloon {
        vm: String,
        #[arg(value_parser = balloon_mib)]
        size: u64,
    },
    /// Start one VM
    Start {
        vm: String,
        #[command(flatten)]
        record: record::RecordFlags,
    },
    /// Print a VM's IP address (defaults to the first NIC with a lease)
    Ip {
        vm: String,
        /// Report this NIC's address instead of the first one.
        #[arg(long)]
        nic: Option<usize>,
    },
    /// Stop one VM (graceful ladder; --force to kill)
    Stop {
        vm: String,
        #[arg(long)]
        force: bool,
    },
    /// Restart one VM
    Restart {
        vm: String,
        #[command(flatten)]
        record: record::RecordFlags,
    },
    /// Destroy one VM: stop it and delete its clone (config retained)
    ///
    /// A dev machine's guest working copy goes with its clone, so this refuses
    /// while its workspace holds guest work the host has not taken (§19.6).
    Destroy {
        vm: String,
        /// Destroy even where a dev machine's workspace holds guest work the host has not taken
        #[arg(long)]
        discard_guest_changes: bool,
    },
    /// Capture a running VM's screen to a PNG file
    Screenshot {
        vm: String,
        /// Output PNG path
        path: String,
    },
    /// Send a key chord (e.g. ctrl-alt-delete)
    Sendkeys { vm: String, chord: String },
    /// Move the mouse pointer to absolute screen coordinates
    MouseMove { vm: String, x: i64, y: i64 },
    /// Click a mouse button, optionally first moving to x,y
    Click {
        vm: String,
        /// Move here before clicking (omit to click at the current position)
        x: Option<i64>,
        y: Option<i64>,
        /// Button to click
        #[arg(long, default_value = "left", value_parser = ["left", "right", "middle"])]
        button: String,
    },
    /// Press, drag from x1,y1 to x2,y2, and release the left button
    Drag {
        vm: String,
        x1: i64,
        y1: i64,
        x2: i64,
        y2: i64,
    },
    /// OCR the screen (optionally a region)
    Ocr {
        vm: String,
        /// Restrict to a region: x y w h
        #[arg(long, num_args = 4, value_names = ["X", "Y", "W", "H"])]
        region: Option<Vec<i64>>,
        /// Upscale the frame this many times before reading it, 1 to 4
        /// (default 3; 1 reads it at its own size)
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=4))]
        scale: Option<u32>,
        /// Page segmentation: block (one block of text: consoles, dialogs),
        /// sparse (scattered text: desktops, lock screens), line (one line),
        /// auto (tesseract's page analysis) [default: block]
        #[arg(long, value_parser = ["block", "sparse", "line", "auto"])]
        layout: Option<String>,
    },
    /// Search the screen for a template image
    FindImage {
        vm: String,
        /// Template image path (PNG/PPM)
        image: String,
        /// Match threshold 0.0–1.0
        #[arg(long, default_value_t = 0.9)]
        threshold: f64,
        /// Restrict the search to a region: x y w h
        #[arg(long, num_args = 4, value_names = ["X", "Y", "W", "H"])]
        region: Option<Vec<i64>>,
    },
}

/// Per-container lifecycle and interaction (PRD §16).
#[derive(Subcommand)]
pub enum ContainerCmd {
    /// Start one container
    Start { container: String },
    /// Stop one container (graceful ladder; --force to kill)
    Stop {
        container: String,
        #[arg(long)]
        force: bool,
    },
    /// Restart one container
    Restart { container: String },
    /// Destroy one container: stop it and delete its scratch state (config retained)
    ///
    /// A dev machine's guest working copy goes with it, so this refuses while
    /// its workspace holds guest work the host has not taken (§19.6).
    Destroy {
        container: String,
        /// Destroy even where a dev machine's workspace holds guest work the host has not taken
        #[arg(long)]
        discard_guest_changes: bool,
    },
    /// Run a command inside the container via the agent
    Exec {
        container: String,
        /// Seconds to wait for the command to finish
        #[arg(long, value_name = "SECS", default_value_t = 120)]
        timeout: u64,
        #[command(flatten)]
        run_as: As,
        /// Command and arguments (after --)
        #[arg(last = true)]
        cmd: Vec<String>,
    },
    /// Tail or dump a container's console log (kernel + stdout/stderr)
    Logs {
        container: String,
        /// Keep following
        #[arg(short, long)]
        follow: bool,
        /// Lines of history to show
        #[arg(short = 'n', long, default_value_t = 100)]
        lines: usize,
    },
    /// Print a container's IP address
    Ip { container: String },
    /// Attach an interactive shell inside the container (Ctrl-] to detach)
    Shell {
        container: String,
        #[command(flatten)]
        run_as: As,
    },
}

/// Kind-neutral machine queries: a VM and a container answer both (PRD §18).
#[derive(Subcommand)]
pub enum MachineCmd {
    /// Install the bundled Windows display drivers on a VM with gpu.virtual_display enabled
    InstallDisplay {
        machine: String,
        /// Signed package directory; defaults to the installed guest bundle
        #[arg(long)]
        package: Option<std::path::PathBuf>,
    },
    /// Install the Red Hat IVSHMEM driver alone on a Windows 11 or Server
    /// 2022 VM with Secure Boot off, for the window device of shared apps
    /// in the console session; a second run changes nothing
    InstallWindowDriver {
        machine: String,
        /// Signed display package directory whose `ivshmem/` holds the
        /// driver; defaults to the installed guest bundle
        #[arg(long)]
        package: Option<std::path::PathBuf>,
    },
    /// What a machine can do beyond the universal commands, probed live: a
    /// display, a console log, in-place reboot, a healthcheck, and whichever
    /// features its agent negotiated
    Capabilities {
        machine: String,
        /// Emit the raw JSON instead of a report
        #[arg(long)]
        json: bool,
    },
    /// Latest guest metrics: CPU, memory and mounted filesystems, plus the
    /// emulator's own CPU use on the host.
    ///
    /// `cpu` is the guest's figure over its last two seconds, a share of all
    /// its CPUs; `host cpu` is the QEMU process over one second, a share of
    /// one host core, so it reads above 100% for a busy multi-vCPU machine.
    /// Reading is not free of side effects: it subscribes the daemon's
    /// sampler, so a machine nothing had asked about starts being sampled.
    Stats {
        machine: String,
        /// Emit the raw JSON instead of a report
        #[arg(long)]
        json: bool,
    },
    /// Push the agent this vmlab ships into a running machine, and mark that
    /// machine diverged.
    ///
    /// A tool, not a policy: the agent normally enters a machine once, when
    /// its template is built, and this changes the running machine in place so
    /// the sealed `agent_version` no longer describes it. Nothing does this by
    /// itself. Rebuilding the template is the other remedy, and the one that
    /// keeps *same template → same machine* true.
    RepairAgent {
        machine: String,
        /// Emit the raw JSON instead of a report
        #[arg(long)]
        json: bool,
    },
}

/// Guest clipboard access over the agent channel (no guest network involved).
#[derive(Subcommand)]
pub enum ClipboardCmd {
    /// Write the guest clipboard to stdout, with no trailing newline added
    Get {
        machine: String,
        /// Emit the raw JSON string instead of the bare text
        #[arg(long)]
        json: bool,
    },
    /// Set the guest clipboard from TEXT, or from stdin when TEXT is omitted.
    ///
    /// Stdin is passed through verbatim, trailing newline included, so
    /// `vmlab clipboard get a | vmlab clipboard set b` round-trips exactly.
    Set {
        machine: String,
        /// The text to copy (omit to read stdin)
        text: Option<String>,
        /// Emit the raw JSON reply instead of a confirmation
        #[arg(long)]
        json: bool,
    },
}

/// Snapshot management (PRD §7.3; containers snapshot identically, §18).
///
/// The one sentence §19.6 wants every snapshot surface to say —
/// [`NOT_A_BACKUP`](crate::labd::workspace::bracket::NOT_A_BACKUP) — reaches
/// both verbs through `after_help` rather than being paraphrased into a doc
/// comment, so what the CLI says and what the daemon's own refusals say cannot
/// drift.
#[derive(Subcommand)]
pub enum SnapshotCmd {
    /// Take a snapshot of one VM/container, or lab-wide with no --vm
    ///
    /// A dev machine's workspace is flushed first and the capture refuses if
    /// the guest holds work the host has never seen (§19.6).
    #[command(after_help = crate::labd::workspace::bracket::NOT_A_BACKUP)]
    Create {
        /// Snapshot name
        name: String,
        /// Machine ([lab/]name); omitted = every VM and container in the lab
        #[arg(long)]
        vm: Option<String>,
    },
    /// Restore a snapshot (resumes running iff it was taken online)
    ///
    /// A dev machine's workspace is discarded guest-side and re-converged from
    /// the host afterwards (§19.6).
    #[command(after_help = crate::labd::workspace::bracket::NOT_A_BACKUP)]
    Restore {
        /// Snapshot name
        name: String,
        /// Machine ([lab/]name); omitted = every VM and container in the lab
        #[arg(long)]
        vm: Option<String>,
        /// Restore without flushing the workspace, discarding unsynced guest changes
        #[arg(long)]
        discard_guest_changes: bool,
    },
    /// List a VM's/container's snapshots
    ///
    /// In a frozen main lab, snapshots taken before the freeze are listed as
    /// locked: they live in a frozen file, and restore and delete refuse
    /// them until `vmlab worktree thaw` (§21.3).
    List { vm: String },
    /// Delete a VM/container snapshot
    Delete { vm: String, name: String },
}

/// config-weave playbook runs (declared with `playbook {}` lab blocks).
/// Exit codes mirror config-weave: 0 ok, 1 step error, 2 validation,
/// 3 reboot still required after bounded retries.
#[derive(Subcommand)]
pub enum PlaybookCmd {
    /// List the lab's playbook blocks and any in-flight runs
    List,
    /// Report drift without changing the guest (re-pushes the playbook first)
    Check {
        /// Machine ([lab/]name)
        machine: String,
        /// Playbook folder path, when several target this machine
        #[arg(long)]
        playbook: Option<String>,
        /// Play name, when several target this machine
        #[arg(long)]
        play: Option<String>,
    },
    /// Push the playbook and converge the guest (auto-reboots on demand)
    Apply {
        /// Machine ([lab/]name)
        machine: String,
        /// Playbook folder path, when several target this machine
        #[arg(long)]
        playbook: Option<String>,
        /// Play name, when several target this machine
        #[arg(long)]
        play: Option<String>,
    },
}

/// Who a person-invoked verb runs as, as the command line spells it — the
/// top rung of PRD §19.2's precedence ladder.
///
/// One value rather than two loose `Option<String>`s because the pair is
/// meaningless split: a password without a user selects nothing, which is
/// why clap requires the one with the other. Every verb that attaches
/// flattens the same pair in, so the two flags read identically wherever
/// they appear.
#[derive(clap::Args, Clone, Debug, Default, PartialEq, Eq)]
pub struct As {
    /// Run as this login: the label a `login {}` block declares, or the
    /// account name as an alias. Defaults to the machine's default login;
    /// `SYSTEM` (Windows) or `root` (Linux) is the agent identity (PRD
    /// §19.2)
    #[arg(long, value_name = "LOGIN")]
    pub user: Option<String>,
    /// Password for an account the lab file does not declare, or one whose
    /// declared password has been rotated
    #[arg(long, value_name = "PASSWORD", requires = "user")]
    pub password: Option<String>,
}

pub fn run() -> ExitCode {
    // The programs of vmlab itself come through Windows too, which can give them the
    // variable of the command that was started first. No folder is meant for them.
    let first = std::env::args_os().nth(1).unwrap_or_default();
    let is_own = first.to_string_lossy().starts_with("__");
    if let Some(handed) = std::env::var_os(crate::wsl::words::VARIABLE)
        && !is_own
    {
        return crate::wsl::words::run(handed);
    }
    run_parsed(Cli::parse())
}

/// Execute a parsed command with the CLI's diagnostics and exit mapping.
pub(crate) fn run_parsed(cli: Cli) -> ExitCode {
    if let Some(instance) = cli.instance.clone() {
        crate::instance::set_flag(instance);
    }
    if matches!(cli.command, Command::HandedOver) {
        broken_pipe::install();
        return match crate::remote_command::take_over() {
            // This is the server already, so nobody looks for another one.
            Ok(cli) => {
                if let Some(instance) = cli.instance.clone() {
                    crate::instance::set_flag(instance);
                }
                run_here(cli, true)
            }
            Err(err) => {
                eprintln!("{}", text::report(&format!("{err:?}")));
                ExitCode::FAILURE
            }
        };
    }
    // The daemons the binary hosts keep std's panic: a daemon whose stdout
    // has gone must not die of it.
    let person_facing = !matches!(
        cli.command,
        Command::Supervisord { .. }
            | Command::Labd { .. }
            | Command::Linkd
            | Command::Deliver { .. }
            | Command::Clientd { .. }
            | Command::WslHold { .. }
            | Command::Vncbridge { .. }
            | Command::Appsession(_)
    );
    if person_facing {
        broken_pipe::install();
    }
    if person_facing {
        match remote::run(&cli) {
            Ok(None) => {}
            Ok(Some(code)) => return code,
            Err(err) if broken_pipe::is_closed_stdout(&err) => broken_pipe::exit_as_sigpipe(),
            Err(err) => {
                eprintln!("{}", text::report(&format!("{err:?}")));
                return ExitCode::FAILURE;
            }
        }
    }
    run_here(cli, person_facing)
}

/// Runs the command on this machine.
fn run_here(cli: Cli, person_facing: bool) -> ExitCode {
    let server = cli.on_server;
    let result = match cli.command {
        Command::Up { vms, wait, record } => {
            record.requests().and_then(|r| lab::cmd_up(vms, wait, r))
        }
        Command::Pull { vms } => lab::cmd_pull(vms),
        Command::Down { vms, force } => lab::cmd_down(vms, force),
        Command::Destroy {
            discard_guest_changes,
        } => lab::cmd_destroy(discard_guest_changes),
        Command::Status { verbose, json } => lab::cmd_status(verbose, json),
        Command::Validate => validate::cmd_validate().map(|_| ()),
        Command::Doctor => return doctor::run(),
        Command::Vm { cmd } => match cmd {
            VmCmd::Start { vm, record } => record
                .requests()
                .and_then(|r| lab::cmd_machine_power(&vm, lab::PowerOp::Start, false, r)),
            VmCmd::Balloon { vm, size } => lab::cmd_vm_balloon(&vm, size),
            VmCmd::Ip { vm, nic } => lab::cmd_machine_ip(&vm, nic),
            VmCmd::Stop { vm, force } => {
                lab::cmd_machine_power(&vm, lab::PowerOp::Stop, force, Vec::new())
            }
            VmCmd::Restart { vm, record } => record
                .requests()
                .and_then(|r| lab::cmd_machine_power(&vm, lab::PowerOp::Restart, false, r)),
            VmCmd::Destroy {
                vm,
                discard_guest_changes,
            } => lab::cmd_machine_destroy(&vm, "vm", discard_guest_changes),
            VmCmd::Screenshot { vm, path } => lab::cmd_vm_screenshot(&vm, &path),
            VmCmd::Sendkeys { vm, chord } => lab::cmd_vm_sendkeys(&vm, &chord),
            VmCmd::MouseMove { vm, x, y } => lab::cmd_vm_mouse_move(&vm, x, y),
            VmCmd::Click { vm, x, y, button } => lab::cmd_vm_click(&vm, x, y, &button),
            VmCmd::Drag { vm, x1, y1, x2, y2 } => lab::cmd_vm_drag(&vm, x1, y1, x2, y2),
            VmCmd::Ocr {
                vm,
                region,
                scale,
                layout,
            } => lab::cmd_vm_ocr(&vm, region, scale, layout.as_deref()),
            VmCmd::FindImage {
                vm,
                image,
                threshold,
                region,
            } => lab::cmd_vm_find_image(&vm, &image, threshold, region),
        },
        Command::Container { cmd } => match cmd {
            ContainerCmd::Start { container } => {
                lab::cmd_machine_power(&container, lab::PowerOp::Start, false, Vec::new())
            }
            ContainerCmd::Stop { container, force } => {
                lab::cmd_machine_power(&container, lab::PowerOp::Stop, force, Vec::new())
            }
            ContainerCmd::Restart { container } => {
                lab::cmd_machine_power(&container, lab::PowerOp::Restart, false, Vec::new())
            }
            ContainerCmd::Destroy {
                container,
                discard_guest_changes,
            } => lab::cmd_machine_destroy(&container, "container", discard_guest_changes),
            ContainerCmd::Exec {
                container,
                timeout,
                run_as,
                cmd,
            } => lab::cmd_container_exec(&container, timeout, cmd, run_as),
            ContainerCmd::Logs {
                container,
                follow,
                lines,
            } => lab::cmd_container_logs(&container, follow, lines),
            ContainerCmd::Ip { container } => lab::cmd_machine_ip(&container, None),
            ContainerCmd::Shell { container, run_as } => {
                lab::cmd_container_shell(&container, run_as)
            }
        },
        Command::Machine { cmd } => match cmd {
            MachineCmd::InstallDisplay { machine, package } => {
                display_install::install(&machine, package.as_deref())
            }
            MachineCmd::InstallWindowDriver { machine, package } => {
                display_install::install_window_driver(&machine, package.as_deref())
            }
            MachineCmd::Capabilities { machine, json } => machine::cmd_capabilities(&machine, json),
            MachineCmd::Stats { machine, json } => machine::cmd_stats(&machine, json),
            MachineCmd::RepairAgent { machine, json } => machine::cmd_repair_agent(&machine, json),
        },
        Command::Clipboard { cmd } => match cmd {
            ClipboardCmd::Get { machine, json } => machine::cmd_clipboard_get(&machine, json),
            ClipboardCmd::Set {
                machine,
                text,
                json,
            } => machine::cmd_clipboard_set(&machine, text, json),
        },
        Command::Debug(args) => debug::run(args),
        Command::Usb { cmd } => usb::cmd_usb(cmd),
        Command::Record { cmd } => record::cmd_record(cmd),
        Command::Dns { json } => lab::cmd_dns(json),
        Command::Lab { cmd } => lab::cmd_lab(cmd),
        Command::Snapshot { cmd } => match cmd {
            SnapshotCmd::Create { name, vm } => lab::cmd_snapshot(vm, name),
            SnapshotCmd::Restore {
                name,
                vm,
                discard_guest_changes,
            } => lab::cmd_restore(vm, name, discard_guest_changes),
            SnapshotCmd::List { vm } => lab::cmd_snapshots(&vm),
            SnapshotCmd::Delete { vm, name } => lab::cmd_snapshot_delete(&vm, name),
        },
        Command::Worktree { cmd } => worktree::cmd_worktree(cmd),
        Command::Playbook { cmd } => match cmd {
            PlaybookCmd::List => lab::cmd_playbook_list(),
            PlaybookCmd::Check {
                machine,
                playbook,
                play,
            } => lab::cmd_playbook_run(&machine, playbook, play, false),
            PlaybookCmd::Apply {
                machine,
                playbook,
                play,
            } => lab::cmd_playbook_run(&machine, playbook, play, true),
        },
        Command::Template { cmd } => crate::template::cli::cmd_template(cmd),
        Command::Console { vm, tcp, clipboard } => console::cmd_console(&vm, tcp, clipboard),
        Command::Vncbridge {
            lab,
            vm,
            native,
            clipboard,
        } => match (native, server) {
            (true, Some(server)) => console::run_native(&server, &lab, &vm, clipboard),
            (_, server) => console::run_bridge(server, lab, vm),
        },
        Command::Script { script, record } => {
            record.requests().and_then(|r| lab::cmd_run(&script, r))
        }
        Command::Jrhi { out } | Command::Wscripti { out } => {
            crate::scripting::write_interface(&out)
                .map_err(anyhow::Error::from)
                .map(|()| println!("wrote {}", out.display()))
        }
        Command::Exec {
            vm,
            timeout,
            run_as,
            cmd,
        } => lab::cmd_exec(&vm, timeout, cmd, run_as),
        Command::Shell { vm, run_as } => lab::cmd_shell(&vm, run_as),
        Command::App { cmd } => match cmd {
            AppCmd::Run(args) => app::cmd_app_run(args),
        },
        Command::Appsession(args) => app::cmd_app_session(args),
        Command::Dev { cmd } => match cmd {
            DevCmd::Sync { cmd } => match cmd {
                DevSyncCmd::Status { machine } => dev::cmd_dev_sync_status(machine),
                DevSyncCmd::Flush { machine } => dev::cmd_dev_sync_flush(machine),
                DevSyncCmd::Diff { paths, machine } => dev::cmd_dev_sync_diff(machine, paths),
                DevSyncCmd::Resolve {
                    paths,
                    host,
                    guest,
                    all,
                    machine,
                } => dev::cmd_dev_sync_resolve(machine, paths, host, guest, all),
            },
        },
        Command::Cp { src, dest } => lab::cmd_cp(&src, &dest),
        Command::Tail { vm, path } => lab::cmd_tail(&vm, &path),
        Command::Eventlog { vm, filter } => lab::cmd_eventlog(&vm, filter.as_deref()),
        Command::Osinfo { vm } => lab::cmd_osinfo(&vm),
        Command::Port {
            machine,
            guest_port,
            json,
        } => port::cmd_port(&machine, &guest_port, json),
        Command::Logs {
            target,
            follow,
            lines,
            output,
        } => lab::cmd_logs(target, follow, lines, output),
        Command::Fastpath => daemon::cmd_fastpath(),
        Command::Account { cmd } => account::cmd_account(cmd),
        Command::Server { cmd } => server::cmd_server(cmd),
        Command::Daemon { cmd } => daemon::cmd_daemon(cmd),
        Command::Supervisord { by_unit, below_tmp } => {
            if below_tmp {
                crate::paths::stay_below_tmp();
            }
            init_daemon_tracing();
            crate::supervisor::run(match by_unit {
                true => crate::supervisor::StartedBy::Unit,
                false => crate::supervisor::StartedBy::Command,
            })
        }
        Command::Labd { lab, root } => {
            init_daemon_tracing();
            crate::labd::run(lab, root)
        }
        Command::Linkd => {
            init_daemon_tracing();
            crate::linkd::run()
        }
        // `run_parsed` has put the command itself in its place.
        Command::HandedOver => Err(anyhow::anyhow!("a command cannot hand itself over")),
        Command::Deliver { client } => {
            let client = crate::client_paths::Client::new(client);
            crate::record::delivery::retry(&client).and_then(|waiting| {
                println!("{}", serde_json::to_string(&waiting)?);
                Ok(())
            })
        }
        Command::WslHold { socket } => crate::wsl::hold::run(&socket),
        Command::Clientd { environment } => {
            init_daemon_tracing();
            crate::clientd::run(environment)
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) if person_facing && broken_pipe::is_closed_stdout(&err) => {
            broken_pipe::exit_as_sigpipe()
        }
        Err(err) => {
            // A config file's issues render as a rich miette report — the
            // offending text underlined in its source — whichever of the four
            // files they came from (ADR-0006). Lab files arrive already
            // rendered; the other three carry their spans in an `IssueError`.
            // Everything else renders as a plain error chain.
            match err.downcast_ref::<crate::config::block::IssueError>() {
                Some(issues) => eprintln!("{:?}", miette::Report::new(issues.diagnostic())),
                None => eprintln!("{}", text::report(&format!("{err:?}"))),
            }
            exit_code_for(&err)
        }
    }
}

/// The process exit code for a failed verb.
///
/// A daemon failure carries an [`ErrorCode`], so a script can branch on what
/// went wrong without matching on the message. Anything else — a config
/// error, an unreachable daemon, a local IO failure — is the plain failure
/// code the CLI has always used.
fn exit_code_for(err: &anyhow::Error) -> ExitCode {
    match err.downcast_ref::<crate::proto::CommandError>() {
        Some(e) => ExitCode::from(e.code.exit_code()),
        None => ExitCode::FAILURE,
    }
}

fn init_daemon_tracing() {
    use tracing_subscriber::EnvFilter;
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with_target(false)
        // It would tell of a line that it cannot write with `eprintln!`, and that
        // panics when nobody reads the errors either. The task would end with it.
        .log_internal_errors(false)
        .init();
}

#[cfg(test)]
mod tests {
    use super::exit_code_for;
    use crate::proto::{CommandError, ErrorCode};

    #[test]
    fn vm_balloon_parses_ram_to_keep_in_whole_mib() {
        use clap::Parser;
        let parse = |size: &str| super::Cli::try_parse_from(["vmlab", "vm", "balloon", "a", size]);
        for (size, expected) in [("512", 512), ("768MiB", 768), ("2GiB", 2048)] {
            let super::Command::Vm {
                cmd: super::VmCmd::Balloon { vm, size },
            } = parse(size).unwrap().command
            else {
                unreachable!()
            };
            assert_eq!(vm, "a");
            assert_eq!(size, expected);
        }
        for bad in ["0", "-1", "100KiB", "18446744073709551615GiB"] {
            assert!(parse(bad).is_err());
        }
    }

    /// Story 15 of the wire-protocol spec: a script branches on why the verb
    /// failed. That only works if the code survives the `anyhow` the verbs
    /// return, so this drives the real conversion rather than the mapping
    /// alone.
    #[test]
    fn a_daemon_failure_exits_with_its_code() {
        for code in ErrorCode::ALL {
            let err = anyhow::Error::new(CommandError::new(*code, "nope"));
            assert_eq!(
                format!("{:?}", exit_code_for(&err)),
                format!("{:?}", std::process::ExitCode::from(code.exit_code())),
                "{code}"
            );
        }
    }

    /// A local failure — a config error, an unreadable file — has no code and
    /// exits the way the CLI always has.
    #[test]
    fn a_local_failure_exits_one() {
        let err = anyhow::anyhow!("cannot read vmlab.wcl");
        assert_eq!(
            format!("{:?}", exit_code_for(&err)),
            format!("{:?}", std::process::ExitCode::FAILURE),
        );
    }
}
