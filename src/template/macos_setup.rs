//! The boots of the build of a macOS template (phase macos-m1, steps TS4 to
//! TS7 of "The finished template" in
//! `hv/docs/plans/phase-macos-m1/DESIGN.md`).
//!
//! The composer makes a disk that no macOS ran from. The build boots it: a
//! first boot, a first login, and a boot for the steps of the template when
//! it has some. Each boot runs on an overlay of its own over the disk of the
//! last good one, `stage-0`, `stage-1` and so on. A boot counts when the
//! build ordered the shutdown, the guest powered itself off, vmlab-hv ended
//! with 0 and the guest did not panic (TB6). Any other end removes the
//! overlay, so no boot starts from the disk of a guest that was cut off.
//!
//! macOS restarts after a panic, and vmlab gives its kernel no serial
//! console, so a panic shows as a reset that nobody asked for.

mod apps;
mod guest;
mod screen;

use std::collections::HashMap;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context as _, Error, Result, anyhow, bail};
use tokio::sync::broadcast;
use tokio::time::Instant;
use vmlab_agent_proto::ShutdownMode;

use super::build::{
    BuildBoot, BuildControl, BuildSpec, EffectiveHardware, Inspection, bridge_playbook_events,
    build_lab_name, cancelable, log_build_gpu, prepare_build_lab, shutdown_for_seal,
    synth_spec_lab,
};
use super::macos::{BootSet, Version};
use crate::config::model::TemplateDef;
use crate::labd::display::Display;
use crate::labd::events::EventLog;
use crate::labd::lab::LabRuntime;
use crate::labd::machine::Machine;
use crate::labd::vm::{PowerState, TemplateParts, VmInstance};
use crate::labd::vm_agent::ExecOutput;
use crate::proto::Event;
use crate::scripting::OutputSink;

/// The name of the build VM, as every build has it.
const BUILD_VM: &str = "build";
/// The boots of one stage: a panic from load on the host ends one of them
/// (S30, `reports/card-3064.md`).
const TRIES: usize = 3;
/// How often the build types the password into the login window.
const LOGINS: usize = 5;
/// How often the build brings a choice of a setup page into its state.
const CHOICES: usize = 3;
/// How often the build has the Dock ask for its icons again.
const ICON_ROUNDS: usize = 4;
/// The looks in a row that must show the same Dock before it counts.
const SAME_DOCK: usize = 3;
/// The free space below which the build ends: a guest that writes to a full
/// file system fails in ways that no message names.
const LEAST_FREE: u64 = 5 << 30;
/// How a panic starts on the console of macOS.
const PANIC: &[u8] = b"panic(cpu";
/// The lines of vmlab-hv's own log that the error of a build repeats.
const LOG_LINES: usize = 12;

/// The times of a boot. A test has short ones.
#[derive(Debug, Clone)]
pub(super) struct Times {
    /// Between two looks at the console and at the free space.
    pub look: Duration,
    /// The most a boot takes up to the order to shut down.
    pub limit: Duration,
    /// The most the guest takes to power off.
    pub shutdown: Duration,
    /// Between two questions to an agent that did not answer.
    pub ask: Duration,
    /// Between two samples of the guest's load.
    pub sample: Duration,
    /// The most that one command takes, where its script allows more.
    pub command: Duration,
    /// From the agent's answer to the first password: the login window draws
    /// within 85 s of it (card #3018), and the agent cannot see it.
    pub login_from: Duration,
    /// Between two passwords, while the console is not the user's.
    pub login_again: Duration,
    /// Between two looks at the state of the guest.
    pub poll: Duration,
    /// Between two keys.
    pub key: Duration,
    /// The most that the window for the type of the keyboard takes to come,
    /// and to go. It came 174 s after the desktop on a busy host.
    pub window: Duration,
    /// From the start of its program to the first page.
    pub window_draws: Duration,
    /// Between two of its pages.
    pub window_page: Duration,
    /// The part of the limit of a boot that is kept for its shutdown.
    pub kept: Duration,
    /// The most that the first-boot work of 27.3.1 takes, from the start of
    /// the boot. One of its programs works without an end (stop G1612).
    pub first_work: Duration,
    /// Between two looks at the screen for a page of the setup.
    pub page_look: Duration,
    /// The most that a choice on a page takes to show its new state.
    pub page_choice: Duration,
    /// From a press of the button of a page to the next one, while the page
    /// is still there: a press while a question opens is lost.
    pub page_again: Duration,
    /// Between the moves and the press of a click: the guest is slow.
    pub click: Duration,
    /// Between two looks at the Dock.
    pub dock_look: Duration,
    /// The most that the Dock takes to come and to stay the same.
    pub dock: Duration,
    /// The part of the limit of a boot that is kept for the icons.
    pub icons: Duration,
    /// The most that the programs take which the build opens once.
    pub apps: Duration,
    /// The most that one of them takes to its drawn window and its icons.
    pub app: Duration,
    /// Between two looks at the window of a program.
    pub app_look: Duration,
    /// From a panic to the reset by the guest's watchdog: 60 to 70 s
    /// (`reports/card-2923.md`), and more on a busy host.
    pub reset: Duration,
}

impl Default for Times {
    fn default() -> Self {
        Self {
            look: Duration::from_secs(1),
            limit: Duration::from_secs(3000),
            shutdown: Duration::from_secs(240),
            ask: Duration::from_secs(2),
            sample: Duration::from_secs(20),
            command: Duration::MAX,
            login_from: Duration::from_secs(120),
            login_again: Duration::from_secs(60),
            poll: Duration::from_secs(3),
            key: Duration::from_millis(100),
            window: Duration::from_secs(480),
            window_draws: Duration::from_secs(20),
            window_page: Duration::from_secs(5),
            kept: Duration::from_secs(60),
            first_work: Duration::from_secs(900),
            page_look: Duration::from_secs(4),
            page_choice: Duration::from_secs(60),
            page_again: Duration::from_secs(60),
            click: Duration::from_millis(600),
            dock_look: Duration::from_secs(10),
            dock: Duration::from_secs(180),
            icons: Duration::from_secs(900),
            apps: Duration::from_secs(780),
            app: Duration::from_secs(180),
            app_look: Duration::from_secs(2),
            reset: Duration::from_secs(180),
        }
    }
}

