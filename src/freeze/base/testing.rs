//! Made-up worktree base archives for the import's tests (#2690). Every
//! byte is invented here: no archive, disk or record comes from a real lab.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::{
    Backing, BaseDisk, BaseMachine, BaseManifest, DIGESTS_FILE, DigestEntry, Digests, FORMAT,
    IMPORTED_GENERATION, ImageBacking, MANIFEST_FILE, MachineKind, TemplateBacking,
};
use crate::labd::state::{MachineState, SnapshotRecord};
use crate::template::qimg::{self, EXPORT_BACKING};

/// The freeze point of every made-up base.
pub const SNAPSHOT: &str = "base";

/// A VM's template reference, and the made-up image of its container.
pub const TEMPLATE: &str = "x86_64/tiny@1.0";
pub const IMAGE: &str = "registry.example/web:1";
pub const IMAGE_DIGEST: &str =
    "sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";

/// The virtual sizes of the made-up disks.
pub const VM_DISK: u64 = 4 << 20;
pub const SCRATCH_DISK: u64 = 1 << 20;

/// One archive entry.
#[derive(Debug, Clone)]
pub enum Entry {
    File(Vec<u8>),
    Dir,
    Symlink(String),
}

/// Write `entries`, in order, as a zstd-compressed tar at `path`.
pub fn write_archive(path: &Path, entries: &[(String, Entry)]) {
    let file = std::fs::File::create(path).unwrap();
    let encoder = zstd::Encoder::new(file, 3).unwrap();
    let mut tar = tar::Builder::new(encoder);
    for (name, entry) in entries {
        let mut h = tar::Header::new_gnu();
        h.set_mode(0o644);
        h.set_uid(0);
        h.set_gid(0);
        match entry {
            Entry::File(bytes) => {
                h.set_entry_type(tar::EntryType::Regular);
                h.set_size(bytes.len() as u64);
                tar.append_data(&mut h, name, bytes.as_slice()).unwrap();
            }
            Entry::Dir => {
                h.set_entry_type(tar::EntryType::Directory);
                h.set_size(0);
                tar.append_data(&mut h, name, std::io::empty()).unwrap();
            }
            Entry::Symlink(target) => {
                h.set_entry_type(tar::EntryType::Symlink);
                h.set_size(0);
                tar.append_link(&mut h, name, target).unwrap();
            }
        }
    }
    tar.into_inner().unwrap().finish().unwrap();
}

pub fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// A blank qcow2 of `size` bytes with no backing file, as bytes.
pub fn blank_qcow2(dir: &Path, size: u64) -> Vec<u8> {
    let path = dir.join(format!("blank-{size}.qcow2"));
    qimg::tool().create_blank(&path, size).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    bytes
}

/// An overlay on `template` whose backing name is the placeholder, as an
/// export writes a VM's primary disk (D3), as bytes.
pub fn exported_overlay(dir: &Path, template: &Path) -> Vec<u8> {
    let path = dir.join("exported.qcow2");
    let _ = std::fs::remove_file(&path);
    qimg::tool().create_linked_clone(template, &path).unwrap();
    qimg::tool().rebase_unsafe(&path, EXPORT_BACKING).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    bytes
}

/// A reduced record of the freeze point (D4), with one made-up MAC.
pub fn reduced(mac: u8, image: Option<(&str, &str)>) -> MachineState {
    MachineState {
        macs: vec![crate::config::model::MacAddr([
            0x52, 0x54, 0, 0x0b, 0xa5, mac,
        ])],
        image_ref: image.map(|(r, _)| r.to_string()),
        image_digest: image.map(|(_, d)| d.to_string()),
        snapshots: BTreeMap::from([(
            SNAPSHOT.to_string(),
            SnapshotRecord {
                online: false,
                taken_at: "2026-12-17T09:00:00Z".parse().unwrap(),
                image_digest: None,
                freeze_point: Some(IMPORTED_GENERATION),
                frozen_in: None,
                hypervisor: Default::default(),
                machine_digest: None,
            },
        )]),
        ..MachineState::default()
    }
}

/// A made-up base: its manifest and its entries between `base.json` and
/// `digests.json`.
#[derive(Debug, Clone)]
pub struct Base {
    pub manifest: BaseManifest,
    pub entries: Vec<(String, Entry)>,
}

