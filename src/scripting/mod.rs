//! The Jarrah scripting surface (PRD §10): vmlab's host module exposing
//! lab/VM/segment handles to provision scripts, event handlers, and ad-hoc
//! runs. Scripts are daemon-unaware; the Jarrah VM is synchronous, so scripts
//! execute on blocking threads and host methods bridge into the lab
//! daemon's tokio runtime via `Handle::block_on` (through [`cancel`], so a
//! provision `up` abandons stops at a host cancellation check or when its
//! bytecode budget is exhausted).

mod cancel;
#[cfg(test)]
pub(crate) use cancel::{Cancelled, enter};
pub(crate) mod files;
mod ocr;
pub mod record;
mod runner;
mod surface;
pub mod terminal;

use crate::sync::LockRecover;
use std::collections::{HashMap, hash_map::Entry};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jarrah::{Context, Fault, HostCtx, HostError, Module, Script, ScriptType, Type, Value};

use crate::client_paths;
use crate::labd::display::Display;
use crate::labd::guest_os::GuestOs;
use crate::labd::lab::LabRuntime;
use crate::labd::machine::{Machine, MachineKind};
use crate::labd::vm::PowerState;
use crate::labd::vm_agent::Logon;
use crate::vision;

pub use cancel::ScriptCancelled;
pub use runner::{OutputSink, ScriptOwner, run_event_handler, run_script_file, run_script_source};
pub(crate) use surface::{
    EmbeddedWscript, WSCRIPT_SURFACE_VERSION, WscriptSurfaceVersion,
    ensure_wscript_surface_supported,
};

/// Convention: reference images resolve relative to the lab root, typically
/// `images/` beside vmlab.wcl (PRD §10.3).
const SCREENSHOT_DIR: &str = "screenshots";

// ---------------------------------------------------------------------------
// Script-visible types
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Default)]
struct PointerTarget {
    at: (i64, i64),
    frame: Option<(u32, u32)>,
}

type PointerPosition = Arc<Mutex<PointerTarget>>;

/// The lab handle every script receives (PRD §10.1).
#[derive(Script)]
#[script(name = "Lab")]
#[script(opaque)]
pub struct LabHandle {
    /// Keep the click target across lookups, even after all handles are dropped.
    pointers: Mutex<HashMap<String, PointerPosition>>,
    pub(crate) runtime: Arc<LabRuntime>,
    pub(crate) rt: tokio::runtime::Handle,
    pub(crate) output: OutputSink,
    /// Directory the running script lives in. Relative reference-image and
    /// screenshot paths resolve against this, so a provision can ship its
    /// reference crops next to itself (the build runs from a separate work
    /// dir, where `runtime.root` points, so that base would not find them).
    pub(crate) ref_base: Arc<std::path::PathBuf>,
    /// The VM this script belongs to, fetched with `lab.this_vm()`: the
    /// machine whose `provision {}` block declared it, or the VM a template
    /// first-boot provision runs against. `None` for handlers and
    /// `vmlab script`.
    pub(crate) owner: Option<runner::ScriptOwner>,
    /// This run, which every recording a script starts belongs to (§11.1,
    /// D7): the daemon finalises what is still live when the run ends.
    pub(crate) run: crate::labd::record::RunId,
}

impl LabHandle {
    /// Whether `name` is the VM whose first-boot provision is the running
    /// script — the only case where full readiness is unreachable and
    /// `is_ready`/`wait_ready` must mean agent-level readiness.
    fn owns_first_boot(&self, name: &str) -> bool {
        self.owner
            .as_ref()
            .is_some_and(|o| o.first_boot && o.vm == name)
    }
}

/// A machine handle (PRD §10.3): the entry point to lifecycle, snapshots,
/// input, screen matching and the guest agent, for a VM or a container alike.
///
/// One handle over [`Machine`], not one per kind. What a particular machine
/// cannot do is reported at call time and names the capability — `screenshot`
/// on a machine with no display fails with "machine `api` has no display",
/// never "no such method" and never "containers cannot have displays".
#[derive(Script)]
#[script(name = "Machine")]
#[script(opaque)]
pub struct MachineHandle {
    name: String,
    pub(crate) runtime: Arc<LabRuntime>,
    pub(crate) rt: tokio::runtime::Handle,
    /// RFB clicks need coordinates. All handles for this machine share them.
    last_pointer: PointerPosition,
    /// Directory the running script lives in (see [`LabHandle::ref_base`]).
    pub(crate) ref_base: Arc<std::path::PathBuf>,
    /// True when this handle targets the machine whose own first-boot
    /// provision is the running script. Full readiness is unreachable until
    /// that script returns (the poller defers the ready flag), so `is_ready` /
    /// `wait_ready` on this handle mean **agent-level** readiness — a
    /// first-boot script that reboots its guest can wait for it to come back.
    /// Everywhere else they mean full readiness.
    pub(crate) first_boot_gated: bool,
    /// Applies to every target of an embedded template script, including
    /// other VMs whose readiness is not gated by this run.
    template_first_boot: bool,
    /// Who guest work through this handle runs as — the **Jarrah rung** of
    /// §19.2's precedence ladder, resolved once by
    /// [`MachineHandle::as_identity`].
    ///
    /// Every handle a script is handed starts `None`, the agent identity,
    /// because a provision run *is* vmlab acting on its own behalf (§19.2).
    /// A script that wants otherwise says so, and gets a second handle onto
    /// the same machine rather than a mode switch on this one — which is what
    /// makes `dev.exec(…)` and `dev.copy_to(…)` land under one identity
    /// without either call repeating it.
    pub(crate) logon: Option<Logon>,
    /// The script run this handle belongs to (see [`LabHandle::run`]).
    pub(crate) run: crate::labd::record::RunId,
    /// The script's output, where a first boot `start()` or `restart()`
    /// runs reports (§6.1).
    pub(crate) output: OutputSink,
}

/// A segment handle (PRD §10.2).
#[derive(Script)]
#[script(name = "Segment")]
#[script(opaque)]
pub struct SegmentHandle {
    pub(crate) segment: String,
    pub(crate) runtime: Arc<LabRuntime>,
    pub(crate) rt: tokio::runtime::Handle,
}

/// Result of `vm.exec` (PRD §10.3).
#[derive(Script, Clone)]
pub struct ExecResult {
    pub exit_code: i64,
    pub stdout: String,
    pub stderr: String,
}

/// One guest metrics sample (`vm.stats()` / `container.stats()`, via the
/// vmlab-agent `metrics` feature).
#[derive(Script, Clone)]
pub struct GuestStats {
    pub cpu_pct: f64,
    pub mem_used: i64,
    pub mem_total: i64,
    pub disks: Vec<DiskStat>,
}

/// One host USB device (`lab.usb_devices()`, `vm.usb_attached()`, PRD
/// §5.2.1).
#[derive(Script, Clone)]
#[script(name = "UsbDevice")]
pub struct ScriptUsbDevice {
    /// The selector naming exactly this device, `port:<bus>-<port>` — what
    /// to hand `usb_attach` when vendor and product ids are not unique.
    pub id: String,
    /// Four lowercase hex digits.
    pub vendor_id: String,
    pub product_id: String,
    pub serial: Option<String>,
    /// The kernel's port path, `<bus>-<port>[.<port>...]`.
    pub port: String,
    pub product: Option<String>,
    pub manufacturer: Option<String>,
    /// `lab/vm` holding it, or `none` while it is free.
    pub attached_to: Option<String>,
}

impl ScriptUsbDevice {
    fn of(d: crate::usb::HostDevice, attached_to: Option<String>) -> Self {
        ScriptUsbDevice {
            id: d.port_selector(),
            vendor_id: d.vendor_id,
            product_id: d.product_id,
            serial: d.serial,
            port: d.port,
            product: d.product,
            manufacturer: d.manufacturer,
            attached_to,
        }
    }
}

/// One mounted filesystem in [`GuestStats`].
#[derive(Script, Clone)]
pub struct DiskStat {
    pub mount: String,
    pub used: i64,
    pub total: i64,
}

impl From<crate::labd::vm_agent::MetricsSnapshot> for GuestStats {
    fn from(m: crate::labd::vm_agent::MetricsSnapshot) -> Self {
        GuestStats {
            cpu_pct: m.cpu_pct as f64,
            mem_used: m.mem_used as i64,
            mem_total: m.mem_total as i64,
            disks: m
                .disks
                .into_iter()
                .map(|d| DiskStat {
                    mount: d.mount,
                    used: d.used as i64,
                    total: d.total as i64,
                })
                .collect(),
        }
    }
}

/// An image match: location + score, usable to anchor a relative
/// mouse click (PRD §10.3).
#[derive(Script, Clone)]
#[script(name = "Match")]
pub struct ScriptMatch {
    pub x: i64,
    pub y: i64,
    pub w: i64,
    pub h: i64,
    pub score: f64,
    /// Center point, for `vm.mouse_move(m.cx, m.cy)`.
    pub cx: i64,
    pub cy: i64,
    pub screen_width: i64,
    pub screen_height: i64,
    /// Always empty for an image match.
    pub text: String,
}

/// A regex match in OCR output. Plain-text OCR supplies only the matched text.
#[derive(Script, Clone)]
#[script(name = "TextMatch")]
pub struct ScriptTextMatch {
    pub text: String,
}

impl ScriptMatch {
    fn new(m: vision::Match, (width, height): (u32, u32)) -> Self {
        let (cx, cy) = m.center();
        ScriptMatch {
            x: m.x as i64,
            y: m.y as i64,
            w: m.w as i64,
            h: m.h as i64,
            score: m.score,
            cx: cx as i64,
            cy: cy as i64,
            screen_width: width.into(),
            screen_height: height.into(),
            text: String::new(),
        }
    }
}