/// The free bytes of a folder's file system, `None` when the host does not
/// say.
type FreeSpace = Arc<dyn Fn(&Path) -> Option<u64> + Send + Sync>;

/// The real sync of the disk of a boot.
type SyncDisk = Arc<dyn Fn(&std::fs::File) -> std::io::Result<()> + Send + Sync>;

/// Reads the words on a picture of the screen.
type Words = Arc<
    dyn Fn(image::RgbImage) -> futures::future::BoxFuture<'static, Result<String>> + Send + Sync,
>;

/// The words that tesseract reads. At twice the size it knew each kept
/// picture of the pages.
fn words(image: image::RgbImage) -> futures::future::BoxFuture<'static, Result<String>> {
    let options = crate::vision::OcrOptions {
        scale: Some(2),
        layout: Some(crate::vision::Layout::Sparse),
    };
    Box::pin(async move { crate::vision::ocr(&image, None, &options).await })
}

/// What a test puts in the place of the clock and of the host.
#[derive(Clone)]
pub(super) struct Rig {
    pub times: Times,
    pub free: FreeSpace,
    pub sync: SyncDisk,
    pub words: Words,
}

impl Default for Rig {
    fn default() -> Self {
        Self {
            times: Times::default(),
            free: Arc::new(super::artefact::free_space),
            sync: Arc::new(std::fs::File::sync_all),
            words: Arc::new(words),
        }
    }
}

/// One of the three boots (TB5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// B1: the work that macOS does in its first boot, and the account.
    FirstBoot,
    /// B2: the first login of that account.
    FirstLogin,
    /// B3: the `provision` and `playbook` of the template.
    Steps,
}

impl Stage {
    fn name(self) -> &'static str {
        match self {
            Stage::FirstBoot => "the first boot",
            Stage::FirstLogin => "the first login",
            Stage::Steps => "the boot for the steps of the template",
        }
    }
}

/// Why a boot does not count.
#[derive(Debug)]
enum Fault {
    /// The machine ended: the reason and the exit status of `vm.stopped`.
    Ended { reason: String, status: String },
    /// The time of the boot, or of its shutdown, is over.
    Hung,
    /// Another try can go better.
    Again(String),
    /// No other try can: the build ends.
    Fatal(anyhow::Error),
}

impl From<anyhow::Error> for Fault {
    fn from(why: anyhow::Error) -> Self {
        Fault::Fatal(why)
    }
}

/// The account that the build makes, as the guest gets it.
struct Account {
    user: String,
    /// The hash of the record and the password, one line each: the standard
    /// input of each step. No message holds it (TB9).
    stdin: Vec<u8>,
}

/// The build that boots.
pub(super) struct Setup<'a> {
    pub def: &'a TemplateDef,
    pub hw: &'a EffectiveHardware,
    pub root: &'a Path,
    pub work: &'a Path,
    pub profiles: &'a crate::profiles::ProfileSet,
    pub log: &'a OutputSink,
    pub control: &'a BuildControl,
    pub boot_set: BootSet,
    pub agent_version: &'a str,
    pub rig: Rig,
}

