//! The unit that starts the supervisor of an account with the machine
//! (`docs/plans/machine-install/DESIGN.md`, section 7). An installation for the
//! whole machine has one unit for all users. Without it `vmlab server pair`
//! writes the same unit into the home of the user.

use std::ffi::CString;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use nix::unistd::{Gid, Group, Uid, User, getgrouplist};

use super::server_setup::{
    MARK, has_systemd, lingers, place, quoted, read_if_there, remove_file, user_unit_folder,
    user_units,
};

pub(super) const UNIT: &str = "vmlab-daemon.service";
/// The unit for the machine. A release has this same file.
const TEXT: &str = include_str!("../../build/vmlab-daemon.service");
const OF_MACHINE: &str = "/usr/local/lib/systemd/user/vmlab-daemon.service";
/// The members of this group may use what is installed for the machine.
const GROUP: &str = "vmlab";

/// The versions that are installed for the machine, one folder for each.
pub(super) const VERSIONS: &str = "/usr/local/lib/vmlab";
pub(super) const PROGRAM: &str = "/usr/local/bin/vmlab";

/// What an account has changed for the unit of the machine, below the folder
/// of its units.
const DROP_IN: &str = "vmlab-daemon.service.d/account.conf";

/// The path of vmlab for a file that is read later. An update deletes the
/// folder of a version, and the link stays (L6).
pub(super) fn lasting_program(program: &Path) -> &Path {
    match program.starts_with(VERSIONS) {
        true => Path::new(PROGRAM),
        false => program,
    }
}

/// The unit for the home of an account, which has no group to ask for.
pub(super) fn text_for_home(program: &str, environment: &str) -> Result<String> {
    let start = format!("ExecStart={} daemon start", quoted(program, true)?);
    let mut text = format!("{MARK}\n");
    for line in TEXT.lines().skip_while(|line| line.starts_with('#')) {
        if line.starts_with("ConditionGroup=") {
            continue;
        }
        match line.starts_with("ExecStart=") {
            true => text += &format!("{start}\n{environment}"),
            false => text += &format!("{line}\n"),
        }
    }
    Ok(text)
}

/// Whether the unit has started this process, and not a command of the user.
pub(super) fn runs_this_process() -> bool {
    std::fs::read_to_string("/proc/self/cgroup").is_ok_and(|groups| is_in_unit(&groups))
}

/// Whether systemd runs this process as a service of the user, and no shell does.
pub(super) fn is_in_a_service() -> bool {
    std::fs::read_to_string("/proc/self/cgroup").is_ok_and(|groups| is_in_service(&groups))
}

fn is_in_service(groups: &str) -> bool {
    groups
        .lines()
        .any(|group| group.contains("/user@") && group.ends_with(".service"))
}

fn is_in_unit(groups: &str) -> bool {
    groups
        .lines()
        .any(|group| group.rsplit('/').next() == Some(UNIT))
}

/// Which unit starts the supervisor of this account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Unit {
    None,
    /// The one of the machine.
    Machine,
    /// The one that `vmlab server pair` wrote into the home.
    Home,
    /// One in the home that vmlab did not write. It hides the one of the
    /// machine, and vmlab leaves it.
    Foreign(PathBuf),
}

/// The unit that systemd uses, and the text of the one in the home.
fn find(folder: &Path, of_machine: &Path) -> Result<(Unit, String)> {
    let home = folder.join(UNIT);
    Ok(match read_if_there(&home)? {
        Some(text) if text.starts_with(MARK) => (Unit::Home, text),
        Some(text) => (Unit::Foreign(home), text),
        None if of_machine.exists() => (Unit::Machine, String::new()),
        None => (Unit::None, String::new()),
    })
}

/// Puts the unit of this account in place and starts it. The unit of the
/// machine takes the place of one that vmlab wrote into the home.
pub(super) fn set_up(program: &str, environment: &str) -> Result<()> {
    if put_in_place(program, environment)? {
        start()?;
    }
    Ok(())
}

/// Start the supervisor through the unit.
pub(super) fn start() -> Result<()> {
    // Not `start`: systemd counts a unit that has run once as started, also
    // after `vmlab daemon stop`. It stops no lab.
    user_units(&["restart", "--no-block", UNIT])?;
    Ok(())
}

/// The unit of this account that vmlab wrote into the home: its `Environment=`
/// lines, each with its end.
pub(super) fn environment_of_home() -> Result<Option<String>> {
    let (unit, text) = find(&user_unit_folder(), Path::new(OF_MACHINE))?;
    let lines = text
        .split_inclusive('\n')
        .filter(|line| line.starts_with("Environment="));
    Ok((unit == Unit::Home).then(|| lines.collect()))
}

