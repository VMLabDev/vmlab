//! Supervisor-side, lab-scoped template operations (PRD §6): list a lab's
//! `template {}` blocks and run builds as background tasks. Progress streams
//! as `template.op.*` events on the supervisor broadcast, with an in-memory
//! log ring per operation.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use super::Supervisor;
use crate::config::model::TemplateDef;
use crate::proto::{CommandError, Event};
use crate::sync::LockRecover;
use crate::template::TemplateStore;

/// Kept log lines per running operation (replayed via `template.op_status`).
const LOG_CAP: usize = 500;

struct OpState {
    kind: &'static str,
    started: chrono::DateTime<chrono::Utc>,
    /// The variant a build is on, once it is past the base (§6.6).
    variant: Option<String>,
    build_lab: Option<String>,
    log: VecDeque<String>,
    /// Structured playbook progress (`playbook.op.*` from the synthetic build
    /// lab, forwarded live as `template.op.step`), kept for resync.
    steps: VecDeque<Value>,
    /// The build VM's `<lab>/<vm>` reference while it can be inspected
    /// (§6.1), for `template.status`.
    machine: Option<String>,
    /// The speed limit a push runs under, bytes per second, once it is
    /// known; for `template.status`.
    upload_limit: Option<u64>,
    cancel: tokio_util::sync::CancellationToken,
}

type OpKey = (String, String, String);

/// Registry of in-flight template operations, keyed by `(lab, arch, template)` —
/// one operation per template at a time (a push cannot race its own build),
/// different templates may run concurrently.
#[derive(Clone, Default)]
pub struct TemplateOps {
    inner: Arc<Mutex<HashMap<OpKey, OpState>>>,
}

impl TemplateOps {
    /// Claim `(lab, template)` for `kind`; the returned guard releases the
    /// claim on drop, so error and panic paths cannot wedge a template.
    pub(super) fn try_begin(
        &self,
        lab: &str,
        arch: &str,
        template: &str,
        kind: &'static str,
    ) -> Result<OpGuard, CommandError> {
        let key = (lab.to_string(), arch.to_string(), template.to_string());
        let mut ops = self.inner.lock_recover();
        if let Some(op) = ops.get(&key) {
            return Err(CommandError::conflict(format!(
                "{} already running for `{arch}/{template}`{} — stop it with \
                 `vmlab template stop {template}`",
                op.kind,
                if lab.is_empty() {
                    String::new()
                } else {
                    format!(" in lab `{lab}`")
                },
            )));
        }
        let cancel = tokio_util::sync::CancellationToken::new();
        ops.insert(
            key.clone(),
            OpState {
                kind,
                started: chrono::Utc::now(),
                variant: None,
                build_lab: (kind == "build")
                    .then(|| crate::template::build::build_lab_name(arch, template)),
                log: VecDeque::new(),
                steps: VecDeque::new(),
                machine: None,
                upload_limit: None,
                cancel: cancel.clone(),
            },
        );
        Ok(OpGuard {
            ops: self.clone(),
            key,
            cancel,
        })
    }

    /// Reserve a build's synthetic lab for its full lifetime, including
    /// preparation and verification when no display is advertised yet.
    pub(super) fn owns_build_lab(&self, name: &str) -> bool {
        self.inner
            .lock_recover()
            .values()
            .any(|op| op.build_lab.as_deref() == Some(name))
    }

    fn append_log(&self, lab: &str, arch: &str, template: &str, line: &str) {
        let mut ops = self.inner.lock_recover();
        if let Some(op) = ops.get_mut(&(lab.to_string(), arch.to_string(), template.to_string())) {
            if op.log.len() == LOG_CAP {
                op.log.pop_front();
            }
            op.log.push_back(line.to_string());
        }
    }

    fn append_step(&self, lab: &str, arch: &str, template: &str, step: Value) {
        let mut ops = self.inner.lock_recover();
        if let Some(op) = ops.get_mut(&(lab.to_string(), arch.to_string(), template.to_string())) {
            if op.steps.len() == LOG_CAP {
                op.steps.pop_front();
            }
            op.steps.push_back(step);
        }
    }

    fn set_variant(&self, lab: &str, arch: &str, template: &str, variant: &str, build_lab: &str) {
        let mut ops = self.inner.lock_recover();
        if let Some(op) = ops.get_mut(&(lab.to_string(), arch.to_string(), template.to_string())) {
            op.variant = Some(variant.to_string());
            op.build_lab = Some(build_lab.to_string());
        }
    }

    fn set_machine(&self, lab: &str, arch: &str, template: &str, machine: Option<String>) {
        let mut ops = self.inner.lock_recover();
        if let Some(op) = ops.get_mut(&(lab.to_string(), arch.to_string(), template.to_string())) {
            op.machine = machine;
        }
    }

