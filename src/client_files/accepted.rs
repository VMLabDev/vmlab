//! The paths outside of the lab folder that the user has accepted, in
//! `paths.json` (F10).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

use super::list::{Allowed, List, Right};
use crate::known_servers::Servers;

const FILE: &str = "paths.json";

/// For each lab folder the paths and the right of each one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Accepted {
    #[serde(default)]
    labs: BTreeMap<PathBuf, BTreeMap<PathBuf, Right>>,
}

impl Accepted {
    /// A file that cannot be read is an error, and never an empty list (K3).
    pub fn load(servers: &Servers) -> Result<Self> {
        let path = servers.folder().join(FILE);
        match std::fs::read(&path) {
            Ok(text) => {
                serde_json::from_slice(&text).with_context(|| format!("reading {}", path.display()))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error).with_context(|| format!("reading {}", path.display())),
        }
    }

    /// Puts a yes on the disk. It is there when this comes back.
    pub fn accept(servers: &Servers, lab: &Path, path: &Path, right: Right) -> Result<()> {
        let _lock = servers.lock()?;
        let mut accepted = Self::load(servers)?;
        let lab = accepted.labs.entry(lab.to_owned()).or_default();
        let old = lab.entry(path.to_owned()).or_insert(right);
        *old = right.max(*old);
        crate::durable_json::save(&servers.folder().join(FILE), &accepted)
    }

    fn has(&self, lab: &Path, path: &Path, right: Right) -> bool {
        let accepted = self.labs.get(lab).and_then(|lab| lab.get(path));
        accepted.is_some_and(|accepted| *accepted >= right)
    }

    /// The paths of this list that still need a yes.
    pub fn open<'a>(&self, list: &'a List) -> Vec<(&'a PathBuf, &'a Allowed)> {
        let open = |(path, allowed): &(&PathBuf, &Allowed)| {
            !self.has(&list.lab, path, allowed.right)
        };
        list.outside().filter(open).collect()
    }
}