impl Setup<'_> {
    /// Boot the composed `disk` until the template is finished. Returns the
    /// disk of the last boot, which the seal makes into one image.
    pub(super) async fn run(&self, disk: &Path) -> Result<PathBuf> {
        let cancel = &self.control.cancel;
        let mut stage = self.stage(0);
        (self.log)("macos-m1: making the disk of the build VM\n".into());
        super::qimg::convert_build_disk(disk, &stage, cancel).await?;
        // The overlays stand on the qcow2, and the composed disk is large.
        std::fs::remove_file(disk).with_context(|| format!("removing {}", disk.display()))?;
        let account = self.account().await?;
        let mut boots = vec![Stage::FirstBoot, Stage::FirstLogin];
        if !self.def.provisions.is_empty() || !self.def.playbooks.is_empty() {
            boots.push(Stage::Steps);
        }
        for (number, boot) in boots.into_iter().enumerate() {
            let made = self.stage(number + 1);
            self.until_good(boot, &account, &stage, &made).await?;
            stage = made;
        }
        Ok(stage)
    }

    /// The account of the template's `login`, its hash made on the host.
    async fn account(&self) -> Result<Account> {
        let login = self.def.logins.first().context("a template with a login")?;
        let password = login.password.clone().context("a login with a password")?;
        let hash = tokio::task::spawn_blocking({
            let password = password.clone();
            move || guest::record_hash(&password, &rand::random())
        });
        let hash = hash.await.context("making the hash of the password")?;
        Ok(Account {
            user: login.user.clone(),
            stdin: format!("{hash}\n{password}\n").into_bytes(),
        })
    }

    fn stage(&self, number: usize) -> PathBuf {
        self.work.join(format!("stage-{number}.qcow2"))
    }

    /// Run `boot` on overlays over `from` until one counts, which becomes
    /// `made`.
    async fn until_good(
        &self,
        boot: Stage,
        account: &Account,
        from: &Path,
        made: &Path,
    ) -> Result<()> {
        let name = boot.name();
        let mut tries = Vec::new();
        for number in 1..=TRIES {
            (self.log)(format!("macos-m1: {name}, try {number} of {TRIES}\n"));
            let began = Instant::now();
            let vm_dir = self.work.join(".vmlab/vms").join(BUILD_VM);
            // Nothing of the last boot stays: no disk and no console.
            remove_dir(&vm_dir)?;
            // The cause of a bad end came at that time. To end the VM after it
            // takes a while.
            let mut took = Duration::ZERO;
            let end = self.boot(boot, account, from, made, began, &mut took).await;
            let hv_log = vm_dir.join("logs/vmlab-hv.log");
            let hv_log = crate::labd::vm::tail_file(&hv_log, LOG_LINES).unwrap_or_default();
            let after = took.as_secs();
            remove_dir(&vm_dir)?;
            let why = match end {
                Ok(()) => {
                    (self.log)(format!("macos-m1: {name} is good after {after} s\n"));
                    return Ok(());
                }
                Err(Fault::Fatal(why)) => {
                    if self.control.cancel.is_cancelled() {
                        bail!("build cancelled");
                    }
                    bail!("macOS: {name}: {why:#}{}", tail(&hv_log));
                }
                Err(Fault::Again(why)) => why,
                Err(Fault::Hung) => "the guest hung: the boot did not end in time".into(),
                Err(Fault::Ended { reason, status }) => {
                    format!("the build VM ended by itself ({reason}, {status})")
                }
            };
            (self.log)(format!(
                "macos-m1: {name}, try {number}: {why} after {after} s; its disk is removed\n"
            ));
            tries.push(format!("try {number}, after {after} s: {why}"));
            // A guest can end because its writes failed.
            self.enough_space()
                .with_context(|| format!("macOS: {name}"))?;
            if number == TRIES {
                bail!(
                    "macOS did not get through {name}: {}{}",
                    tries.join("; "),
                    tail(&hv_log)
                );
            }
        }
        unreachable!("the last try returns")
    }

    /// Refuse a file system that is about to be full.
    fn enough_space(&self) -> Result<()> {
        match (self.rig.free)(self.work) {
            Some(free) if free < LEAST_FREE => bail!(
                "less than {} GiB are free on the file system {}, which holds the build ({})",
                LEAST_FREE >> 30,
                mount_point(self.work).display(),
                self.work.display()
            ),
            _ => Ok(()),
        }
    }

    /// One try: `Ok` when the boot counts, with its disk at `made`.
    async fn boot(
        &self,
        boot: Stage,
        account: &Account,
        from: &Path,
        made: &Path,
        began: Instant,
        took: &mut Duration,
    ) -> Result<(), Fault> {
        let cancel = &self.control.cancel;
        let spec = self.spec(boot).await?;
        let lab_name = build_lab_name(&self.def.arch, &self.def.name);
        let attached = match boot {
            Stage::Steps => BuildBoot::Install {
                cdrom: None,
                guest_iso: None,
            },
            Stage::FirstBoot | Stage::FirstLogin => BuildBoot::Bare,
        };
        let lab = synth_spec_lab(&spec, self.hw, &lab_name, BUILD_VM, self.root, attached)?;
        let labfile = prepare_build_lab(self.work, &lab, "<build>")?;
        let (events, _) = broadcast::channel::<Event>(256);
        bridge_playbook_events(&events, self.control.on_event.clone());
        let stopped = events.subscribe();
        let event_log = Arc::new(EventLog::for_build(&lab_name, events));
        let runtime = cancelable(cancel, LabRuntime::build(labfile, event_log, self.profiles));
        let runtime = runtime.await?;
        // As in every build: the steps do not wait for the readiness of the
        // machine, the agent stays the one on the disk, and the host does
        // not speak first.
        for flag in [
            &runtime.provisions_wait_ready,
            &runtime.agent_updates,
            &runtime.fallback_hello,
        ] {
            flag.store(false, Ordering::Relaxed);
        }
        let vm = runtime.vm(BUILD_VM)?;
        self.dress(&vm);
        let disk = vm.dirs.primary_disk();
        std::fs::create_dir_all(disk.parent().expect("the disk has a folder"))
            .context("making the folder of the build VM")?;
        super::qimg::create_linked_clone(from, &disk)
            .await
            .context("making the overlay of the boot")?;
        // The key bags on the disk open under the state of the boot that made
        // it (card #3678). What the SEP gives for a session comes with it.
        self.boot_set.copy_sep_files(&vm.dirs.sep_state())?;
        // vmlab-hv answers the flushes of this disk before the host has
        // synced it, so that a slow disk of the host does not bring S40, and
        // the sync comes after the boot (TB7). The file is open from before
        // the boot, because an error that the kernel met while it wrote is
        // told only to a file that was open then.
        vm.sync_disk_by_the_build();
        let written = std::fs::File::open(&disk).context("opening the overlay of the boot")?;

        log_build_gpu(&spec, &self.def.arch, vm.hypervisor(), self.log);
        let inspectable = self.control.inspectable.clone();
        let inspection =
            Inspection::open(&runtime, &vm, self.def.gui, inspectable, self.log).await?;
        let mut watch = Watch {
            setup: self,
            stopped,
            vm: vm.clone(),
            console: Console::new(vm.dirs.logs.join("serial.log")),
            deadline: Some(began + self.rig.times.limit),
            answered: Arc::new(AtomicBool::new(false)),
            steps: boot == Stage::Steps,
        };
        let end = self
            .play(boot, account, &runtime, &vm, &mut watch, began)
            .await;
        *took = began.elapsed();
        if end.is_err() {
            let _ = runtime.down(&[], true).await;
        }
        drop(inspection);
        end?;
        if cancel.is_cancelled() {
            return Err(anyhow!("build cancelled").into());
        }
        let sync = self.rig.sync.clone();
        let synced = tokio::task::spawn_blocking(move || sync(&written)).await;
        synced
            .context("the sync of the disk")?
            .context("the disk of the boot did not reach the storage of the host")?;
        std::fs::rename(&disk, made)
            .with_context(|| format!("keeping the disk as {}", made.display()))?;
        // Of a boot that counts alone, as the disk is; the seal takes it.
        super::macos::copy_private(&vm.dirs.sep_state(), &self.boot_set.sep_state())?;
        Ok(())
    }

    /// Start the machine, do the work of `boot` in it and judge its end
    /// (TB6).
    async fn play(
        &self,
        boot: Stage,
        account: &Account,
        runtime: &Arc<LabRuntime>,
        vm: &Arc<VmInstance>,
        watch: &mut Watch<'_>,
        began: Instant,
    ) -> Result<(), Fault> {
        if boot == Stage::Steps {
            return self.steps(runtime, vm, watch).await;
        }
        let up = cancelable(&self.control.cancel, runtime.up(&[], self.log.clone()));
        if let Err(why) = up.await {
            // Its process can miss a time limit on a busy host (stop G2531).
            let why = why.context("the build VM did not start");
            return Err(match self.control.cancel.is_cancelled() {
                true => Fault::Fatal(why),
                false => Fault::Again(format!("{why:#}")),
            });
        }
        let guest = Guest {
            vm: vm.clone(),
            times: self.rig.times.clone(),
        };
        watch
            .during(async {
                guest.answers().await?;
                (self.log)("macos-m1: the agent answered\n".into());
                self.no_sleep(&guest).await?;
                let times = &self.rig.times;
                let newest = self.boot_set.release() == Version::V27_3_1;
                if boot == Stage::FirstBoot {
                    let until = newest.then(|| began + times.first_work);
                    self.settle(&guest, until).await?;
                    self.make_account(&guest, account).await?;
                    return self.remove_reports(&guest).await;
                }
                self.log_in(&guest, account).await?;
                let desktop = async {
                    if newest {
                        self.step(&guest, &guest::UPDATES_OFF, &[], None).await?;
                    }
                    self.keyboard_type(&guest, account).await?;
                    let until = began + times.limit.saturating_sub(times.kept);
                    if newest {
                        self.settle(&guest, Some(until - times.icons)).await?;
                        guest.move_pointer().await;
                        let drawn = self.icons(&guest, until).await;
                        // After the Dock: a blank tile there empties the
                        // store, and the icons of the programs with it.
                        if self.def.open_apps && drawn {
                            let end = (until - times.dock).min(Instant::now() + times.apps);
                            if !self.open_apps(&guest, account, end).await {
                                self.empty_icons(&guest, "again").await;
                                self.icons(&guest, until).await;
                            }
                        }
                    } else {
                        self.settle(&guest, Some(until)).await?;
                    }
                    self.remove_reports(&guest).await
                };
                tokio::select! {
                    result = desktop => result,
                    () = guest.keep_screen_awake() => unreachable!(),
                }
            })
            .await?;
        self.shut_down(&guest, watch).await
    }

    /// B1.1: turn the sleep of the guest off.
    async fn no_sleep(&self, guest: &Guest) -> Result<(), Fault> {
        self.step(guest, &guest::AWAKE, &[], None).await.map(drop)
    }

    /// B1.2 and B2.4: wait until no process of the guest works any more. The
    /// first boot of 13.5 has to get there, or it runs into its limit. The
    /// work of 27.3.1 and the work after a login may go on `until` a time,
    /// and the disk is good all the same.
    async fn settle(&self, guest: &Guest, until: Option<Instant>) -> Result<(), Fault> {
        let mut loads = Vec::new();
        let mut busiest = String::new();
        let mut before: Option<guest::Sample> = None;
        while !guest::settled(&loads) {
            let next = Instant::now() + self.rig.times.sample;
            if until.is_some_and(|until| next > until) {
                (self.log)(format!(
                    "macos-m1: macOS still works{busiest}, and the time for that work is over: \
                     the disk is good without its end\n"
                ));
                return Ok(());
            }
            let output = guest.run(&guest::SAMPLE, &[], None).await;
            if let Some(sample) = guest::Sample::parse(&String::from_utf8_lossy(&output.stdout)) {
                if let Some(before) = &before {
                    let guest::Load { name, cpus, all } = sample.load_since(before);
                    let processes = sample.processes();
                    (self.log)(format!(
                        "macos-m1: {processes} processes use {all} CPUs, the busiest {cpus}\n"
                    ));
                    busiest = format!(" (\"{name}\" uses {cpus} CPUs)");
                    loads.push(cpus);
                }
                before = Some(sample);
            }
            tokio::time::sleep_until(next).await;
        }
        (self.log)("macos-m1: macOS is through its work\n".into());
        Ok(())
    }

    /// B1.3: the record, the password, the home and the check of them.
    async fn make_account(&self, guest: &Guest, account: &Account) -> Result<(), Fault> {
        for script in &guest::ACCOUNT {
            let stdin = Some(account.stdin.clone());
            self.step(guest, script, &[&account.user], stdin).await?;
        }
        Ok(())
    }

    /// B2.1 and B2.2: type the password into the login window, and wait for
    /// the desktop of the user.
    async fn log_in(&self, guest: &Guest, account: &Account) -> Result<(), Fault> {
        let times = &self.rig.times;
        let password = self.def.logins.first().and_then(|l| l.password.as_deref());
        let password = password.context("a login with a password")?;
        tokio::time::sleep(times.login_from).await;
        let mut number = 0;
        loop {
            number += 1;
            // Over what the field holds. An error of the keyboard can name a
            // character, so it stays out of the message.
            let typed = async {
                let display = guest.display()?;
                let key = u64::try_from(times.key.as_millis())?;
                for chord in ["meta-a", "backspace"] {
                    display.send_keys(chord).await?;
                    tokio::time::sleep(times.key).await;
                }
                display.type_text(&format!("{password}\n"), key).await
            };
            let sent = typed.await.is_ok();
            (self.log)(format!(
                "macos-m1: the password is typed, time {number} of {LOGINS}{}\n",
                if sent {
                    ""
                } else {
                    ", but not all keys were taken"
                }
            ));
            let until = Instant::now() + times.login_again;
            if guest.shows(&guest::LOGGED_IN, account, until).await {
                break;
            }
            if number == LOGINS {
                return Err(Fault::Again(format!(
                    "the user was not logged in after the password was typed {LOGINS} times"
                )));
            }
        }
        (self.log)("macos-m1: the user is logged in\n".into());
        let pages = screen::pages(self.boot_set.release());
        let mut pressed = HashMap::new();
        let mut logged_out = None;
        let mut read_errors = 0;
        while !guest.shows(&guest::DESKTOP, account, Instant::now()).await {
            // run retries unanswered commands. Count only explicit negatives.
            // Allow several normal polls for a transient mismatch, and require
            // three answers even when a busy host stretches the polls out.
            let login = guest.run(&guest::LOGGED_IN, &[&account.user], None).await;
            if login.exit_code == 1 {
                let (since, count) = logged_out.get_or_insert_with(|| (Instant::now(), 0));
                *count += 1;
                if *count >= 3 && since.elapsed() >= Duration::from_secs(30) {
                    return Err(Fault::Again(
                        "the login session ended before the desktop appeared".into(),
                    ));
                }
            } else {
                logged_out = None;
            }
            if pages.is_empty() {
                tokio::time::sleep(times.poll).await;
            } else {
                if login.exit_code == 0 {
                    self.setup_page(guest, pages, &mut pressed, &mut read_errors)
                        .await?;
                }
                tokio::time::sleep(times.page_look).await;
            }
        }
        (self.log)("macos-m1: the desktop is there\n".into());
        Ok(())
    }

    /// Look at the screen once and answer the page of the setup that it
    /// shows. `pressed` has the time of the last press on each page. The
    /// page goes on only when the screen shows each choice as it must be.
    async fn setup_page(
        &self,
        guest: &Guest,
        pages: &'static [screen::Page],
        pressed: &mut HashMap<&'static str, Instant>,
        read_errors: &mut usize,
    ) -> Result<(), Fault> {
        let times = &self.rig.times;
        // A picture that did not come is no page: the next look is soon.
        let Some(image) = guest.picture().await else {
            return Ok(());
        };
        let Ok(words) = (self.rig.words)(image).await else {
            *read_errors += 1;
            if *read_errors >= 3 {
                return Err(Fault::Again(
                    "reading the pages of the setup failed three times in a row".into(),
                ));
            }
            (self.log)("warning: reading the pages of the setup failed, looking again\n".into());
            return Ok(());
        };
        *read_errors = 0;
        let Some(page) = screen::page(pages, &words) else {
            return Ok(());
        };
        if (pressed.get(page.name)).is_some_and(|at| at.elapsed() < times.page_again) {
            return Ok(());
        }
        for &(x, y, on) in page.choices {
            if !self.choose(guest, (x, y), on).await {
                return Err(Fault::Again(format!(
                    "a choice on the page \"{}\" of the setup does not take its state",
                    page.name
                )));
            }
        }
        guest.click(page.button).await;
        pressed.insert(page.name, Instant::now());
        (self.log)(format!(
            "macos-m1: the page \"{}\" of the setup is answered\n",
            page.name
        ));
        Ok(())
    }

    /// Bring the choice at `at` into the state `on`: whether the screen shows
    /// it.
    async fn choose(&self, guest: &Guest, at: (u32, u32), on: bool) -> bool {
        let times = &self.rig.times;
        for number in 0..=CHOICES {
            let until = Instant::now() + times.page_choice;
            loop {
                let image = guest.picture().await;
                let state = image.map(|image| screen::is_on(&image, at));
                if state == Some(on) {
                    return true;
                }
                // Before the first click one picture is enough.
                if (number == 0 && state.is_some()) || Instant::now() >= until {
                    break;
                }
                tokio::time::sleep(times.page_look).await;
            }
            if number < CHOICES {
                guest.click(at).await;
            }
        }
        false
    }

    /// Look for tiles of the Dock without a picture, and have macOS draw the
    /// icons again while there are some. An icon that was drawn too late
    /// stays blank in the store of icons on the disk, so with a blank tile
    /// at the end the store is left empty: each clone then draws its own.
    /// Returns whether the Dock has all of its pictures.
    async fn icons(&self, guest: &Guest, until: Instant) -> bool {
        let times = &self.rig.times;
        for round in 0.. {
            let blank = self.dock(guest).await;
            (self.log)(match &blank {
                Some(blank) => format!(
                    "macos-m1: {} of {} programs in the Dock have no picture{}\n",
                    blank.len(),
                    screen::PROGRAMS,
                    match blank[..] {
                        [] => String::new(),
                        _ => format!(", by their places: {blank:?}"),
                    }
                ),
                None => "macos-m1: the screen shows no Dock that stays the same\n".into(),
            });
            if blank.is_some_and(|blank| blank.is_empty()) {
                return true;
            }
            let time = Instant::now() + times.dock < until;
            let again = round < ICON_ROUNDS && time;
            // A picture is no reason to throw a good boot away.
            self.empty_icons(guest, if again { "again" } else { "leave" })
                .await;
            if again {
                continue;
            }
            (self.log)(
                "warning: macos-m1: the Dock never had all of its pictures, so the template has \
                 no finished icons: a clone draws them at its first login, and some can stay \
                 blank there\n"
                    .into(),
            );
            return false;
        }
        unreachable!("the last round returns")
    }

    /// Empty the store of finished icons, see `guest/icons-empty.sh`.
    async fn empty_icons(&self, guest: &Guest, how: &str) {
        let emptied = guest.run(&guest::ICONS_EMPTY, &[how], None).await;
        if emptied.exit_code != 0 {
            (self.log)(format!(
                "warning: macos-m1: the store of icons in the guest is not empty (the step \
                 ended with {}), so blank pictures can stay in the template\n",
                emptied.exit_code
            ));
        }
    }

    /// The blank places of the Dock, when [`SAME_DOCK`] looks in a row show
    /// the same ones.
    async fn dock(&self, guest: &Guest) -> Option<Vec<u32>> {
        let times = &self.rig.times;
        let until = Instant::now() + times.dock;
        let mut last = None;
        let mut same = 0;
        while Instant::now() < until {
            tokio::time::sleep(times.dock_look).await;
            let image = guest.picture().await;
            let blank = image.and_then(|image| screen::blank_tiles(&image));
            same = if blank == last { same + 1 } else { 1 };
            last = blank;
            if last.is_some() && same >= SAME_DOCK {
                return last;
            }
        }
        None
    }

    /// B2.3: answer the window that asks for the type of the USB keyboard.
    /// macOS shows it in each login until it has an answer.
    async fn keyboard_type(&self, guest: &Guest, account: &Account) -> Result<(), Fault> {
        let times = &self.rig.times;
        let comes = Instant::now() + times.window;
        if !guest.shows(&guest::KEYBOARD_RUNS, account, comes).await {
            return Err(Fault::Again(
                "the window for the type of the keyboard did not come".into(),
            ));
        }
        tokio::time::sleep(times.window_draws).await;
        let goes = Instant::now() + times.window;
        while Instant::now() < goes {
            guest
                .run(&guest::KEYBOARD_FRONT, &[&account.user], None)
                .await;
            for key in guest::KEYBOARD_KEYS {
                tokio::time::sleep(times.window_page).await;
                // A key that is lost is one more round.
                if let Ok(display) = guest.display() {
                    let _ = display.type_text(key, 0).await;
                }
            }
            let until = Instant::now() + times.window_draws;
            if guest.shows(&guest::KEYBOARD_DONE, account, until).await {
                (self.log)("macos-m1: macOS has the type of the keyboard\n".into());
                return Ok(());
            }
        }
        Err(Fault::Again(
            "the window for the type of the keyboard stayed open".into(),
        ))
    }

    /// Count the problem reports about the window server and remove them.
    async fn remove_reports(&self, guest: &Guest) -> Result<(), Fault> {
        let output = self.step(guest, &guest::REPORTS, &[], None).await?;
        // The lines are a count and a type. Only numbers go into the log.
        let text = String::from_utf8_lossy(&output.stdout);
        for line in text.lines() {
            let numbers: Vec<u32> = line.split(' ').filter_map(|w| w.parse().ok()).collect();
            if let [count, kind] = numbers[..] {
                (self.log)(format!(
                    "macos-m1: {count} problem reports of type {kind} about the window server \
                     are removed\n"
                ));
            }
        }
        Ok(())
    }

    /// Run a script that must end with 0. The log and the error have its
    /// name and its code, and never what it printed.
    async fn step(
        &self,
        guest: &Guest,
        script: &guest::Script,
        arguments: &[&str],
        stdin: Option<Vec<u8>>,
    ) -> Result<ExecOutput, Fault> {
        let (name, output) = (script.name, guest.run(script, arguments, stdin).await);
        let code = output.exit_code;
        (self.log)(format!("macos-m1: the step \"{name}\" ended with {code}\n"));
        match code {
            0 => Ok(output),
            _ => Err(Fault::Again(format!(
                "the step \"{name}\" in the guest ended with {code}"
            ))),
        }
    }

    /// The order to shut down, and the end that makes the boot count.
    async fn shut_down(&self, guest: &Guest, watch: &mut Watch<'_>) -> Result<(), Fault> {
        (self.log)("macos-m1: the guest shuts down\n".into());
        watch.deadline = Some(Instant::now() + self.rig.times.shutdown);
        let off = async {
            guest.power_off().await;
            std::future::pending::<Result<(), Fault>>().await
        };
        match watch.during(off).await {
            Err(Fault::Ended { reason, status })
                if reason == "guest_initiated" && status == "exit status: 0" => {}
            Err(Fault::Hung) => {
                return Err(Fault::Again("the guest did not power off in time".into()));
            }
            Err(other) => return Err(other),
            Ok(()) => unreachable!("only the end of the machine ends the shutdown"),
        }
        let stopped = guest.vm.wait_state(PowerState::Stopped, SETTLE).await;
        Ok(stopped?)
    }

    /// B3: the build boot of every other template, with its steps. A step
    /// that fails ends the build, and a panic is one more try.
    async fn steps(
        &self,
        runtime: &Arc<LabRuntime>,
        vm: &Arc<VmInstance>,
        watch: &mut Watch<'_>,
    ) -> Result<(), Fault> {
        let guest = Guest {
            vm: vm.clone(),
            times: self.rig.times.clone(),
        };
        let answered = watch.answered.clone();
        *runtime.pre_provision.write().expect("pre_provision lock") =
            Some(Arc::new(move |_, _| {
                let (guest, answered) = (guest.clone(), answered.clone());
                Box::pin(async move {
                    let _ = guest.answers().await;
                    if guest.vm.unexplained_resets() > 0 {
                        // No step runs in the boot after a panic. The watch
                        // ends this one.
                        std::future::pending::<()>().await;
                    }
                    answered.store(true, Ordering::SeqCst);
                    Ok(())
                })
            }));
        let log = self.log.clone();
        let work = async {
            let up = runtime.up(&[], log.clone()).await;
            up.context("a step of the template failed")?;
            log("macos-m1: the guest shuts down\n".into());
            let off = shutdown_for_seal(vm).await;
            Ok(off.context("the build VM did not shut down")?)
        };
        match watch.during(work).await {
            Err(Fault::Fatal(why)) => Err(self.failed_step(vm, watch, why).await),
            Ok(()) if watch.console.panicked() => Err(panicked()),
            Ok(()) if vm.unexplained_resets() > 0 => Err(reset_itself()),
            end => end,
        }
    }

    /// Whether a step failed by itself, for `why`, or because the guest
    /// panicked under it. A guest that panicked is silent until its watchdog
    /// resets it.
    async fn failed_step(&self, vm: &VmInstance, watch: &mut Watch<'_>, why: Error) -> Fault {
        let (cancel, times) = (&self.control.cancel, &self.rig.times);
        let until = Instant::now() + times.reset;
        loop {
            tokio::select! {
                () = cancel.cancelled() => return Fault::Fatal(why),
                () = tokio::time::sleep(times.look) => {}
            }
            if watch.console.panicked() {
                return panicked();
            }
            if vm.unexplained_resets() > 0 {
                return reset_itself();
            }
            if vm.state().await != PowerState::Running
                || vm.agent_answering().await
                || Instant::now() >= until
            {
                return Fault::Fatal(why);
            }
        }
    }

    /// The machine of `boot`: the template's own, without a network card
    /// unless it is the boot of the steps and the template has one (TB8).
    async fn spec(&self, boot: Stage) -> Result<BuildSpec<'_>> {
        let info = super::qimg::image_info(&self.stage(0)).await?;
        let mut spec = BuildSpec::base(self.def);
        spec.disk = info.virtual_size;
        spec.nat_by_default = false;
        if boot != Stage::Steps {
            spec.nics = &[];
        }
        Ok(spec)
    }

    /// Give the build VM what a clone gets from its template: the boot set
    /// and the stamp of the agent.
    fn dress(&self, vm: &VmInstance) {
        let parts = vm.template();
        vm.set_template(TemplateParts {
            resolved: parts.resolved.clone(),
            backing: None,
            disk_size: parts.disk_size,
            first_boot: None,
            agent_version: Some(self.agent_version.to_string()),
            logins: Vec::new(),
            variant: None,
            template_vars: None,
            template_m1n1: None,
            template_macos: Some(self.boot_set.clone()),
            template_boot_logo: None,
        });
    }
}

