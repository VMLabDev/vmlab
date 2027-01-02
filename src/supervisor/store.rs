//! The template store and the OCI registries it talks to, as supervisor
//! commands (PRD §3, §6).
//!
//! PRD §3 gives the supervisor "serialised writes to the template store
//! (pulls, builds, imports …; reads are lock-free)". This module is that
//! ownership in code: every `store.*` and `registry.*` command lands here, and
//! nothing above the supervisor opens the store itself. The store's own
//! `flock` still does the serialising — routing is about there being one
//! implementation, not about safety.
//!
//! Reads route for the same reason and take no lock, exactly as they did when
//! the CLI ran them in-process.
//!
//! **Failures answer with [`ErrorCode::Failed`]**, the code for "attempted,
//! and it failed". That is deliberate rather than lazy: these commands
//! replaced in-process CLI work whose every failure exited 1, and `Failed` is
//! the code that still exits 1. A wrongly *shaped* request is still an
//! `invalid_argument` — the wire decoder answers that before a handler runs.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};

use super::Supervisor;
use super::backing;
use super::templates::op_sink;
use crate::config::model::{TemplateRef, VariantRef, parse_template_ref};
use crate::proto::{CommandError, Event};
use crate::template::TemplateStore;
use crate::template::meta::TemplateMeta;
use crate::template::store::uses;
use crate::template::store_view::{
    ForgottenUses, InstalledVersion, NeededVersion, PrunePlan, PushStarted, RemoteStatus,
    ScannedUses, StoreEntry, StoredVersion, TemplateSummary, TemplateUse, VariantSummary,
};

/// Serialise a typed answer, which cannot realistically fail — every view in
/// `store_view` is plain data.
fn answer<T: serde::Serialize>(value: T) -> Result<Value, CommandError> {
    serde_json::to_value(value).map_err(|e| CommandError::internal(e.to_string()))
}

fn store() -> Result<TemplateStore> {
    TemplateStore::open_default()
}

/// A local store reference, split.
struct StoreRef {
    arch: String,
    name: String,
    version: Option<String>,
    variant: Option<VariantRef>,
}

/// Split `<arch>/<name>[@<version>][#<variant>]`, refusing anything that is
/// not a local store reference.
fn parse_store_ref(reference: &str) -> Result<StoreRef> {
    match parse_template_ref(reference).map_err(|e| anyhow!(e))? {
        TemplateRef::Store {
            arch,
            name,
            version,
            variant,
        } => Ok(StoreRef {
            arch,
            name,
            version,
            variant,
        }),
        _ => bail!("expected a local store reference `<arch>/<name>[@<version>]`"),
    }
}

/// Split a reference that names a whole version, refusing a `#<variant>`.
fn parse_version_ref(reference: &str) -> Result<(String, String, Option<String>)> {
    let r = parse_store_ref(reference)?;
    if let Some(v) = r.variant {
        bail!(
            "`{reference}` names one variant (`#{v}`); this command works on a whole version — \
             drop the `#{v}`"
        );
    }
    Ok((r.arch, r.name, r.version))
}

fn disk_path(store: &TemplateStore, t: &TemplateMeta) -> PathBuf {
    store
        .version_path(&t.arch, &t.name, &t.version)
        .join(crate::template::store::DISK_FILE)
}

/// The base disk, then every variant overlay, of one listed version.
fn disks(store: &TemplateStore, t: &TemplateMeta) -> Vec<PathBuf> {
    let base = disk_path(store, t);
    let dir = base.parent().map(PathBuf::from).unwrap_or_default();
    let mut out = vec![base];
    out.extend(
        t.variants
            .iter()
            .map(|v| dir.join(crate::template::meta::variant_disk_rel(&v.name))),
    );
    out
}

