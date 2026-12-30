//! Each path of the host that a lab file names, in one place (F7 in section 6 of
//! `docs/plans/server-mode/DESIGN.md`).
//!
//! In server mode these paths mean the client. The client makes its list of
//! allowed paths out of them (`client_files::list`), and the server resolves
//! them (`client_paths`). A new field with a path of the host belongs here, or
//! it works on neither side.

use std::path::PathBuf;

pub(crate) use crate::client_files::message::Right;
use crate::config::LabFile;
use crate::config::model::{
    ArtefactSource, DiskBlock, Media, Playbook, Provision, TemplateDef, TemplateSource,
    VolumeSource,
};

pub(crate) struct Named<'a> {
    /// As the lab file has it.
    pub path: &'a mut PathBuf,
    /// What the lab needs of it.
    pub right: Right,
    /// What names it, for messages.
    pub by: String,
    /// `~` at its begin is the home folder. In the other fields it is a name.
    pub has_home: bool,
}

type Visit<'a> = dyn FnMut(Named<'_>) + 'a;

/// All paths of the lab and of the templates beside it. The host folder of a
/// workspace is not among them: server mode has no workspaces yet.
pub(crate) fn each(file: &mut LabFile, visit: &mut Visit<'_>) {
    for vm in &mut file.lab.vms {
        let by = format!("vm \"{}\"", vm.name);
        fields(
            [
                (&mut vm.cdrom, "cdrom"),
                (&mut vm.floppy, "floppy"),
                (&mut vm.m1n1, "m1n1"),
                (&mut vm.sep_session, "sep_session"),
                (&mut vm.boot_logo, "boot_logo"),
                (&mut vm.secure_boot_vars, "secure_boot_vars"),
            ],
            &by,
            visit,
        );
        sources(&mut vm.media, &mut vm.extra_disks, &by, visit);
        for share in &mut vm.shares {
            visit(Named {
                path: &mut share.host,
                right: writable(!share.readonly),
                by: format!("{by}: share"),
                has_home: true,
            });
        }
        steps(&mut vm.provisions, &mut vm.playbooks, &by, visit);
    }
    for container in &mut file.lab.containers {
        let by = format!("container \"{}\"", container.name);
        for volume in &mut container.volumes {
            if let VolumeSource::Host(host) = &mut volume.source {
                visit(Named {
                    path: host,
                    right: writable(!volume.read_only),
                    by: format!("{by}: volume"),
                    has_home: false,
                });
            }
        }
        steps(
            &mut container.provisions,
            &mut container.playbooks,
            &by,
            visit,
        );
    }
    for handler in &mut file.lab.handlers {
        read(&mut handler.run, format!("on \"{}\"", handler.event), visit);
    }
    each_of_templates(&mut file.templates, visit);
}

/// The files that the builds of these templates read.
pub(crate) fn each_of_templates(templates: &mut [TemplateDef], visit: &mut Visit<'_>) {
    for template in templates {
        let by = format!("template \"{}\"", template.name);
        fields(
            [
                (&mut template.m1n1, "m1n1"),
                (&mut template.sep_session, "sep_session"),
                (&mut template.boot_logo, "boot_logo"),
                (&mut template.secure_boot_vars, "secure_boot_vars"),
                (&mut template.first_boot, "first_boot"),
            ],
            &by,
            visit,
        );
        match &mut template.source {
            TemplateSource::Iso(source)
            | TemplateSource::Qcow2(source)
            | TemplateSource::Image(source) => {
                if let ArtefactSource::Path { path, .. } = source {
                    read(path, format!("{by}: source"), visit);
                }
            }
            TemplateSource::Template { .. } | TemplateSource::Scratch { .. } => {}
        }
        sources(&mut template.media, &mut template.extra_disks, &by, visit);
        steps(
            &mut template.provisions,
            &mut template.playbooks,
            &by,
            visit,
        );
        for variant in &mut template.variants {
            let by = format!("{by}: variant \"{}\"", variant.name);
            fields([(&mut variant.first_boot, "first_boot")], &by, visit);
            sources(&mut variant.media, &mut [], &by, visit);
            steps(&mut variant.provisions, &mut variant.playbooks, &by, visit);
        }
    }
}

fn writable(is_writable: bool) -> Right {
    match is_writable {
        true => Right::Write,
        false => Right::Read,
    }
}

fn read(path: &mut PathBuf, by: String, visit: &mut Visit<'_>) {
    visit(Named {
        path,
        right: Right::Read,
        by,
        has_home: false,
    });
}

fn fields<const N: usize>(
    fields: [(&mut Option<PathBuf>, &str); N],
    by: &str,
    visit: &mut Visit<'_>,
) {
    for (path, field) in fields {
        if let Some(path) = path {
            read(path, format!("{by}: {field}"), visit);
        }
    }
}

fn sources(media: &mut [Media], disks: &mut [DiskBlock], by: &str, visit: &mut Visit<'_>) {
    for media in media {
        read(&mut media.from, format!("{by}: media"), visit);
    }
    for disk in disks {
        fields([(&mut disk.from, "disk")], by, visit);
    }
}

fn steps(
    provisions: &mut [Provision],
    playbooks: &mut [Playbook],
    by: &str,
    visit: &mut Visit<'_>,
) {
    for provision in provisions {
        read(&mut provision.script, format!("{by}: provision"), visit);
    }
    for playbook in playbooks {
        read(&mut playbook.path, format!("{by}: playbook"), visit);
    }
}