impl Base {
    /// One container `web` with a named volume `shared`, and, when
    /// `template` names a template disk, one VM `dc` over it.
    pub fn new(scratch: &Path, template: Option<(&Path, &str)>) -> Self {
        let mut machines = Vec::new();
        let mut entries = Vec::new();
        if let Some((disk, sha)) = template {
            machines.push(BaseMachine {
                name: "dc".into(),
                kind: MachineKind::Vm,
                arch: "x86_64".into(),
                source: TEMPLATE.into(),
                disks: vec![BaseDisk {
                    name: "disk0.qcow2".into(),
                    virtual_size: VM_DISK,
                }],
                backing: Backing::Template(TemplateBacking {
                    reference: TEMPLATE.into(),
                    variant: None,
                    disks: vec![sha.to_string()],
                }),
            });
            let file = |name: &str, bytes: Vec<u8>| (format!("dc/{name}"), Entry::File(bytes));
            entries.push(("dc".to_string(), Entry::Dir));
            entries.push(file("disk0.qcow2", exported_overlay(scratch, disk)));
            entries.push(file("clone-source", format!("{TEMPLATE}\n").into_bytes()));
            entries.push(file("firstboot.done", Vec::new()));
            entries.push(file("OVMF_VARS.fd", vec![0x5a; 4096]));
            entries.push(("dc/tpm-state".to_string(), Entry::Dir));
            entries.push(file("tpm-state/tpm2-00.permall", vec![0x11; 64]));
            entries.push(file(
                "state.json",
                serde_json::to_vec(&reduced(1, None)).unwrap(),
            ));
        }
        machines.push(BaseMachine {
            name: "web".into(),
            kind: MachineKind::Container,
            arch: "x86_64".into(),
            source: IMAGE.into(),
            disks: vec![BaseDisk {
                name: "scratch.qcow2".into(),
                virtual_size: SCRATCH_DISK,
            }],
            backing: Backing::Image(ImageBacking {
                digest: IMAGE_DIGEST.into(),
            }),
        });
        entries.push(("web".to_string(), Entry::Dir));
        entries.push((
            "web/scratch.qcow2".to_string(),
            Entry::File(blank_qcow2(scratch, SCRATCH_DISK)),
        ));
        entries.push((
            "web/state.json".to_string(),
            Entry::File(serde_json::to_vec(&reduced(2, Some((IMAGE, IMAGE_DIGEST)))).unwrap()),
        ));
        entries.push(("volumes".to_string(), Entry::Dir));
        entries.push(("volumes/shared".to_string(), Entry::Dir));
        entries.push((
            "volumes/shared/note.txt".to_string(),
            Entry::File(b"made up".to_vec()),
        ));
        let mut base = Base {
            manifest: BaseManifest {
                format: FORMAT,
                vmlab: crate::version::BUILD.to_string(),
                created: "2026-12-17T09:00:00Z".parse().unwrap(),
                lab: "l".into(),
                commit: None,
                snapshot: SNAPSHOT.into(),
                unpacked_bytes: 0,
                with_templates: false,
                machines,
                volumes: vec!["shared".into()],
            },
            entries,
        };
        base.manifest.unpacked_bytes = base.payload_bytes();
        base
    }

    /// The bytes of every file entry.
    pub fn payload_bytes(&self) -> u64 {
        self.entries
            .iter()
            .map(|(_, e)| match e {
                Entry::File(b) => b.len() as u64,
                _ => 0,
            })
            .sum()
    }

    /// `digests.json` for the file entries as they are now, with
    /// `base.json` listed as an export lists it (#2689).
    pub fn digests(&self) -> Vec<u8> {
        let mut d = Digests::default();
        let manifest = self.manifest.to_json();
        d.insert(DigestEntry {
            path: MANIFEST_FILE.to_string(),
            sha256: sha256(&manifest),
            size: manifest.len() as u64,
        });
        for (path, e) in &self.entries {
            if let Entry::File(bytes) = e {
                d.insert(DigestEntry {
                    path: path.clone(),
                    sha256: sha256(bytes),
                    size: bytes.len() as u64,
                });
            }
        }
        d.to_json()
    }

    /// Every entry of the archive, `base.json` first and `digests.json` last.
    pub fn archive_entries(&self) -> Vec<(String, Entry)> {
        let mut all = vec![(
            MANIFEST_FILE.to_string(),
            Entry::File(self.manifest.to_json()),
        )];
        all.extend(self.entries.iter().cloned());
        all.push((DIGESTS_FILE.to_string(), Entry::File(self.digests())));
        all
    }

    /// The archive, written to `dir/base.tar.zst`.
    pub fn write(&self, dir: &Path) -> PathBuf {
        let path = dir.join("base.tar.zst");
        write_archive(&path, &self.archive_entries());
        path
    }

    /// The file entry at `path`, to change in place.
    pub fn file_mut(&mut self, path: &str) -> &mut Vec<u8> {
        match self.entries.iter_mut().find(|(p, _)| p == path) {
            Some((_, Entry::File(bytes))) => bytes,
            other => panic!("{path}: {other:?}"),
        }
    }
}
