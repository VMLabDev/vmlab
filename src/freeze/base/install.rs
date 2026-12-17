//! The install of an imported base as generation 1 (`docs/plans/
//! worktree-base-export/DESIGN.md` D7 steps 3 and 4, #2690), as steps with
//! undos for the executor a freeze runs on ([`crate::freeze::steps`]).
//!
//! Planned once the staged archive has passed K8 and its header checks
//! ([`super::unpack`]), from values only (ADR-0003). The main lab's machines
//! are built from the installed generation by the same lab-daemon plan a
//! worktree lab's `up` makes (§21.2), whose steps follow these in one list.

use std::path::PathBuf;

use anyhow::{Result, bail};

use super::IMPORTED_GENERATION;
use crate::freeze::steps::{Plan, Step};
use crate::freeze::{freeze_root, generation_dir};
use crate::template::qimg::EXPORT_BACKING;

/// What the install needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallInput {
    /// The lab's working data.
    pub lab_local: PathBuf,
    /// The staging directory the archive was unpacked into, on the same file
    /// system as `lab_local`'s `freeze/`.
    pub staging: PathBuf,
    /// Each staged primary disk, and the local template disk K5 found with
    /// the same bytes as the one it was exported over.
    pub rebinds: Vec<(PathBuf, PathBuf)>,
    /// Every disk of the base, relative to the generation directory.
    pub disks: Vec<PathBuf>,
}

/// The steps of D7 steps 3 and 4: each primary disk's placeholder backing
/// name replaced by the local template disk's path without reading data
/// (K5 has shown the bytes are the same, so the unsafe rebase is safe), the
/// staging directory moved to `freeze/1/`, and every disk made read-only.
///
/// Refused when generation 1 is there already, which K2 refuses first.
pub fn plan_install(input: &InstallInput) -> Result<Plan> {
    let generation = generation_dir(&input.lab_local, IMPORTED_GENERATION);
    if generation.exists() {
        bail!(
            "{} exists already; run `vmlab worktree thaw` and `vmlab destroy` first",
            generation.display()
        );
    }
    let mut plan = Plan::default();
    for (disk, template) in &input.rebinds {
        plan.push(
            Step::Rebase {
                disk: disk.clone(),
                backing: template.clone(),
            },
            vec![Step::Rebase {
                disk: disk.clone(),
                backing: PathBuf::from(EXPORT_BACKING),
            }],
        );
    }
    let root = freeze_root(&input.lab_local);
    plan.push(
        Step::CreateDir { path: root.clone() },
        vec![Step::RemoveIfEmpty { path: root }],
    );
    plan.push(
        Step::Rename {
            from: input.staging.clone(),
            to: generation.clone(),
        },
        vec![Step::Rename {
            from: generation.clone(),
            to: input.staging.clone(),
        }],
    );
    for disk in &input.disks {
        let path = generation.join(disk);
        plan.push(
            Step::ReadOnly { path: path.clone() },
            vec![Step::Writable { path }],
        );
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::freeze::steps::execute;
    use crate::template::store::qcow2_backing_file;

    #[tokio::test]
    async fn the_install_rebinds_moves_and_freezes_and_undoes_it_all() {
        let tmp = tempfile::tempdir().unwrap();
        let lab_local = tmp.path().join(".vmlab");
        let template = tmp.path().join("store-disk.qcow2");
        crate::template::qimg::tool()
            .create_blank(&template, 1 << 20)
            .unwrap();
        let staging = lab_local.join(".staging-base-x");
        std::fs::create_dir_all(staging.join("dc")).unwrap();
        let disk = staging.join("dc/disk0.qcow2");
        std::fs::write(
            &disk,
            crate::freeze::base::testing::exported_overlay(tmp.path(), &template),
        )
        .unwrap();
        let input = InstallInput {
            lab_local: lab_local.clone(),
            staging: staging.clone(),
            rebinds: vec![(disk.clone(), template.clone())],
            disks: vec![PathBuf::from("dc/disk0.qcow2")],
        };
        let plan = plan_install(&input).unwrap();
        let generation = lab_local.join("freeze/1");
        assert_eq!(
            plan.forward(),
            vec![
                &Step::Rebase {
                    disk: disk.clone(),
                    backing: template.clone()
                },
                &Step::CreateDir {
                    path: lab_local.join("freeze")
                },
                &Step::Rename {
                    from: staging.clone(),
                    to: generation.clone()
                },
                &Step::ReadOnly {
                    path: generation.join("dc/disk0.qcow2")
                },
            ]
        );

        let applied = execute(plan).await.unwrap();
        let installed = generation.join("dc/disk0.qcow2");
        assert_eq!(
            qcow2_backing_file(&installed).unwrap().as_deref(),
            Some(template.to_str().unwrap())
        );
        let mode = installed.metadata().unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o444);
        assert!(!staging.exists());
        assert!(plan_install(&input).is_err(), "generation 1 is there now");

        assert!(applied.rollback().await.is_empty());
        assert_eq!(
            qcow2_backing_file(&disk).unwrap().as_deref(),
            Some(EXPORT_BACKING)
        );
        assert!(!lab_local.join("freeze").exists());
    }
}
