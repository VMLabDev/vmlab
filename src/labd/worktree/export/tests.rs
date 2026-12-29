use std::io::Read;

use sha2::{Digest, Sha256};

use super::*;
use crate::labd::state::SnapshotRecord;

fn config() -> WorktreeConfig {
    WorktreeConfig {
        generation: 2,
        snapshot: "base".into(),
        imported: false,
    }
}

fn machine(local: &Path, name: &str, container: bool) -> Result<PathBuf> {
    let dir = freeze::machine_dir(local, 2, name);
    fs::create_dir_all(&dir)?;
    let mut record = MachineState::default();
    if container {
        record.image_ref = Some("demo:1".into());
        record.image_digest = Some(format!("sha256:{}", "a".repeat(64)));
        qimg::tool().create_blank(&dir.join(CONTAINER_DISK), 1 << 20)?;
    } else {
        fs::write(dir.join("clone-source"), "x86_64/demo\n")?;
    }
    for snapshot in ["old", "base"] {
        record.snapshots.insert(
            snapshot.into(),
            SnapshotRecord {
                online: false,
                taken_at: chrono::Utc::now(),
                image_digest: record.image_digest.clone(),
                freeze_point: Some(2),
                frozen_in: None,
                hypervisor: Default::default(),
                machine_digest: None,
            },
        );
    }
    fs::write(dir.join(MACHINE_STATE_FILE), serde_json::to_vec(&record)?)?;
    Ok(dir)
}

fn template(store: &TemplateStore) -> Result<PathBuf> {
    let dir = store.root().join("x86_64/demo/1");
    fs::create_dir_all(&dir)?;
    fs::write(
        dir.join(crate::template::META_FILE),
        r#"import <vmlab-meta.wcl>
template_meta "demo" {
  arch = "x86_64"
  version = "1"
  created = "2026-12-17T00:00:00Z"
}
"#,
    )?;
    let disk = dir.join(store::DISK_FILE);
    qimg::tool().create_blank(&disk, 2 << 20)?;
    Ok(disk)
}

#[test]
fn exports_only_the_committed_freeze_point() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let local = tmp.path();
    config().save(local)?;
    let store = TemplateStore::new(local.join("store"));
    let disk = template(&store)?;
    let old = freeze::machine_dir(local, 1, "vm");
    fs::create_dir_all(&old)?;
    let old = old.join(VM_PRIMARY_DISK);
    let tool = qimg::tool();
    tool.create_linked_clone(&disk, &old)?;
    let vm = machine(local, "vm", false)?;
    let primary = vm.join(VM_PRIMARY_DISK);
    tool.create_linked_clone(&old, &primary)?;
    tool.snapshot_create(&primary, "old")?;
    let before = store::sha256_file(&primary)?;
    tool.create_blank(&vm.join("disk-data.qcow2"), 1 << 20)?;
    machine(local, "app", true)?;
    fs::create_dir(vm.join("tpm-state"))?;
    for name in [
        "tsc-hz",
        "sep-state",
        "sep-session",
        "log",
        "tpm-state/empty",
        "OVMF_VARS.fd",
        "firstboot.done",
    ] {
        fs::write(vm.join(name), [])?;
    }
    let volume = freeze::volumes_dir(local, 2).join("data");
    fs::create_dir_all(volume.join("empty"))?;
    fs::write(volume.join("file"), [])?;
    let out = local.join("base.tar.zst");
    let plan = || Plan::read(local, selected(local, local)?, "lab".into(), &store);
    plan()?.write(&out, None, None)?;
    assert_eq!(out.metadata()?.permissions().mode() & 0o777, 0o600);
    assert!(plan()?.write(&out, None, None).is_err());
    assert!(store::sha256_file(&primary)? == before);
    let mut archive = tar::Archive::new(zstd::Decoder::new(fs::File::open(out)?)?);
    let mut files = BTreeMap::new();
    let mut order = Vec::new();
    for entry in archive.entries()? {
        let mut entry = entry?;
        let name = entry.path()?.to_string_lossy().into_owned();
        assert_eq!(entry.header().uid()?, 0);
        assert_eq!(entry.header().gid()?, 0);
        order.push(name.clone());
        if entry.header().entry_type().is_file() {
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes)?;
            assert!(files.insert(name, bytes).is_none());
        }
    }
    assert_eq!(order.first().unwrap(), base::MANIFEST_FILE);
    assert_eq!(order.last().unwrap(), base::DIGESTS_FILE);
    let manifest = BaseManifest::parse(&files[base::MANIFEST_FILE])?;
    assert!(!manifest.with_templates);
    assert!(!files.contains_key("template-0.tar.zst"));
    assert_eq!(
        manifest.unpacked_bytes,
        files.values().map(|v| v.len() as u64).sum::<u64>()
    );
    let digests = base::Digests::parse(&files.remove(base::DIGESTS_FILE).unwrap())?;
    assert_eq!(digests.entries().count(), files.len());
    for (name, data) in &files {
        let entry = digests.get(name).unwrap();
        assert_eq!(entry.size, data.len() as u64);
        assert!(entry.sha256 == hex::encode(Sha256::digest(data)));
    }
    assert!(
        order
            .iter()
            .any(|s| s.trim_end_matches('/') == "volumes/data/empty")
    );
    for name in [
        "volumes/data/file",
        "vm/tpm-state/empty",
        "vm/OVMF_VARS.fd",
        "vm/firstboot.done",
        "vm/disk-data.qcow2",
        "app/scratch.qcow2",
    ] {
        assert!(files.contains_key(name));
    }
    for left_out in ["tsc-hz", "sep-state", "sep-session", "log"] {
        assert!(!files.contains_key(&format!("vm/{left_out}")), "{left_out}");
    }
    let state: MachineState = serde_json::from_slice(&files["vm/state.json"])?;
    assert_eq!(state.snapshots.len(), 1);
    assert_eq!(state.snapshots["base"].freeze_point, Some(1));
    let vm = manifest.machine("vm").unwrap();
    assert_eq!(vm.disks[0].virtual_size, 2 << 20);
    assert!(
        matches!(&vm.backing, Backing::Template(t) if t.reference == "x86_64/demo@1" && t.disks == [store::sha256_file(&disk)?])
    );
    assert!(matches!(
        manifest.machine("app").unwrap().backing,
        Backing::Image(_)
    ));
    let exported = local.join("delta.qcow2");
    fs::write(&exported, &files["vm/disk0.qcow2"])?;
    assert!(store::qcow2_backing_file(&exported)?.as_deref() == Some(qimg::EXPORT_BACKING));
    Ok(())
}