/// The most the daemon takes to close a machine that has ended.
const SETTLE: Duration = Duration::from_secs(120);

/// The cause of a panic. S30 comes from load on the host, so the load is a
/// part of it.
fn panicked() -> Fault {
    let load = std::fs::read_to_string("/proc/loadavg").unwrap_or_default();
    let load = load.split(' ').next().unwrap_or_default().to_string();
    let cpus = std::thread::available_parallelism().map_or(0, usize::from);
    Fault::Again(format!(
        "the guest panicked, with a load of {load} on the {cpus} CPUs of the host (a busy host \
         can bring this: build when it has less to do)"
    ))
}

/// A reset that vmlab did not ask for and that no step waited for.
fn reset_itself() -> Fault {
    Fault::Again(
        "the guest reset itself, as macOS does after a panic (a step that restarts the guest \
         must wait for it with `wait_rebooted`)"
            .into(),
    )
}

/// What ends a boot from outside of the guest's work: looked at beside it.
struct Watch<'a> {
    setup: &'a Setup<'a>,
    stopped: broadcast::Receiver<Event>,
    vm: Arc<VmInstance>,
    console: Console,
    /// When the boot has hung.
    deadline: Option<Instant>,
    /// In B3: the agent answered, and the steps take what they take.
    answered: Arc<AtomicBool>,
    /// The boot runs the steps of the template, which may restart the guest
    /// and turn it off.
    steps: bool,
}

