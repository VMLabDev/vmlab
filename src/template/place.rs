//! Which template store is in use and why (S1, S2, S4 and S6 of
//! `docs/plans/machine-install/DESIGN.md`).

use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use nix::unistd::{Gid, Group, Uid, User};

use super::store::TemplateStore;

/// The store that the members of the group [`GROUP`] share. It may be a
/// mount or a link: only root can write into the folder that it is in.
pub const SHARED_STORE: &str = "/var/lib/vmlab/templates";
/// The group of [`SHARED_STORE`].
pub const GROUP: &str = "vmlab";
/// The mode of each folder in a shared store (M1).
pub const FOLDER_MODE: u32 = 0o2770;

/// What chose the store: the steps of S1, in their order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// `template_store` in the host configuration.
    Setting,
    /// [`SHARED_STORE`] exists.
    Machine,
    /// Neither: the data folder of the account.
    Account,
}

/// The chosen store, not opened yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub root: PathBuf,
    pub step: Step,
    /// The store in the data folder of the account.
    private: PathBuf,
}

/// A chosen folder as the disk has it.
#[derive(Debug, Clone, Copy)]
struct Folder {
    owner: u32,
    gid: u32,
    mode: u32,
}

impl Folder {
    fn of(found: &fs::Metadata) -> Self {
        Self {
            owner: found.uid(),
            gid: found.gid(),
            mode: found.mode() & 0o7777,
        }
    }
}

/// The account that wants to use a shared store.
#[derive(Debug, Clone)]
struct Account {
    name: String,
    uid: u32,
    /// This process has the group.
    has_group: bool,
    /// The system lists the account in the group.
    listed: bool,
}

impl Place {
    /// The store for a host configuration that says `setting`.
    pub fn find(setting: Option<&Path>) -> Self {
        // Tests of the crate never reach the store of the machine (S2).
        let machine = (!cfg!(test)).then_some(Path::new(SHARED_STORE));
        Self::choose(
            setting,
            machine.filter(|path| is_there(path)),
            std::env::var_os("XDG_DATA_HOME").as_deref(),
            &crate::paths::home(),
            crate::paths::private_template_store_dir(),
        )
    }

    /// S1 as a value. `machine` is the shared store when it exists.
    fn choose(
        setting: Option<&Path>,
        machine: Option<&Path>,
        xdg_data_home: Option<&OsStr>,
        home: &Path,
        private: PathBuf,
    ) -> Self {
        let usual_data_folder = xdg_data_home
            .is_none_or(|dir| dir.is_empty() || Path::new(dir) == home.join(".local/share"));
        let (root, step) = match (setting, machine) {
            (Some(root), _) => (root.to_path_buf(), Step::Setting),
            (None, Some(root)) if usual_data_folder => (root.to_path_buf(), Step::Machine),
            _ => (private.clone(), Step::Account),
        };
        Self {
            root,
            step,
            private,
        }
    }

    /// Why this store was chosen, for `vmlab doctor` (S5).
    pub fn reason(&self) -> String {
        match self.step {
            Step::Setting => "template_store in the host configuration".into(),
            Step::Machine => format!("the store of this machine, {SHARED_STORE}, exists"),
            Step::Account => "the data folder of the account".into(),
        }
    }

    /// Open the store. A shared store that the account may not use is an
    /// error and never a reason to use another one (S4).
    pub fn open(&self) -> Result<TemplateStore> {
        let store = self.open_store()?;
        // Tests of the crate never write the list of the account.
        Ok(if cfg!(test) {
            store
        } else {
            store.keeping_uses(crate::paths::template_uses_file())
        })
    }

    fn open_store(&self) -> Result<TemplateStore> {
        protect_machine_store();
        if self.step == Step::Account {
            return Ok(TemplateStore::new(self.root.clone()));
        }
        let folder = match fs::metadata(&self.root) {
            Ok(found) if !found.is_dir() => {
                bail!("the template store {} is not a folder", self.root.display())
            }
            Ok(found) => Folder::of(&found),
            // The first template makes it.
            Err(e) if e.kind() == ErrorKind::NotFound && !is_there(&self.root) => {
                return Ok(TemplateStore::new(self.root.clone()));
            }
            Err(e) => {
                return Err(e).with_context(|| {
                    format!("cannot open the template store {}", self.root.display())
                });
            }
        };
        let me = Uid::effective();
        if self.step == Step::Setting && is_own(folder, me.as_raw()) {
            return Ok(TemplateStore::new(self.root.clone()));
        }
        let gid = Gid::from_raw(folder.gid);
        let group = Group::from_gid(gid).ok().flatten().map(|g| g.name);
        let needed = match self.step {
            Step::Machine => Some(GROUP),
            _ => group.as_deref().filter(|_| folder.gid != 0),
        };
        if let Some(why) = refusal(
            &self.root,
            folder,
            group.as_deref(),
            needed,
            &Account::of(me, gid),
            Path::new("/run/systemd/system").is_dir(),
        ) {
            bail!("{why}");
        }
        Ok(TemplateStore::shared(
            self.root.clone(),
            gid,
            self.private.clone(),
        ))
    }
}