/// One declared or inherited identity (`m.logins()`, PRD §19.2).
///
/// The Jarrah rung of §19.2's precedence ladder is *reading* as well as
/// overriding: a provision script creates exactly the account the lab file
/// declares, rather than the password existing in two places that drift. So
/// `password` crosses as it was written — `none` where the author declared
/// none, never an empty string a script would happily pass to `net user`.
///
/// `elevated` and `default` cross **resolved**, because a script asking "is
/// this the default identity" wants the answer vmlab will act on, and a lone
/// machine-declared login is the default without saying so. An inherited
/// login is never the default.
#[derive(Script, Clone)]
#[script(name = "Login")]
pub struct ScriptLogin {
    /// What `--user` and `as_login` select this identity by.
    pub label: String,
    /// The guest account, e.g. `PROBE\dev`.
    pub user: String,
    /// The declared secret, or `none` where the author declared none — never
    /// an empty string a script would pass to `net user` as a password.
    pub password: Option<String>,
    /// Whether the session runs elevated. Elevation is Windows-only (§19.2),
    /// so this is false on a Linux guest, where declaring it is a validation
    /// error and the session is simply whatever the account is.
    pub elevated: bool,
    /// Whether this is the machine's default identity, with the lone-login
    /// rule applied.
    pub default: bool,
    /// `machine` or `template`, without exposing a template login as default.
    pub origin: String,
}

/// Every declared login of one machine, with §19.2's two implicit rules
/// applied: a lone login is the default, and an undeclared `elevated`
/// defaults true on Windows only.
///
/// The guest OS decides the elevation default rather than [`Login::elevated`]
/// doing it alone, or `if login.elevated { … add to Administrators }` would
/// branch true on every Linux login — for a field §19.2 says cannot exist
/// there. A written value always survives, whichever guest reads it.
fn script_logins(logins: &[crate::config::model::Login], os: GuestOs) -> Vec<ScriptLogin> {
    let default = crate::config::model::default_login(logins);
    logins
        .iter()
        .map(|l| ScriptLogin {
            label: l.label.clone(),
            user: l.user.clone(),
            password: l.password.clone(),
            elevated: l.elevated.unwrap_or(os == GuestOs::Windows),
            default: default.is_some_and(|d| std::ptr::eq(d, l)),
            origin: match l.origin {
                crate::config::model::LoginOrigin::Machine => "machine",
                crate::config::model::LoginOrigin::Template => "template",
            }
            .to_string(),
        })
        .collect()
}

/// Event payload for handler scripts (PRD §10.4: handlers receive
/// `(event, lab)`). `data` is the JSON payload as text.
#[derive(Script, Clone)]
#[script(name = "Event")]
pub struct EventData {
    pub name: String,
    pub vm: String,
    pub data: String,
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn estr(e: impl std::fmt::Display) -> String {
    format!("{e:#}")
}

/// One cache per wait. Load in list order so an earlier match still skips
/// unreadable references later in the list.
fn find_in_frame<'a>(
    screen: &image::RgbImage,
    paths: &'a [PathBuf],
    templates: &mut HashMap<&'a PathBuf, image::RgbImage>,
    opts: &vision::MatchOptions,
) -> Result<Option<ScriptMatch>, String> {
    for path in paths {
        let template = match templates.entry(path) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(
                vision::load_screen(path)
                    .map_err(|e| format!("reference image {}: {e:#}", path.display()))?,
            ),
        };
        if let Some(m) = vision::find_template(screen, template, opts) {
            return Ok(Some(ScriptMatch::new(m, screen.dimensions())));
        }
    }
    Ok(None)
}

impl MachineHandle {
    fn block<F, T>(&self, fut: F) -> T
    where
        F: std::future::Future<Output = T>,
    {
        cancel::block_on(&self.rt, fut)
    }

    fn name(&self) -> &str {
        &self.name
    }

    /// Reload can replace or remove a machine between calls.
    fn machine(&self) -> Result<Arc<dyn Machine>, String> {
        self.runtime.machine(self.name()).map_err(estr)
    }

    /// A second handle onto the same machine, whose guest work runs as
    /// `selector` — the Jarrah rung of §19.2's precedence ladder.
    ///
    /// `selector` is a `login {}` label, the account name as an alias, or the
    /// family floor (`SYSTEM` / `root`), which resolves back to the agent
    /// identity. `password` is the pair's other half: the secret for an
    /// account the lab file does not declare, or a rotated one.
    ///
    /// The resolution is [`crate::labd::identity::resolve`] and nothing else,
    /// so a script and `vmlab exec --user` cannot disagree about what a label
    /// names — including the loud failure on a selector nothing matches,
    /// which is what stops a provision from silently writing into
    /// `systemprofile` (§19.2).
    ///
    /// It resolves **here**, not at the call it precedes, because that is what
    /// makes §19.8's guarantee usable: the handle is minted once and every
    /// method on it — `exec`, `copy_to`, `terminal` — lands in the same
    /// user's home, whether or not that profile existed a moment ago.
    ///
    /// **A deliberate divergence from the PRD's spelling.** §10.3 and §19.8
    /// both describe this rung as `opts` on `exec` carrying `user`/`password`.
    /// Jarrah host methods are fixed-arity with no named or optional
    /// arguments and no overloading, so there is no `opts` bag to put them in;
    /// the choice was a second method per arity (`exec_as`, `exec_as_timeout`,
    /// and then one per file verb) or one handle carrying the identity. The
    /// handle wins on the thing §19.8 actually asks for: an identity said once
    /// covers `copy_to` and `terminal` too, and what a provision places in a
    /// login's home is files at least as often as they are commands. The rung, its
    /// resolution and its precedence are unchanged — only where the pair is
    /// written moves.
    fn as_identity(&self, selector: &str, password: Option<&str>) -> Result<MachineHandle, String> {
        let machine = self.machine()?;
        let logon = crate::labd::identity::resolve(
            self.name(),
            &machine.logins(),
            machine.guest_os(),
            Some(selector),
            password,
        )
        .map_err(estr)?;
        Ok(MachineHandle {
            name: self.name.clone(),
            runtime: self.runtime.clone(),
            rt: self.rt.clone(),
            // Shared, not fresh: it is one machine and one pointer, so a
            // `mouse_move` on either handle is the position the other clicks.
            last_pointer: self.last_pointer.clone(),
            ref_base: self.ref_base.clone(),
            first_boot_gated: self.first_boot_gated,
            template_first_boot: self.template_first_boot,
            logon,
            run: self.run,
            output: self.output.clone(),
        })
    }

    /// `m.ocr()`, `m.ocr_region()` and `m.ocr_opts()`: one capture, read.
    fn ocr(&self, req: ocr::OcrRequest) -> Result<String, String> {
        self.block(self.display()?.ocr(req.region, &req.options))
            .map_err(estr)
    }

    /// `m.wait_for_text()` and `m.wait_for_text_opts()`: OCR the screen once
    /// a second until `pattern` matches or `timeout_secs` runs out.
    fn wait_for_text(
        &self,
        pattern: &str,
        timeout_secs: i64,
        req: ocr::OcrRequest,
    ) -> Result<ScriptTextMatch, String> {
        let timeout = script_timeout(timeout_secs, 0)?;
        let display = self.display()?;
        let re = regex::Regex::new(pattern).map_err(|e| format!("bad pattern: {e}"))?;
        let result = self.block(wait_for_text_match(&re, timeout, || {
            display.ocr(req.region, &req.options)
        }));
        let text = result.map_err(estr)?.ok_or_else(|| {
            format!(
                "timed out after {timeout_secs}s waiting for /{pattern}/ on {}",
                self.name()
            )
        })?;
        Ok(ScriptTextMatch { text })
    }

    /// `m.record(path, opts)` (§11.1): start recording this machine's
    /// console. An empty `path` takes the lab's default; a relative one is
    /// against the lab root. The recording belongs to this script's run, so
    /// the daemon finalises it when the run ends if the script does not.
    fn record(
        &self,
        path: &str,
        opts: &std::collections::HashMap<String, String>,
    ) -> Result<record::RecordingHandle, String> {
        let options = record::parse_opts(opts)?;
        if client_paths::Client::of(&self.runtime.root).is_none()
            && client_paths::Client::of(&self.ref_base).is_some()
        {
            return Err("recording a template build on a server is unsupported".into());
        }
        let path = if path.is_empty() {
            None
        } else {
            let abs = client_paths::resolve(&self.runtime.root, path.as_ref());
            Some(abs.display().to_string())
        };
        let runtime = self.runtime.clone();
        let machine = self.name().to_string();
        let run = self.run;
        let started = self
            .block(async move {
                runtime
                    .record_start(&machine, path.as_deref(), &options, Some(run))
                    .await
            })
            .map_err(estr)?;
        Ok(record::RecordingHandle {
            machine: started.machine,
            path: started.path.display().to_string(),
            runtime: self.runtime.clone(),
            rt: self.rt.clone(),
        })
    }

    /// An attachment as the record a script sees, holder spelled `lab/vm`.
    fn usb_record(&self, a: crate::usb::Attachment) -> ScriptUsbDevice {
        let holder = format!("{}/{}", self.runtime.name, a.machine);
        ScriptUsbDevice::of(a.device, Some(holder))
    }

    fn usb_attach(&self, selector: &str, force: bool) -> Result<ScriptUsbDevice, String> {
        if self.template_first_boot {
            return Err(format!(
                "template first-boot scripts cannot attach host USB devices to \"{}\". \
                 Use a lab provision or vmlab usb attach instead.",
                self.name()
            ));
        }
        let runtime = self.runtime.clone();
        let machine = self.name().to_string();
        let selector = selector.to_string();
        let a = self
            .block(async move { runtime.usb_attach(&machine, &selector, force).await })
            .map_err(estr)?;
        Ok(self.usb_record(a))
    }

    fn usb_detach(&self, selector: Option<&str>) -> Result<(), String> {
        let runtime = self.runtime.clone();
        let machine = self.name().to_string();
        let selector = selector.map(str::to_string);
        self.block(async move { runtime.usb_detach(&machine, selector.as_deref()).await })
            .map(|_| ())
            .map_err(estr)
    }

    /// Relative local paths resolve against the running script's directory. In the
    /// lab of a client all of them mean the client, also in a build of a template,
    /// whose own root is on the server.
    fn resolve_ref(&self, path: &str) -> PathBuf {
        let of = client_paths::Client::of;
        let client = of(&self.runtime.root).or_else(|| of(&self.ref_base));
        client_paths::resolve_for(client.as_ref(), &self.ref_base, path.as_ref())
    }

