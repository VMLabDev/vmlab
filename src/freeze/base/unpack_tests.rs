use std::os::unix::fs::PermissionsExt;

use super::*;
use crate::freeze::base::testing::{Base, Entry, TEMPLATE, VM_DISK, write_archive};

struct Fixture {
    _tmp: tempfile::TempDir,
    dir: PathBuf,
    base: Base,
}

/// A made-up base with a VM over a made-up template and a container.
fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_path_buf();
    let template = dir.join("template.disk.qcow2");
    crate::template::qimg::tool()
        .create_blank(&template, VM_DISK)
        .unwrap();
    let sha = crate::template::store::sha256_file(&template).unwrap();
    let base = Base::new(&dir, Some((&template, &sha)));
    Fixture {
        _tmp: tmp,
        dir,
        base,
    }
}

impl Fixture {
    fn staging(&self) -> PathBuf {
        let s = self.dir.join("staging");
        let _ = std::fs::remove_dir_all(&s);
        std::fs::create_dir(&s).unwrap();
        s
    }

    /// Unpack `entries` as an archive of this fixture's manifest.
    fn unpack_entries(&self, entries: &[(String, Entry)]) -> Result<(PathBuf, Unpacked)> {
        let archive = self.dir.join("a.tar.zst");
        write_archive(&archive, entries);
        let staging = self.staging();
        let bytes = self.base.manifest.to_json();
        let u = unpack(&archive, &staging, &bytes, &self.base.manifest)?;
        Ok((staging, u))
    }

    fn unpack(&self) -> Result<(PathBuf, Unpacked)> {
        self.unpack_entries(&self.base.archive_entries())
    }
}

fn err(r: Result<impl std::fmt::Debug>) -> String {
    format!("{:#}", r.unwrap_err())
}

#[test]
fn the_manifest_is_read_alone_from_the_first_entry() {
    let f = fixture();
    let archive = f.base.write(&f.dir);
    assert_eq!(read_manifest(&archive).unwrap(), f.base.manifest.to_json());

    let mut entries = f.base.archive_entries();
    entries.swap(0, 1);
    write_archive(&archive, &entries);
    let why = err(read_manifest(&archive));
    assert!(why.contains("first entry is not base.json"), "{why}");

    std::fs::write(&archive, b"not zstd").unwrap();
    assert!(read_manifest(&archive).is_err());
}

#[test]
fn every_entry_unpacks_private_and_k8_passes() {
    let f = fixture();
    let (staging, u) = f.unpack().unwrap();
    verify(&staging, &u).unwrap();
    assert_eq!(
        u.files.keys().map(String::as_str).collect::<Vec<_>>(),
        [
            "dc/OVMF_VARS.fd",
            "dc/clone-source",
            "dc/disk0.qcow2",
            "dc/firstboot.done",
            "dc/state.json",
            "dc/tpm-state/tpm2-00.permall",
            "volumes/shared/note.txt",
            "web/scratch.qcow2",
            "web/state.json",
        ]
    );
    let mode = |p: &str| {
        std::fs::metadata(staging.join(p))
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    };
    assert_eq!(mode("dc/state.json"), 0o600);
    assert_eq!(mode("dc/tpm-state"), 0o700);
    assert_eq!(mode("volumes/shared/note.txt"), 0o600);
    assert!(!staging.join("base.json").exists());
    assert!(!staging.join("digests.json").exists());
}

#[test]
fn k8_lists_every_damaged_missing_and_unlisted_file() {
    let mut f = fixture();
    let digests = f.base.digests();
    f.base.file_mut("dc/OVMF_VARS.fd")[0] ^= 1;
    f.base.file_mut("dc/clone-source").push(b' ');
    f.base.manifest.unpacked_bytes += 64;
    let mut entries = f.base.archive_entries();
    // The digests of the undamaged base, so two files differ.
    *entries.last_mut().unwrap() = ("digests.json".into(), Entry::File(digests));
    // One file it lists is gone, and one it does not list is there.
    entries.retain(|(p, _)| p != "volumes/shared/note.txt");
    entries.insert(
        entries.len() - 1,
        (
            "dc/tpm-state/extra".into(),
            Entry::File(b"made up".to_vec()),
        ),
    );
    let (staging, u) = f.unpack_entries(&entries).unwrap();
    let why = err(verify(&staging, &u).map(|()| 0));
    for want in [
        "K8: dc/OVMF_VARS.fd does not have the sha256",
        "K8: dc/clone-source holds",
        "K8: dc/tpm-state/extra is not listed",
        "K8: volumes/shared/note.txt is listed in digests.json and not in the archive",
        "the archive is damaged",
    ] {
        assert!(why.contains(want), "{want}: {why}");
    }
}

#[test]
fn k8_checks_the_manifest_an_export_lists_against_the_one_read() {
    let mut f = fixture();
    let digests = f.base.digests();
    f.base.manifest.lab = "another".into();
    let mut entries = f.base.archive_entries();
    *entries.last_mut().unwrap() = ("digests.json".into(), Entry::File(digests));
    let (staging, u) = f.unpack_entries(&entries).unwrap();
    let why = err(verify(&staging, &u).map(|()| 0));
    assert!(
        why.contains("K8: base.json does not have the size and sha256"),
        "{why}"
    );
}

