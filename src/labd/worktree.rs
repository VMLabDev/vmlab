//! Worktree labs, the lab daemon's half (PRD §21, ADR-0019): `vmlab worktree
//! freeze` and `thaw`, restoring a freeze point, and the guards that keep a
//! frozen file from being written or a depended-on freeze from being removed.
//!
//! These run here rather than in the CLI for the reason every snapshot verb
//! does: the lab daemon owns `state.json` and knows each machine's power
//! state and disks, and a freeze rewrites both. What the plans are made of —
//! the facts, the refusals, the steps — lives in [`crate::freeze`]; this file
//! gathers the facts, holds the state lock across the run and commits the
//! records only once every disk is done.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use serde_json::{Value, json};

use super::forward_plan;
use super::freeze_clone;
use super::lab::LabRuntime;
use super::machine::Machine;
use super::state::LabState;
use super::vm::PowerState;
use crate::freeze::inspect::{self, disk_facts};
use crate::freeze::plan::{self, CARRIED, FreezeInput, FreezeMachine, ThawDisk, ThawInput};
use crate::freeze::ports;
use crate::freeze::steps::{execute, rolled_back};
use crate::freeze::{self as fz, WorktreeConfig};
use crate::proto::CommandError;
use crate::template::store::TemplateStore;

mod bundles;
mod export;

/// How long a freeze-point restore waits for a running machine to stop.
const STOP_WAIT: Duration = Duration::from_secs(60);

/// Why a locked snapshot (§21.3) refuses `verb`.
pub(crate) fn locked_refusal(machine: &str, snap: &str, generation: u32, verb: &str) -> String {
    format!(
        "\"{machine}\": snapshot \"{snap}\" was taken before generation {generation} was \
         frozen, so it lives in a frozen file that worktree labs read — it is locked, and \
         {verb} it would write that file. `vmlab worktree thaw` unlocks it once no worktree \
         uses the freeze"
    )
}

impl LabRuntime {
    /// Whether this lab is in a linked git worktree rather than the main
    /// checkout.
    fn in_linked_worktree(&self) -> bool {
        fz::main_lab_root(&self.root).is_some()
    }

    /// `vmlab worktree freeze <snapshot>` (§21.1).
    pub async fn worktree_freeze(&self, snapshot: &str) -> Result<Value> {
        super::vm::validate_snapshot_name(snapshot)?;
        let _working = self.working(format!("a worktree freeze at `{snapshot}`"));
        let _layout = self.freeze_delete.write().await;
        let mut state = self.state.lock().await;
        let previous = WorktreeConfig::load(&self.lab_local)?;
        let generation = fz::generations(&self.lab_local)
            .last()
            .copied()
            .into_iter()
            .chain(previous.as_ref().map(|c| c.generation))
            .max()
            .unwrap_or(0)
            + 1;
        let mut marked = state.clone();
        plan::mark_frozen(&mut marked, snapshot, generation);

        let mut machines = Vec::new();
        let mut carried = BTreeMap::new();
        for m in self.machines() {
            let name = m.name().to_string();
            let mut disks = Vec::new();
            for path in m.disk_paths() {
                let facts = disk_facts(&path).await?;
                disks.push((path, facts));
            }
            let present: Vec<String> = CARRIED
                .iter()
                .filter(|f| m.local_dir().join(f).exists())
                .map(|f| f.to_string())
                .collect();
            carried.insert(name.clone(), present);
            machines.push(FreezeMachine {
                record: state
                    .machines
                    .get(&name)
                    .and_then(|s| s.snapshots.get(snapshot))
                    .cloned(),
                stopped: m.state().await == PowerState::Stopped,
                local_dir: m.local_dir().to_path_buf(),
                state_json: serde_json::to_vec_pretty(
                    &marked.machines.get(&name).cloned().unwrap_or_default(),
                )?,
                name,
                disks,
            });
        }
        let volumes: Vec<String> = std::fs::read_dir(self.lab_local.join(fz::VOLUMES_DIR))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().is_dir())
            .filter_map(|e| e.file_name().to_str().map(str::to_string))
            .collect();
        let input = FreezeInput {
            lab_local: self.lab_local.clone(),
            in_linked_worktree: self.in_linked_worktree(),
            generation,
            snapshot: snapshot.to_string(),
            machines,
            volumes,
        };
        let plan = plan::plan_freeze(&input, &carried)?;
        // The frozen files go on needing the templates when the machines are
        // destroyed. Recorded before they are there, and again after it, for
        // a correction of the list that ran in between.
        let uses = self.template_uses();
        let frozen: Vec<(PathBuf, PathBuf)> = input
            .machines
            .iter()
            .flat_map(|m| m.disks.iter().map(move |(disk, _)| (&m.name, disk)))
            .filter_map(|(name, disk)| {
                let dir = fz::machine_dir(&self.lab_local, generation, name);
                Some((dir.join(disk.file_name()?), disk.clone()))
            })
            .collect();
        drop(uses.hold(frozen.clone()).await?);
        let applied = execute(plan).await?;
        if let Err(e) = uses
            .note(frozen.into_iter().map(|(disk, _)| disk).collect())
            .await
        {
            let failed = applied.rollback().await;
            return Err(rolled_back(e, &failed));
        }