fn file_size(path: &std::path::Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

/// Everything one version occupies: the base and its variant overlays.
fn disk_size(store: &TemplateStore, t: &TemplateMeta) -> u64 {
    disks(store, t).iter().map(|d| file_size(d)).sum()
}

/// A listed version's variants as `template list` shows them: the default
/// marked, a stale one flagged, each overlay's own size.
fn variant_rows(store: &TemplateStore, t: &TemplateMeta) -> Vec<VariantSummary> {
    let default = t.default_variant().map(|d| d.name.clone());
    let dir = disk_path(store, t)
        .parent()
        .map(PathBuf::from)
        .unwrap_or_default();
    t.variants
        .iter()
        .map(|v| VariantSummary {
            name: v.name.clone(),
            default: default.as_deref() == Some(v.name.as_str()),
            stale: t.is_stale(v),
            description: v.description.clone(),
            created: v.created.to_rfc3339(),
            sha256: v.sha256.clone(),
            size: file_size(&dir.join(crate::template::meta::variant_disk_rel(&v.name))),
        })
        .collect()
}

/// `store.list`: every template in the store with its disk size, and — when
/// asked — whether that exact version and architecture is already published.
pub async fn list(remote: bool) -> Result<Value, CommandError> {
    let (templates, sizes, variants, private) =
        tokio::task::spawn_blocking(move || -> Result<_> {
            let store = store()?;
            let templates = store.list()?;
            let sizes: Vec<u64> = templates
                .iter()
                .map(|t| file_size(&disk_path(&store, t)))
                .collect();
            let variants: Vec<Vec<VariantSummary>> =
                templates.iter().map(|t| variant_rows(&store, t)).collect();
            let private: Vec<bool> = templates
                .iter()
                .map(|t| store.is_private_version(&t.arch, &t.name, &t.version))
                .collect();
            Ok((templates, sizes, variants, private))
        })
        .await
        .map_err(|e| e.to_string())??;

    let statuses: Vec<RemoteStatus> = if remote {
        use futures::StreamExt as _;
        // Owned triples first: the futures outlive the borrow of `templates`.
        let asked: Vec<(Option<String>, String, String)> = templates
            .iter()
            .map(|t| (t.registry.clone(), t.version.clone(), t.arch.clone()))
            .collect();
        futures::stream::iter(
            asked
                .into_iter()
                .map(|(registry, version, arch)| registry_status(registry, version, arch)),
        )
        .buffered(8)
        .collect()
        .await
    } else {
        Vec::new()
    };

    let rows: Vec<StoreEntry> = templates
        .iter()
        .enumerate()
        .map(|(i, t)| StoreEntry {
            meta: TemplateSummary::from(t),
            size: sizes[i],
            remote: statuses.get(i).copied(),
            private: private[i],
            variants: variants[i].clone(),
        })
        .collect();
    answer(rows)
}

/// Whether the registry a template names already carries this exact version
/// and architecture.
async fn registry_status(registry: Option<String>, version: String, arch: String) -> RemoteStatus {
    let Some(reg) = registry else {
        return RemoteStatus::Local;
    };
    let Ok(r) = crate::oci::Registry::new(&reg) else {
        return RemoteStatus::Unknown;
    };
    match r.index_arches(&version).await {
        Ok(arches) if arches.contains(&arch) => RemoteStatus::Published,
        _ => RemoteStatus::Missing,
    }
}

/// `store.remove`: drop one exact version — the base and every variant — or,
/// for `<arch>/<name>@<version>#<variant>`, that one variant (§6.6).
///
/// Refused, unless forced, while a clone in a registered lab is backed by a
/// disk the removal would delete: the base or a variant overlay for a
/// version, the overlay alone for a variant.
///
/// In a shared store another account can need the version too. `used_by` names
/// the accounts that a forced removal passes over (U7).
pub async fn remove(
    reference: String,
    force: bool,
    used_by: Vec<String>,
) -> Result<Value, CommandError> {
    if !force && !used_by.is_empty() {
        return Err(CommandError::invalid("used_by needs force"));
    }
    let passed: Vec<u32> = used_by
        .iter()
        .map(|account| uses::account_number(account))
        .collect::<Result<_>>()
        .map_err(|e| format!("{e:#}"))?;
    let store = store()?.passing_marks_of(passed);
    let removed = remove_from(store, registered_labs, reference, force)
        .await
        .map_err(|e| format!("{e:#}"))?;
    answer(removed)
}

/// [`remove`] from `store`, with `labs` the registered labs. The clones are
/// scanned under the store's exclusive lock, which a lab holds shared while
/// it makes a clone, so a clone made while the removal waits for the lock
/// is seen, and none can be made between the scan and the deletion (review
/// templates-registry N7).
async fn remove_from(
    store: TemplateStore,
    labs: impl Fn() -> Vec<(String, PathBuf)> + Send + 'static,
    reference: String,
    force: bool,
) -> Result<StoredVersion> {
    let r = parse_store_ref(&reference)?;
    tokio::task::spawn_blocking(move || -> Result<StoredVersion> {
        let StoreRef {
            arch,
            name,
            version,
            variant,
        } = r;
        let version = version.ok_or_else(|| {
            anyhow!("specify the exact version to remove, e.g. {arch}/{name}@<version>")
        })?;
        let variant = variant.map(|v| v.as_str().to_string());
        store.remove(
            &arch,
            &name,
            &version,
            variant.as_deref(),
            force,
            &|doomed| {
                if force {
                    return None;
                }
                match clones_now(&store, &labs()) {
                    Ok(in_use) => backed_clones_reason(&in_use, doomed),
                    Err(reason) => Some(reason),
                }
            },
        )?;
        Ok(StoredVersion {
            arch,
            name,
            version,
            variant,
        })
    })
    .await
    .context("template removal task")?
}

/// Why `doomed` cannot be deleted: the clones (`lab/vm`) backed by one of
/// them. `None` when none is.
pub(super) fn backed_clones_reason(
    clones: &[(PathBuf, String)],
    doomed: &[PathBuf],
) -> Option<String> {
    let doomed: HashSet<PathBuf> = doomed.iter().map(|d| uses::real(d)).collect();
    // A machine reaches a doomed disk through several of its own disks, or
    // a base through its variant: name it once.
    let mut named = HashSet::new();
    let mut users: Vec<&str> = clones
        .iter()
        .filter(|(backing, _)| doomed.contains(backing))
        .map(|(_, who)| who.as_str())
        .filter(|who| named.insert(*who))
        .collect();
    let all = users.len();
    users.retain(|who| *who != uses::UNKNOWN_LABS);
    match users.as_slice() {
        [] => (all != 0).then(|| uses::UNKNOWN_LABS.to_owned()),
        [one] => Some(format!("the clone of machine {one} is backed by it")),
        many => Some(format!(
            "the clones of machines {} are backed by it",
            many.join(", ")
        )),
    }
}

/// `store.prune`: per `<arch>/<name>` family, keep the `keep` newest builds
/// and drop the rest.
///
/// The answer is always the plan — what would go, what is being kept back
/// because a clone still leans on it, and how many bytes are involved — with
/// `applied` saying whether it was carried out. A caller that wants a dry run
/// asks for the plan and stops there, which is one code path rather than two.
pub async fn prune(
    filter: Option<String>,
    keep: usize,
    apply: bool,
    force: bool,
) -> Result<Value, CommandError> {
    if keep == 0 {
        return Err(CommandError::failed(
            "keep must be >= 1 (use `store.remove` to remove specific versions)",
        ));
    }
    let plan = prune_in(store()?, registered_labs, filter, keep, apply, force)
        .await
        .map_err(|e| format!("{e:#}"))?;
    answer(plan)
}

/// [`prune`] in `store`, with `labs` the registered labs. An applied prune
/// scans the clones and removes under one hold of the store's exclusive
/// lock, which a lab holds shared while it makes a clone: a clone made
/// while the prune waits for the lock holds its version back, and none can
/// be made between the scan and the deletion (review templates-registry N7).
async fn prune_in(
    store: TemplateStore,
    labs: impl Fn() -> Vec<(String, PathBuf)> + Send + 'static,
    filter: Option<String>,
    keep: usize,
    apply: bool,
    force: bool,
) -> Result<PrunePlan> {
    let templates = tokio::task::spawn_blocking({
        let store = store.clone();
        move || store.list()
    })
    .await
    .context("template list task")??;

    let candidates = superseded(templates, filter.as_deref(), keep);

    if !apply {
        // In-use protection: store disks currently backing a clone are
        // skipped unless forced.
        let in_use: HashSet<PathBuf> = if force || candidates.is_empty() {
            HashSet::new()
        } else {
            clones_of(&store, &labs())
                .await
                .map_err(|reason| anyhow!(reason))?
                .into_iter()
                .map(|(backing, _)| backing)
                .collect()
        };
        return Ok(prune_plan(&store, candidates, &in_use, false).0);
    }

    tokio::task::spawn_blocking(move || -> Result<PrunePlan> {
        let held = store.lock_exclusive()?;
        let in_use: HashSet<PathBuf> = if force || candidates.is_empty() {
            HashSet::new()
        } else {
            clones_now(&store, &labs())
                .map_err(|reason| anyhow!(reason))?
                .into_iter()
                .map(|(backing, _)| backing)
                .collect()
        };
        let (plan, to_remove) = prune_plan(&store, candidates, &in_use, true);
        for t in &to_remove {
            store
                .remove_held(&held, &t.arch, &t.name, &t.version, None, true, &|_| None)
                .with_context(|| format!("removing {}/{}@{}", t.arch, t.name, t.version))?;
        }
        Ok(plan)
    })
    .await
    .context("template prune task")?
}

/// The plan of a prune of `candidates` while the disks of `in_use` back a
/// clone, with the versions it removes.
fn prune_plan(
    store: &TemplateStore,
    candidates: Vec<TemplateMeta>,
    in_use: &HashSet<PathBuf>,
    applied: bool,
) -> (PrunePlan, Vec<TemplateMeta>) {
    let mut to_remove = Vec::new();
    let mut skipped = Vec::new();
    let mut needed = Vec::new();
    for t in candidates {
        // Forced or not, a prune never passes over another account (U7).
        let version = StoredVersion::of(&t);
        if let Some(why) = store.needed_by_others(&version) {
            needed.push(NeededVersion { version, why });
            continue;
        }
        // A version is held back while a clone leans on its base or on any
        // of its variants (§6.6).
        let held = disks(store, &t)
            .into_iter()
            .any(|disk| in_use.contains(&uses::real(&disk)));
        if held {
            skipped.push(t);
        } else {
            to_remove.push(t);
        }
    }
    let plan = PrunePlan {
        freed: to_remove.iter().map(|t| disk_size(store, t)).sum(),
        remove: to_remove.iter().map(StoredVersion::of).collect(),
        skipped: skipped.iter().map(StoredVersion::of).collect(),
        needed,
        applied,
    };
    (plan, to_remove)
}

/// The builds a prune would drop: versions older than the `keep` newest
/// usable versions of each matching family. Newer incomplete versions can
/// still be under construction and do not consume a retention slot.
///
/// `templates` arrives in the store's own order — arch, then name, then
/// ascending version — so a family is a run of adjacent entries and "the
/// newest `keep`" is its tail.
fn superseded(
    templates: Vec<TemplateMeta>,
    filter: Option<&str>,
    keep: usize,
) -> Vec<TemplateMeta> {
    let mut families: Vec<((String, String), Vec<TemplateMeta>)> = Vec::new();
    for t in templates {
        if !family_matches(filter, &t.arch, &t.name) {
            continue;
        }
        match families.last_mut() {
            Some((k, v)) if k.0 == t.arch && k.1 == t.name => v.push(t),
            _ => families.push(((t.arch.clone(), t.name.clone()), vec![t])),
        }
    }
    families
        .into_iter()
        .flat_map(|(_, metas)| {
            let cut = metas
                .iter()
                .enumerate()
                .rev()
                .filter(|(_, meta)| meta.has_usable_default())
                .nth(keep - 1)
                .map_or(0, |(index, _)| index);
            metas.into_iter().take(cut)
        })
        .collect()
}

/// Whether a `filter` selects `<arch>/<name>`: `None` matches all; `arch/name`
/// is exact; `arch/` matches any name in that arch; a bare `name` matches that
/// leaf name in any arch.
fn family_matches(filter: Option<&str>, arch: &str, name: &str) -> bool {
    let Some(f) = filter else { return true };
    match f.split_once('/') {
        Some((a, "")) => a == arch,
        Some((a, n)) => a == arch && n == name,
        None => f == name,
    }
}

/// Every image a clone leans on, as (canonical image, who): for each qcow2
/// in the working data of every registered lab and of the rest of its
/// worktree family (§21.5), every image anywhere in its backing chain —
/// frozen generations, a template variant and its base alike. The who is
/// `lab/vm`, a frozen file carrying its generation (see [`backing::owner`]).
/// Best-effort: unreadable labs and images end a chain early rather than
/// failing, so a scan hiccup never blocks a prune.
///
/// The registry has the labs with a daemon only. The stopped ones come from the
/// list that the account keeps ([`uses`]), where what cannot be read counts as
/// used, and a list that cannot be read is the reason to refuse.
async fn clones_of(
    store: &TemplateStore,
    registered: &[(String, PathBuf)],
) -> Result<Vec<(PathBuf, String)>, String> {
    let (mut clones, scanned) = scan(registered).await;
    let listed = store.listed_clones(&scanned);
    clones.extend(listed.map_err(|e| format!("{e:#}"))?);
    Ok(clones)
}

/// Every registered lab, as (name, root).
fn registered_labs() -> Vec<(String, PathBuf)> {
    // The supervisor refuses to start on a registry it cannot read, and
    // writes only what parses, so an error here is a file changed under it.
    super::registry::Registry::load()
        .unwrap_or_else(|error| {
            tracing::warn!("no registered labs for the backing scan: {error:#}");
            Default::default()
        })
        .labs()
        .iter()
        .map(|l| (l.name.clone(), l.root.clone()))
        .collect()
}

/// The labs `registered` names and their families: the clones, and every disk
/// that was looked at.
async fn scan(registered: &[(String, PathBuf)]) -> (Vec<(PathBuf, String)>, HashSet<PathBuf>) {
    let roots = backing::scan_roots(
        registered,
        crate::freeze::main_lab_root,
        crate::freeze::worktree_lab_roots,
    );
    let read = |image: PathBuf| async move {
        crate::template::qimg::image_info(&image)
            .await
            .ok()
            .and_then(|info| info.backing_file)
    };
    let mut headers = backing::Headers::new();
    let mut out = Vec::new();
    let mut scanned = HashSet::new();
    for scan in roots {
        for disk in backing::lab_disks(&crate::paths::lab_local_dir(&scan.root)) {
            let who = backing::owner(&scan.label, &disk);
            for image in backing::backing_chain(&disk.path, &mut headers, &read).await {
                out.push((image, who.clone()));
            }
            scanned.extend(disk.path.canonicalize());
        }
    }
    (out, scanned)
}

/// The in-use check a variant rebuild and a pull ask before they replace a
/// variant overlay (§6.6): the clones of every registered lab backed by the
/// given disks, read when it is asked. It reads the lab registry and the
/// labs' disks only, so a lab daemon can ask it as well as the supervisor.
pub(crate) fn in_use_check() -> crate::template::build::InUse {
    Arc::new(|disks| {
        Box::pin(async move {
            let store = match store() {
                Ok(store) => store,
                Err(e) => return Some(format!("{e:#}")),
            };
            match clones_of(&store, &registered_labs()).await {
                Ok(clones) => backed_clones_reason(&clones, &disks),
                Err(reason) => Some(reason),
            }
        })
    })
}

/// `store.uses`: the versions that the disks of this account need, once the
/// list is in line with the disks.
pub async fn uses() -> Result<Value, CommandError> {
    let (uses, moved) = on_store(|store| {
        store.correct_uses()?;
        Ok((store.listed_uses()?, store.moved_versions()?))
    })
    .await?;
    let uses = uses.into_iter().map(|(entry, there)| view(entry, there));
    let moved = moved.into_iter().map(|moved| TemplateUse {
        template: moved.version.to_string(),
        lab: PathBuf::new(),
        disk: PathBuf::new(),
        there: true,
        moved: true,
    });
    answer(uses.chain(moved).collect::<Vec<_>>())
}

/// `store.scan_uses`: record what the labs below `folder` need (V8).
pub async fn scan_uses(folder: PathBuf) -> Result<Value, CommandError> {
    let found = on_store(move |store| {
        let folder = folder
            .canonicalize()
            .with_context(|| format!("reading {}", folder.display()))?;
        let (labs, unread) = backing::labs_below(&folder);
        let mut found = ScannedUses {
            unread,
            ..Default::default()
        };
        for root in labs {
            let mut count = 0;
            // The data can also be from before `VMLAB_WORK_DIR` was set.
            let beside = root.join(crate::paths::LAB_DIR);
            let mut places = vec![crate::paths::lab_local_dir(&root), beside];
            places.dedup();
            for data in places {
                let disks: Vec<_> = backing::lab_disks(&data)
                    .into_iter()
                    .map(|disk| (disk.path.clone(), disk.path))
                    .collect();
                let lab = uses::Lab {
                    root: &root,
                    data: &data,
                };
                let unread_disks = store.scan_disks(lab, &disks)?;
                count += disks.len() - unread_disks.len();
                found.unread_disks.extend(unread_disks);
            }
            found.labs.push((root, count));
        }
        let moved = store.moved_versions()?.into_iter();
        found.moved = moved.map(|moved| moved.version).collect();
        Ok(found)
    })
    .await?;
    answer(found)
}

/// `store.forget_moved`: the caller says that the list has all labs now.
pub async fn forget_moved() -> Result<Value, CommandError> {
    let moved = on_store(|store| store.forget_moved()).await?;
    answer(moved.into_iter().map(|m| m.version).collect::<Vec<_>>())
}

fn view(entry: uses::Use, there: bool) -> TemplateUse {
    TemplateUse {
        template: entry.version.to_string(),
        lab: entry.lab,
        disk: entry.disk,
        there,
        moved: false,
    }
}

/// `store.forget_uses`: drop what the lab at `lab` needs, except for disks that
/// are still there.
pub async fn forget_uses(lab: PathBuf) -> Result<Value, CommandError> {
    let lab = uses::real(&lab);
    let done = on_store(move |store| store.forget_uses(|entry| uses::real(&entry.lab) == lab));
    let done = done.await?;
    answer(ForgottenUses {
        dropped: done.dropped.into_iter().map(|e| view(e, false)).collect(),
        kept: done.kept.into_iter().map(|e| view(e, true)).collect(),
    })
}

/// `store.copy_uses`: the lab with the working data `from_data` moves to `to`.
pub async fn copy_uses(
    from_data: PathBuf,
    to: PathBuf,
    to_data: PathBuf,
) -> Result<Value, CommandError> {
    on_store(move |store| {
        let to = uses::Lab {
            root: &to,
            data: &to_data,
        };
        store.copy_uses(&from_data, to)
    })
    .await?;
    Ok(Value::Null)
}

async fn on_store<T: Send + 'static>(
    run: impl FnOnce(&TemplateStore) -> Result<T> + Send + 'static,
) -> Result<T, CommandError> {
    tokio::task::spawn_blocking(move || run(&store()?))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| CommandError::failed(format!("{e:#}")))
}