/// `false` when a unit of somebody else is there.
pub(super) fn put_in_place(program: &str, environment: &str) -> Result<bool> {
    let folder = user_unit_folder();
    let (unit, text) = find(&folder, Path::new(OF_MACHINE))?;
    if let Unit::Foreign(path) = &unit {
        println!(
            "{} is there and vmlab did not write it, so it stays as it is. It decides how vmlabd \
             starts",
            path.display()
        );
        return Ok(false);
    }
    if Path::new(OF_MACHINE).exists() && is_member() {
        use_unit_of_machine(&folder, &unit, &text, environment)?;
    } else {
        let new = text_for_home(program, environment)?;
        if unit != Unit::Home || super::server_setup::is_other_unit(&text, &new) {
            crate::durable_json::ensure_directory(&folder)?;
            let path = folder.join(UNIT);
            place(&path, new.as_bytes(), 0o644)?;
            println!("Written: {}", path.display());
            user_units(&["daemon-reload"])?;
        }
    }
    if !is_enabled(&folder) {
        user_units(&["enable", UNIT])?;
    }
    Ok(true)
}

/// Turns to the unit of the machine (A7). What the old unit, or this shell, has
/// set differently for the account goes into a drop-in.
fn use_unit_of_machine(folder: &Path, unit: &Unit, old: &str, environment: &str) -> Result<()> {
    let drop_in = folder.join(DROP_IN);
    let before = read_if_there(&drop_in)?;
    if *unit != Unit::Home && before.is_some() {
        return Ok(());
    }
    let manager = user_units(&["show-environment"])?;
    let lines = match unit {
        Unit::Home => own_lines(old, &manager),
        // The PATH of one shell is no choice of the user.
        _ => own_lines(environment, &manager)
            .into_iter()
            .filter(|line| !line.starts_with("Environment=\"PATH="))
            .collect(),
    };
    let text = drop_in_text(&lines);
    let mut changed = false;
    if !lines.is_empty() && before.as_deref() != Some(&text) {
        anyhow::ensure!(
            before.is_none_or(|before| before.starts_with(MARK)),
            "{} is there and vmlab did not write it, so it stays as it is. Move it away first",
            drop_in.display()
        );
        crate::durable_json::ensure_directory(drop_in.parent().context("it has a folder")?)?;
        place(&drop_in, text.as_bytes(), 0o644)?;
        println!("Written: {}", drop_in.display());
        changed = true;
    }
    if *unit == Unit::Home {
        let home = folder.join(UNIT);
        // Its link for the start goes with it. The one for all users stays.
        user_units(&["disable", UNIT])?;
        remove_file(&home)?;
        println!("Deleted: {}. {OF_MACHINE} takes its place", home.display());
        changed = true;
    }
    if changed {
        user_units(&["daemon-reload"])?;
    }
    Ok(())
}

fn drop_in_text(lines: &[String]) -> String {
    format!("{MARK}\n[Service]\n{}\n", lines.join("\n"))
}

/// The `Environment=` lines of a unit that say something else than systemd and
/// vmlab do without them.
fn own_lines(unit: &str, manager: &str) -> Vec<String> {
    let of_manager = |name: &str| {
        let value = |line: &str| Some(line.strip_prefix(name)?.strip_prefix('=')?.to_owned());
        manager.lines().find_map(value)
    };
    let usual = |name: &str| {
        let below_home = match name {
            "XDG_CONFIG_HOME" => ".config",
            "XDG_DATA_HOME" => ".local/share",
            "XDG_STATE_HOME" => ".local/state",
            _ => return None,
        };
        let path = crate::paths::home().join(below_home);
        Some(path.to_str()?.to_owned())
    };
    unit.lines()
        .filter(|line| line.starts_with("Environment="))
        .filter(|line| match variable_in(line) {
            Some((name, value)) => of_manager(&name).or_else(|| usual(&name)) != Some(value),
            None => true,
        })
        .map(str::to_owned)
        .collect()
}

/// The variable in a line that vmlab wrote, the reverse of [`quoted`].
fn variable_in(line: &str) -> Option<(String, String)> {
    let words = line.strip_prefix("Environment=\"")?.strip_suffix('"')?;
    let mut text = String::new();
    let mut chars = words.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' | '%' => text.push(chars.next()?),
            '"' => return None,
            c => text.push(c),
        }
    }
    let (name, value) = text.split_once('=')?;
    Some((name.to_owned(), value.to_owned()))
}