        // The records, then `worktree.json` last: its presence is what makes
        // the family frozen, so it appears only once everything under it is.
        // The main lab's declared fixed ports go into the family's port
        // record as slot 0's before it (§21.7), so a worktree lab never
        // takes one while the main lab is down; a failure puts back the
        // main lab's records as they were and leaves the worktrees' alone.
        let config = WorktreeConfig {
            generation,
            snapshot: snapshot.to_string(),
            // A base imported from another machine stays one: refreezing
            // keeps the guests' identities (#2690, Q5).
            imported: previous.as_ref().is_some_and(|p| p.imported),
        };
        let declared = ports::main_declared(forward_plan::declared_fixed(&self.config().lab));
        let mut main_ports = None;
        let committed = marked
            .save(&self.lab_local)
            .and_then(|()| {
                ports::update(&self.lab_local, |f| {
                    main_ports = Some(f.main_records());
                    f.replace_main(declared);
                })
            })
            .and_then(|()| config.save(&self.lab_local));
        if let Err(e) = committed {
            let failed = applied.rollback().await;
            let _ = state.save(&self.lab_local);
            if let Some(records) = main_ports {
                let _ = ports::restore_main(&self.lab_local, records);
            }
            let _ = match &previous {
                Some(p) => p.save(&self.lab_local),
                None => WorktreeConfig::remove(&self.lab_local),
            };
            return Err(rolled_back(e, &failed));
        }
        *state = marked;
        let warnings = applied.finish().await;
        let names: Vec<String> = input.machines.iter().map(|m| m.name.clone()).collect();
        self.events.emit(
            "worktree.frozen",
            json!({"generation": generation, "snapshot": snapshot, "machines": names}),
        );
        Ok(json!({
            "generation": generation,
            "snapshot": snapshot,
            "machines": names,
            "warnings": warnings,
        }))
    }

    /// `vmlab worktree import <archive>` (`docs/plans/worktree-base-export/
    /// DESIGN.md` D7, #2690): install another machine's exported base as
    /// generation 1 and build the main lab from it.
    ///
    /// In order, nothing written before K1 to K7 pass: `base.json` read on
    /// its own and checked against this lab, the store and the image cache;
    /// the bounded unpack into a staging directory inside `.vmlab/` and K8;
    /// the header checks; then one step list with undos — the rebind, the
    /// move to `freeze/1/`, the read-only disks, and each machine built from
    /// the freeze as a worktree lab's `up` builds it (§21.2) — and last the
    /// records, the port record and `worktree.json`, marked imported. Any
    /// failure after the first step undoes every step.
    ///
    /// Hold the store lock through commit. Bundled imports need the
    /// exclusive lock to undo newly installed versions on failure.
    pub async fn worktree_import(&self, archive: &Path) -> Result<Value> {
        self.worktree_import_with(
            archive,
            TemplateStore::open(&self.host_cfg)?,
            crate::oci::image::ImageCache::open_default(),
            crate::config::hypervisor::HostFacts::probe(),
        )
        .await
    }

    /// [`Self::worktree_import`] against the template store `store`, the
    /// image cache `cache` and the host `host` (K6).
    pub(super) async fn worktree_import_with(
        &self,
        archive: &Path,
        store: TemplateStore,
        cache: crate::oci::image::ImageCache,
        host: crate::config::hypervisor::HostFacts,
    ) -> Result<Value> {
        use crate::freeze::base::check::{self as k, ImportFacts};
        use crate::freeze::base::{BaseManifest, install, unpack};

        let _working = self.working("a worktree base import");
        let _layout = self.freeze_delete.write().await;
        let mut state = self.state.lock().await;

        let path = archive.to_path_buf();
        let manifest_bytes = blocking(move || unpack::read_manifest(&path))
            .await
            .map_err(|e| CommandError::conflict(format!("{e:#}")))?;
        let parsed = BaseManifest::parse(&manifest_bytes);
        let bundled = parsed.as_ref().is_ok_and(|m| m.with_templates);
        let mut versions = blocking(move || bundles::Versions::new(store, bundled)).await?;
        let (local, mut template_disks) = match parsed {
            Ok(m) => store_facts(&versions, &cache, &m)?,
            // K1 refuses it below, with the reason.
            Err(_) => Default::default(),
        };
        let mut facts = ImportFacts {
            vmlab: crate::version::BUILD.to_string(),
            lab: self.import_lab_facts().await?,
            declared: self.import_declared(&host),
            store: local,
        };
        let accepted = k::preflight(&manifest_bytes, &facts)
            .map_err(|refused| CommandError::conflict(refused.to_string()))?;
        let manifest = accepted.manifest;

        let prefix = format!("{}base-", crate::staging::STAGING_PREFIX);
        let _ = crate::staging::sweep(&self.lab_local, &prefix);
        let staging = crate::staging::StagingDir::create(&self.lab_local, &prefix, 0o700)?;
        let staged = staging.path().to_path_buf();
        let rebinds = {
            let (archive, staged, manifest, bytes) = (
                archive.to_path_buf(),
                staged.clone(),
                manifest.clone(),
                manifest_bytes.clone(),
            );
            blocking(move || {
                let unpacked = unpack::unpack(&archive, &staged, &bytes, &manifest)?;
                unpack::verify(&staged, &unpacked)?;
                unpack::check_staged(&staged, &manifest)
            })
            .await
            .map_err(|e| CommandError::conflict(format!("{e:#}")))?
        };

        if bundled {
            let dir = staged.clone();
            let base = manifest.clone();
            versions = blocking(move || versions.install(&dir, &base))
                .await
                .map_err(|e| CommandError::conflict(format!("{e:#}")))?;
            (facts.store, template_disks) = store_facts(&versions, &cache, &manifest)?;
            k::check(&manifest_bytes, &facts)
                .map_err(|refused| CommandError::conflict(refused.to_string()))?;
        }
        let config = WorktreeConfig {
            generation: crate::freeze::base::IMPORTED_GENERATION,
            snapshot: manifest.snapshot.clone(),
            imported: true,
        };
        let observed = freeze_clone::observe_import(
            &self.root,
            &self.lab_local,
            &staged,
            config.clone(),
            &self.freeze_declared,
        );
        let built = freeze_clone::plan(&self.freeze_declared, &observed)
            .expect("an import observes a family");
        let not_cloned: Vec<String> = manifest
            .machines
            .iter()
            .filter_map(|m| match built.machines.get(&m.name) {
                Some(freeze_clone::Source::Freeze(_)) => None,
                Some(freeze_clone::Source::Template(why) | freeze_clone::Source::Refused(why)) => {
                    Some(format!("\"{}\": {why}", m.name))
                }
                Some(freeze_clone::Source::Built) => {
                    Some(format!("\"{}\": it has a disk already", m.name))
                }
                None => Some(format!(
                    "\"{}\": vmlab.wcl declares no such machine",
                    m.name
                )),
            })
            .collect();
        if !not_cloned.is_empty() {
            return Err(CommandError::conflict(format!(
                "the worktree base cannot be imported: a machine of the archive would not be built \
                 from it:\n  {}",
                not_cloned.join("\n  ")
            ))
            .into());
        }
        let mut steps = install::plan_install(&install::InstallInput {
            lab_local: self.lab_local.clone(),
            staging: staged.clone(),
            rebinds: rebinds
                .into_iter()
                .map(|r| {
                    let template = template_disks
                        .get(&r.machine)
                        .cloned()
                        .expect("K5 found every VM's template");
                    (r.disk, template)
                })
                .collect(),
            disks: unpack::disk_paths(&manifest),
        })?;
        freeze_clone::install_steps(&built, &mut steps);
        // The frozen disk of each VM and the disk that is cloned from it.
        let disks: Vec<(PathBuf, PathBuf)> = template_disks
            .iter()
            .flat_map(|(name, template)| {
                let disk = crate::freeze::base::VM_PRIMARY_DISK;
                [
                    fz::machine_dir(&self.lab_local, config.generation, name),
                    self.lab_local.join("vms").join(name),
                ]
                .map(|dir| (dir.join(disk), template.clone()))
            })
            .collect();
        let (root, data) = (self.root.clone(), self.lab_local.clone());
        versions = blocking(move || {
            let lab = crate::template::store::uses::Lab {
                root: &root,
                data: &data,
            };
            versions.record(lab, &disks)?;
            Ok(versions)
        })
        .await?;
        let applied = execute(steps).await?;

        // The records, the ports and the ledgers, then `worktree.json` last,
        // as a freeze commits: its presence is what makes the family frozen.
        let mut imported = state.clone();
        for (name, clone) in built.clones() {
            imported
                .machines
                .insert(name.to_string(), clone.record.clone());
        }
        let declared = ports::main_declared(forward_plan::declared_fixed(&self.config().lab));
        let mut main_ports = None;
        let mut ledgers: Vec<(PathBuf, Option<Vec<u8>>)> = Vec::new();
        let committed = imported
            .save(&self.lab_local)
            .and_then(|()| {
                ports::update(&self.lab_local, |f| {
                    main_ports = Some(f.main_records());
                    f.replace_main(declared);
                })
            })
            .and_then(|()| {
                // An `@dev` machine's guest tree is the exporter's: the
                // re-seed carries this checkout's tree in before its watch
                // opens (§19.6), as for a worktree clone.
                for (name, _) in built.clones() {
                    let Some(ws) = self.ledger_workspace_of(name) else {
                        continue;
                    };
                    ledgers.push((ws.ledger_path.clone(), std::fs::read(&ws.ledger_path).ok()));
                    crate::labd::workspace::ledger::Ledger::mark_rewound(
                        &ws.ledger_path,
                        &ws.host_root,
                        &ws.guest_root,
                    )?;
                }
                Ok(())
            })
            .and_then(|()| config.save(&self.lab_local));
        if let Err(e) = committed {
            let failed = applied.rollback().await;
            let _ = state.save(&self.lab_local);
            if let Some(records) = main_ports {
                let _ = ports::restore_main(&self.lab_local, records);
            }
            for (path, before) in ledgers {
                let _ = match before {
                    Some(bytes) => std::fs::write(&path, bytes),
                    None => std::fs::remove_file(&path),
                };
            }
            let _ = WorktreeConfig::remove(&self.lab_local);
            return Err(rolled_back(e, &failed));
        }
        versions.commit();
        *state = imported;
        let warnings = applied.finish().await;
        let names: Vec<String> = manifest.machines.iter().map(|m| m.name.clone()).collect();
        self.events.emit(
            "worktree.imported",
            json!({
                "generation": config.generation,
                "snapshot": config.snapshot,
                "machines": names,
                "vmlab": manifest.vmlab,
            }),
        );
        Ok(json!({
            "generation": config.generation,
            "snapshot": config.snapshot,
            "machines": names,
            "notes": accepted.notes,
            "warnings": warnings,
        }))
    }

    /// K2's facts: where the lab stands before an import.
    async fn import_lab_facts(&self) -> Result<crate::freeze::base::check::LabFacts> {
        let mut running = Vec::new();
        let mut with_disks = Vec::new();
        for m in self.machines() {
            if m.state().await != PowerState::Stopped {
                running.push(m.name().to_string());
            }
            if m.disk_paths().iter().any(|p| p.exists()) {
                with_disks.push(m.name().to_string());
            }
        }
        let with_volumes = std::fs::read_dir(self.lab_local.join(fz::VOLUMES_DIR))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().is_dir())
            .filter_map(|e| e.file_name().to_str().map(str::to_string))
            .collect();
        let free_bytes = nix::sys::statvfs::statvfs(&self.lab_local)
            .map(|s| s.blocks_available() * s.fragment_size())
            .unwrap_or(0);
        Ok(crate::freeze::base::check::LabFacts {
            linked_worktree: self.in_linked_worktree(),
            running,
            frozen: WorktreeConfig::load(&self.lab_local)?.is_some()
                || fz::freeze_root(&self.lab_local).exists(),
            with_disks,
            with_volumes,
            free_bytes,
        })
    }

    /// K3, K4 and K6's facts: every machine the lab file declares.
    fn import_declared(
        &self,
        host: &crate::config::hypervisor::HostFacts,
    ) -> Vec<crate::freeze::base::check::DeclaredMachine> {
        use crate::config::hypervisor::vmlab_refusals;
        use crate::config::model::MachineCfg;
        use crate::freeze::base::MachineKind;
        use crate::freeze::base::check::{DeclaredDisk, DeclaredMachine};
        let config = self.config();
        // The hardware a template adds is not resolved here: what vmlab-hv
        // refuses of it is said again by `up` before any boot, as today.
        let vms = config.lab.vms.iter().map(|vm| DeclaredMachine {
            name: vm.name.clone(),
            kind: MachineKind::Vm,
            source: super::vm::clone_source(vm),
            disks: std::iter::once(DeclaredDisk {
                name: crate::freeze::base::VM_PRIMARY_DISK.to_string(),
                virtual_size: vm.disk,
            })
            .chain(vm.extra_disks.iter().map(|d| DeclaredDisk {
                name: format!("disk-{}.qcow2", d.name),
                virtual_size: d.size.filter(|_| d.from.is_none()),
            }))
            .collect(),
            refusals: vmlab_refusals(MachineCfg::Vm(vm), host, None),
        });
        let containers = config.lab.containers.iter().map(|c| DeclaredMachine {
            name: c.name.clone(),
            kind: MachineKind::Container,
            source: c.image.reference.clone(),
            disks: vec![DeclaredDisk {
                name: crate::freeze::base::CONTAINER_DISK.to_string(),
                virtual_size: None,
            }],
            refusals: vmlab_refusals(MachineCfg::Container(c), host, None),
        });
        vms.chain(containers).collect()
    }

    /// `vmlab worktree thaw` (§21.3).
    pub async fn worktree_thaw(&self, drop_online: bool) -> Result<Value> {
        let _working = self.working("a worktree thaw");
        if self.in_linked_worktree() {
            return Err(CommandError::conflict(
                "this lab is in a linked git worktree; only the main checkout's lab thaws — \
                 run `vmlab worktree thaw` there",
            )
            .into());
        }
        let freeze_root = fz::freeze_root(&self.lab_local);
        if WorktreeConfig::load(&self.lab_local)?.is_none() && !freeze_root.exists() {
            return Err(CommandError::conflict(
                "this lab is not frozen, so there is nothing to thaw",
            )
            .into());
        }
        self.refuse_while_depended_on("cannot thaw").await?;

        let _layout = self.freeze_delete.write().await;
        let mut state = self.state.lock().await;
        let mut points = inspect::generation_points(&self.lab_local);
        for m in state.machines.values() {
            for (name, r) in &m.snapshots {
                if let Some(g) = r.freeze_point {
                    points.entry(g).or_insert_with(|| name.clone());
                }
            }
        }
        let mut machines = Vec::new();
        for m in self.machines() {
            let mut disks = Vec::new();
            for path in m.disk_paths() {
                let mut chain = inspect::chain(&path).await.into_iter();
                let Some(top) = chain.next() else { continue };
                let layers = chain
                    .map_while(|f| inspect::generation_of(&f.path, &freeze_root).map(|g| (g, f)))
                    .collect();
                disks.push(ThawDisk { top, layers });
            }
            let online_records = state
                .machines
                .get(m.name())
                .into_iter()
                .flat_map(|s| s.snapshots.iter())
                .filter(|(_, r)| r.online)
                .map(|(n, _)| n.clone())
                .collect();
            machines.push(plan::ThawMachine {
                name: m.name().to_string(),
                stopped: m.state().await == PowerState::Stopped,
                disks,
                online_records,
            });
        }
        let input = ThawInput {
            lab_local: self.lab_local.clone(),
            in_linked_worktree: false,
            machines,
            points,
            drop_online,
        };
        let thaw = plan::plan_thaw(&input)?;
        let applied = execute(thaw.plan).await?;

        let mut thawed = state.clone();
        let removed = plan::thaw_records(&mut thawed, &thaw.survivors);
        if let Err(e) = thawed.save(&self.lab_local) {
            let failed = applied.rollback().await;
            let _ = state.save(&self.lab_local);
            return Err(rolled_back(e, &failed));
        }
        *state = thawed;
        let mut warnings = Vec::new();
        if let Err(e) = WorktreeConfig::remove(&self.lab_local) {
            warnings.push(format!("{e:#}"));
        }
        // Outside a family nothing shifts a port (§21.7).
        if let Err(e) = ports::remove(&self.lab_local) {
            warnings.push(format!("{e:#}"));
        }
        warnings.extend(applied.finish().await);
        let removed: Vec<Value> = removed
            .into_iter()
            .map(|(machine, name)| json!({"machine": machine, "name": name}))
            .collect();
        self.events
            .emit("worktree.thawed", json!({"dropped": removed.clone()}));
        Ok(json!({"dropped": removed, "warnings": warnings}))
    }

    /// Refuse `what` while a linked worktree's disk backs onto any of this
    /// lab's generations (§21.5). Nothing to check in a linked worktree or a
    /// lab that was never frozen.
    pub(crate) async fn refuse_while_depended_on(&self, what: &str) -> Result<()> {
        if self.in_linked_worktree() || !fz::freeze_root(&self.lab_local).exists() {
            return Ok(());
        }
        let deps = inspect::dependants(&self.root).await;
        if deps.is_empty() {
            return Ok(());
        }
        Err(CommandError::conflict(inspect::dependants_refusal(what, &deps)).into())
    }

    /// Restore the freeze point of generation `generation` on `m` (§21.3):
    /// stop it like any offline restore, then empty its overlays down to the
    /// frozen files they back onto, and put back the UEFI variables and the
    /// TPM state the freeze copied. The same in the main lab and a worktree.
    ///
    /// The caller has asked [`Self::plan_freeze_point_restore`] already. It
    /// is asked again here, ahead of the stop, for a caller that did not.
    pub(crate) async fn restore_freeze_point(
        &self,
        m: &Arc<dyn Machine>,
        snap: &str,
        generation: u32,
    ) -> Result<()> {
        if m.state().await != PowerState::Stopped {
            self.plan_freeze_point_restore(m.as_ref(), snap, generation)
                .await?;
            self.stop_with_forwards(m.as_ref(), false).await?;
            m.wait_state(PowerState::Stopped, STOP_WAIT).await?;
        }
        // Planned from the disks as the stop left them.
        let plan = self
            .plan_freeze_point_restore(m.as_ref(), snap, generation)
            .await?;
        let applied = execute(plan).await?;
        for warning in applied.finish().await {
            tracing::warn!("{}: {warning}", m.name());
        }
        Ok(())
    }

    /// The steps of a freeze-point restore of `m`, or why it is refused
    /// (§21.3). It reads the disks' headers and changes nothing, so a restore
    /// asks it before anything moves and again once the machine has stopped.
    pub(crate) async fn plan_freeze_point_restore(
        &self,
        m: &dyn Machine,
        snap: &str,
        generation: u32,
    ) -> Result<crate::freeze::steps::Plan> {
        let mut disks = Vec::new();
        for path in m.disk_paths() {
            let facts = disk_facts(&path).await?.ok_or_else(|| {
                CommandError::conflict(format!(
                    "\"{}\" has no disk {} to restore",
                    m.name(),
                    path.display()
                ))
            })?;
            disks.push(facts);
        }
        let firmware = inspect::firmware_facts(m.local_dir(), &disks);
        plan::plan_point_restore(m.name(), snap, generation, &disks, &firmware)
    }
}