    // A bundled provision can live in the server's template store. Only
    // reads may be relative to that directory.
    fn result_path(&self, path: &str) -> PathBuf {
        client_paths::script_result(&self.runtime.root, &self.ref_base, path.as_ref())
    }

    /// This machine's framebuffer, or an error naming the capability.
    ///
    /// The gate is the capability probe, never the machine kind: the day a
    /// container reports a display, every screen method below works on it
    /// unchanged. The message says what this machine does not offer, not what
    /// its kind could never have.
    fn display(&self) -> Result<Display, String> {
        self.machine()?
            .display()
            .ok_or_else(|| format!("machine `{}` has no display", self.name()))
    }

    /// `exec` / `exec_timeout` over the vmlab-agent transport (streamed,
    /// captured output).
    fn exec(
        &self,
        cmd: String,
        args: Vec<String>,
        timeout: Duration,
    ) -> Result<ExecResult, String> {
        self.block(async {
            let agent = self.machine()?.agent().await.map_err(estr)?;
            let mut argv = vec![cmd];
            argv.extend(args);
            let r = agent
                .exec(argv, vec![], None, None, timeout, self.logon.clone())
                .await
                .map_err(estr)?;
            Ok(ExecResult {
                exit_code: r.exit_code as i64,
                stdout: String::from_utf8_lossy(&r.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&r.stderr).into_owned(),
            })
        })
    }

    fn match_opts(threshold: f64, region: Vec<i64>) -> Result<vision::MatchOptions, String> {
        vision::validate_threshold(threshold)?;
        let region = match region.as_slice() {
            [] => None,
            [x, y, w, h] => Some(region_coordinates([*x, *y, *w, *h])),
            _ => {
                return Err(format!(
                    "region needs [x, y, w, h], got {} elements",
                    region.len()
                ));
            }
        };
        Ok(vision::MatchOptions { threshold, region })
    }

    fn find_once<'a>(
        &self,
        paths: &'a [PathBuf],
        templates: &mut HashMap<&'a PathBuf, image::RgbImage>,
        opts: &vision::MatchOptions,
    ) -> Result<Option<ScriptMatch>, String> {
        let display = self.display()?;
        let screen = self.block(display.grab()).map_err(estr)?;
        find_in_frame(&screen, paths, templates, opts)
    }

    fn wait_for(
        &self,
        refs: &[String],
        threshold: f64,
        region: Vec<i64>,
        timeout_secs: i64,
        interval_ms: i64,
    ) -> Result<ScriptMatch, String> {
        let opts = Self::match_opts(threshold, region)?;
        let timeout = script_timeout(timeout_secs, 0)?;
        let deadline = std::time::Instant::now() + timeout;
        let paths: Vec<_> = refs.iter().map(|r| self.resolve_ref(r)).collect();
        let mut templates = HashMap::new();
        loop {
            if let Some(m) = self.find_once(&paths, &mut templates, &opts)? {
                return Ok(m);
            }
            if std::time::Instant::now() >= deadline {
                return Err(format!(
                    "timed out after {timeout_secs}s waiting for {:?} on {}",
                    refs,
                    self.name()
                ));
            }
            cancel::sleep(
                "interval_ms",
                Duration::from_millis(interval_ms.max(50) as u64),
            )?;
        }
    }
}

impl LabHandle {
    fn handle_for(&self, machine: Arc<dyn Machine>) -> MachineHandle {
        let first_boot_gated = self.owns_first_boot(machine.name());
        MachineHandle {
            name: machine.name().to_string(),
            runtime: self.runtime.clone(),
            rt: self.rt.clone(),
            last_pointer: self
                .pointers
                .lock_recover()
                .entry(machine.name().to_owned())
                .or_default()
                .clone(),
            ref_base: self.ref_base.clone(),
            first_boot_gated,
            template_first_boot: self.owner.as_ref().is_some_and(|owner| owner.first_boot),
            // The agent identity, which is what everything vmlab does on its
            // own behalf keeps (§19.2). A script asks for another by name.
            logon: None,
            run: self.run,
            output: self.output.clone(),
        }
    }
}

// ---------------------------------------------------------------------------
// Module registration
// ---------------------------------------------------------------------------

fn script_duration(argument: &str, duration: Duration) -> Result<Duration, String> {
    // Bound the wait even when the platform's clock can represent it.
    const MAX_SCRIPT_DURATION: Duration = Duration::from_secs(365 * 24 * 60 * 60);
    if duration > MAX_SCRIPT_DURATION {
        return Err(format!(
            "{argument} of {duration:?} exceeds the maximum of 365 days"
        ));
    }
    Ok(duration)
}

fn script_timeout(timeout_secs: i64, minimum_secs: i64) -> Result<Duration, String> {
    script_duration(
        "timeout_secs",
        Duration::from_secs(timeout_secs.max(minimum_secs) as u64),
    )
}