impl Watch<'_> {
    /// Do `work`, unless something ends the boot before.
    async fn during<T>(
        &mut self,
        work: impl Future<Output = Result<T, Fault>>,
    ) -> Result<T, Fault> {
        tokio::select! {
            biased;
            fault = self.fault() => Err(fault),
            done = work => done,
        }
    }

    /// Resolves with what ended the boot.
    async fn fault(&mut self) -> Fault {
        let mut look = tokio::time::interval(self.setup.rig.times.look);
        loop {
            tokio::select! {
                () = self.setup.control.cancel.cancelled() => {
                    return Fault::Fatal(anyhow!("build cancelled"));
                }
                event = self.stopped.recv() => {
                    if let Ok(event) = event
                        && let Some(fault) = self.ended(&event)
                    {
                        return fault;
                    }
                }
                _ = look.tick() => {
                    if let Some(fault) = self.look() {
                        return fault;
                    }
                }
            }
        }
    }

    /// Whether `event` is the end of the machine.
    fn ended(&mut self, event: &Event) -> Option<Fault> {
        if event.event != "vm.stopped" {
            return None;
        }
        let field = |name: &str| event.data[name].as_str().unwrap_or_default().to_string();
        let (reason, status) = (field("reason"), field("status"));
        if self.console.panicked() {
            return Some(panicked());
        }
        // A step may stop its machine, and start it again.
        (!self.steps || reason == "crashed").then_some(Fault::Ended { reason, status })
    }

    fn look(&mut self) -> Option<Fault> {
        if self.console.panicked() {
            return Some(panicked());
        }
        let answered = self.answered.load(Ordering::SeqCst);
        // A step may restart the guest, and waits for it after that. So the
        // resets under the steps are judged when the steps are over.
        if !(self.steps && answered) && self.vm.unexplained_resets() > 0 {
            return Some(reset_itself());
        }
        if let Err(why) = self.setup.enough_space() {
            return Some(Fault::Fatal(why));
        }
        let hung = self.deadline.is_some_and(|end| Instant::now() >= end);
        (hung && !answered).then_some(Fault::Hung)
    }
}