/// `store.export`: write one template to a portable archive.
pub async fn export(reference: String, out: PathBuf) -> Result<Value, CommandError> {
    tokio::task::spawn_blocking(move || -> Result<()> {
        let (arch, name, version) = parse_version_ref(&reference)?;
        store()?.export(&arch, &name, version.as_deref(), &out)?;
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(Value::Null)
}

/// `store.trust`: show the scripts of one version that run on the host, and
/// agree to those that the caller has read.
pub async fn trust(reference: String, agree: Vec<String>) -> Result<Value, CommandError> {
    let scripts = tokio::task::spawn_blocking(move || -> Result<_> {
        let (arch, name, version) = parse_version_ref(&reference)?;
        store()?.trust_scripts(&arch, &name, version.as_deref(), &agree)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("{e:#}"))?;
    answer(scripts)
}

/// `store` as an install with `overwrite` must see it: refusing to replace
/// a version while a clone in one of the labs `labs` names, or in the rest
/// of a lab's worktree family, is backed by one of its disks. Replacing a
/// version deletes its disks exactly as removing it does, and every clone is
/// a delta against them. Without `overwrite` no version is replaced and no
/// lab is scanned.
///
/// The labs and their clones are read each time the store asks — under its
/// lock at the install — not when the operation starts: a pull downloads
/// and an import unpacks for minutes before it installs, and a clone made or
/// a lab registered in that window must stop the replace (review
/// templates-registry F20).
fn guarding_replace(
    store: TemplateStore,
    overwrite: bool,
    labs: impl Fn() -> Vec<(String, PathBuf)> + Send + Sync + 'static,
) -> TemplateStore {
    if !overwrite {
        return store;
    }
    let listed = store.clone();
    store.refusing_replace(move |doomed| match clones_now(&listed, &labs()) {
        Ok(in_use) => backed_clones_reason(&in_use, doomed),
        Err(reason) => Some(reason),
    })
}

/// [`clones_of`] for a synchronous caller, whatever thread it runs on: the
/// store asks its guard from a blocking thread at the install and from a
/// pull's task before the download. The scan runs on a thread of its own
/// with its own runtime, so it neither needs nor blocks on the caller's. A
/// scan that cannot run is the reason the replace is refused.
fn clones_now(
    store: &TemplateStore,
    labs: &[(String, PathBuf)],
) -> Result<Vec<(PathBuf, String)>, String> {
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| format!("cannot scan the labs for clones: {e}"))?
                    .block_on(clones_of(store, labs))
            })
            .join()
            .unwrap_or_else(|_| Err("the scan of the labs for clones failed".to_string()))
    })
}