/// Build the `lab` host module (PRD §10). All state rides inside the opaque
/// handles, so the same module serves compile-checking and live execution.
pub fn lab_module() -> Module {
    let mut m = Module::new("vmlab");
    m.doc("vmlab lab/VM/segment API (PRD §10)");

    m.fn_("sleep_ms", |ms: i64| {
        Fault(
            cancel::sleep("sleep_ms", Duration::from_millis(ms.max(0) as u64))
                .map_err(HostError::msg),
        )
    });

    // Host environment variable, or "" when unset. Lets build/provision
    // scripts carry operator toggles (e.g. VMLAB_SKIP_UPDATES=1 for fast
    // test template builds) without schema changes.
    m.fn_("env", |name: &str| -> String {
        std::env::var(name).unwrap_or_default()
    });

    // The TempleOS agent as text to type at its shell (PRD §7.4): TempleOS
    // reads no ISO 9660 and has no network, so a template's provision lands
    // the agent with `vm.type_text_paced(vmlab::templeos_agent_script(), 40)`.
    m.fn_("templeos_agent_script", || -> Result<String, String> {
        let asset =
            crate::agent_asset::ensure_agent_asset(crate::agent_asset::AgentOs::TempleOs, "x86_64")
                .map_err(|e| format!("{e:#}"))?;
        let src = String::from_utf8(asset.read().map_err(|e| format!("{e:#}"))?)
            .map_err(|_| "the TempleOS agent source is not UTF-8".to_string())?;
        Ok(crate::agent_asset::templeos_typescript(&src))
    });

    // -- Lab (§10.1) ---------------------------------------------------------
    m.ty::<LabHandle>()
        .method("name", |l: &LabHandle| l.runtime.name.clone())
        .method("log", |l: &LabHandle, msg: &str| {
            (l.output)(format!("{msg}\n"));
        })
        .method(
            "machine",
            |l: &LabHandle, name: &str| -> Result<MachineHandle, String> {
                Ok(l.handle_for(l.runtime.machine(name).map_err(estr)?))
            },
        )
        .method("machines", |l: &LabHandle| -> Vec<MachineHandle> {
            l.runtime.machines().map(|m| l.handle_for(m)).collect()
        })
        // `vm` and `container` are `machine` with a kind check, kept because
        // they read well in a script that knows what it declared — and because
        // the error ("x is a container") is a better one than "no such
        // machine". The handle they return is the same.
        .method(
            "vm",
            |l: &LabHandle, name: &str| -> Result<MachineHandle, String> {
                let m = l.runtime.machine(name).map_err(estr)?;
                if m.kind() != MachineKind::Vm {
                    return Err(format!("\"{name}\" is a container — use lab.container()"));
                }
                Ok(l.handle_for(m))
            },
        )
        .method(
            "this_vm",
            |l: &LabHandle| -> Result<MachineHandle, String> {
                let owner = l.owner.as_ref().ok_or(
                    "this_vm() is only available inside a machine's own provision or a template \
                 first-boot script",
                )?;
                Ok(l.handle_for(l.runtime.machine(&owner.vm).map_err(estr)?))
            },
        )
        .method("vms", |l: &LabHandle| -> Vec<MachineHandle> {
            l.runtime
                .machines()
                .filter(|m| m.kind() == MachineKind::Vm)
                .map(|m| l.handle_for(m))
                .collect()
        })
        .method(
            "container",
            |l: &LabHandle, name: &str| -> Result<MachineHandle, String> {
                let m = l.runtime.machine(name).map_err(estr)?;
                if m.kind() != MachineKind::Container {
                    return Err(format!("\"{name}\" is a vm — use lab.vm()"));
                }
                Ok(l.handle_for(m))
            },
        )
        // Host USB devices, each with the machine holding it (§5.2.1).
        .method(
            "usb_devices",
            |l: &LabHandle| -> Result<Vec<ScriptUsbDevice>, String> {
                let listed = cancel::block_on(&l.rt, l.runtime.usb_devices()).map_err(estr)?;
                Ok(listed
                    .into_iter()
                    .map(|d| ScriptUsbDevice::of(d.device, d.attached_to))
                    .collect())
            },
        )
        .method("containers", |l: &LabHandle| -> Vec<MachineHandle> {
            l.runtime
                .machines()
                .filter(|m| m.kind() == MachineKind::Container)
                .map(|m| l.handle_for(m))
                .collect()
        })
        .method(
            "segment",
            |l: &LabHandle, name: &str| -> Result<SegmentHandle, String> {
                let exists = cancel::block_on(&l.rt, async {
                    l.runtime.network.lock().await.segments.contains_key(name)
                });
                if !exists {
                    return Err(format!(
                        "no segment \"{name}\" in lab \"{}\"",
                        l.runtime.name
                    ));
                }
                Ok(SegmentHandle {
                    segment: name.to_string(),
                    runtime: l.runtime.clone(),
                    rt: l.rt.clone(),
                })
            },
        );

    // -- Segment (§10.2) -----------------------------------------------------
    m.ty::<SegmentHandle>()
        .method("name", |s: &SegmentHandle| s.segment.clone())
        .method(
            "dns_set",
            |s: &SegmentHandle, name: String, ip: String| -> Result<i64, String> {
                let ip: std::net::Ipv4Addr = ip.parse().map_err(|_| format!("bad IP `{ip}`"))?;
                s.with_zone(|z| z.set_static(&name, ip) as i64)
            },
        )
        .method(
            "dns_sinkhole",
            |s: &SegmentHandle, pattern: &str| -> Result<i64, String> {
                s.with_zone(|z| {
                    z.add_sinkhole(pattern, crate::config::model::SinkholeMode::Nxdomain) as i64
                })
            },
        )
        .method(
            "dns_clear",
            |s: &SegmentHandle, rule_id: i64| -> Result<bool, String> {
                s.with_zone(|z| z.remove_rule(rule_id as u64))
            },
        )
        .method(
            "block",
            |s: &SegmentHandle, cidr: &str| -> Result<i64, String> {
                s.rule_block(cidr, None, None)
            },
        )
        .method(
            "block_port",
            |s: &SegmentHandle, cidr: String, proto: String, port: i64| -> Result<i64, String> {
                s.rule_block(&cidr, Some(&proto), Some(port))
            },
        )
        .method(
            "unblock",
            |s: &SegmentHandle, rule_id: i64| -> Result<bool, String> { s.rule_remove(rule_id) },
        )
        .method(
            "redirect",
            |s: &SegmentHandle, from: String, to: String| -> Result<i64, String> {
                s.rule_redirect(&from, &to)
            },
        )
        .method(
            "forward",
            |s: &SegmentHandle,
             host_port: i64,
             vm: String,
             guest_port: i64|
             -> Result<i64, String> { s.add_forward(host_port, &vm, guest_port) },
        )
        .method(
            "route_to",
            |s: &SegmentHandle, other: &str| -> Result<(), String> { s.route_to(other, true) },
        )
        .method(
            "unroute_to",
            |s: &SegmentHandle, other: &str| -> Result<(), String> { s.route_to(other, false) },
        )
        .method("rules", |s: &SegmentHandle| -> Result<String, String> {
            s.rules_json()
        });

    // -- Machine (§10.3, §16, §18) --------------------------------------------
    //
    // One surface for every machine. What a machine cannot do is reported at
    // call time and names the capability, so a script written against a VM
    // runs against a container and fails — if it fails at all — for a reason a
    // lab author can act on.
    m.ty::<MachineHandle>()
        .method("name", |h: &MachineHandle| h.name().to_string())
        .method("kind", |h: &MachineHandle| -> Fault<String> {
            Fault(h.machine().map_err(HostError::msg).map(|machine| {
                match machine.kind() {
                    MachineKind::Vm => "vm",
                    MachineKind::Container => "container",
                }
                .into()
            }))
        })
        // Lifecycle / state
        .method("start", |h: &MachineHandle| -> Result<(), String> {
            let runtime = h.runtime.clone();
            let name = h.name().to_string();
            let output = h.output.clone();
            h.block(async move {
                runtime.start_machine(&name).await?;
                runtime.run_owed_first_boot(&name, &output).await
            })
            .map_err(estr)
        })
        // Through the lab, so that no start of the machine crosses the stop.
        .method("stop", |h: &MachineHandle| -> Result<(), String> {
            let runtime = h.runtime.clone();
            let name = h.name().to_string();
            h.block(async move { runtime.stop_machine_alone(&name, false).await })
                .map_err(estr)
        })
        .method("stop_force", |h: &MachineHandle| -> Result<(), String> {
            let runtime = h.runtime.clone();
            let name = h.name().to_string();
            h.block(async move { runtime.stop_machine_alone(&name, true).await })
                .map_err(estr)
        })
        .method("restart", |h: &MachineHandle| -> Result<(), String> {
            let runtime = h.runtime.clone();
            let name = h.name().to_string();
            let output = h.output.clone();
            h.block(async move { runtime.restart_machine(&name, false, &output).await })
                .map_err(estr)
        })
        // Clean QMP `quit`: exits QEMU *gracefully*, flushing block-device
        // caches first (unlike stop_force's SIGKILL). For guests with no ACPI
        // (DOS, Win 3.x) this is the only way to seal a consistent disk — a
        // SIGKILL can drop unflushed qcow2 writes and leave it unbootable.
        .method("poweroff", |h: &MachineHandle| -> Result<(), String> {
            h.block(h.machine()?.poweroff()).map_err(estr)
        })
        // Force the medium out of the install CD-ROM (the `cdrom =` drive, a
        // template build's `source "iso"`) and no other drive, so an installer
        // that reboots from CD falls through to the disk. Out until QEMU
        // restarts; a guest reboot keeps it out.
        .method("eject_cdrom", |h: &MachineHandle| -> Result<(), String> {
            h.block(h.machine()?.eject_cdrom()).map_err(estr)
        })
        // The power state's own wire spelling — `suspended` included, for a
        // guest that went to sleep — so a script reads what `status` shows.
        .method("state", |h: &MachineHandle| {
            Fault(
                h.machine()
                    .map(|machine| h.block(machine.state()).to_string())
                    .map_err(HostError::msg),
            )
        })
        // Readiness. Inside the machine's own first-boot provision the ready
        // flag is deferred until that script returns, so these mean "does the
        // agent answer right now" there (see `MachineHandle::first_boot_gated`)
        // — a live signal the script can use to watch its own guest reboot —
        // and full readiness everywhere else.
        .method("is_ready", |h: &MachineHandle| {
            Fault(h.machine().map_err(HostError::msg).map(|machine| {
                if h.first_boot_gated {
                    h.block(machine.agent_answering())
                } else {
                    h.block(machine.is_ready())
                }
            }))
        })
        .method(
            "wait_ready",
            |h: &MachineHandle, timeout_secs: i64| -> Result<(), String> {
                let timeout = script_timeout(timeout_secs, 0)?;
                let machine = h.machine()?;
                if h.first_boot_gated {
                    h.block(machine.wait_agent_answering(timeout)).map_err(estr)
                } else {
                    h.block(machine.wait_ready(timeout)).map_err(estr)
                }
            },
        )
        // Healthy = the healthcheck's latest verdict; a machine declaring none
        // counts as healthy once it is ready.
        .method("is_healthy", |h: &MachineHandle| {
            Fault(
                h.machine()
                    .map(|machine| h.block(machine.is_healthy()))
                    .map_err(HostError::msg),
            )
        })
        // The live agent probe, ungated: goes false while the guest is down or
        // mid-reboot even though the sticky ready flag stays set. What a build
        // provision needs to watch an in-guest reboot it requested (`is_ready`
        // outside first-boot never drops while QEMU runs).
        .method("agent_answering", |h: &MachineHandle| {
            Fault(
                h.machine()
                    .map(|machine| h.block(machine.agent_answering()))
                    .map_err(HostError::msg),
            )
        })
        // The reboot signal `agent_answering` cannot give: a guest that
        // reboots between two pings answers the next one through the new
        // boot's agent. Compare boot identities instead.
        .method("boot_id", |h: &MachineHandle| -> Result<String, String> {
            h.block(h.machine()?.boot_id()).map_err(estr)
        })
        // Until the boot identity differs from `since`, then until the machine
        // is ready again — in the same sense `wait_ready` means here — inside
        // one budget.
        .method(
            "wait_rebooted",
            |h: &MachineHandle, since: String, timeout_secs: i64| -> Result<(), String> {
                let timeout = script_timeout(timeout_secs, 0)?;
                let deadline = tokio::time::Instant::now() + timeout;
                let machine = h.machine()?;
                h.block(async {
                    machine.wait_rebooted(&since, timeout).await?;
                    let left = deadline.saturating_duration_since(tokio::time::Instant::now());
                    if h.first_boot_gated {
                        machine.wait_agent_answering(left).await
                    } else {
                        machine.wait_ready(left).await
                    }
                })
                .map_err(estr)
            },
        )
        .method(
            "wait_shutdown",
            |h: &MachineHandle, timeout_secs: i64| -> Result<(), String> {
                h.block(
                    h.machine()?
                        .wait_state(PowerState::Stopped, script_timeout(timeout_secs, 0)?),
                )
                .map_err(estr)
            },
        )
        .method("ip", |h: &MachineHandle| -> Result<String, String> {
            h.block(h.machine()?.guest_ip(None)).map_err(estr)
        })
        .method(
            "ip_nic",
            |h: &MachineHandle, nic: i64| -> Result<String, String> {
                h.block(h.machine()?.guest_ip(Some(nic.max(0) as usize)))
                    .map_err(estr)
            },
        )
        // Snapshots (§10.3, §18) — routed through the runtime so records,
        // events and pin-guarding stay in one place.
        .method(
            "snapshot",
            |h: &MachineHandle, name: &str| -> Result<(), String> {
                let runtime = h.runtime.clone();
                let machine = h.name().to_string();
                let snap = name.to_string();
                h.block(async move { runtime.snapshot(&machine, &snap).await })
                    .map(|_| ())
                    .map_err(estr)
            },
        )
        .method(
            "restore",
            |h: &MachineHandle, name: &str| -> Result<(), String> {
                let runtime = h.runtime.clone();
                let machine = h.name().to_string();
                let snap = name.to_string();
                h.block(async move { runtime.restore(&machine, &snap, false).await })
                    .map(|_warnings| ())
                    .map_err(estr)
            },
        )
        // §19.6's explicit discard flag, as its own verb rather than as a
        // second argument to `restore`. Two reasons, both about the flag being
        // *asked for*: a boolean argument reads as `m.restore("clean", true)`
        // at the call site, which says nothing about what the `true` destroys;
        // and a `restore` that took one silently would be the destruction the
        // flag exists to prevent, one typo away.
        .method(
            "restore_discarding_workspace",
            |h: &MachineHandle, name: &str| -> Result<(), String> {
                let runtime = h.runtime.clone();
                let machine = h.name().to_string();
                let snap = name.to_string();
                h.block(async move { runtime.restore(&machine, &snap, true).await })
                    .map(|_warnings| ())
                    .map_err(estr)
            },
        )
        .method(
            "snapshots",
            |h: &MachineHandle| -> Result<Vec<String>, String> {
                let runtime = h.runtime.clone();
                let machine = h.name().to_string();
                let val = h
                    .block(async move { runtime.snapshots(&machine).await })
                    .map_err(estr)?;
                Ok(val
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter(|s| s["pending"].as_bool() != Some(true))
                            .filter_map(|s| s["name"].as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default())
            },
        )
        .method(
            "delete_snapshot",
            |h: &MachineHandle, name: &str| -> Result<(), String> {
                let runtime = h.runtime.clone();
                let machine = h.name().to_string();
                let snap = name.to_string();
                h.block(async move { runtime.delete_snapshot(&machine, &snap).await })
                    .map_err(estr)
            },
        )
        // Input (§10.3) — the Display capability.
        .method(
            "send_keys",
            |h: &MachineHandle, chord: &str| -> Result<(), String> {
                h.block(h.display()?.send_keys(chord)).map_err(estr)
            },
        )
        .method(
            "type_text",
            |h: &MachineHandle, text: &str| -> Result<(), String> {
                h.block(h.display()?.type_text(text, 35)).map_err(estr)
            },
        )
        .method(
            "type_text_paced",
            |h: &MachineHandle, text: String, delay_ms: i64| -> Result<(), String> {
                let delay_ms = delay_ms.max(0) as u64;
                script_duration("delay_ms", Duration::from_millis(delay_ms))?;
                h.block(h.display()?.type_text(&text, delay_ms))
                    .map_err(estr)
            },
        )
        .method(
            "mouse_move",
            |h: &MachineHandle, x: i64, y: i64| -> Result<(), String> {
                let display = h.display()?;
                h.block(display.mouse_move(x, y)).map_err(estr)?;
                *h.last_pointer.lock_recover() = PointerTarget {
                    at: (x, y),
                    frame: None,
                };
                Ok(())
            },
        )
        .method(
            "mouse_click",
            |h: &MachineHandle, button: &str| -> Result<(), String> {
                let display = h.display()?;
                let target = *h.last_pointer.lock_recover();
                h.block(display.click_at(button, Some(target.at), target.frame))
                    .map_err(estr)
            },
        )
        .method(
            "mouse_click_match",
            |h: &MachineHandle, m: ScriptMatch, button: String| -> Result<(), String> {
                if !(0..m.screen_width).contains(&m.cx) || !(0..m.screen_height).contains(&m.cy) {
                    return Err("match centre outside screen".into());
                }
                let target = PointerTarget {
                    at: (m.cx, m.cy),
                    frame: Some((
                        u32::try_from(m.screen_width).map_err(estr)?,
                        u32::try_from(m.screen_height).map_err(estr)?,
                    )),
                };
                let display = h.display()?;
                h.block(display.click_at(&button, Some(target.at), target.frame))
                    .map_err(estr)?;
                *h.last_pointer.lock_recover() = target;
                Ok(())
            },
        )
        .method(
            "mouse_drag",
            |h: &MachineHandle, x1: i64, y1: i64, x2: i64, y2: i64| -> Result<(), String> {
                let display = h.display()?;
                h.block(display.mouse_drag(x1, y1, x2, y2)).map_err(estr)?;
                *h.last_pointer.lock_recover() = PointerTarget {
                    at: (x2, y2),
                    frame: None,
                };
                Ok(())
            },
        )
        // Screen (§10.3) — the Display capability.
        .method(
            "screenshot",
            |h: &MachineHandle, path: &str| -> Result<String, String> {
                let display = h.display()?;
                let out = if path.is_empty() {
                    let root = if client_paths::Client::of(&h.runtime.root).is_some() {
                        &h.runtime.root
                    } else {
                        &h.ref_base
                    };
                    let dir =
                        client_paths::results(root, &h.runtime.lab_local).join(SCREENSHOT_DIR);
                    dir.join(format!(
                        "{}-{}.png",
                        h.name(),
                        chrono::Utc::now().format("%Y%m%dT%H%M%S%.3f")
                    ))
                } else {
                    h.result_path(path)
                };
                h.block(display.screenshot(&out)).map_err(estr)?;
                Ok(client_paths::visible(&out).display().to_string())
            },
        )
        .method(
            "record",
            |h: &MachineHandle,
             path: String,
             opts: std::collections::HashMap<String, String>|
             -> Result<record::RecordingHandle, String> { h.record(&path, &opts) },
        )
        .method(
            "wait_for_image",
            |h: &MachineHandle, image: String, timeout_secs: i64| -> Result<ScriptMatch, String> {
                h.wait_for(&[image], 0.9, vec![], timeout_secs, 1000)
            },
        )
        .method(
            "wait_for_image_opts",
            |h: &MachineHandle,
             image: String,
             timeout_secs: i64,
             threshold: f64,
             region: Vec<i64>|
             -> Result<ScriptMatch, String> {
                h.wait_for(&[image], threshold, region, timeout_secs, 1000)
            },
        )
        .method(
            "wait_for_any",
            |h: &MachineHandle,
             images: Vec<String>,
             timeout_secs: i64|
             -> Result<ScriptMatch, String> {
                h.wait_for(&images, 0.9, vec![], timeout_secs, 1000)
            },
        )
        .method(
            "find_image",
            |h: &MachineHandle, image: &str| -> Result<Option<ScriptMatch>, String> {
                let opts = MachineHandle::match_opts(0.9, vec![])?;
                h.find_once(&[h.resolve_ref(image)], &mut HashMap::new(), &opts)
            },
        )
        .method("ocr", |h: &MachineHandle| -> Result<String, String> {
            h.ocr(ocr::OcrRequest::default())
        })
        .method(
            "ocr_region",
            |h: &MachineHandle, region: Vec<i64>| -> Result<String, String> {
                let opts = MachineHandle::match_opts(0.9, region)?;
                h.ocr(ocr::OcrRequest {
                    region: opts.region,
                    ..Default::default()
                })
            },
        )
        .method(
            "ocr_opts",
            |h: &MachineHandle,
             opts: std::collections::HashMap<String, String>|
             -> Result<String, String> { h.ocr(ocr::parse_opts(&opts)?) },
        )
        .method(
            "wait_for_text",
            |h: &MachineHandle,
             pattern: String,
             timeout_secs: i64|
             -> Result<ScriptTextMatch, String> {
                h.wait_for_text(&pattern, timeout_secs, ocr::OcrRequest::default())
            },
        )
        .method(
            "wait_for_text_opts",
            |h: &MachineHandle,
             pattern: String,
             timeout_secs: i64,
             opts: std::collections::HashMap<String, String>|
             -> Result<ScriptTextMatch, String> {
                h.wait_for_text(&pattern, timeout_secs, ocr::parse_opts(&opts)?)
            },
        )
        // Guest agent (§10.3). Exec and file transfer ride the vmlab-agent
        // channel (streamed, no polling, no base64); guests from pre-agent
        // templates have no exec transport at all.
        .method(
            "exec",
            |h: &MachineHandle, cmd: String, args: Vec<String>| -> Result<ExecResult, String> {
                h.exec(cmd, args, Duration::from_secs(120))
            },
        )
        .method(
            "exec_timeout",
            |h: &MachineHandle,
             cmd: String,
             args: Vec<String>,
             timeout_secs: i64|
             -> Result<ExecResult, String> {
                h.exec(cmd, args, script_timeout(timeout_secs, 1)?)
            },
        )
        .method(
            "copy_to",
            |h: &MachineHandle, local: String, guest_path: String| -> Result<(), String> {
                let src = h.resolve_ref(&local);
                h.block(async {
                    let agent = h.machine()?.agent().await.map_err(estr)?;
                    agent
                        .push_file_as(&src, &guest_path, None, h.logon.clone())
                        .await
                        .map(|_| ())
                        .map_err(estr)
                })
            },
        )
        .method(
            "copy_from",
            |h: &MachineHandle, guest_path: String, local: String| -> Result<(), String> {
                let machine = h.machine()?;
                let out = h.result_path(&local);
                h.block(async {
                    let agent = machine.agent().await.map_err(estr)?;
                    agent
                        .pull_file_as(&guest_path, &out, h.logon.clone())
                        .await
                        .map(|_| ())
                        .map_err(estr)
                })
            },
        )
        // Console log: a container's captured stdout/stderr, a VM's serial log.
        .method(
            "logs",
            |h: &MachineHandle, lines: i64| -> Result<String, String> {
                match h.machine()?.console_log(lines.max(0) as usize) {
                    Some(r) => r.map_err(estr),
                    None => Err(format!("machine `{}` has no console log", h.name())),
                }
            },
        )
        // Interactive terminal (send/expect; vmlab-agent `terminal` feature).
        .method(
            "terminal",
            |h: &MachineHandle| -> Result<terminal::TerminalHandle, String> {
                let session = h.block(async {
                    let agent = h.machine()?.agent().await.map_err(estr)?;
                    agent
                        .open_terminal(
                            terminal::SCRIPT_COLS,
                            terminal::SCRIPT_ROWS,
                            None,
                            vec![],
                            h.logon.clone(),
                        )
                        .await
                        .map_err(estr)
                })?;
                Ok(terminal::TerminalHandle::new(
                    h.name().to_string(),
                    h.rt.clone(),
                    session,
                ))
            },
        )
        // Host USB passthrough (§5.2.1). `force` is its own verb, as
        // `restore_discarding_workspace` is: Jarrah has no optional
        // arguments, and `usb_attach(sel, true)` would not say what the
        // `true` overrides — taking the host's keyboard, mouse or mounted
        // disk away.
        .method(
            "usb_attach",
            |h: &MachineHandle, selector: &str| -> Result<ScriptUsbDevice, String> {
                h.usb_attach(selector, false)
            },
        )
        .method(
            "usb_attach_force",
            |h: &MachineHandle, selector: &str| -> Result<ScriptUsbDevice, String> {
                h.usb_attach(selector, true)
            },
        )
        .method(
            "usb_detach",
            |h: &MachineHandle, selector: &str| -> Result<(), String> {
                h.usb_detach(Some(selector))
            },
        )
        .method(
            "usb_detach_all",
            |h: &MachineHandle| -> Result<(), String> { h.usb_detach(None) },
        )
        .method(
            "usb_attached",
            |h: &MachineHandle| -> Result<Vec<ScriptUsbDevice>, String> {
                let runtime = h.runtime.clone();
                let machine = h.name().to_string();
                let attached = h
                    .block(async move { runtime.usb_attached(Some(&machine)).await })
                    .map_err(estr)?;
                Ok(attached.into_iter().map(|a| h.usb_record(a)).collect())
            },
        )
        .method("logins", |h: &MachineHandle| {
            Fault(
                h.machine()
                    .map(|machine| script_logins(&machine.logins(), machine.guest_os()))
                    .map_err(HostError::msg),
            )
        })
        // Identity (§19.2's Jarrah rung). Both return a second handle onto
        // the same machine rather than switching this one, so the identity is
        // said once and every call on the result carries it — which is what
        // §19.8's "a provision step can address the dev login's home before
        // that user has ever logged on" is spelled as.
        .method(
            "as_login",
            |h: &MachineHandle, selector: String| -> Result<MachineHandle, String> {
                h.as_identity(&selector, None)
            },
        )
        .method(
            "as_account",
            |h: &MachineHandle, user: String, password: String| -> Result<MachineHandle, String> {
                h.as_identity(&user, Some(&password))
            },
        )
        .method("stats", |h: &MachineHandle| -> Result<GuestStats, String> {
            h.block(async {
                let agent = h.machine()?.agent().await.map_err(estr)?;
                agent
                    .stats(Duration::from_secs(10))
                    .await
                    .map(GuestStats::from)
                    .map_err(estr)
            })
        });

    // -- Terminal sessions (send/expect) ---------------------------------------
    m.ty::<record::RecordingHandle>()
        .method(
            "stop",
            |r: &record::RecordingHandle| -> Result<String, String> { r.stop() },
        )
        .method("path", |r: &record::RecordingHandle| -> String { r.path() });

    m.ty::<terminal::TerminalHandle>()
        .method(
            "send",
            |t: &terminal::TerminalHandle, text: String| -> Result<(), String> { t.send(&text) },
        )
        .method(
            "send_line",
            |t: &terminal::TerminalHandle, text: String| -> Result<(), String> {
                t.send_line(&text)
            },
        )
        .method("read", |t: &terminal::TerminalHandle| -> String {
            t.read()
        })
        .method(
            "expect",
            |t: &terminal::TerminalHandle,
             pattern: String,
             timeout_secs: i64|
             -> Result<String, String> { t.expect(&pattern, timeout_secs) },
        )
        .method(
            "resize",
            |t: &terminal::TerminalHandle, cols: i64, rows: i64| -> Result<(), String> {
                t.resize(cols, rows)
            },
        )
        .method("close", |t: &terminal::TerminalHandle| t.close());

    m
}

/// Build the full Jarrah context for compiling and running lab scripts.
pub fn context() -> Context {
    let context = Context::new()
        .module(lab_module())
        .register_type::<ExecResult>()
        .register_type::<ScriptMatch>()
        .register_type::<ScriptTextMatch>()
        .register_type::<EventData>()
        .register_type::<GuestStats>()
        .register_type::<DiskStat>()
        .register_type::<ScriptLogin>()
        // The name of `Machine` in older scripts.
        .alias_type::<MachineHandle>("Vm");
    // Every host call is a point where a cancelled run stops.
    let mut registry = context.registry().clone();
    for entry in &mut registry.host_fns {
        let imp = entry.imp.clone();
        entry.imp = Arc::new(move |ctx: &mut dyn HostCtx, args: Vec<Value>| {
            cancel::check();
            imp.call(ctx, args)
        });
    }
    Context::from_registry(registry)
}

#[derive(Clone, Copy)]
pub enum ScriptEntry {
    Main,
    Handler,
}

impl ScriptEntry {
    fn name(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Handler => "handle",
        }
    }
}