/// The console of the guest, looked at for a panic only. Its text is that of
/// Apple's kernel and goes into no message (C2).
struct Console {
    path: PathBuf,
    seen: u64,
    /// The end of what was read, for a mark that two reads share.
    end: Vec<u8>,
    panicked: bool,
}

impl Console {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            seen: 0,
            end: Vec::new(),
            panicked: false,
        }
    }

    /// Whether the console has a panic, by what it gained since the last
    /// call. vmlab-hv cuts a console at its size limit, and it is then read
    /// from its start.
    fn panicked(&mut self) -> bool {
        let Ok(mut file) = std::fs::File::open(&self.path) else {
            return self.panicked;
        };
        if file.metadata().is_ok_and(|m| m.len() < self.seen) {
            self.seen = 0;
            self.end.clear();
        }
        let mut chunk = vec![0; 64 << 10];
        while !self.panicked && file.seek(SeekFrom::Start(self.seen)).is_ok() {
            let Ok(n @ 1..) = file.read(&mut chunk) else {
                break;
            };
            self.seen += n as u64;
            self.end.extend_from_slice(&chunk[..n]);
            self.panicked = self.end.windows(PANIC.len()).any(|w| w == PANIC);
            let keep = self.end.len().saturating_sub(PANIC.len() - 1);
            self.end.drain(..keep);
        }
        self.panicked
    }
}