    pub(super) fn set_upload_limit(
        &self,
        lab: &str,
        arch: &str,
        template: &str,
        limit: Option<u64>,
    ) {
        let mut ops = self.inner.lock_recover();
        if let Some(op) = ops.get_mut(&(lab.to_string(), arch.to_string(), template.to_string())) {
            op.upload_limit = limit;
        }
    }

    /// Cancel the operation claiming `(lab, arch, template)`, provided it is
    /// the `kind` the caller means to stop — stopping a build and stopping a
    /// push are different requests, and answering the wrong one would cancel
    /// work nobody asked about.
    pub(super) fn cancel(
        &self,
        lab: &str,
        arch: &str,
        template: &str,
        kind: &str,
    ) -> Result<(), CommandError> {
        let ops = self.inner.lock_recover();
        // The lab is where the operation is *filed*, not what identifies it:
        // a build claims the lab of the directory it was started from, and a
        // stop asks with the lab of the directory the user is standing in.
        // Those differ routinely — `just <t>-build` cd's into the template's
        // own directory, while the operator stops it from the repository root
        // — and the mismatch made `template stop` answer "no build running"
        // about the very build `template build` was refusing as already
        // running. Unstoppable except by restarting the supervisor.
        //
        // So fall back to the pair that does identify the work. Only when
        // exactly one operation matches: two labs building the same template
        // is the case the lab is there to tell apart, and guessing between
        // them would cancel work nobody asked about.
        let op = ops
            .get(&(lab.to_string(), arch.to_string(), template.to_string()))
            .or_else(|| {
                let mut hits = ops
                    .iter()
                    .filter(|((_, a, t), _)| a == arch && t == template);
                match (hits.next(), hits.next()) {
                    (Some((_, op)), None) => Some(op),
                    _ => None,
                }
            })
            .ok_or_else(|| {
                CommandError::not_found(format!("no {kind} running for `{arch}/{template}`"))
            })?;
        if op.kind != kind {
            return Err(CommandError::conflict(format!(
                "the operation running for `{arch}/{template}` is a {}",
                op.kind
            )));
        }
        op.cancel.cancel();
        Ok(())
    }

    /// Cancel every running operation, of any kind and lab. Returns how many
    /// were running.
    fn cancel_all(&self) -> usize {
        let ops = self.inner.lock_recover();
        for op in ops.values() {
            op.cancel.cancel();
        }
        ops.len()
    }

    /// The synthetic lab of every running build.
    fn build_labs(&self) -> Vec<String> {
        self.inner
            .lock_recover()
            .values()
            .filter_map(|op| op.build_lab.clone())
            .collect()
    }

    /// Every running operation, oldest first, for `template.status`.
    fn running(&self) -> Vec<crate::template::store_view::RunningOp> {
        let ops = self.inner.lock_recover();
        let mut rows: Vec<_> = ops
            .iter()
            .map(
                |((lab, arch, template), op)| crate::template::store_view::RunningOp {
                    lab: lab.clone(),
                    arch: arch.clone(),
                    template: template.clone(),
                    kind: op.kind.to_string(),
                    started: op.started.to_rfc3339(),
                    variant: op.variant.clone(),
                    machine: op.machine.clone(),
                    upload_limit: op.upload_limit,
                },
            )
            .collect();
        rows.sort_by(|a, b| a.started.cmp(&b.started));
        rows
    }

    /// The running operation for `(lab, template)`, as JSON for `template.list`.
    fn op_of(&self, lab: &str, arch: &str, template: &str) -> Value {
        let ops = self.inner.lock_recover();
        match ops.get(&(lab.to_string(), arch.to_string(), template.to_string())) {
            Some(op) => json!({
                "kind": op.kind,
                "started": op.started.to_rfc3339(),
                "variant": op.variant,
            }),
            None => Value::Null,
        }
    }
}

/// Releases a [`TemplateOps`] claim on drop.
pub(super) struct OpGuard {
    ops: TemplateOps,
    key: OpKey,
    cancel: tokio_util::sync::CancellationToken,
}

impl OpGuard {
    pub(super) fn cancel_token(&self) -> tokio_util::sync::CancellationToken {
        self.cancel.clone()
    }
}

impl Drop for OpGuard {
    fn drop(&mut self) {
        self.ops.inner.lock_recover().remove(&self.key);
    }
}

/// Parse a template file and return its `template {}` blocks. `file` is the
/// file to read — a shell may point at any of them — and defaults to the
/// lab's own `vmlab.wcl`, which is the only one the console knows about.
/// `root` stays the directory every root-relative path in the blocks resolves
/// against.
pub(super) fn load_defs(root: &Path, file: Option<&Path>) -> Result<Vec<TemplateDef>, String> {
    let path = match file {
        Some(file) => file.to_path_buf(),
        None => root.join(crate::paths::LAB_FILE),
    };
    let source = std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let tf = crate::config::load_template_source(&source, &path.display().to_string(), root)
        .map_err(|e| format!("{:?}", miette::Report::new(e)))?;
    Ok(tf.templates)
}