/// Run `f` off the async runtime.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| anyhow::anyhow!("worktree import task: {e}"))?
}

/// K5's facts: what the template store and the image cache hold for the
/// manifest's backings, and for each VM the local template disk its primary
/// disk is rebound to when the digests agree. The image cache is asked
/// offline only: an image it lacks counts as pullable, because `up` pulls a
/// container at the digest its record pins.
fn store_facts(
    versions: &bundles::Versions,
    cache: &crate::oci::image::ImageCache,
    manifest: &crate::freeze::base::BaseManifest,
) -> Result<(
    crate::freeze::base::check::StoreFacts,
    BTreeMap<String, PathBuf>,
)> {
    use crate::freeze::base::Backing;
    use crate::freeze::base::check::{ImageFact, StoreFacts, TemplateFact};
    let mut facts = StoreFacts::default();
    let mut disks = BTreeMap::new();
    for m in &manifest.machines {
        match &m.backing {
            Backing::Template(t) => {
                let Some((arch, rest)) = t.reference.split_once('/') else {
                    continue;
                };
                let Some((name, version)) = rest.split_once('@') else {
                    continue;
                };
                // A name the store refuses as a key, or a corrupt version,
                // is a template the store does not hold.
                let Ok(Some(installed)) = versions.installed(arch, name, version) else {
                    continue;
                };
                let base = match &installed.meta.sha256 {
                    Some(d) => d.clone(),
                    None => crate::template::store::sha256_file(&installed.disk_path)?,
                };
                let mut chain = vec![base];
                let mut disk = installed.disk_path.clone();
                if let Some(v) = &t.variant {
                    let Some(variant) = installed.meta.variants.iter().find(|x| &x.name == v)
                    else {
                        continue;
                    };
                    chain.push(variant.sha256.clone());
                    disk = installed.variant_disk(v);
                }
                facts.templates.insert(
                    (t.reference.clone(), t.variant.clone()),
                    TemplateFact {
                        disks: chain,
                        local: installed.meta.pulled_from.is_none(),
                    },
                );
                disks.insert(m.name.clone(), disk);
            }
            Backing::Image(i) => {
                let fact = if cache.cached_image(&i.digest).is_some() {
                    ImageFact::Cached
                } else {
                    ImageFact::Pullable
                };
                facts.images.insert(i.digest.clone(), fact);
            }
        }
    }
    Ok((facts, disks))
}