/// The files of this account that vmlab wrote, for `vmlab server uninstall`.
pub(super) fn own_files(folder: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for name in [UNIT, DROP_IN] {
        let path = folder.join(name);
        if read_if_there(&path)?.is_some_and(|text| text.starts_with(MARK)) {
            files.push(path);
        }
    }
    Ok(files)
}

/// Whether the daemon of this account still starts after that.
pub(super) fn is_of_machine() -> bool {
    Path::new(OF_MACHINE).exists() && is_member()
}

fn own_user() -> Option<User> {
    User::from_uid(Uid::effective()).ok()?
}

/// Whether the account is in the group, also when this session is older than
/// that.
fn is_member() -> bool {
    let groups = || {
        let user = own_user()?;
        let group = Group::from_name(GROUP).ok()??;
        let name = CString::new(user.name).ok()?;
        let all: Vec<Gid> = getgrouplist(&name, user.gid).ok()?;
        Some(all.contains(&group.gid))
    };
    groups().unwrap_or(false)
}

/// Whether the unit is turned on, for all users or for this one. The systemd of
/// the account may not run, so this looks at the links.
fn is_enabled(folder: &Path) -> bool {
    [
        "/etc/systemd/user",
        "/usr/local/lib/systemd/user",
        "/usr/lib/systemd/user",
    ]
    .into_iter()
    .map(Path::new)
    .chain([folder])
    .any(|folder| {
        let link = folder.join("default.target.wants").join(UNIT);
        link.symlink_metadata().is_ok()
    })
}

/// What decides whether the supervisor of an account starts with the machine.
struct Facts {
    has_systemd: bool,
    unit: Unit,
    is_member: bool,
    is_enabled: bool,
    lingers: bool,
    account: String,
}

/// Whether the supervisor of this account starts with the machine, in words.
pub(super) fn at_boot() -> String {
    let folder = user_unit_folder();
    let account = own_user().map(|user| user.name).unwrap_or_default();
    let unit = match find(&folder, Path::new(OF_MACHINE)) {
        Ok((unit, _)) => unit,
        Err(error) => return format!("not known: {error:#}"),
    };
    let facts = Facts {
        has_systemd: has_systemd(),
        unit,
        is_member: is_member(),
        is_enabled: is_enabled(&folder),
        lingers: lingers(&account),
        account,
    };
    facts.in_words()
}