fn find_def(
    root: &Path,
    file: Option<&Path>,
    template: &str,
    arch: Option<&str>,
) -> Result<TemplateDef, CommandError> {
    let mut matches = load_defs(root, file)?
        .into_iter()
        .filter(|d| d.name == template && arch.is_none_or(|a| d.arch == a));
    let first = matches.next().ok_or_else(|| {
        CommandError::not_found(match arch {
            Some(arch) => format!("no template named `{arch}/{template}` in the lab config"),
            None => format!("no template named `{template}` in the lab config"),
        })
    })?;
    if arch.is_none() && matches.next().is_some() {
        return Err(CommandError::invalid(format!(
            "template name `{template}` is ambiguous; specify its architecture"
        )));
    }
    Ok(first)
}

/// `template.list`: the lab's template definitions joined with their local
/// store versions (newest first) and any in-flight operation.
pub async fn list(
    lab: String,
    root: PathBuf,
    file: Option<PathBuf>,
    ops: TemplateOps,
) -> Result<Value, CommandError> {
    let entries = tokio::task::spawn_blocking(move || -> Result<Vec<Value>, CommandError> {
        let defs = load_defs(&root, file.as_deref())?;
        let store = TemplateStore::new(crate::paths::template_store_dir());
        Ok(defs
            .iter()
            .map(|def| {
                let mut versions = store.versions_of(&def.arch, &def.name).unwrap_or_default();
                versions.sort_by(|a, b| crate::template::store::compare_versions(b, a));
                json!({
                    "name": def.name,
                    "arch": def.arch,
                    "version_prefix": def.version,
                    "registry": def.registry,
                    "local_versions": versions,
                })
            })
            .collect())
    })
    .await
    .map_err(|e| e.to_string())??;

    let rows: Vec<Value> = entries
        .into_iter()
        .map(|mut e| {
            e["op"] = ops.op_of(
                &lab,
                e["arch"].as_str().unwrap_or_default(),
                e["name"].as_str().unwrap_or_default(),
            );
            e
        })
        .collect();
    Ok(Value::Array(rows))
}

/// Which build of a template a `template.build` asks for.
pub struct BuildTarget {
    /// A pinned version: the one to build, or with `variants` the installed
    /// one to build them onto.
    pub version: Option<String>,
    /// Only these variants, onto an installed version (§6.6).
    pub variants: Option<Vec<String>>,
}

/// Cancel a build when the client that started it goes away (template
/// rebuild F5): `client_gone` is that client's connection, fired when it
/// closes. A CLI interrupted, killed or hung up on leaves nobody following
/// the build, and a build nobody follows still holds the one-build rule's
/// claim and a build VM. Watching ends once `finished` fires, so a build
/// that ended on its own is never reported as abandoned.
fn stop_when_client_leaves(
    client_gone: tokio_util::sync::CancellationToken,
    cancel: tokio_util::sync::CancellationToken,
    finished: tokio_util::sync::CancellationToken,
    log: crate::scripting::OutputSink,
) {
    tokio::spawn(async move {
        tokio::select! {
            () = finished.cancelled() => {}
            () = client_gone.cancelled() => {
                if !cancel.is_cancelled() && !finished.is_cancelled() {
                    log("the client that started this build went away; stopping the build".into());
                    cancel.cancel();
                }
            }
        }
    });
}