/// The refusal for taking a snapshot under a name a freeze owns: a locked
/// record's, or a freeze point's. Taking it again would replace the record
/// that says where the snapshot really lives.
pub(crate) fn take_refusal(state: &LabState, machine: &str, snap: &str) -> Option<String> {
    let record = state.machines.get(machine)?.snapshots.get(snap)?;
    if let Some(g) = record.frozen_in {
        return Some(locked_refusal(machine, snap, g, "replacing"));
    }
    record.freeze_point.map(|g| {
        format!(
            "\"{machine}\": \"{snap}\" is generation {g}'s freeze point, which every lab of \
             the family restores — take the new snapshot under another name"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::labd::state::SnapshotRecord;

    fn record() -> SnapshotRecord {
        SnapshotRecord {
            online: false,
            taken_at: chrono::Utc::now(),
            image_digest: None,
            freeze_point: None,
            frozen_in: None,
            hypervisor: Default::default(),
            machine_digest: None,
        }
    }

    #[test]
    fn a_freeze_owned_name_cannot_be_taken_again() {
        let mut state = LabState::default();
        let m = state.machine_mut("dc");
        let mut locked = record();
        locked.frozen_in = Some(1);
        let mut point = record();
        point.freeze_point = Some(2);
        m.snapshots.insert("early".into(), locked);
        m.snapshots.insert("base".into(), point);
        m.snapshots.insert("plain".into(), record());
        let why = take_refusal(&state, "dc", "early").unwrap();
        assert!(why.contains("vmlab worktree thaw"), "{why}");
        let why = take_refusal(&state, "dc", "base").unwrap();
        assert!(why.contains("freeze point"), "{why}");
        assert_eq!(take_refusal(&state, "dc", "plain"), None);
        assert_eq!(take_refusal(&state, "dc", "new"), None);
    }
}
