//! What this process may open of the device nodes that machines use.
//!
//! A device node lets in an account or a group, and a process keeps the
//! groups it started with. The daemon and the shell of one account can have
//! different ones, and the daemon is the one that starts machines. So
//! `vmlab doctor` asks the daemon (`host.devices`) and does not look itself.

use std::io::ErrorKind;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use nix::unistd::{Gid, Group, Uid, User};
use serde::{Deserialize, Serialize};

pub(crate) const KVM: &str = "/dev/kvm";

/// Every device of the host and the account that opened them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Devices {
    pub account: String,
    pub uid: u32,
    pub devices: Vec<Device>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Device {
    pub path: PathBuf,
    pub access: Access,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(crate) enum Access {
    /// It opens for reading and writing.
    Usable,
    Absent,
    Denied(Denied),
    /// It fails for a reason that is not a right.
    Failed {
        error: String,
    },
}

/// The facts that decide which command gives the right.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Denied {
    /// The permission bits of the node.
    pub mode: u32,
    /// The group of the node, by name, or by number when it has none.
    pub group: String,
    /// The process has this group.
    pub in_group: bool,
    /// The account is in this group now, for a process that starts new.
    pub member: bool,
}

/// What this process may open now.
pub(crate) fn inspect() -> Devices {
    let uid = Uid::current();
    let user = User::from_uid(uid).ok().flatten();
    let account = match &user {
        Some(user) => user.name.clone(),
        None => uid.to_string(),
    };
    let devices = nodes(Path::new("/dev/dri"))
        .into_iter()
        .map(|path| Device {
            access: access(&path, user.as_ref()),
            path,
        })
        .collect();
    Devices {
        account,
        uid: uid.as_raw(),
        devices,
    }
}

/// The nodes that vmlab opens, with each render node that the host has.
fn nodes(dri: &Path) -> Vec<PathBuf> {
    let mut render: Vec<PathBuf> = std::fs::read_dir(dri)
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("renderD"))
        })
        .collect();
    render.sort();
    [KVM, "/dev/vhost-net", "/dev/net/tun", "/dev/udmabuf"]
        .into_iter()
        .map(PathBuf::from)
        .chain(render)
        .collect()
}

fn access(path: &Path, user: Option<&User>) -> Access {
    let opened = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(nix::libc::O_NONBLOCK)
        .open(path);
    let error = match opened {
        Ok(_) => return Access::Usable,
        Err(error) if error.kind() == ErrorKind::NotFound => return Access::Absent,
        Err(error) => error,
    };
    let node = match std::fs::metadata(path) {
        Ok(node) if error.kind() == ErrorKind::PermissionDenied => node,
        _ => {
            return Access::Failed {
                error: error.to_string(),
            };
        }
    };
    let gid = Gid::from_raw(node.gid());
    let has = |groups: nix::Result<Vec<Gid>>| groups.is_ok_and(|groups| groups.contains(&gid));
    let member = user.is_some_and(|user| {
        std::ffi::CString::new(user.name.as_str())
            .is_ok_and(|name| has(nix::unistd::getgrouplist(&name, user.gid)))
    });
    Access::Denied(Denied {
        mode: node.mode() & 0o777,
        group: match Group::from_gid(gid) {
            Ok(Some(group)) => group.name,
            _ => gid.to_string(),
        },
        in_group: gid == Gid::effective() || has(nix::unistd::getgroups()),
        member,
    })
}

impl Devices {
    /// Which right is missing, and what gives it.
    pub(crate) fn remedy(&self, path: &Path, denied: &Denied) -> String {
        let Denied { mode, group, .. } = denied;
        let (account, path) = (&self.account, path.display());
        if mode & 0o006 == 0o006 || (denied.by_group() && denied.in_group) {
            return format!(
                "its mode {mode:04o} and its group {group} let {account} in, so a container or \
                 a security policy refuses it: give the container the device {path}"
            );
        }
        if !denied.by_group() {
            return format!(
                "it has the mode {mode:04o} and the group {group}, so no group gives it: check \
                 the udev rules of the distribution and run sudo udevadm trigger {path}"
            );
        }
        if denied.member {
            format!(
                "{account} is in the group {group}, but the daemon or this login is older than that"
            )
        } else {
            format!("run sudo usermod -aG {group} {account}, which adds it to the group {group}")
        }
    }

    /// How a new group reaches the daemon, when a device waits for one. A
    /// process keeps its groups, and so does the systemd of an account that
    /// lingers, which starts the daemon.
    pub(crate) fn new_groups(&self) -> Option<String> {
        let waits = self.devices.iter().any(|device| match &device.access {
            Access::Denied(denied) => denied.by_group() && !denied.in_group,
            _ => false,
        });
        let (account, uid) = (&self.account, self.uid);
        waits.then(|| {
            format!(
                "a new group applies after a restart of the computer. Without one: stop your \
                 labs, run vmlab daemon stop, log out, run sudo systemctl restart \
                 user@{uid}.service as another user (it ends every program of {account}) and \
                 log in again"
            )
        })
    }
}

