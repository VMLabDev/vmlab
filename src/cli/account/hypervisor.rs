//! A vmlab-hv that the host configuration names (V11). vmlab has its own one
//! now, and a vmlab-hv of another version can fail.

use std::path::Path;

use anyhow::{Context as _, Result, ensure};

use super::{Left, ask};
use crate::config::host::HostConfig;

const SETTINGS: [&str; 2] = ["vmlab_hv", "vmlab_hv_viewer"];

/// Ask about each of the two lines. Nothing else of the file is shown.
pub(super) fn settings(left: &mut Left) -> Result<()> {
    let path = crate::paths::config_dir().join("config.wcl");
    settings_in(&path, left, &ask)
}

pub(super) fn settings_in(
    path: &Path,
    left: &mut Left,
    ask: &dyn Fn(&str) -> Result<bool>,
) -> Result<()> {
    for name in SETTINGS {
        let Some(text) = super::super::server_setup::read_if_there(path)? else {
            return Ok(());
        };
        let Ok(host) = HostConfig::parse(&text, &path.display().to_string()) else {
            // The daemon says why. The text can have secrets in it.
            left.add(format!(
                "{} cannot be read, so its settings {} and {} were not looked at",
                path.display(),
                SETTINGS[0],
                SETTINGS[1]
            ));
            return Ok(());
        };
        let value = match name {
            "vmlab_hv" => &host.vmlab_hv,
            _ => &host.vmlab_hv_viewer,
        };
        let Some(value) = value else { continue };
        let stays = format!(
            "{name} in {} names {}, so vmlab uses that one and not its own. Your machines \
             can fail to start with a vmlab-hv of another version. To use vmlab's own one, delete \
             this setting",
            path.display(),
            value.display()
        );
        let Some((line, without)) = without_line(&text, name) else {
            left.add(stays);
            continue;
        };
        println!("\n{} has this line:\n  {line}", path.display());
        println!("It names a program of another install, which then runs in place of vmlab's own.");
        if !ask("Delete this line?")? {
            left.add(stays);
            continue;
        }
        let mut expected = host.clone();
        match name {
            "vmlab_hv" => expected.vmlab_hv = None,
            _ => expected.vmlab_hv_viewer = None,
        }
        let now = HostConfig::parse(&without, &path.display().to_string());
        if now.is_ok_and(|now| now == expected) {
            write(path, &without)?;
            println!("Deleted the line from {}.", path.display());
        } else {
            left.add(stays);
        }
    }
    Ok(())
}

/// The one line that sets `name`, and the text without it. `None` when it is
/// not alone in its line.
fn without_line<'a>(text: &'a str, name: &str) -> Option<(&'a str, String)> {
    let sets = |line: &str| {
        let value = line.trim_start().strip_prefix(name)?.trim_start();
        let value = value.strip_prefix('=')?.trim();
        // One text and nothing after it.
        let inner = value.strip_prefix('"')?.strip_suffix('"')?;
        (!inner.contains('"')).then_some(())
    };
    let mut found = text
        .split_inclusive('\n')
        .filter(|line| sets(line).is_some());
    let line = found.next()?;
    if found.next().is_some() {
        return None;
    }
    let at = line.as_ptr() as usize - text.as_ptr() as usize;
    let without = format!("{}{}", &text[..at], &text[at + line.len()..]);
    Some((line.trim(), without))
}

/// In one step, at the real place of the file and with its mode.
fn write(path: &Path, text: &str) -> Result<()> {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
    let real = path
        .canonicalize()
        .with_context(|| format!("reading {}", path.display()))?;
    let meta = real.metadata()?;
    ensure!(
        meta.uid() == nix::unistd::Uid::effective().as_raw(),
        "{} belongs to another account, so it was not changed",
        real.display()
    );
    super::super::server_setup::place(&real, text.as_bytes(), meta.permissions().mode() & 0o7777)
}