/// The guest as the steps of the build use it: over its agent.
#[derive(Clone)]
struct Guest {
    vm: Arc<VmInstance>,
    times: Times,
}

impl Guest {
    /// Wait for the agent. Silence is no failure: the limit of the boot ends
    /// the wait.
    async fn answers(&self) -> Result<(), Fault> {
        loop {
            // The daemon remembers a failed handshake for 30 s.
            self.vm.clear_agent_failure().await;
            if self.vm.agent().await.is_ok() {
                return Ok(());
            }
            tokio::time::sleep(self.times.ask).await;
        }
    }

    /// Whether `script` ends with 0 for the user of `account`, asked again
    /// `until` a time.
    async fn shows(&self, script: &guest::Script, account: &Account, until: Instant) -> bool {
        loop {
            let output = self.run(script, &[&account.user], None).await;
            if output.exit_code == 0 {
                return true;
            }
            if Instant::now() >= until {
                return false;
            }
            tokio::time::sleep(self.times.poll).await;
        }
    }

    fn display(&self) -> Result<Display> {
        let display = self.vm.clone().display();
        display.context("the build VM has no display")
    }

    /// The present picture of the screen, `None` when none came.
    async fn picture(&self) -> Option<image::RgbImage> {
        self.display().ok()?.grab().await.ok()
    }