/// `store.import`: read a template back out of an archive, with its
/// variants (§6.6). With `overwrite` it is refused while a clone is backed
/// by the version it would replace.
pub async fn import(
    archive: PathBuf,
    overwrite: bool,
    trust_scripts: bool,
) -> Result<Value, CommandError> {
    let meta = import_into(store()?, registered_labs, archive, overwrite, trust_scripts)
        .await
        .map_err(|e| format!("{e:#}"))?;
    let mut result = answer(InstalledVersion::of(&meta))?;
    result["script_paths"] = serde_json::json!(crate::template::trust::script_paths(&meta));
    Ok(result)
}

/// [`import`] into `store`, with `labs` the registered labs.
async fn import_into(
    store: TemplateStore,
    labs: impl Fn() -> Vec<(String, PathBuf)> + Send + Sync + 'static,
    archive: PathBuf,
    overwrite: bool,
    trust_scripts: bool,
) -> Result<TemplateMeta> {
    let store = guarding_replace(store, overwrite, labs);
    tokio::task::spawn_blocking(move || {
        store.import_trusting_scripts(&archive, overwrite, trust_scripts)
    })
    .await
    .context("template import task")?
}

/// `store.pull`: download a published template into the store — the base,
/// its default variant, and the variant a `#<variant>` names or, with
/// `all_variants`, every one (§6.6). With `overwrite` it is refused while a
/// clone is backed by the version it would replace.
pub async fn pull(
    target: String,
    arch: Option<String>,
    overwrite: bool,
    all_variants: bool,
) -> Result<Value, CommandError> {
    let store = guarding_replace(store()?, overwrite, registered_labs);
    let meta = crate::template::oci_bridge::pull(
        &target,
        arch.as_deref(),
        &store,
        overwrite,
        all_variants,
        in_use_check(),
    )
    .await
    .context("pulling from registry")
    .map_err(|e| format!("{e:#}"))?;
    answer(InstalledVersion::of(&meta))
}