/// Compile a script and check the signature vmlab will call (PRD §5.1).
pub fn check_script_entry(source: &str, entry: ScriptEntry) -> Result<(), String> {
    let mut unit = context().compile(source).map_err(runner::compile_error)?;
    check_compiled_entry(&mut unit, entry)
}

fn check_compiled_entry(unit: &mut jarrah::CompiledUnit, entry: ScriptEntry) -> Result<(), String> {
    let name = entry.name();
    let Some((_, signature)) = unit.exports.get(name) else {
        return Err(format!(
            "the script must define a non-generic function named {name}"
        ));
    };
    let lab = LabHandle::script_type(&mut unit.defs);
    let params = match entry {
        ScriptEntry::Main => vec![lab],
        ScriptEntry::Handler => vec![EventData::script_type(&mut unit.defs), lab],
    };
    let expected = jarrah::FnSig::new(params, Type::Unit);
    if *signature != expected {
        let expected = Type::Fn(Box::new(expected)).display(&unit.defs);
        let actual = Type::Fn(Box::new(signature.clone())).display(&unit.defs);
        return Err(format!(
            "{name} must have signature {expected}, got {actual}"
        ));
    }
    Ok(())
}

#[cfg(test)]
fn check_script_source(source: &str) -> Result<(), String> {
    context()
        .compile(source)
        .map(|_| ())
        .map_err(runner::compile_error)
}