/// A disk of this account can be a clone of a template in [`SHARED_STORE`]
/// while another store is in use, so its rules hold whatever was chosen.
fn protect_machine_store() {
    let Some(found) = (!cfg!(test))
        .then(|| fs::metadata(SHARED_STORE).ok())
        .flatten()
    else {
        return;
    };
    if !is_own(Folder::of(&found), Uid::effective().as_raw()) {
        vmlab_disk::shared::protect(Path::new(SHARED_STORE));
    }
}

/// A folder that somebody named in the configuration is a store of this
/// account alone when the account owns it and it gives its group to nothing.
/// Each other one is shared, and has the rules of [`SHARED_STORE`].
fn is_own(folder: Folder, me: u32) -> bool {
    folder.owner == me && folder.mode & 0o2000 == 0
}

fn is_there(path: &Path) -> bool {
    !matches!(path.symlink_metadata(), Err(e) if e.kind() == ErrorKind::NotFound)
}

impl Account {
    fn of(uid: Uid, group: Gid) -> Self {
        let user = User::from_uid(uid).ok().flatten();
        let listed = user.as_ref().is_some_and(|user| {
            user.gid == group
                || std::ffi::CString::new(user.name.as_str()).is_ok_and(|name| {
                    nix::unistd::getgrouplist(&name, user.gid)
                        .is_ok_and(|groups| groups.contains(&group))
                })
        });
        Self {
            name: user.map_or_else(|| uid.to_string(), |user| user.name),
            uid: uid.as_raw(),
            has_group: uid.is_root()
                || nix::unistd::getegid() == group
                || nix::unistd::getgroups().is_ok_and(|groups| groups.contains(&group)),
            listed,
        }
    }
}

/// Why `account` may not use the shared store at `root` (S4). `group` is the
/// name of its group, `needed` the group that it must have.
fn refusal(
    root: &Path,
    folder: Folder,
    group: Option<&str>,
    needed: Option<&str>,
    account: &Account,
    systemd: bool,
) -> Option<String> {
    let root = root.display();
    let (Some(needed), true) = (
        needed.filter(|needed| group == Some(*needed)),
        folder.mode == FOLDER_MODE,
    ) else {
        let found = group.map_or_else(|| folder.gid.to_string(), str::to_owned);
        let needed = needed.unwrap_or(GROUP);
        return Some(format!(
            "the template store {root} has the wrong group or mode: it has the group {found} and \
             the mode {:04o}, and needs the group {needed} and the mode {FOLDER_MODE:04o}. As \
             root: chgrp {needed} {root} && chmod {FOLDER_MODE:04o} {root}",
            folder.mode
        ));
    };
    if account.has_group {
        return None;
    }
    let steps = new_group_steps(account.uid, systemd);
    let name = &account.name;
    Some(if account.listed {
        format!(
            "the account {name} is in the group {needed}, but this session or its vmlab daemon is \
             older than that, so it cannot open the template store {root} yet.\n{steps}"
        )
    } else {
        format!(
            "the account {name} is not in the group {needed}, so it cannot open the template \
             store {root}. Add it:\n  sudo usermod -aG {needed} {name}\n{steps}"
        )
    })
}