/// `store.push`: start uploading one store version, reporting progress the
/// way every other long template operation does — as `template.op.*` events
/// against `lab`, claimed in the same registry a lab-scoped build or push
/// claims. A console watching that lab sees a CLI push, and can stop it.
pub async fn push(
    sup: Arc<Supervisor>,
    reference: String,
    target: Option<String>,
    source: Option<String>,
    moving_tag: crate::oci::client::MovingTag,
    lab: String,
    upload_limit: Option<u64>,
) -> Result<Value, CommandError> {
    let resolved = tokio::task::spawn_blocking(move || -> Result<_> {
        let (arch, name, version) = parse_version_ref(&reference)?;
        let resolved = store()?.resolve_version(&arch, &name, version.as_deref())?;
        Ok(resolved)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("{e:#}"))?;

    // Target repo: the caller's, else the template's own `registry` field.
    let Some(repo) = target.or_else(|| resolved.meta.registry.clone()) else {
        return Err(CommandError::failed(
            "no push target — pass one (ghcr.io/owner/name) or set `registry` in the template",
        ));
    };
    let arch = resolved.meta.arch.clone();
    let name = resolved.meta.name.clone();
    let version = resolved.meta.version.clone();
    let target = crate::oci::with_version_tag(&repo, &version).map_err(|e| format!("{e:#}"))?;

    let guard = sup.template_ops.try_begin(&lab, &arch, &name, "push")?;
    let cancel = guard.cancel_token();
    let started = answer(PushStarted {
        pushing: StoredVersion::of(&resolved.meta),
        target: target.clone(),
        source: source.clone(),
        moving_tag: moving_tag.name.to_string(),
    })?;
    sup.emit(Event::new(
        "template.op.start",
        &*lab,
        json!({"template": name, "arch": arch, "kind": "push", "version": version}),
    ));

    let log = op_sink(sup.clone(), lab.clone(), arch.clone(), name.clone(), "push");
    let ops = sup.template_ops.clone();
    tokio::spawn(async move {
        let _guard = guard;
        log(format!("pushing {arch}/{name}@{version} to {target}\n"));
        let upload = async {
            // The file's `oci_chunk_size`, not the default one, so a host
            // config that does not load fails the push.
            let host_cfg = crate::config::host::HostConfig::load_default()
                .context("the host config is unreadable")?;
            // The push's own `--limit`, else the host's `oci_upload_limit`.
            let limit = upload_limit.or(host_cfg.oci_upload_limit);
            ops.set_upload_limit(&lab, &arch, &name, limit);
            for line in limit_notes(limit, host_cfg.oci_chunk_size) {
                log(format!("{line}\n"));
            }
            crate::template::oci_bridge::push(
                &resolved.dir,
                &target,
                host_cfg.oci_chunk_size,
                &arch,
                source.as_deref(),
                Some(moving_tag),
                limit,
            )
            .await
        };
        let done = json!({"template": name, "arch": arch, "kind": "push", "version": version});
        // Cancelling drops the upload future, which drops the connection
        // mid-body. There is no partial state to unwind: an OCI blob is not
        // committed until its final PUT, so the registry discards it.
        tokio::select! {
            _ = cancel.cancelled() => {
                sup.emit(Event::new("template.op.cancelled", &*lab, done));
            }
            result = upload => match result {
                Ok(report) => {
                    for line in report.lines() {
                        log(format!("{line}\n"));
                    }
                    sup.emit(Event::new("template.op.done", &*lab, done));
                }
                Err(e) => {
                    let mut data = done;
                    data["error"] = json!(push_error(&e));
                    sup.emit(Event::new("template.op.error", &*lab, data));
                }
            },
        }
    });
    Ok(started)
}

fn push_error(error: &anyhow::Error) -> String {
    let mut message = format!("{error:#}");
    if error.is::<crate::oci::client::Unauthorized>() {
        message.push_str(" — run `vmlab template login <registry>` first");
    }
    message
}

/// What a push's log says of its speed limit: the limit, and a warning when
/// one chunk at that rate outlasts the ten minutes after which GHCR drops an
/// upload session.
fn limit_notes(limit: Option<u64>, chunk_size: u64) -> Vec<String> {
    let Some(rate) = limit else {
        return Vec::new();
    };
    let mut notes = vec![format!(
        "upload limit {}",
        crate::config::rate::describe(rate)
    )];
    let seconds = chunk_size / rate.max(1);
    if seconds > 600 {
        notes.push(format!(
            "warning: one chunk of up to {chunk_size} bytes takes up to {} minutes at this limit; \
             a registry such as GHCR drops an upload session after 10 — lower `oci_chunk_size`",
            seconds.div_ceil(60)
        ));
    }
    notes
}

/// `store.stop_push`: abort a running push, the counterpart of
/// `template.stop_build`.
pub fn stop_push(
    sup: Arc<Supervisor>,
    lab: String,
    arch: String,
    template: String,
) -> Result<Value, CommandError> {
    sup.template_ops.cancel(&lab, &arch, &template, "push")?;
    Ok(json!({"stopping": true}))
}

// ---------------------------------------------------------------------------
// Registries
// ---------------------------------------------------------------------------

/// `registry.search`: search one namespace, or every configured namespace of
/// the right kind, and merge the results.
pub async fn search(
    query: Option<String>,
    namespace: Option<String>,
    arch: Option<String>,
    containers: bool,
) -> Result<Value, CommandError> {
    use crate::template::registries;

    let namespaces = match namespace {
        Some(one) => vec![one],
        None => registries::list()
            .map_err(|e| format!("{e:#}"))?
            .into_iter()
            .filter(|entry| {
                if containers {
                    entry.use_for.containers()
                } else {
                    entry.use_for.vms()
                }
            })
            .map(|entry| entry.namespace)
            .collect(),
    };

    let mut rows = Vec::new();
    let mut warnings = Vec::new();
    let mut errors = Vec::new();
    for namespace in &namespaces {
        match crate::template::catalog::search_catalog(
            query.clone(),
            namespace.clone(),
            arch.clone(),
            containers,
        )
        .await
        {
            Ok(found) => {
                rows.extend(found.rows);
                warnings.extend(found.warnings);
            }
            Err(error) => errors.push(format!("{namespace}: {error:#}")),
        }
    }
    // Every namespace failing is a failed search; some of them failing is a
    // warning beside the results that did come back.
    if rows.is_empty() && !errors.is_empty() {
        return Err(CommandError::failed(errors.join("\n")));
    }
    warnings.extend(errors);
    rows.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.repo.cmp(&b.repo)));
    rows.dedup_by(|a, b| a.reference == b.reference);
    answer(crate::template::catalog::CatalogSearch {
        rows,
        warnings,
        namespaces: namespaces.len(),
    })
}