fn region_coordinates(values: [i64; 4]) -> (u32, u32, u32, u32) {
    let [x, y, w, h] = values.map(|v| v.clamp(0, i64::from(u32::MAX)) as u32);
    (x, y, w, h)
}

/// Write the `.jrhi` interface file for LSP support (PRD §10).
pub fn write_interface(path: &std::path::Path) -> std::io::Result<()> {
    context().write_interface(path)
}

async fn wait_for_text_match<F>(
    re: &regex::Regex,
    timeout: Duration,
    mut read_text: impl FnMut() -> F,
) -> anyhow::Result<Option<String>>
where
    F: std::future::Future<Output = anyhow::Result<String>>,
{
    let deadline = tokio::time::Instant::now() + timeout;
    let search = async {
        // timeout_at polls the search first, even when both are ready.
        while tokio::time::Instant::now() < deadline {
            let text = read_text().await;
            if tokio::time::Instant::now() >= deadline {
                break;
            }
            if let Some(found) = re.find(&text?) {
                return Ok(Some(found.as_str().to_owned()));
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        Ok(None)
    };
    tokio::time::timeout_at(deadline, search)
        .await
        .unwrap_or(Ok(None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_861_a_script_without_its_entry_point_fails_validation() {
        for source in [
            "fn mian(lab: Lab) {}",
            "fn main() {}",
            "fn main(n: int) {}",
            "fn main(lab: Lab) -> int { 1 }",
        ] {
            assert!(
                check_script_entry(source, ScriptEntry::Main).is_err(),
                "{source}"
            );
        }
        check_script_entry("fn main(lab: Lab) {}", ScriptEntry::Main).unwrap();
        check_script_entry("fn handle(event: Event, lab: Lab) {}", ScriptEntry::Handler).unwrap();
        assert!(
            check_script_entry("fn handle(lab: Lab, event: Event) {}", ScriptEntry::Handler)
                .is_err()
        );
    }

    #[test]
    fn card_861_region_coordinates_do_not_wrap() {
        let coordinates = vec![4294967301, 0, 10, 10];
        let matches = MachineHandle::match_opts(0.9, coordinates).unwrap();
        let ocr =
            ocr::parse_opts(&[("region".into(), "4294967301,0,10,10".into())].into()).unwrap();
        assert_eq!(
            (matches.region, ocr.region),
            (Some((u32::MAX, 0, 10, 10)), Some((u32::MAX, 0, 10, 10)))
        );
    }

    #[test]
    fn a_huge_sleep_ms_faults_without_a_cancellation_token() {
        let ctx = context();
        let unit = ctx
            .compile("use vmlab\nfn main() { vmlab::sleep_ms(9223372036854775807) }\n")
            .unwrap();
        let error = jarrah::Vm::new(&ctx)
            .call_unit::<_, ()>(&unit, "main", ())
            .unwrap_err()
            .to_string();
        assert!(error.contains("sleep_ms"), "{error}");
        assert!(error.contains("exceeds the maximum"), "{error}");
    }

    #[tokio::test(start_paused = true)]
    async fn wait_for_text_zero_skips_capture() {
        let re = regex::Regex::new("ready").unwrap();
        let mut started = false;
        let result = wait_for_text_match(&re, Duration::ZERO, || {
            started = true;
            std::future::ready(Ok("ready".to_owned()))
        })
        .await;
        assert!(!started);
        assert_eq!(result.unwrap(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn wait_for_text_rejects_a_match_at_the_deadline() {
        let re = regex::Regex::new("ready").unwrap();
        let second = Duration::from_secs(1);
        let result = wait_for_text_match(&re, second, || async {
            tokio::time::sleep(second).await;
            Ok("ready".to_owned())
        })
        .await;
        assert_eq!(result.unwrap(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn wait_for_text_keeps_its_timeout_while_tesseract_runs() {
        let re = regex::Regex::new("ready").unwrap();
        let started = std::cell::Cell::new(false);
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            wait_for_text_match(&re, Duration::from_secs(1), || {
                started.set(true);
                std::future::pending()
            }),
        )
        .await;
        assert!(started.get());
        assert_eq!(
            result.expect("OCR exceeded the wait deadline").unwrap(),
            None
        );
    }

    #[test]
    fn api_compiles_against_module() {
        let src = r#"
use vmlab

fn provision_dc(lab: Lab) {
    let Ok(dc) = lab.vm("dc01") else {
        lab.log("no dc01")
        return
    }
    match dc.wait_ready(600) {
        Ok(_) => lab.log("dc01 ready"),
        Err(e) => lab.log("not ready: " + e),
    }
    match dc.exec("ipconfig", ["/all"]) {
        Ok(r) => lab.log(r.stdout),
        Err(e) => lab.log("exec failed: " + e),
    }
    let k0 = dc.send_keys("ctrl-alt-del")
    let k1 = dc.type_text("Password1!\n")
    match dc.wait_for_image("images/login.png", 120) {
        Ok(m) => {
            let cl = dc.mouse_click_match(m, "left")
            lab.log("clicked")
        }
        Err(e) => lab.log(e),
    }
}

fn main(lab: Lab) {
    lab.log("lab " + lab.name())
    for vm in lab.vms() {
        lab.log(vm.name() + ": " + vm.state())
    }
    provision_dc(lab)
}
"#;
        check_script_source(src).expect("API surface should type-check");
    }

    /// Every operation is on every machine. Before ADR-0002 the surface was
    /// split by Rust type: a container handle had no `snapshot`, no power
    /// control and no `ip_nic`; a VM handle had no `logs` and no `is_healthy`.
    /// A script asking for one got "no such method", which told a lab author
    /// nothing about *this* machine.
    #[test]
    fn one_surface_for_both_kinds() {
        let src = r#"
use vmlab

fn drive(lab: Lab, m: Machine) {
    let s = m.start()
    match m.wait_ready(120) {
        Ok(_) => lab.log(m.name() + " (" + m.kind() + ") is ready"),
        Err(e) => lab.log("not ready: " + e),
    }
    match m.ip() {
        Ok(ip) => lab.log("ip " + ip),
        Err(e) => lab.log(e),
    }
    let nic0 = m.ip_nic(0)
    if m.is_ready() && m.is_healthy() && m.agent_answering() {
        match m.exec("uname", ["-a"]) {
            Ok(r) => { if r.exit_code == 0 { lab.log(r.stdout) } else { lab.log(r.stderr) } }
            Err(e) => lab.log("exec failed: " + e),
        }
        let t = m.exec_timeout("sleep", ["5"], 10)
    }
    let up = m.copy_to("conf/app.conf", "/etc/app.conf")
    let down = m.copy_from("/var/log/app.log", "logs/app.log")
    match m.logs(50) {
        Ok(text) => lab.log(text),
        Err(e) => lab.log(e),
    }
    let snap = m.snapshot("clean")
    match m.snapshots() {
        Ok(names) => { for n in names { lab.log(n) } }
        Err(e) => lab.log(e),
    }
    let rs = m.restore("clean")
    let rd = m.restore_discarding_workspace("clean")
    let ds = m.delete_snapshot("clean")
    let r = m.restart()
    let st = m.stop()
    let sf = m.stop_force()
    let po = m.poweroff()
    let w = m.wait_shutdown(60)
}

fn main(lab: Lab) {
    let Ok(web) = lab.container("web") else { return }
    drive(lab, web)
    let Ok(dc) = lab.vm("dc01") else { return }
    drive(lab, dc)
    let Ok(any) = lab.machine("api") else { return }
    drive(lab, any)
    for m in lab.machines() { lab.log(m.name() + ": " + m.state()) }
    for c in lab.containers() { lab.log(c.name()) }
}
"#;
        check_script_source(src).expect("one machine surface should type-check");
    }

    /// The screen operations are on every machine too — a container calling
    /// one fails at runtime naming the Display capability, not at compile time
    /// naming its kind. That is what keeps the expansion point open: the day a
    /// container reports a display, this script runs unchanged.
    #[test]
    fn screen_operations_are_on_every_machine() {
        let src = r#"
use vmlab

fn main(lab: Lab) {
    let Ok(web) = lab.container("web") else { return }
    match web.screenshot("") {
        Ok(path) => lab.log(path),
        Err(e) => lab.log(e),
    }
    let k = web.send_keys("ctrl-alt-del")
    let o = web.ocr()
}
"#;
        check_script_source(src).expect("screen methods must exist on a container handle");
    }

    /// §19.2: a provision script reads the machine's declared logins so it
    /// creates *exactly* the account the lab declares, rather than the
    /// password existing in two places that drift.
    #[test]
    fn declared_logins_are_readable_from_a_script() {
        let src = r#"
use vmlab

fn create_accounts(lab: Lab, m: Machine) {
    for login in m.logins() {
        let Some(password) = login.password else {
            lab.log("no secret declared for " + login.user)
            continue
        }
        let r = m.exec("net", ["user", login.user, password, "/add"])
        if login.default {
            lab.log(login.label + " is the default identity")
        }
        if login.elevated {
            let g = m.exec("net", ["localgroup", "Administrators", login.user, "/add"])
        }
    }
}

fn main(lab: Lab) {
    let Ok(dc) = lab.vm("dc01") else { return }
    create_accounts(lab, dc)
    let Ok(box) = lab.container("buildbox") else { return }
    create_accounts(lab, box)
}
"#;
        check_script_source(src).expect("m.logins() must be on every machine handle");
    }

    /// §19.8's one stated guarantee: a `provision {}` step can address the
    /// dev login's home **before that user has ever logged on**. The script
    /// rung of §19.2's ladder is what makes it true, so it has to be
    /// spellable — `m.as_login(label)` for a declared identity, and
    /// `m.as_account(user, password)` for one the lab file does not declare.
    #[test]
    fn a_script_can_run_guest_work_as_a_declared_login() {
        let src = r#"
use vmlab

fn place_home_bits(lab: Lab, m: Machine) {
    let Ok(dev) = m.as_login("dev") else {
        lab.log("no `dev` login declared")
        return
    }
    // The write lands in the real dev user's home, whether or not that
    // profile existed a moment ago (PRD §19.8).
    let r = dev.exec("cmd", ["/c", "mkdir", "C:\\Users\\dev\\.config"])
    let c = dev.copy_to("gitconfig", "C:\\Users\\dev\\.gitconfig")
    let Ok(t) = dev.terminal() else { return }
    let done = t.close()
}

fn main(lab: Lab) {
    let Ok(dc) = lab.vm("dc01") else { return }
    place_home_bits(lab, dc)
    // An account the lab file never declared needs its secret with it, the
    // same pair `vmlab exec --user/--password` takes.
    let Ok(audit) = dc.as_account("PROBE\\audit", "s3cret") else { return }
    let r = audit.exec("whoami", [])
}
"#;
        check_script_source(src)
            .expect("the Jarrah rung of §19.2's precedence ladder must be spellable");
    }

    /// What crosses to a script: the secret exactly as declared, and the two
    /// flags resolved the way vmlab will act on them.
    #[test]
    fn logins_cross_with_the_implicit_rules_applied() {
        use crate::config::model::Login;
        let login = |label: &str, password: Option<&str>, elevated, default| Login {
            label: label.into(),
            origin: Default::default(),
            user: format!("PROBE\\{label}"),
            password: password.map(str::to_string),
            elevated,
            default,
            autologon: false,
            span: (0, 0),
        };

        // A lone login is the default without saying so, and elevation
        // defaults to true on Windows.
        let lone = script_logins(
            &[login("dev", Some("vmlab123!"), None, None)],
            GuestOs::Windows,
        );
        assert!(lone[0].default);
        assert!(lone[0].elevated);
        assert_eq!(lone[0].password.as_deref(), Some("vmlab123!"));
        assert_eq!(lone[0].user, r"PROBE\dev");

        // With more than one, only the marked one is the default.
        let pair = script_logins(
            &[
                login("dev", Some("s"), Some(false), None),
                login("admin", None, None, Some(true)),
            ],
            GuestOs::Windows,
        );
        assert!(!pair[0].default);
        assert!(!pair[0].elevated);
        assert!(pair[1].default);
        // An undeclared secret stays undeclared — never an empty string a
        // script would pass to `net user` as a password.
        assert!(pair[1].password.is_none());

        // Elevation is Windows-only (§19.2), so a Linux login that never
        // declared it does not report one — `if login.elevated { … sudoers }`
        // must not fire for a field the guest cannot have.
        let linux = script_logins(&[login("dev", None, None, None)], GuestOs::Linux);
        assert!(!linux[0].elevated);
        assert!(linux[0].default);
        // A written value still survives on either guest, so a Windows VM on
        // an unclassifiable profile is not silently de-elevated.
        let written = script_logins(&[login("dev", Some("s"), Some(true), None)], GuestOs::Linux);
        assert!(written[0].elevated);

        assert!(script_logins(&[], GuestOs::Windows).is_empty());
    }

    #[test]
    fn inherited_logins_report_their_origin_without_becoming_default() {
        let mut file = crate::config::load_template_source(
            r#"import <vmlab.wcl>
template "t" { arch = "x86_64" version = "1" source "scratch" {}
login "dev" { user = "dev" default = true }
}"#,
            "<test>",
            std::path::Path::new("/tmp"),
        )
        .unwrap();
        let template = file.templates.remove(0);
        let inherited = crate::config::model::effective_logins(&[], &template.logins);
        let exposed = script_logins(&inherited, GuestOs::Linux);
        assert_eq!(exposed.len(), 1);
        assert_eq!(exposed[0].origin, "template");
        assert!(!exposed[0].default);
        let source = r#"use vmlab
fn main(lab: Lab) {
    let vm = lab.this_vm().expect("no target")
    for login in vm.logins() { lab.log(login.origin) }
    let dev = vm.as_login("dev")
}
"#;
        check_script_source(source).unwrap();
    }

    /// The console recording surface (surface 4): `record` with and without
    /// options, and the handle's `stop` and `path`.
    #[test]
    fn record_api_compiles() {
        let src = r#"
use vmlab

fn main(lab: Lab) {
    let Ok(vm) = lab.vm("box") else { return }
    let r = vm.record("demo.mp4", #{ "compress_idle": "2", "timeline": "true" }).expect("record")
    lab.log("recording to " + r.path())
    let plain = vm.record("", #{}).expect("default path")
    match plain.stop() {
        Ok(path) => lab.log("finalised " + path),
        Err(e) => lab.log(e),
    }
    let done: string = r.stop().expect("stop")
}
"#;
        check_script_source(src).expect("record API surface should type-check");
    }

    #[test]
    fn a_text_match_has_no_click_point() {
        for call in [
            r#"vm.wait_for_text("Continue", 1)"#,
            r#"vm.wait_for_text_opts("Continue", 1, #{})"#,
        ] {
            let source = format!(
                r#"
use vmlab
fn main(vm: Machine) {{
    let found = {call}.expect("Continue")
    let click = vm.mouse_move(found.cx, found.cy)
}}
"#
            );
            let error = check_script_source(&source).expect_err("OCR exposes a click point");
            assert!(error.contains("no field `cx`"), "{error}");
        }
    }

    #[test]
    fn match_keeps_the_full_frame_size_for_a_region_click() {
        let paths = [PathBuf::from("button.png")];
        let screen = image::RgbImage::new(16, 8);
        let mut templates = HashMap::from([(&paths[0], image::RgbImage::new(2, 2))]);
        let opts = MachineHandle::match_opts(1.0, vec![6, 4, 2, 2]).unwrap();
        let m = find_in_frame(&screen, &paths, &mut templates, &opts)
            .unwrap()
            .unwrap();
        assert_eq!((m.cx, m.cy), (7, 5));
        assert_eq!((m.screen_width, m.screen_height), (16, 8));
    }

    #[test]
    fn image_wait_reuses_references_across_frames_only() {
        let dir = tempfile::tempdir().unwrap();
        let paths = [dir.path().join("first.png"), dir.path().join("second.png")];
        let black = image::RgbImage::new(2, 2);
        let white = image::RgbImage::from_pixel(2, 2, image::Rgb([255; 3]));
        let opts = MachineHandle::match_opts(0.9, vec![]).unwrap();
        let find = |screen, cache: &mut _| find_in_frame(screen, &paths, cache, &opts);
        vision::save_png(&white, &paths[0]).unwrap();
        assert!(find(&white, &mut HashMap::new()).unwrap().is_some());

        vision::save_png(&white, &paths[1]).unwrap();
        let mut templates = HashMap::new();
        assert!(find(&black, &mut templates).unwrap().is_none());
        std::fs::remove_file(&paths[0]).unwrap();
        std::fs::remove_file(&paths[1]).unwrap();
        assert!(find(&black, &mut templates).unwrap().is_none());
        assert!(find(&white, &mut templates).unwrap().is_some());
        assert!(find(&white, &mut HashMap::new()).is_err());
    }

    #[test]
    fn image_wait_options_reject_invalid_thresholds() {
        for threshold in [f64::NAN, -1.0, 1.5] {
            let error = MachineHandle::match_opts(threshold, vec![]).unwrap_err();
            assert!(error.contains("match threshold"), "{error}");
        }
        for threshold in [0.0, 1.0] {
            assert!(MachineHandle::match_opts(threshold, vec![]).is_ok());
        }
    }

    /// The OCR options surface (surface 5): `ocr_opts` and
    /// `wait_for_text_opts` beside the plain calls they extend.
    #[test]
    fn ocr_options_api_compiles() {
        let src = r#"
use vmlab

fn main(lab: Lab) {
    let Ok(vm) = lab.vm("box") else { return }
    let all: string = vm.ocr().expect("ocr")
    let top: string = vm.ocr_region([0, 0, 1024, 40]).expect("ocr_region")
    let sparse: string = vm.ocr_opts(#{ "layout": "sparse", "scale": "2" }).expect("ocr_opts")
    let title: string = vm.ocr_opts(#{ "region": "0,0,1024,40", "layout": "line" }).expect("line")
    match vm.wait_for_text_opts("(?i)password", 30, #{ "scale": "4" }) {
        Ok(m) => lab.log(m.text),
        Err(e) => lab.log(e),
    }
    let plain: TextMatch = vm.wait_for_text("login:", 30).expect("login prompt")
    lab.log(plain.text)
}
"#;
        check_script_source(src).expect("OCR options surface should type-check");
    }

    #[test]
    fn terminal_api_compiles() {
        // The send/expect terminal handle + metrics, on VMs and containers.
        let src = r#"
use vmlab

fn main(lab: Lab) {
    let Ok(vm) = lab.vm("box") else { return }
    match vm.terminal() {
        Ok(t) => {
            let s = t.send_line("hostname")
            match t.expect("box", 10) {
                Ok(out) => lab.log("saw: " + out),
                Err(e) => lab.log(e),
            }
            let raw = t.send("\u{3}")
            lab.log(t.read())
            let rz = t.resize(200, 50)
            t.close()
        }
        Err(e) => lab.log("no terminal: " + e),
    }
    match vm.stats() {
        Ok(s) => {
            let cpu: float = s.cpu_pct
            let mem: int = s.mem_used
            for d in s.disks {
                let usage: int = d.used
                lab.log(d.mount)
            }
        }
        Err(e) => lab.log(e),
    }
    let Ok(web) = lab.container("web") else { return }
    let ct = web.terminal()
    let cs = web.stats()
}
"#;
        check_script_source(src).expect("terminal API surface should type-check");
    }

    #[test]
    fn bad_scripts_rejected() {
        // Wrong arg type to exec.
        let err = check_script_source(
            "use vmlab\nfn main(lab: Lab) { let v = lab.vm(\"a\") let _ = v.exec(1, []) }",
        )
        .unwrap_err();
        assert!(!err.is_empty());
        // Unknown method.
        assert!(check_script_source("use vmlab\nfn main(lab: Lab) { lab.frobnicate() }").is_err());
    }

    #[test]
    fn first_boot_this_vm_compiles() {
        // A template first-boot provision reaches its VM via lab.this_vm().
        let src = r#"
use vmlab

fn main(lab: Lab) {
    let vm = lab.this_vm().expect("no target vm")
    for i in 0..10 {
        match vm.exec("cmd.exe", ["/c", "if exist C:\\m (exit 0) else (exit 1)"]) {
            Ok(r) => { if r.exit_code == 0 { return } }
            Err(e) => lab.log("waiting: " + e),
        }
        vmlab::sleep_ms(1000)
    }
}
"#;
        check_script_source(src).expect("first-boot this_vm() should type-check");
    }

    #[test]
    fn legacy_windows_first_boot_fixture_still_compiles() {
        // Exact source from vmlab-templates@8f25d56. Compatibility fixtures
        // are add-only: never edit one when the host surface changes.
        let source = include_str!("fixtures/surface-legacy/windows-server-2025-firstboot.jrh");
        check_script_source(source).expect("legacy Jarrah surfaces are a compatibility contract");
    }

    #[test]
    fn current_and_legacy_machine_names_are_the_same_type() {
        let source = r#"
use vmlab

fn legacy(machine: Vm) -> string { machine.name() }
fn current(machine: Machine) -> string { legacy(machine) }

fn main(lab: Lab) {
    let machine = lab.this_vm().expect("no target")
    lab.log(legacy(machine))
    lab.log(current(machine))
}
"#;
        check_script_source(source).expect("Vm must be a silent alias for Machine");
    }

    #[test]
    fn unstamped_and_supported_template_surfaces_are_accepted() {
        ensure_wscript_surface_supported("x86_64/win11@legacy", None).unwrap();
        ensure_wscript_surface_supported("x86_64/win11@v1", Some(1.into())).unwrap();
        ensure_wscript_surface_supported("x86_64/win11@v2", Some(2.into())).unwrap();
        ensure_wscript_surface_supported("x86_64/win11@v3", Some(3.into())).unwrap();
        ensure_wscript_surface_supported("x86_64/win11@v4", Some(4.into())).unwrap();
        ensure_wscript_surface_supported("x86_64/win11@v5", Some(5.into())).unwrap();
        ensure_wscript_surface_supported("x86_64/win11@current", Some(WSCRIPT_SURFACE_VERSION))
            .unwrap();
    }

    #[test]
    fn a_template_above_the_surface_ceiling_asks_for_a_newer_vmlab() {
        let err =
            ensure_wscript_surface_supported("x86_64/win11@newer", Some(8.into())).unwrap_err();
        assert_eq!(
            err,
            "template `x86_64/win11@newer` records Jarrah surface 8, newer than this host's 7; \
             upgrade vmlab to use it"
        );
    }

    #[test]
    fn a_template_below_the_surface_floor_gets_one_actionable_error() {
        let err = ensure_wscript_surface_supported("x86_64/win11@old", Some(0.into())).unwrap_err();
        assert_eq!(
            err,
            "template `x86_64/win11@old` records Jarrah surface 0, below this host's supported \
             floor 1; rebuild the template with this vmlab version"
        );
        assert!(
            !err.contains("E02"),
            "must not expose compiler cascades: {err}"
        );
    }

    #[test]
    fn handler_signature_compiles() {
        let src = r#"
use vmlab

fn handle(event: Event, lab: Lab) {
    lab.log("event " + event.name + " on " + event.vm)
    if event.name == "container.crashed" {
        let Ok(machine) = lab.machine(event.vm) else { return }
        let started = machine.start()
    }
}
"#;
        check_script_source(src).expect("a crash handler can explicitly start the machine");
    }

    /// `eject_cdrom` is registered on the machine handle and returns the
    /// `Result[unit, string]` every fallible machine method does.
    #[test]
    fn eject_cdrom_is_a_machine_method() {
        let src = r#"
fn main(lab: Lab) {
    let Ok(m) = lab.vm("w95") else { return }
    let r: Result[unit, string] = m.eject_cdrom()
}
"#;
        check_script_source(src).expect("eject_cdrom type-checks on a machine handle");
    }

    #[test]
    fn interface_file_generates() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("vmlab.wscripti");
        write_interface(&path).unwrap();
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.contains("mod vmlab"), "{content}");
        assert!(content.contains("Lab"), "{content}");
        assert!(content.contains("type Vm = Machine"), "{content}");
    }
}

#[cfg(test)]
mod example_tests {
    use super::check_script_source;

    #[test]
    fn parallel_provision_fixture_compiles() {
        check_script_source(include_str!("../../e2e/labs/core-lab/scripts/parallel.jrh")).unwrap();
    }

    /// Every script of the repo that vmlab runs (the examples, the e2e labs
    /// and templates, the win3d probe) must type-check against the host
    /// module. The `playbooks` of an e2e lab hold resources of config-weave,
    /// which has its own modules.
    #[test]
    fn shipped_scripts_compile() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut stack: Vec<_> = ["examples", "e2e/labs", "e2e/templates", "guest/win3d/labs"]
            .map(|dir| root.join(dir))
            .into();
        let mut checked = 0usize;
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    if !path.ends_with("playbooks") {
                        stack.push(path);
                    }
                } else if matches!(
                    path.extension().and_then(|e| e.to_str()),
                    Some("jrh" | "ws" | "wscript")
                ) {
                    let src = std::fs::read_to_string(&path)
                        .unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
                    check_script_source(&src).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                    checked += 1;
                }
            }
        }
        assert!(
            checked >= 40,
            "expected the scripts of the repo, found {checked}"
        );
    }
}