/// `template.build`: kick off a background build of `template` from the lab's
/// config, streaming progress as `template.op.*` events. Returns as soon as
/// the build is claimed and spawned. With `client_gone`, the build is
/// cancelled when that connection closes ([`stop_when_client_leaves`]).
#[allow(clippy::too_many_arguments)]
pub async fn start_build(
    sup: Arc<Supervisor>,
    lab: String,
    root: PathBuf,
    template: String,
    arch: Option<String>,
    target: BuildTarget,
    file: Option<PathBuf>,
    client_gone: Option<tokio_util::sync::CancellationToken>,
) -> Result<Value, CommandError> {
    let BuildTarget { version, variants } = target;
    let (def, profiles) = {
        let (root, template, arch, file) =
            (root.clone(), template.clone(), arch.clone(), file.clone());
        tokio::task::spawn_blocking(move || -> Result<_, CommandError> {
            let def = find_def(&root, file.as_deref(), &template, arch.as_deref())?;
            let profiles = crate::profiles::ProfileSet::load_default()
                .map_err(|e| format!("loading profiles: {e:#}"))?;
            Ok((def, profiles))
        })
        .await
        .map_err(|e| e.to_string())??
    };
    let arch = def.arch.clone();

    let guard = sup
        .template_ops
        .try_begin(&lab, &arch, &template, "build")?;
    let cancel = guard.cancel_token();
    sup.emit(Event::new(
        "template.op.start",
        &*lab,
        json!({"template": template, "arch": arch, "kind": "build"}),
    ));

    let log = op_sink(
        sup.clone(),
        lab.clone(),
        arch.clone(),
        template.clone(),
        "build",
    );
    let finished = tokio_util::sync::CancellationToken::new();
    if let Some(client_gone) = client_gone {
        stop_when_client_leaves(client_gone, cancel.clone(), finished.clone(), log.clone());
    }
    tokio::spawn(async move {
        // Declared first so it drops last: the watch on the client ends only
        // after the claim is released.
        let _finished = finished.drop_guard();
        let _guard = guard;
        let store = TemplateStore::new(crate::paths::template_store_dir());
        let ready_sup = sup.clone();
        let ready_lab = lab.clone();
        let ready_arch = arch.clone();
        let ready_template = template.clone();
        // The build VM, while the machine verbs can reach it: kept on the op
        // for `template.status` and announced as `template.op.console`.
        let inspectable: crate::template::build::Inspectable = Arc::new(move |machine| {
            let reference = machine.map(crate::template::build::BuildMachine::reference);
            ready_sup.template_ops.set_machine(
                &ready_lab,
                &ready_arch,
                &ready_template,
                reference.clone(),
            );
            ready_sup.emit(Event::new(
                "template.op.console",
                &*ready_lab,
                json!({
                    "template": ready_template,
                    "arch": ready_arch,
                    "kind": "build",
                    "machine": reference,
                    "hypervisor": machine.map(|machine| machine.hypervisor),
                    "gui": machine.is_some_and(|machine| machine.gui),
                }),
            ));
        });
        // Forward the synthetic build lab's playbook step stream as
        // `template.op.step` (live) and into the resync ring.
        let step_sup = sup.clone();
        let (step_lab, step_arch, step_template) = (lab.clone(), arch.clone(), template.clone());
        let on_event: crate::template::build::BuildEvent = Arc::new(move |ev| {
            if ev.event == "template.built" {
                step_sup.emit(ev);
                return;
            }
            let payload = json!({
                "template": step_template,
                "arch": step_arch,
                "kind": "build",
                "event": ev.event,
                "data": ev.data,
            });
            step_sup.template_ops.append_step(
                &step_lab,
                &step_arch,
                &step_template,
                payload.clone(),
            );
            step_sup.emit(Event::new("template.op.step", &*step_lab, payload));
        });
        // Each variant's start is a stage of the one build: kept on the op
        // for `template.list` and announced as `template.op.variant`.
        let variant_sup = sup.clone();
        let (variant_lab, variant_arch, variant_template) =
            (lab.clone(), arch.clone(), template.clone());
        let on_variant: crate::template::build::VariantStarted =
            Arc::new(move |variant, build_lab| {
                variant_sup.template_ops.set_variant(
                    &variant_lab,
                    &variant_arch,
                    &variant_template,
                    variant,
                    build_lab,
                );
                variant_sup.emit(Event::new(
                    "template.op.variant",
                    &*variant_lab,
                    json!({
                        "template": variant_template,
                        "arch": variant_arch,
                        "kind": "build",
                        "variant": variant,
                    }),
                ));
            });
        // A variant rebuild must not replace an overlay a clone is backed by;
        // the registered labs are asked at the time, not when the build began.
        let in_use = super::store::in_use_check();
        let result = crate::template::build::build_template(
            &def,
            &root,
            &store,
            &profiles,
            log,
            crate::template::build::BuildTarget {
                version: version.as_deref(),
                variants: variants.as_deref(),
            },
            crate::template::build::BuildControl {
                inspectable: Some(inspectable),
                on_event: Some(on_event),
                on_variant: Some(on_variant),
                in_use: Some(in_use),
                cancel: cancel.clone(),
            },
        )
        .await;
        match result {
            Ok(meta) => sup.emit(Event::new(
                "template.op.done",
                &*lab,
                json!({"template": template, "arch": arch, "kind": "build", "version": meta.version}),
            )),
            Err(_) if cancel.is_cancelled() => sup.emit(Event::new(
                "template.op.cancelled",
                &*lab,
                json!({"template": template, "arch": arch, "kind": "build"}),
            )),
            Err(e) => sup.emit(Event::new(
                "template.op.error",
                &*lab,
                json!({"template": template, "arch": arch, "kind": "build", "error": format!("{e:#}")}),
            )),
        }
    });
    Ok(json!({"started": true}))
}

/// `template.status`: every running template operation.
pub fn status(ops: &TemplateOps) -> Value {
    json!(ops.running())
}