impl Denied {
    /// The group of the node is what opens it.
    fn by_group(&self) -> bool {
        self.mode & 0o066 == 0o060 && self.group != "root"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    fn devices() -> Devices {
        Devices {
            account: "alice".into(),
            uid: 1001,
            devices: Vec::new(),
        }
    }

    fn remedy(mode: u32, group: &str, in_group: bool, member: bool) -> String {
        let denied = Denied {
            mode,
            group: group.into(),
            in_group,
            member,
        };
        devices().remedy(Path::new("/dev/x"), &denied)
    }

    #[test]
    fn the_remedy_names_the_group_of_the_node_and_the_account() {
        for group in ["kvm", "render"] {
            let text = remedy(0o660, group, false, false);
            let command = format!("sudo usermod -aG {group} alice");
            assert!(text.contains(&command), "{text}");
        }
    }

    #[test]
    fn a_member_with_an_old_daemon_is_told_to_restart_and_not_to_join() {
        let text = remedy(0o660, "kvm", false, true);
        assert!(text.contains("older than that"), "{text}");
        assert!(!text.contains("usermod"), "{text}");
    }

    #[test]
    fn a_group_that_does_not_help_is_not_offered() {
        for (mode, group, in_group) in [
            (0o600, "kvm", false),
            (0o640, "kvm", false),
            (0o660, "root", false),
            (0o666, "kvm", false),
            (0o660, "kvm", true),
        ] {
            let text = remedy(mode, group, in_group, in_group);
            assert!(!text.contains("usermod"), "{mode:o} {group}: {text}");
            assert!(
                !text.contains("older than that"),
                "{mode:o} {group}: {text}"
            );
        }
    }

    #[test]
    fn the_steps_for_a_new_group_come_only_when_one_helps() {
        let steps = |mode, in_group| {
            let denied = Denied {
                mode,
                group: "kvm".into(),
                in_group,
                member: false,
            };
            let mut devices = devices();
            let path = KVM.into();
            let access = Access::Denied(denied);
            devices.devices.push(Device { path, access });
            devices.new_groups()
        };
        let text = steps(0o660, false).expect("a group is missing");
        assert!(text.contains("vmlab daemon stop"), "{text}");
        assert!(text.contains("user@1001.service"), "{text}");
        assert_eq!(steps(0o660, true), None);
        assert_eq!(steps(0o600, false), None);
        assert_eq!(devices().new_groups(), None);
    }

    #[test]
    fn a_node_is_opened_and_not_only_looked_at() {
        let dir = tempfile::tempdir().unwrap();
        let node = dir.path().join("node");
        assert_eq!(access(&node, None), Access::Absent);
        std::fs::write(&node, "").unwrap();
        assert_eq!(access(&node, None), Access::Usable);
        assert!(matches!(access(dir.path(), None), Access::Failed { .. }));
        if Uid::effective().is_root() {
            return; // Root opens every file.
        }
        std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0o440)).unwrap();
        let user = User::from_uid(Uid::current()).unwrap();
        let Access::Denied(denied) = access(&node, user.as_ref()) else {
            panic!("a file without the write bit opened");
        };
        assert_eq!(denied.mode, 0o440);
        assert!(denied.in_group);
    }

    #[test]
    fn every_render_node_is_listed_after_the_fixed_ones() {
        let dri = tempfile::tempdir().unwrap();
        for name in ["renderD129", "card0", "renderD128", "by-path"] {
            std::fs::write(dri.path().join(name), "").unwrap();
        }
        let nodes = nodes(dri.path());
        assert_eq!(nodes[0], Path::new(KVM));
        assert_eq!(
            nodes[4..],
            [dri.path().join("renderD128"), dri.path().join("renderD129")]
        );
        assert_eq!(super::nodes(Path::new("/no/such/folder")).len(), 4);
    }

    #[test]
    fn the_answer_of_the_daemon_reads_back() {
        let mut answer = devices();
        let denied = Denied {
            mode: 0o660,
            group: "kvm".into(),
            in_group: false,
            member: true,
        };
        for access in [
            Access::Usable,
            Access::Absent,
            Access::Denied(denied),
            Access::Failed { error: "x".into() },
        ] {
            let path = KVM.into();
            answer.devices.push(Device { path, access });
        }
        let wire = serde_json::to_value(&answer).unwrap();
        assert_eq!(serde_json::from_value::<Devices>(wire).unwrap(), answer);
    }
}