#[test]
fn an_entry_the_format_does_not_have_is_refused() {
    let f = fixture();
    for (path, entry) in [
        ("dc/tsc-hz", Entry::File(b"1".to_vec())),
        ("other/disk0.qcow2", Entry::File(b"x".to_vec())),
        ("volumes/unlisted/a", Entry::File(b"x".to_vec())),
        ("web/OVMF_VARS.fd", Entry::File(b"x".to_vec())),
        ("dc/disk-new.qcow2", Entry::File(b"x".to_vec())),
        ("dc/state.json/x", Entry::File(b"x".to_vec())),
    ] {
        let mut entries = f.base.archive_entries();
        entries.insert(1, (path.to_string(), entry));
        let why = err(f.unpack_entries(&entries));
        assert!(
            why.contains(path) && why.contains("damaged"),
            "{path}: {why}"
        );
    }
}

#[test]
fn a_link_is_refused_even_where_a_tree_may_hold_anything() {
    let f = fixture();
    let mut entries = f.base.archive_entries();
    entries.insert(
        1,
        (
            "volumes/shared/escape".into(),
            Entry::Symlink("/etc".into()),
        ),
    );
    let why = err(f.unpack_entries(&entries));
    assert!(why.contains("links and special files are refused"), "{why}");
    assert!(!f.dir.join("staging/volumes/shared/escape").exists());
}

#[test]
fn digests_come_last_and_once() {
    let f = fixture();
    let mut entries = f.base.archive_entries();
    entries.push(("web/state.json".into(), Entry::File(b"{}".to_vec())));
    let why = err(f.unpack_entries(&entries));
    assert!(why.contains("follows digests.json"), "{why}");

    let mut entries = f.base.archive_entries();
    entries.pop();
    let why = err(f.unpack_entries(&entries));
    assert!(why.contains("ends without digests.json"), "{why}");

    let mut entries = f.base.archive_entries();
    let twice = entries[2].clone();
    entries.insert(3, twice);
    let why = err(f.unpack_entries(&entries));
    assert!(why.contains("twice"), "{why}");
}

#[test]
fn an_archive_larger_than_its_manifest_says_is_refused() {
    let mut f = fixture();
    f.base.manifest.unpacked_bytes = f.base.payload_bytes() - 1;
    let why = err(f.unpack());
    assert!(why.contains("more than the"), "{why}");
}

#[test]
fn a_manifest_that_changed_after_the_checks_is_refused() {
    let f = fixture();
    let archive = f.base.write(&f.dir);
    let mut other = f.base.manifest.clone();
    other.lab = "another".into();
    let why = err(unpack(
        &archive,
        &f.staging(),
        &other.to_json(),
        &f.base.manifest,
    ));
    assert!(why.contains("changed while it was imported"), "{why}");
}

#[test]
fn the_staged_machines_pass_and_the_vm_disk_is_rebound() {
    let f = fixture();
    let (staging, _) = f.unpack().unwrap();
    let rebinds = check_staged(&staging, &f.base.manifest).unwrap();
    assert_eq!(
        rebinds,
        vec![Rebind {
            machine: "dc".into(),
            disk: staging.join("dc/disk0.qcow2"),
        }]
    );
    assert_eq!(
        disk_paths(&f.base.manifest),
        vec![
            PathBuf::from("dc/disk0.qcow2"),
            PathBuf::from("web/scratch.qcow2")
        ]
    );
}

#[test]
fn every_staged_difference_is_listed() {
    let mut f = fixture();
    // The VM disk names no backing, the container's another size, the
    // container's record keeps a second snapshot, and the VM's source is
    // another template.
    let blank = crate::freeze::base::testing::blank_qcow2(&f.dir, VM_DISK);
    *f.base.file_mut("dc/disk0.qcow2") = blank;
    f.base.manifest.machines[1].disks[0].virtual_size += 512;
    let mut record = crate::freeze::base::testing::reduced(
        2,
        Some((
            crate::freeze::base::testing::IMAGE,
            crate::freeze::base::testing::IMAGE_DIGEST,
        )),
    );
    let mut extra = record.snapshots["base"].clone();
    extra.freeze_point = None;
    record.snapshots.insert("later".into(), extra);
    *f.base.file_mut("web/state.json") = serde_json::to_vec(&record).unwrap();
    *f.base.file_mut("dc/clone-source") = b"x86_64/other@1\n".to_vec();
    f.base.manifest.unpacked_bytes = f.base.payload_bytes();
    let (staging, _) = f.unpack().unwrap();
    let why = err(check_staged(&staging, &f.base.manifest));
    for want in [
        "vm \"dc\": disk0.qcow2 must name the backing file \"template.qcow2\" and names none",
        "container \"web\": scratch.qcow2: its virtual size is",
        "container \"web\": its state.json is not the record of the freeze point \"base\" alone",
        "its clone-source is not the source",
    ] {
        assert!(why.contains(want), "{want}: {why}");
    }
    assert!(!why.contains(TEMPLATE), "no content is repeated: {why}");
}

#[test]
fn a_container_disk_with_a_backing_file_is_refused() {
    let mut f = fixture();
    let template = f.dir.join("template.disk.qcow2");
    let over = crate::freeze::base::testing::exported_overlay(&f.dir, &template);
    // The same virtual size the manifest names for the container's disk.
    f.base.manifest.machines[1].disks[0].virtual_size = VM_DISK;
    *f.base.file_mut("web/scratch.qcow2") = over;
    f.base.manifest.unpacked_bytes = f.base.payload_bytes();
    let (staging, _) = f.unpack().unwrap();
    let why = err(check_staged(&staging, &f.base.manifest));
    assert!(
        why.contains("scratch.qcow2 must name no backing file and names \"template.qcow2\""),
        "{why}"
    );
}