/// How an account starts to use a group that it was added to (A6).
fn new_group_steps(uid: u32, systemd: bool) -> String {
    // The one command that also works with a daemon of an older vmlab.
    let stop = "  1. Run: vmlab daemon stop. It also stops your labs.\n";
    if systemd {
        format!(
            "To use the group, restart the computer.\nWithout a restart:\n{stop}  2. Save your \
             work and log out. The next step ends every program of your account.\n  3. As another \
             user or as root: sudo systemctl restart user@{uid}.service\n  4. Log in again."
        )
    } else {
        format!("To use the group:\n{stop}  2. Log out and log in again.")
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use super::*;

    /// S1 and S2: the setting, then the store of the machine unless
    /// `XDG_DATA_HOME` names another data folder, then the account.
    #[test]
    fn the_order_of_the_stores() {
        let home = Path::new("/home/a");
        let machine = Path::new(SHARED_STORE);
        let private = || PathBuf::from("/data/vmlab/templates");
        let choose = |setting: Option<&str>, machine, xdg: Option<&str>| {
            let place = Place::choose(
                setting.map(Path::new),
                machine,
                xdg.map(OsStr::new),
                home,
                private(),
            );
            (place.root, place.step)
        };
        let there = Some(machine);
        for xdg in [None, Some(""), Some("/home/a/.local/share")] {
            let found = choose(None, there, xdg);
            assert_eq!(found, (machine.into(), Step::Machine), "{xdg:?}");
        }
        for (machine, xdg) in [(there, Some("/elsewhere")), (None, None)] {
            let found = choose(None, machine, xdg);
            assert_eq!(found, (private(), Step::Account), "{xdg:?}");
        }
        for (machine, xdg) in [(there, None), (None, None), (there, Some("/elsewhere"))] {
            let found = choose(Some("/big/store"), machine, xdg);
            assert_eq!(found, ("/big/store".into(), Step::Setting), "{xdg:?}");
        }
        // A test build has no store of the machine, also when one is there.
        assert_eq!(Place::find(None).step, Step::Account);
    }

    /// S4: each reason has its own text.
    #[test]
    fn a_shared_store_that_cannot_be_used_says_why() {
        let folder = |mode| Folder {
            owner: 0,
            gid: 900,
            mode,
        };
        let account = |has_group, listed| Account {
            name: "bob".into(),
            uid: 1001,
            has_group,
            listed,
        };
        let root = Path::new(SHARED_STORE);
        let why = |mode, group, account: Account, systemd| {
            refusal(root, folder(mode), group, Some(GROUP), &account, systemd)
        };
        let ours = Some(GROUP);
        assert_eq!(why(0o2770, ours, account(true, true), true), None);
        // A group given with newgrp or sg is in no list and works.
        assert_eq!(why(0o2770, ours, account(true, false), true), None);

        let outside = why(0o2770, ours, account(false, false), true).unwrap();
        assert!(outside.contains("bob is not in the group vmlab"));
        assert!(outside.contains("sudo usermod -aG vmlab bob"), "{outside}");
        assert!(outside.contains("systemctl restart user@1001.service"));

        let old = why(0o2770, ours, account(false, true), false).unwrap();
        assert!(old.contains("bob is in the group vmlab, but this session or its vmlab daemon"));
        assert!(!old.contains("usermod") && !old.contains("systemctl"));
        // `vmlab down` refuses a daemon of an older vmlab, as after an update.
        assert!(!old.contains("vmlab down"));
        assert!(old.contains("vmlab daemon stop") && old.contains("Log out and log in"));

        for (mode, group) in [
            (0o2755, ours),
            (0o0770, ours),
            (0o2700, ours),
            (0o2770, Some("users")),
            (0o2770, None),
        ] {
            let wrong = why(mode, group, account(true, true), true).unwrap();
            assert!(wrong.contains("wrong group or mode"), "{wrong}");
            assert!(wrong.contains("chmod 2770 /var/lib/vmlab/templates"));
        }
    }

    /// A folder of the configuration is the account's own one, unless it
    /// hands its group on or has another owner.
    #[test]
    fn a_named_folder_is_shared_or_the_accounts_own() {
        let folder = |owner, mode| Folder {
            owner,
            gid: 900,
            mode,
        };
        assert!(is_own(folder(1000, 0o0775), 1000));
        assert!(!is_own(folder(1000, 0o2770), 1000));
        assert!(!is_own(folder(0, 0o0755), 1000));
    }

    /// S6: a store behind a link is used as the folder is, and a link to
    /// nothing is an error and not an empty store.
    #[test]
    fn a_store_may_be_a_link() {
        let tmp = tempfile::tempdir().unwrap();
        let disk = tmp.path().join("disk");
        fs::create_dir(&disk).unwrap();
        fs::set_permissions(&disk, fs::Permissions::from_mode(FOLDER_MODE)).unwrap();
        let link = tmp.path().join("templates");
        symlink(&disk, &link).unwrap();
        let place = Place {
            root: link.clone(),
            step: Step::Setting,
            private: tmp.path().join("private"),
        };
        // The group root is never one to share a store with.
        if nix::unistd::getegid().as_raw() != 0 {
            let store = place.open().unwrap();
            assert_eq!(store.root(), link);
            assert!(store.is_shared());
        }
        fs::remove_dir(&disk).unwrap();
        let err = format!("{:#}", place.open().unwrap_err());
        assert!(err.contains("cannot open the template store"), "{err}");

        let absent = Place {
            root: tmp.path().join("new"),
            ..place
        };
        assert!(!absent.open().unwrap().is_shared());
    }
}