/// `registry.login`: store credentials for a registry host.
///
/// The password never reaches an event, an operation log or a trace: this
/// handler is the only thing that sees it, and it hands it straight to the
/// credential store.
pub async fn login(
    registry: String,
    username: String,
    password: String,
) -> Result<Value, CommandError> {
    crate::template::oci_bridge::login(&registry, &username, &password)
        .await
        .map_err(|e| format!("{e:#}"))?;
    Ok(Value::Null)
}

/// `registry.namespaces`: the searchable namespaces this host is configured
/// with.
pub fn namespaces() -> Result<Value, CommandError> {
    answer(crate::template::registries::list().map_err(|e| format!("{e:#}"))?)
}

/// `registry.namespace_add`: add or update one searchable namespace.
pub fn namespace_add(
    namespace: String,
    use_for: crate::template::registries::RegistryUse,
) -> Result<Value, CommandError> {
    let entry =
        crate::template::registries::add(&namespace, use_for).map_err(|e| format!("{e:#}"))?;
    serde_json::to_value(entry).map_err(|e| CommandError::internal(e.to_string()))
}

/// `registry.namespace_remove`: drop one searchable namespace.
pub fn namespace_remove(namespace: String) -> Result<Value, CommandError> {
    crate::template::registries::remove(&namespace).map_err(|e| format!("{e:#}"))?;
    let normalised = crate::template::registries::normalise_namespace(&namespace)
        .map_err(|e| format!("{e:#}"))?;
    answer(normalised)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_login_hint_requires_an_authentication_failure() {
        for message in ["bad digest sha256:ab401cd", "unknown tag unauthorized"] {
            assert_eq!(push_error(&anyhow!(message)), message);
        }
        let error = anyhow!(crate::oci::client::Unauthorized).context("uploading manifest");
        let message = push_error(&error);
        assert!(message.contains("uploading manifest"));
        assert!(message.contains("vmlab template login"));
    }

    #[test]
    fn a_push_log_names_its_limit_and_a_chunk_too_slow_for_it() {
        assert!(limit_notes(None, 512 << 20).is_empty());
        assert_eq!(
            limit_notes(Some(6_250_000), 512 << 20),
            vec!["upload limit 50 Mbit/s".to_string()]
        );
        // 512 MiB at 1 Mbit/s is over an hour.
        let notes = limit_notes(Some(125_000), 512 << 20);
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(notes[1].contains("lower `oci_chunk_size`"), "{notes:?}");
    }

    #[test]
    fn family_filter_matching() {
        // None matches everything.
        assert!(family_matches(None, "x86_64", "win11"));
        // Exact arch/name.
        assert!(family_matches(Some("x86_64/win11"), "x86_64", "win11"));
        assert!(!family_matches(Some("x86_64/win11"), "x86_64", "win10"));
        assert!(!family_matches(Some("x86_64/win11"), "aarch64", "win11"));
        // arch-only (trailing slash) matches any name in that arch.
        assert!(family_matches(Some("x86_64/"), "x86_64", "anything"));
        assert!(!family_matches(Some("x86_64/"), "aarch64", "anything"));
        // Bare name matches that leaf name in any arch.
        assert!(family_matches(
            Some("ubuntu-24.04"),
            "x86_64",
            "ubuntu-24.04"
        ));
        assert!(family_matches(
            Some("ubuntu-24.04"),
            "aarch64",
            "ubuntu-24.04"
        ));
        assert!(!family_matches(
            Some("ubuntu-24.04"),
            "x86_64",
            "ubuntu-26.04"
        ));
    }

    /// A store entry with only the three fields a prune looks at.
    fn meta(arch: &str, name: &str, version: &str) -> TemplateMeta {
        TemplateMeta {
            name: name.into(),
            arch: arch.into(),
            version: version.into(),
            profile: None,
            cpus: None,
            memory: None,
            disk: None,
            firmware: None,
            tpm: None,
            secure_boot: None,
            secure_boot_keys: None,
            display: None,
            cpu_model: None,
            hyperv: None,
            apple_smc: None,
            input: None,
            tsc: None,
            accel: None,
            board: None,
            created: chrono::Utc::now(),
            origin: None,
            registry: None,
            pulled_from: None,
            sha256: None,
            first_boot_script: None,
            agent_version: None,
            wscript_surface: None,
            variants_expected: false,
            apple_derived: false,
            logins: Vec::new(),
            variants: Vec::new(),
        }
    }

    fn refs(metas: &[TemplateMeta]) -> Vec<String> {
        metas
            .iter()
            .map(|t| format!("{}/{}@{}", t.arch, t.name, t.version))
            .collect()
    }

    #[test]
    fn prune_keeps_the_newest_usable_version() {
        let mut pending = meta("x86_64", "win", "1.0.2");
        pending.variants_expected = true;
        assert_eq!(
            refs(&superseded(
                vec![
                    meta("x86_64", "win", "1.0.0"),
                    meta("x86_64", "win", "1.0.1"),
                    pending,
                ],
                None,
                1,
            )),
            ["x86_64/win@1.0.0"]
        );
    }

    /// The store lists ascending by version within a family, so the newest
    /// `keep` are its tail and everything before them is superseded.
    #[test]
    fn a_prune_keeps_the_newest_of_every_family() {
        let store = vec![
            meta("aarch64", "base", "1.0"),
            meta("x86_64", "base", "1.0"),
            meta("x86_64", "base", "1.1"),
            meta("x86_64", "base", "1.2"),
            meta("x86_64", "other", "3.0"),
        ];
        // Every family keeps its own newest — `aarch64/base` and
        // `x86_64/other` are each alone and survive.
        assert_eq!(
            refs(&superseded(store.clone(), None, 1)),
            ["x86_64/base@1.0", "x86_64/base@1.1"]
        );
        assert_eq!(
            refs(&superseded(store.clone(), None, 2)),
            ["x86_64/base@1.0"]
        );
        assert!(superseded(store.clone(), None, 3).is_empty());
        // A filter narrows which families are considered at all.
        assert!(superseded(store.clone(), Some("aarch64/"), 1).is_empty());
        assert_eq!(
            refs(&superseded(store, Some("x86_64/base"), 1)),
            ["x86_64/base@1.0", "x86_64/base@1.1"]
        );
    }

    /// The in-use check names the machines whose clone is backed by one of
    /// the doomed disks, and only those (§6.6: per variant).
    #[test]
    fn in_use_names_the_clones_backed_by_a_doomed_disk() {
        let dir = tempfile::tempdir().unwrap();
        let standard = dir.path().join("standard.qcow2");
        let extra = dir.path().join("extra.qcow2");
        std::fs::write(&standard, b"s").unwrap();
        std::fs::write(&extra, b"e").unwrap();
        let clones = vec![
            (extra.canonicalize().unwrap(), "lab/x".to_string()),
            (extra.canonicalize().unwrap(), "lab/y".to_string()),
        ];
        assert_eq!(
            backed_clones_reason(&clones, std::slice::from_ref(&standard)),
            None
        );
        let why = backed_clones_reason(&clones, &[standard, extra]).expect("in use");
        assert!(why.contains("lab/x, lab/y"), "{why}");
    }

    /// A store version `x86_64/t@1` whose base is a blank qcow2 of `size`
    /// bytes, exported to `archive`.
    fn archive_of_a_version(dir: &std::path::Path, size: u64, archive: &std::path::Path) {
        use crate::template::store::{DISK_FILE, sha256_file};
        let source = TemplateStore::new(dir.join("templates"));
        std::fs::create_dir_all(source.root()).unwrap();
        let staging = tempfile::tempdir_in(source.root()).unwrap().keep();
        let disk = staging.join(DISK_FILE);
        crate::template::qimg::tool()
            .create_blank(&disk, size)
            .unwrap();
        let mut m = meta("x86_64", "t", "1");
        m.sha256 = Some(sha256_file(&disk).unwrap());
        source.install(&staging, &m, false).unwrap();
        source.export("x86_64", "t", Some("1"), archive).unwrap();
    }

    /// An import with `overwrite` deletes the version's disks as a removal
    /// does, so it is refused the same way while a clone in a registered lab
    /// is backed by one, and the version stays as it was (review
    /// templates-registry F2).
    #[tokio::test]
    async fn an_overwriting_import_is_refused_while_a_clone_is_backed_by_the_version() {
        let tmp = tempfile::tempdir().unwrap();
        let first = tmp.path().join("first.tar.zst");
        let second = tmp.path().join("second.tar.zst");
        archive_of_a_version(&tmp.path().join("a"), 1 << 20, &first);
        archive_of_a_version(&tmp.path().join("b"), 2 << 20, &second);

        let store = TemplateStore::new(tmp.path().join("store"));
        std::fs::create_dir_all(store.root()).unwrap();
        import_into(store.clone(), Vec::new, first, false, false)
            .await
            .unwrap();
        let installed = store.resolve_version("x86_64", "t", Some("1")).unwrap();
        let before = std::fs::read(&installed.disk_path).unwrap();

        // A registered lab whose machine `dc01` runs on a linked clone of
        // the installed disk.
        let lab_root = tmp.path().join("lab");
        let machine = crate::paths::lab_local_dir(&lab_root).join("vms/dc01");
        std::fs::create_dir_all(&machine).unwrap();
        crate::template::qimg::tool()
            .create_linked_clone(
                &installed.disk_path.canonicalize().unwrap(),
                &machine.join("disk0.qcow2"),
            )
            .unwrap();
        let labs = vec![("corp".to_string(), lab_root)];

        let err = import_into(
            store.clone(),
            move || labs.clone(),
            second.clone(),
            true,
            false,
        )
        .await
        .expect_err("the clone of corp/dc01 is backed by the version");
        let text = format!("{err:#}");
        assert!(text.contains("refusing to replace"), "{text}");
        assert!(text.contains("corp/dc01"), "{text}");
        assert_eq!(std::fs::read(&installed.disk_path).unwrap(), before);

        // With no clone backed by it, the same import replaces the version.
        import_into(store.clone(), Vec::new, second, true, false)
            .await
            .unwrap();
        assert_ne!(std::fs::read(&installed.disk_path).unwrap(), before);
    }

    /// The replace guard looks at the clones when the install asks it, not
    /// when the operation starts: a clone made while a long pull downloads
    /// or an import unpacks is a delta against the version still installed,
    /// and replacing that version corrupts it (review templates-registry
    /// F20).
    #[tokio::test]
    async fn an_overwriting_import_asks_about_the_clones_at_the_install() {
        let tmp = tempfile::tempdir().unwrap();
        let first = tmp.path().join("first.tar.zst");
        let second = tmp.path().join("second.tar.zst");
        archive_of_a_version(&tmp.path().join("a"), 1 << 20, &first);
        archive_of_a_version(&tmp.path().join("b"), 2 << 20, &second);

        let store = TemplateStore::new(tmp.path().join("store"));
        std::fs::create_dir_all(store.root()).unwrap();
        import_into(store.clone(), Vec::new, first, false, false)
            .await
            .unwrap();
        let installed = store.resolve_version("x86_64", "t", Some("1")).unwrap();
        let before = std::fs::read(&installed.disk_path).unwrap();

        // The lab is registered, with no clone yet, when the operation
        // starts and its guard is made.
        let lab_root = tmp.path().join("lab");
        let machine = crate::paths::lab_local_dir(&lab_root).join("vms/dc01");
        std::fs::create_dir_all(&machine).unwrap();
        let labs = vec![("corp".to_string(), lab_root)];
        let guarded = guarding_replace(store.clone(), true, move || labs.clone());

        // `up` makes a linked clone of the installed version in the window.
        crate::template::qimg::tool()
            .create_linked_clone(
                &installed.disk_path.canonicalize().unwrap(),
                &machine.join("disk0.qcow2"),
            )
            .unwrap();

        let err = tokio::task::spawn_blocking(move || {
            guarded.import_trusting_scripts(&second, true, false)
        })
        .await
        .unwrap()
        .expect_err("the clone of corp/dc01 made in the window is backed by the version");
        let text = format!("{err:#}");
        assert!(text.contains("refusing to replace"), "{text}");
        assert!(text.contains("corp/dc01"), "{text}");
        assert_eq!(std::fs::read(&installed.disk_path).unwrap(), before);
    }

    /// `x86_64/t@<version>` installed in `store`, a blank qcow2 as its base.
    fn install_a_version(store: &TemplateStore, version: &str) -> PathBuf {
        use crate::template::store::{DISK_FILE, sha256_file};
        std::fs::create_dir_all(store.root()).unwrap();
        let staging = tempfile::tempdir_in(store.root()).unwrap().keep();
        let disk = staging.join(DISK_FILE);
        crate::template::qimg::tool()
            .create_blank(&disk, 1 << 20)
            .unwrap();
        let mut m = meta("x86_64", "t", version);
        m.sha256 = Some(sha256_file(&disk).unwrap());
        store.install(&staging, &m, false).unwrap();
        store
            .resolve_version("x86_64", "t", Some(version))
            .unwrap()
            .disk_path
            .canonicalize()
            .unwrap()
    }

    /// A registered lab `corp` whose machine `dc01` has no disk yet, and
    /// the directory its disk goes in.
    fn a_lab_with_no_clone(tmp: &std::path::Path) -> (Vec<(String, PathBuf)>, PathBuf) {
        let lab_root = tmp.join("lab");
        let machine = crate::paths::lab_local_dir(&lab_root).join("vms/dc01");
        std::fs::create_dir_all(&machine).unwrap();
        (vec![("corp".to_string(), lab_root)], machine)
    }

    /// Wait until `task` is blocked on the store lock: still running after
    /// a moment.
    async fn still_waiting<T>(task: &mut tokio::task::JoinHandle<T>) {
        let early = tokio::time::timeout(std::time::Duration::from_millis(300), task).await;
        assert!(early.is_err(), "the task did not wait for the clone's lock");
    }

    /// A clone in the making holds the store's lock shared, and a removal
    /// scans the clones under the exclusive lock: a clone made while the
    /// removal is asked for is seen, and the version stays (review
    /// templates-registry N7).
    #[tokio::test]
    async fn a_removal_sees_the_clone_made_while_it_waits_for_the_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let store = TemplateStore::new(tmp.path().join("store"));
        let base = install_a_version(&store, "1");
        let (labs, machine) = a_lab_with_no_clone(tmp.path());

        let cloning = store.lock_for_clone().unwrap();
        let mut removal = tokio::spawn(remove_from(
            store.clone(),
            move || labs.clone(),
            "x86_64/t@1".to_string(),
            false,
        ));
        still_waiting(&mut removal).await;
        crate::template::qimg::tool()
            .create_linked_clone(&base, &machine.join("disk0.qcow2"))
            .unwrap();
        drop(cloning);

        let err = removal
            .await
            .unwrap()
            .expect_err("the clone of corp/dc01 is backed by the version");
        let text = format!("{err:#}");
        assert!(text.contains("refusing to remove"), "{text}");
        assert!(text.contains("corp/dc01"), "{text}");
        assert!(base.is_file());
    }

    /// The same for an applied prune: the version the clone made while the
    /// prune waited leans on is held back (review templates-registry N7).
    #[tokio::test]
    async fn a_prune_holds_back_the_version_cloned_while_it_waits_for_the_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let store = TemplateStore::new(tmp.path().join("store"));
        let old = install_a_version(&store, "1");
        let new = install_a_version(&store, "2");
        let (labs, machine) = a_lab_with_no_clone(tmp.path());

        let cloning = store.lock_for_clone().unwrap();
        let mut prune = tokio::spawn(prune_in(
            store.clone(),
            move || labs.clone(),
            None,
            1,
            true,
            false,
        ));
        still_waiting(&mut prune).await;
        crate::template::qimg::tool()
            .create_linked_clone(&old, &machine.join("disk0.qcow2"))
            .unwrap();
        drop(cloning);

        let plan = prune.await.unwrap().unwrap();
        assert!(plan.applied);
        assert!(plan.remove.is_empty(), "{:?}", plan.remove);
        assert_eq!(plan.skipped.len(), 1, "{:?}", plan.skipped);
        assert_eq!(plan.skipped[0].version, "1");
        assert!(old.is_file() && new.is_file());
    }

    /// With no clone, an applied prune still removes the superseded version.
    #[tokio::test]
    async fn an_applied_prune_removes_what_no_clone_leans_on() {
        let tmp = tempfile::tempdir().unwrap();
        let store = TemplateStore::new(tmp.path().join("store"));
        let old = install_a_version(&store, "1");
        let new = install_a_version(&store, "2");
        let (labs, _) = a_lab_with_no_clone(tmp.path());
        let plan = prune_in(store, move || labs.clone(), None, 1, true, false)
            .await
            .unwrap();
        assert_eq!(plan.remove.len(), 1);
        assert!(!old.exists() && new.is_file());
    }

    #[test]
    fn a_variant_reference_is_refused_where_a_version_is_meant() {
        let err = parse_version_ref("x86_64/win11@1#extra").unwrap_err();
        assert!(err.to_string().contains("drop the `#extra`"), "{err}");
        let r = parse_store_ref("x86_64/win11@1#extra").unwrap();
        assert_eq!(r.variant, Some(VariantRef::Named("extra".into())));
    }

    #[test]
    fn a_store_reference_needs_arch_and_name() {
        let (arch, name, version) = parse_version_ref("x86_64/win11@26100.1").unwrap();
        assert_eq!((arch.as_str(), name.as_str()), ("x86_64", "win11"));
        assert_eq!(version.as_deref(), Some("26100.1"));
        let (_, _, version) = parse_version_ref("x86_64/win11").unwrap();
        assert_eq!(version, None);
        // A registry reference is not a store reference.
        assert!(parse_version_ref("ghcr.io/owner/name:1.0").is_err());
    }
}