    /// Keep the screen saver away even during a long agent call.
    async fn keep_screen_awake(&self) {
        loop {
            self.move_pointer().await;
            tokio::time::sleep(Duration::from_secs(300)).await;
        }
    }

    /// Two nearby points in the desktop interior ensure motion even if the
    /// pointer stayed where we left it. Both are well outside the Dock.
    async fn move_pointer(&self) {
        let Ok(display) = self.display() else { return };
        for x in [200, 204] {
            let _ = display.mouse_move(x, 200).await;
        }
    }

    /// Move the pointer to `(x, y)` and press its first button. A click that
    /// is lost shows on the screen.
    async fn click(&self, (x, y): (u32, u32)) {
        let (x, y) = (i64::from(x), i64::from(y));
        let Ok(display) = self.display() else { return };
        for at in [(x - 6, y - 4), (x, y)] {
            let _ = display.mouse_move(at.0, at.1).await;
            tokio::time::sleep(self.times.click).await;
        }
        let _ = display.mouse_click("left", Some((x, y))).await;
    }

    /// Run a script, again while the agent gives no answer: each one can run
    /// twice. The error of a command repeats its arguments, so it goes
    /// nowhere.
    async fn run(
        &self,
        script: &guest::Script,
        arguments: &[&str],
        stdin: Option<Vec<u8>>,
    ) -> ExecOutput {
        let most = Duration::from_secs(script.seconds).min(self.times.command);
        loop {
            if let Ok(agent) = self.vm.agent().await
                && let Ok(output) = agent
                    .exec(
                        script.argv(arguments),
                        Vec::new(),
                        None,
                        stdin.clone(),
                        most,
                        None,
                    )
                    .await
            {
                return output;
            }
            self.vm.clear_agent_failure().await;
            tokio::time::sleep(self.times.ask).await;
        }
    }

    /// Give the order to shut down, again while the agent is silent.
    async fn power_off(&self) {
        loop {
            if let Ok(agent) = self.vm.agent().await
                && agent
                    .shutdown_guest(ShutdownMode::Powerdown, self.times.ask)
                    .await
                    .is_ok()
            {
                return;
            }
            self.vm.clear_agent_failure().await;
            tokio::time::sleep(self.times.ask).await;
        }
    }
}

/// The end of vmlab-hv's own log, for an error. The folder that holds it
/// goes away with the build.
fn tail(log: &str) -> String {
    if log.is_empty() {
        return String::new();
    }
    format!("\nthe last lines of the log of vmlab-hv:\n{log}")
}

fn remove_dir(path: &Path) -> Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(why) if why.kind() != std::io::ErrorKind::NotFound => {
            Err(why).with_context(|| format!("removing {}", path.display()))
        }
        _ => Ok(()),
    }
}

/// The folder at which the file system that holds `path` is mounted.
fn mount_point(path: &Path) -> PathBuf {
    use std::os::unix::fs::MetadataExt as _;
    let device = |path: &Path| std::fs::metadata(path).map(|m| m.dev()).ok();
    let own = device(path);
    path.ancestors()
        .take_while(|p| device(p) == own)
        .last()
        .unwrap_or(path)
        .to_path_buf()
}

#[cfg(test)]
pub(super) mod tests;