/// How long a supervisor shutdown waits for its cancelled template
/// operations before it kills what their build VMs left running. A cancelled
/// build forces its VM down at once, but one caught sealing finishes its
/// graceful shutdown first.
pub(super) const STOP_DEADLINE: std::time::Duration = std::time::Duration::from_secs(60);

/// Cancel every template operation and wait until each has ended: a
/// cancelled build stops its build VM and the VM's helpers (swtpm) itself.
/// Past `deadline`, SIGKILL every process still running for a build's
/// synthetic lab, so the supervisor never exits leaving one behind.
pub(super) async fn stop_all(ops: &TemplateOps, deadline: std::time::Duration) {
    let running = ops.cancel_all();
    if running == 0 {
        return;
    }
    tracing::info!("stopping {running} template operation(s) before shutdown");
    let started = std::time::Instant::now();
    loop {
        // Again each round: a build claimed while the first cancel ran.
        if ops.cancel_all() == 0 {
            return;
        }
        if started.elapsed() >= deadline {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    for lab in ops.build_labs() {
        let killed = crate::qemu::process::kill_lab_orphans(&lab, None);
        tracing::warn!(
            "build in {lab} did not stop within {}s; killed {killed} process(es) it left running",
            deadline.as_secs()
        );
    }
}

/// Stop the active build for one exact architecture/template pair.
pub fn stop_build(
    sup: Arc<Supervisor>,
    lab: String,
    arch: String,
    template: String,
) -> Result<Value, CommandError> {
    sup.template_ops.cancel(&lab, &arch, &template, "build")?;
    Ok(json!({"stopping": true}))
}

/// An [`OutputSink`](crate::scripting::OutputSink) that appends to the op's
/// log ring and broadcasts each line as a `template.op.log` event.
pub(super) fn op_sink(
    sup: Arc<Supervisor>,
    lab: String,
    arch: String,
    template: String,
    kind: &'static str,
) -> crate::scripting::OutputSink {
    Arc::new(move |text: String| {
        for line in text.split('\n').filter(|l| !l.trim().is_empty()) {
            sup.template_ops.append_log(&lab, &arch, &template, line);
            sup.emit(Event::new(
                "template.op.log",
                &*lab,
                json!({"template": template, "arch": arch, "kind": kind, "line": line}),
            ));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_build_reserves_its_lab_before_and_after_display_announcements() {
        let ops = TemplateOps::default();
        let guard = ops.try_begin("source", "x86", "base", "build").unwrap();
        assert!(ops.owns_build_lab("build-x86-base"));
        assert!(!ops.owns_build_lab("build-x86_64-base"));
        assert!(!ops.owns_build_lab("build-x86-other"));

        ops.set_machine("source", "x86", "base", Some("build-x86-base/build".into()));
        assert!(ops.owns_build_lab("build-x86-base"));
        ops.set_machine("source", "x86", "base", None);
        assert!(ops.owns_build_lab("build-x86-base"));
        ops.set_variant("source", "x86", "base", "desktop", "build-variant-abc");
        assert!(!ops.owns_build_lab("build-x86-base"));
        assert!(ops.owns_build_lab("build-variant-abc"));
        assert_eq!(ops.build_labs(), ["build-variant-abc"]);

        drop(guard);
        assert!(!ops.owns_build_lab("build-variant-abc"));
    }

    #[test]
    fn a_push_does_not_reserve_a_build_lab() {
        let ops = TemplateOps::default();
        let _push = ops.try_begin("source", "x86", "base", "push").unwrap();
        assert!(!ops.owns_build_lab("build-x86-base"));
    }

    #[test]
    fn concurrent_architectures_reserve_separate_build_labs() {
        let ops = TemplateOps::default();
        let x86 = ops.try_begin("source", "x86", "base", "build").unwrap();
        let _x64 = ops.try_begin("source", "x86_64", "base", "build").unwrap();
        assert!(ops.owns_build_lab("build-x86-base"));
        assert!(ops.owns_build_lab("build-x86_64-base"));
        drop(x86);
        assert!(!ops.owns_build_lab("build-x86-base"));
        assert!(ops.owns_build_lab("build-x86_64-base"));
    }

    /// A build is filed under the lab it was started from, and a stop asks
    /// with the lab the operator is standing in. Those differ routinely — the
    /// justfile cd's into each template's own directory — and when the lookup
    /// insisted on an exact match, `template stop` reported "no build running"
    /// about the build `template build` was refusing as already running.
    #[test]
    fn a_build_can_be_stopped_from_another_lab() {
        let ops = TemplateOps::default();
        let _guard = ops
            .try_begin("built-here", "x86_64", "base", "build")
            .unwrap();
        ops.cancel("standing-there", "x86_64", "base", "build")
            .expect("the arch/template pair identifies the work");
    }

    /// Except when two labs are building the same template: that is precisely
    /// what the lab distinguishes, and cancelling a guess would stop work
    /// nobody asked about.
    #[test]
    fn an_ambiguous_stop_is_refused() {
        let ops = TemplateOps::default();
        let _a = ops.try_begin("lab-a", "x86_64", "base", "build").unwrap();
        let _b = ops.try_begin("lab-b", "x86_64", "base", "build").unwrap();
        assert!(ops.cancel("lab-c", "x86_64", "base", "build").is_err());
        ops.cancel("lab-a", "x86_64", "base", "build")
            .expect("an exact lab still resolves");
    }

    #[test]
    fn second_op_on_same_template_rejected() {
        let ops = TemplateOps::default();
        let _guard = ops.try_begin("lab1", "x86_64", "base", "build").unwrap();
        let Err(err) = ops.try_begin("lab1", "x86_64", "base", "push") else {
            panic!("second claim should be rejected");
        };
        assert_eq!(err.code, crate::proto::ErrorCode::Conflict);
        assert!(err.message.contains("build already running"), "{err}");
        // Other templates and other labs are unaffected.
        ops.try_begin("lab1", "aarch64", "base", "build").unwrap();
        ops.try_begin("lab1", "x86_64", "other", "build").unwrap();
        ops.try_begin("lab2", "x86_64", "base", "build").unwrap();
    }

    #[test]
    fn guard_drop_releases_claim() {
        let ops = TemplateOps::default();
        drop(ops.try_begin("lab1", "x86_64", "base", "build").unwrap());
        ops.try_begin("lab1", "x86_64", "base", "push").unwrap();
    }

    #[test]
    fn cancellation_targets_one_build_architecture() {
        let ops = TemplateOps::default();
        let x86 = ops.try_begin("lab1", "x86_64", "base", "build").unwrap();
        let arm = ops.try_begin("lab1", "aarch64", "base", "build").unwrap();

        ops.cancel("lab1", "x86_64", "base", "build").unwrap();
        assert!(x86.cancel_token().is_cancelled());
        assert!(!arm.cancel_token().is_cancelled());
    }

    /// A fake build behind a real supervisor socket: the handler claims the
    /// op as `template.build` does, ties it to the connection with
    /// [`stop_when_client_leaves`], and the build runs until it is cancelled.
    struct FakeBuilds {
        ops: TemplateOps,
        attached: bool,
        logged: Arc<Mutex<Vec<String>>>,
        cancelled: Arc<std::sync::atomic::AtomicBool>,
    }

    #[async_trait::async_trait]
    impl crate::proto::server::Handler<crate::proto::SupRequest> for FakeBuilds {
        async fn handle(
            &self,
            _req: crate::proto::SupRequest,
            stream: &crate::proto::server::Streamer,
        ) -> Result<Value, CommandError> {
            let guard = self.ops.try_begin("lab1", "x86_64", "base", "build")?;
            let cancel = guard.cancel_token();
            let finished = tokio_util::sync::CancellationToken::new();
            if self.attached {
                let logged = self.logged.clone();
                let log: crate::scripting::OutputSink =
                    Arc::new(move |line| logged.lock_recover().push(line));
                stop_when_client_leaves(
                    stream.disconnect_token(),
                    cancel.clone(),
                    finished.clone(),
                    log,
                );
            }
            let cancelled = self.cancelled.clone();
            tokio::spawn(async move {
                let _finished = finished.drop_guard();
                let _guard = guard;
                cancel.cancelled().await;
                // The build's own teardown: its VM forced down, its working
                // directory removed.
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                cancelled.store(true, std::sync::atomic::Ordering::SeqCst);
            });
            Ok(json!({"started": true}))
        }
    }

    async fn fake_build_then_drop_client(attached: bool) -> (TemplateOps, Arc<FakeBuilds>) {
        let tmp = tempfile::tempdir().unwrap();
        let sock = tmp.path().join("sup.sock");
        let ops = TemplateOps::default();
        let handler = Arc::new(FakeBuilds {
            ops: ops.clone(),
            attached,
            logged: Arc::default(),
            cancelled: Arc::default(),
        });
        let server =
            crate::proto::server::Server::<crate::proto::SupRequest>::bind(&sock, handler.clone())
                .await
                .unwrap();
        let client = crate::proto::client::SupClient::connect(&sock)
            .await
            .unwrap();
        client
            .send(crate::proto::SupRequest::TemplateStatus {})
            .await
            .unwrap();
        assert_eq!(ops.running().len(), 1, "the fake build is running");
        // The CLI killed: its connection closes without a stop request.
        drop(client);
        // Give an attached build's teardown time to run.
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        drop(server);
        (ops, handler)
    }

    /// Template rebuild F5: a CLI that dies while following its build takes
    /// the build with it. The supervisor cancels it, the build tears itself
    /// down and releases the claim, so a second build is not refused by a
    /// build nobody follows — nor run beside it.
    #[tokio::test]
    async fn a_build_stops_when_the_client_that_started_it_goes_away() {
        let (ops, handler) = fake_build_then_drop_client(true).await;
        assert!(
            handler.cancelled.load(std::sync::atomic::Ordering::SeqCst),
            "the build was cancelled"
        );
        assert!(ops.running().is_empty(), "the claim is released");
        let logged = handler.logged.lock_recover().clone();
        assert!(
            logged.iter().any(|line| line.contains("went away")),
            "the build log says why it stopped: {logged:?}"
        );
        ops.try_begin("lab1", "x86_64", "base", "build")
            .expect("a new build may start");
    }

    /// An unattached build (a client that predates `attached`, or one that
    /// asks to detach) keeps running when its client leaves, and only
    /// `template.stop_build` ends it.
    #[tokio::test]
    async fn an_unattached_build_outlives_its_client() {
        let (ops, handler) = fake_build_then_drop_client(false).await;
        assert!(!handler.cancelled.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(ops.running().len(), 1);
        ops.cancel("lab1", "x86_64", "base", "build").unwrap();
    }

    /// A build that ended on its own is not cancelled, nor reported as
    /// abandoned, when its client leaves afterwards.
    #[tokio::test]
    async fn a_finished_build_is_not_stopped_by_its_client_leaving() {
        let gone = tokio_util::sync::CancellationToken::new();
        let cancel = tokio_util::sync::CancellationToken::new();
        let finished = tokio_util::sync::CancellationToken::new();
        let logged: Arc<Mutex<Vec<String>>> = Arc::default();
        let sink = logged.clone();
        stop_when_client_leaves(
            gone.clone(),
            cancel.clone(),
            finished.clone(),
            Arc::new(move |line| sink.lock_recover().push(line)),
        );
        finished.cancel();
        tokio::task::yield_now().await;
        gone.cancel();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(!cancel.is_cancelled());
        assert!(logged.lock_recover().is_empty());
    }

    /// `vmlab daemon stop` with a build in flight (VML-100): the shutdown
    /// cancels every operation and returns only once each has ended, which
    /// for a build is after it forced its VM down.
    #[tokio::test]
    async fn stop_all_cancels_every_operation_and_waits_for_it_to_end() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let ops = TemplateOps::default();
        let mut ended = Vec::new();
        for (template, kind) in [("base", "build"), ("other", "push")] {
            let guard = ops.try_begin("lab1", "x86_64", template, kind).unwrap();
            let cancel = guard.cancel_token();
            let done = Arc::new(AtomicBool::new(false));
            ended.push(done.clone());
            tokio::spawn(async move {
                let _guard = guard;
                cancel.cancelled().await;
                // The build's own teardown: `down(force)` of its build VM.
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                done.store(true, Ordering::SeqCst);
            });
        }
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            stop_all(&ops, STOP_DEADLINE),
        )
        .await
        .expect("returns as soon as the operations end, not at the deadline");
        assert!(ended.iter().all(|d| d.load(Ordering::SeqCst)));
        assert!(ops.running().is_empty());
    }

    /// A build that does not end by the deadline does not get to leave its
    /// VM behind: the shutdown kills the vmlab-hv and swtpm of its synthetic
    /// lab. The two are stand-ins (`sh` under those names, running a loop)
    /// with the argv markers the orphan reaper knows them by.
    #[tokio::test]
    async fn stop_all_kills_what_a_stuck_build_left_running() {
        use std::os::unix::process::ExitStatusExt;
        let scratch = tempfile::tempdir().unwrap();
        std::fs::write(scratch.path().join("socket"), "while :; do sleep 1; done\n").unwrap();
        for name in ["vmlab-hv", "swtpm"] {
            std::os::unix::fs::symlink("/bin/sh", scratch.path().join(name)).unwrap();
        }
        let template = format!("vml100-stuck-{}", std::process::id());
        let vm_dir = crate::paths::lab_runtime_dir(&crate::template::build::build_lab_name(
            "x86_64", &template,
        ))
        .join("vms")
        .join("build");
        let spawn = |exe: &str, args: Vec<String>| {
            std::process::Command::new(scratch.path().join(exe))
                .arg("socket")
                .args(args)
                .current_dir(scratch.path())
                .spawn()
                .unwrap()
        };
        let mut children = [
            spawn(
                "vmlab-hv",
                vec![
                    "--machine".into(),
                    vm_dir.join("machine.json").display().to_string(),
                ],
            ),
            spawn(
                "swtpm",
                vec![
                    "--ctrl".into(),
                    format!("type=unixio,path={}", vm_dir.join("swtpm.ctrl").display()),
                ],
            ),
        ];

        let ops = TemplateOps::default();
        // Held for the whole test: the build never ends by itself.
        let _stuck = ops.try_begin("lab1", "x86_64", &template, "build").unwrap();
        stop_all(&ops, std::time::Duration::from_millis(200)).await;

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut statuses = Vec::new();
        for child in &mut children {
            let status = loop {
                if let Some(status) = child.try_wait().unwrap() {
                    break Some(status);
                }
                if std::time::Instant::now() >= deadline {
                    break None;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            };
            statuses.push(status);
        }
        for child in &mut children {
            let _ = child.kill();
            let _ = child.wait();
        }
        for status in statuses {
            let status = status.expect("the build's process is gone");
            assert_eq!(status.signal(), Some(9), "{status:?}");
        }
    }

    #[test]
    fn op_of_reflects_running_state() {
        let ops = TemplateOps::default();
        assert_eq!(ops.op_of("lab1", "x86_64", "base"), Value::Null);
        let _guard = ops.try_begin("lab1", "x86_64", "base", "push").unwrap();
        let op = ops.op_of("lab1", "x86_64", "base");
        assert_eq!(op["kind"], "push");
        assert!(op["started"].as_str().is_some());
    }

    /// `template status` names the build VM while it can be reached, across
    /// every lab, and forgets it again when the build lets it go.
    #[test]
    fn running_ops_carry_the_build_machine_while_it_is_inspectable() {
        let ops = TemplateOps::default();
        assert!(ops.running().is_empty());
        let _build = ops.try_begin("lab-a", "x86_64", "base", "build").unwrap();
        let _push = ops.try_begin("", "x86_64", "other", "push").unwrap();
        let rows = ops.running();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r.machine.is_none()));

        ops.set_machine(
            "lab-a",
            "x86_64",
            "base",
            Some("build-x86_64-base/build".into()),
        );
        let build = ops
            .running()
            .into_iter()
            .find(|r| r.kind == "build")
            .unwrap();
        assert_eq!(build.lab, "lab-a");
        assert_eq!(build.machine.as_deref(), Some("build-x86_64-base/build"));

        ops.set_machine("lab-a", "x86_64", "base", None);
        assert!(ops.running().iter().all(|r| r.machine.is_none()));
    }

    /// `template status` shows the limit a running push is under.
    #[test]
    fn a_running_push_carries_its_upload_limit() {
        let ops = TemplateOps::default();
        let _push = ops.try_begin("", "x86_64", "base", "push").unwrap();
        assert_eq!(ops.running()[0].upload_limit, None);
        ops.set_upload_limit("", "x86_64", "base", Some(2_500_000));
        assert_eq!(ops.running()[0].upload_limit, Some(2_500_000));
    }

    #[tokio::test]
    async fn list_joins_defs_store_and_ops() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join(crate::paths::LAB_FILE),
            r#"import <vmlab.wcl>
template "base" {
  arch    = "x86_64"
  version = "1.0"
  registry = "ghcr.io/acme/base"
  source "scratch" { }
}
"#,
        )
        .unwrap();
        let ops = TemplateOps::default();
        let _guard = ops.try_begin("lab1", "x86_64", "base", "build").unwrap();
        let rows = list("lab1".into(), root.path().to_path_buf(), None, ops)
            .await
            .unwrap();
        let rows = rows.as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["name"], "base");
        assert_eq!(rows[0]["arch"], "x86_64");
        assert_eq!(rows[0]["version_prefix"], "1.0");
        assert_eq!(rows[0]["registry"], "ghcr.io/acme/base");
        assert_eq!(rows[0]["local_versions"], json!([]));
        assert_eq!(rows[0]["op"]["kind"], "build");
    }

    #[test]
    fn find_def_reports_missing_template() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join(crate::paths::LAB_FILE),
            "import <vmlab.wcl>\ntemplate \"base\" { arch = \"x86_64\" version = \"1\" source \"scratch\" { } }\n",
        )
        .unwrap();
        assert!(find_def(root.path(), None, "base", None).is_ok());
        let err = find_def(root.path(), None, "nope", None).unwrap_err();
        assert_eq!(err.code, crate::proto::ErrorCode::NotFound);
        assert!(err.message.contains("no template named"), "{err}");
    }

    #[test]
    fn find_def_requires_arch_for_duplicate_names() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join(crate::paths::LAB_FILE),
            r#"import <vmlab.wcl>
template "base" { arch = "x86_64" version = "1" source "scratch" { } }
template "base" { arch = "aarch64" version = "1" source "scratch" { } }
"#,
        )
        .unwrap();
        let err = find_def(root.path(), None, "base", None).unwrap_err();
        assert_eq!(err.code, crate::proto::ErrorCode::InvalidArgument);
        assert!(err.message.contains("ambiguous"), "{err}");
        assert_eq!(
            find_def(root.path(), None, "base", Some("aarch64"))
                .unwrap()
                .arch,
            "aarch64"
        );
    }
}