#[test]
fn bundles_one_exact_version_and_rolls_back_only_new_installs() -> Result<()> {
    use crate::freeze::base::unpack;
    use crate::labd::worktree::bundles::Versions;

    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let source = TemplateStore::new(root.join("source"));
    let disk = template(&source)?;
    for name in ["first", "second"] {
        let vm = machine(root, name, false)?;
        qimg::tool().create_linked_clone(&disk, &vm.join(VM_PRIMARY_DISK))?;
    }
    let out = root.join("bundle.tar.zst");
    Plan::read(root, config(), "lab".into(), &source)?.write(&out, None, Some(&source))?;
    let bytes = unpack::read_manifest(&out)?;
    let manifest = BaseManifest::parse(&bytes)?;
    assert_eq!(manifest.bundles().len(), 1);
    let target = TemplateStore::new(root.join("target"));
    let install = || -> Result<Versions> {
        let stage = tempfile::tempdir_in(root)?;
        let unpacked = unpack::unpack(&out, stage.path(), &bytes, &manifest)?;
        unpack::verify(stage.path(), &unpacked)?;
        let versions = Versions::new(target.clone(), true)?.install(stage.path(), &manifest)?;
        assert!(!stage.path().join("template-0.tar.zst").exists());
        Ok(versions)
    };
    drop(install()?);
    assert!(target.installed("x86_64", "demo", "1")?.is_none());
    install()?.commit();
    drop(install()?);
    let found = target.installed("x86_64", "demo", "1")?.unwrap();
    assert!(store::sha256_file(&found.disk_path)? == store::sha256_file(&disk)?);
    Ok(())
}

#[test]
fn refuses_unfrozen_and_linked_checkouts() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    assert!(
        selected(root, root)
            .unwrap_err()
            .to_string()
            .contains("not frozen")
    );
    config().save(root)?;
    let git = root.join("main/.git/worktrees/wt");
    fs::create_dir_all(&git)?;
    fs::write(root.join(".git"), format!("gitdir: {}\n", git.display()))?;
    assert!(
        selected(root, root)
            .unwrap_err()
            .to_string()
            .contains("linked git worktree")
    );
    Ok(())
}

#[test]
fn refuses_apple_derived_and_unbacked_vms_before_writing() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let local = tmp.path();
    let store = TemplateStore::new(local.join("store"));
    let disk = template(&store)?;
    fs::write(disk.with_file_name(store::APPLE_DERIVED_FILE), [])?;
    let vm = machine(local, "vm", false)?;
    qimg::tool().create_linked_clone(&disk, &vm.join(VM_PRIMARY_DISK))?;
    let refusal = || {
        format!(
            "{:#}",
            Plan::read(local, config(), "lab".into(), &store)
                .err()
                .unwrap()
        )
    };
    assert!(refusal().contains("apple-derived"));
    let scratch = machine(local, "blank", false)?;
    qimg::tool().create_blank(&scratch.join(VM_PRIMARY_DISK), 1 << 20)?;
    assert!(refusal().contains("scratch VM"));
    Ok(())
}

/// TS8 of phase macos-m1: a VM of a worktree that clones a built macOS
/// template is refused by the mark of the version behind its disk.
#[tokio::test]
async fn refuses_a_clone_of_a_built_macos_template() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let local = tmp.path();
    let store = crate::template::build::tests::made_up_macos_version(local).await;
    let built = store.resolve_version("aarch64", "mac", None)?;
    let vm = machine(local, "vm", false)?;
    qimg::tool().create_linked_clone(&built.disk_path, &vm.join(VM_PRIMARY_DISK))?;
    let err = Plan::read(local, config(), "lab".into(), &store)
        .err()
        .unwrap();
    assert!(format!("{err:#}").contains("does not export"), "{err:#}");
    Ok(())
}

#[test]
fn never_follows_a_link_in_a_volume() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let local = tmp.path();
    machine(local, "app", true)?;
    let volume = freeze::volumes_dir(local, 2).join("data");
    fs::create_dir_all(&volume)?;
    std::os::unix::fs::symlink(local, volume.join("link"))?;
    let store = TemplateStore::new(local.join("store"));
    assert!(Plan::read(local, config(), "lab".into(), &store).is_err());
    Ok(())
}