impl Facts {
    fn in_words(&self) -> String {
        let why = match &self.unit {
            _ if !self.has_systemd => "systemd does not run here".to_owned(),
            Unit::None => format!("there is no {UNIT}"),
            Unit::Foreign(path) => {
                return format!("not known, because vmlab did not write {}", path.display());
            }
            Unit::Machine if !self.is_member => format!(
                "{UNIT} is for the group {GROUP}, and {} is not in it",
                self.account
            ),
            _ if !self.is_enabled => {
                format!("{UNIT} is off. To turn it on: systemctl --user enable {UNIT}")
            }
            _ if !self.lingers => {
                return format!(
                    "no, at your login. An administrator can change that: sudo loginctl \
                     enable-linger {}",
                    self.account
                );
            }
            _ => return "yes".to_owned(),
        };
        format!("no, with the first command. {why}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn l6_a_unit_names_the_link_and_no_version() {
        let of_version = Path::new("/usr/local/lib/vmlab/0.54.0-1a2b3c4d/bin/vmlab");
        assert_eq!(lasting_program(of_version), Path::new(PROGRAM));
        for other in [
            "/home/ann/.local/bin/vmlab",
            "/usr/local/lib/vmlab-old/vmlab",
        ] {
            assert_eq!(lasting_program(Path::new(other)), Path::new(other));
        }
        let start = format!("ExecStart={PROGRAM} daemon start");
        assert!(TEXT.lines().any(|line| line == start), "{TEXT}");
        assert!(!TEXT.contains(VERSIONS));
    }

    #[test]
    fn a2_the_unit_of_the_machine_is_for_the_group() {
        let condition = format!("ConditionGroup={GROUP}");
        let unit = TEXT.split("[Service]").next().unwrap();
        assert!(unit.lines().any(|line| line == condition), "{TEXT}");
    }

    #[test]
    fn the_unit_of_a_home_is_the_one_that_older_versions_wrote() {
        let text = text_for_home("/home/ann/.local/bin/vmlab", "Environment=\"A=b\"\n").unwrap();
        let expected = format!(
            "{MARK}
[Unit]
Description=The supervisor of vmlab

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=\"/home/ann/.local/bin/vmlab\" daemon start
Environment=\"A=b\"

[Install]
WantedBy=default.target
"
        );
        assert_eq!(text, expected);
    }

    #[test]
    fn a7_only_what_differs_goes_into_the_drop_in() {
        let home = crate::paths::home();
        let usual = format!("XDG_DATA_HOME={}", home.join(".local/share").display());
        let line = |text: &str| format!("Environment={}", quoted(text, false).unwrap());
        let other = [
            line("PATH=/opt/a b/bin:/usr/bin"),
            line("XDG_STATE_HOME=/big/100% \"x\"\\state"),
            line("VMLAB_WORK_DIR=/big/work"),
            // Somebody else wrote it, so it is kept as it is.
            "Environment=EDITOR=vi PAGER=less".to_owned(),
        ];
        let unit = format!(
            "{MARK}\n[Service]\n{}\n{}\n",
            other.join("\n"),
            line(&usual)
        );
        assert_eq!(own_lines(&unit, "PATH=/usr/bin\nHOME=/h\n"), other);
        let same = "PATH=/opt/a b/bin:/usr/bin\nVMLAB_WORK_DIR=/big/work\n";
        assert_eq!(own_lines(&unit, same), [&*other[1], &*other[3]]);
        assert!(own_lines(&line(&usual), "").is_empty());
    }

    #[test]
    fn a7_an_own_unit_of_the_user_hides_the_one_of_the_machine() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("home");
        let machine = root.path().join("machine.service");
        let found = || find(&folder, &machine).unwrap().0;
        assert_eq!(found(), Unit::None);
        std::fs::write(&machine, TEXT).unwrap();
        assert_eq!(found(), Unit::Machine);
        std::fs::create_dir(&folder).unwrap();
        let home = folder.join(UNIT);
        std::fs::write(&home, text_for_home("/a", "").unwrap()).unwrap();
        assert_eq!(found(), Unit::Home);
        assert_eq!(own_files(&folder).unwrap(), std::slice::from_ref(&home));
        std::fs::write(&home, "[Service]\n").unwrap();
        assert_eq!(found(), Unit::Foreign(home));
        assert!(own_files(&folder).unwrap().is_empty());
    }

    #[test]
    fn a10_the_start_of_the_unit_is_told_from_a_command() {
        let of_user = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/";
        assert!(is_in_unit(&format!("{of_user}{UNIT}\n")));
        assert!(!is_in_unit(&format!("{of_user}run-p1-i2.scope\n")));
        assert!(!is_in_unit(&format!("{of_user}{UNIT}/other.scope\n")));
        assert!(!is_in_unit(""));
        assert!(is_in_service(&format!("{of_user}run-p1-i2.service\n")));
        assert!(!is_in_service(&format!("{of_user}run-p1-i2.scope\n")));
        assert!(!is_in_service(
            "0::/init.scope\n0::/system.slice/a.service\n"
        ));
    }

    #[test]
    fn a10_the_reason_is_named_when_it_does_not_start_with_the_machine() {
        let all = || Facts {
            has_systemd: true,
            unit: Unit::Machine,
            is_member: true,
            is_enabled: true,
            lingers: true,
            account: "ann".to_owned(),
        };
        assert_eq!(all().in_words(), "yes");
        let home = Facts {
            unit: Unit::Home,
            is_member: false,
            ..all()
        };
        assert_eq!(home.in_words(), "yes");
        for (facts, part) in [
            (
                Facts {
                    has_systemd: false,
                    ..all()
                },
                "systemd does not run",
            ),
            (
                Facts {
                    unit: Unit::None,
                    ..all()
                },
                "there is no vmlab-daemon",
            ),
            (
                Facts {
                    unit: Unit::Foreign("/x".into()),
                    ..all()
                },
                "did not write /x",
            ),
            (
                Facts {
                    is_member: false,
                    ..all()
                },
                "ann is not in it",
            ),
            (
                Facts {
                    is_enabled: false,
                    ..all()
                },
                "systemctl --user enable",
            ),
            (
                Facts {
                    lingers: false,
                    ..all()
                },
                "enable-linger ann",
            ),
        ] {
            let words = facts.in_words();
            assert!(words.starts_with("no") && words.contains(part), "{words}");
        }
    }
}
