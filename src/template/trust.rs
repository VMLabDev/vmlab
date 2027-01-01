//! Checks at the untrusted template boundary, before constructing store paths.
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail, ensure};
use sha2::{Digest as _, Sha256};

use super::TemplateMeta;

pub(crate) fn component(value: &str) -> Result<()> {
    ensure!(
        !value.is_empty()
            && value.len() <= 128
            && (value.as_bytes()[0].is_ascii_lowercase() || value.as_bytes()[0].is_ascii_digit())
            && value
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
            && !value.contains(".."),
        "invalid template path component `{value}`: expected [a-z0-9][a-z0-9._-]*, at most 128 bytes, without .."
    );
    Ok(())
}

pub(crate) fn store_key(arch: &str, name: &str, version: Option<&str>) -> Result<()> {
    component(arch)?;
    component(name)?;
    if let Some(version) = version {
        component(version)?;
    }
    Ok(())
}

pub(crate) fn names(meta: &TemplateMeta) -> Result<()> {
    store_key(&meta.arch, &meta.name, Some(&meta.version))?;
    for variant in &meta.variants {
        component(&variant.name)?;
    }
    Ok(())
}

pub(crate) fn scripts(meta: &TemplateMeta, trusted: bool) -> Result<()> {
    ensure!(
        trusted
            || (meta.first_boot_script.is_none()
                && meta.variants.iter().all(|v| v.first_boot_script.is_none())),
        "template first_boot_script refused: allow its registry repository in host.trusted_template_repositories, or explicitly import with --trust-scripts"
    );
    Ok(())
}

/// Whether `host/repository` is in the trust list: an entry names one
/// repository exactly, or a namespace when it ends in `/`.
///
/// The match is on text, so it holds only for a repository that reaches the
/// registry as written. One with a `..` segment, or another spelling the
/// request path would not keep, is trusted by no entry
/// ([`crate::oci::reference::repository_is_plain`]).
pub(crate) fn repository_trusted(allowed: &[String], host: &str, repository: &str) -> bool {
    if !crate::oci::reference::repository_is_plain(repository) {
        return false;
    }
    let actual = format!("{host}/{repository}");
    allowed
        .iter()
        .any(|name| name == &actual || (name.ends_with('/') && actual.starts_with(name)))
}

pub(crate) fn script_paths(meta: &TemplateMeta) -> Vec<String> {
    let mut paths = Vec::new();
    if meta.first_boot_script.is_some() {
        paths.push("template.wcl:first_boot_script".into());
    }
    for variant in &meta.variants {
        if variant.first_boot_script.is_some() {
            paths.push(format!(
                "template.wcl:variant/{}/first_boot_script",
                variant.name
            ));
        }
    }
    paths
}

/// The scripts of `meta` that run on the host, each with its variant.
pub(crate) fn host_scripts(meta: &TemplateMeta) -> Vec<(Option<&str>, &str)> {
    let base = meta.first_boot_script.as_deref().map(|text| (None, text));
    let variants = meta.variants.iter().filter_map(|variant| {
        let text = variant.first_boot_script.as_deref()?;
        Some((Some(variant.name.as_str()), text))
    });
    base.into_iter().chain(variants).collect()
}

pub(crate) fn script_digest(script: &str) -> String {
    hex::encode(Sha256::digest(script))
}

/// The scripts from a shared store that this account agreed to, by the
/// digest of their text: one empty file for each (T4 of
/// `docs/plans/machine-install/DESIGN.md`).
#[derive(Debug, Clone)]
pub(crate) struct Agreed(PathBuf);

impl Agreed {
    pub(crate) fn of_account() -> Self {
        Self::at(crate::paths::state_dir().join("trusted-scripts"))
    }

    pub(crate) fn at(dir: PathBuf) -> Self {
        Self(dir)
    }

    pub(crate) fn has(&self, script: &str) -> bool {
        self.0.join(script_digest(script)).is_file()
    }

    pub(crate) fn add(&self, script: &str) -> Result<()> {
        let file = self.0.join(script_digest(script));
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.0)
            .and_then(|()| std::fs::File::create(&file))
            .with_context(|| format!("keeping the agreement to a script in {}", file.display()))?;
        Ok(())
    }

    /// Fail unless `script`, which came with the template disk `disk`, may
    /// run on the host as this account: it is from no shared store, or the
    /// account agreed to this text.
    pub(crate) fn check(&self, disk: &Path, script: &str) -> Result<()> {
        let Some(place) = vmlab_disk::shared::locate(disk)? else {
            return Ok(());
        };
        if self.has(script) {
            return Ok(());
        }
        let parts: Vec<_> = place
            .below()
            .iter()
            .map(|part| part.to_string_lossy())
            .collect();
        let [arch, name, version, ..] = parts.as_slice() else {
            bail!("{} is no disk of a template", disk.display());
        };
        bail!(
            "the template {arch}/{name}@{version} is from the store that the members share, and \
             has a first-boot script that runs on this computer as your account. You did not \
             agree to this script, so it does not run. Read it and agree to it with: vmlab \
             template trust {arch}/{name}@{version}"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// T4: an agreement is to one text, and a script from no shared store
    /// needs none.
    #[test]
    fn an_agreement_is_to_one_text_of_a_shared_store() {
        let tmp = tempfile::tempdir().unwrap();
        let (store, agreed) = (
            tmp.path().join("store"),
            Agreed::at(tmp.path().join("state/a")),
        );
        std::fs::create_dir(&store).unwrap();
        vmlab_disk::shared::protect(&store);
        let disk = store.join("x86_64/t/1/variants/a/disk.qcow2");
        let why = agreed.check(&disk, "one").unwrap_err().to_string();
        assert!(why.ends_with("vmlab template trust x86_64/t@1"), "{why}");
        agreed.add("one").unwrap();
        agreed.add("one").unwrap();
        agreed.check(&disk, "one").unwrap();
        agreed.check(&disk, "one ").unwrap_err();
        agreed
            .check(&tmp.path().join("own/disk.qcow2"), "two")
            .unwrap();
    }

    #[test]
    fn repository_trust_is_exact_and_default_denies() {
        assert!(!repository_trusted(&[], "ghcr.io", "org/template"));
        let allowed = vec!["ghcr.io/org/template".to_string()];
        assert!(repository_trusted(&allowed, "ghcr.io", "org/template"));
        for repo in [
            "org/template-evil",
            "org/template/sub",
            "org",
            "org/template:tag",
        ] {
            assert!(!repository_trusted(&allowed, "ghcr.io", repo));
        }
        assert!(!repository_trusted(
            &allowed,
            "evil.ghcr.io",
            "org/template"
        ));
        let defaults = crate::config::host::HostConfig::default().trusted_template_repositories;
        assert!(repository_trusted(
            &defaults,
            "ghcr.io",
            "vmlabdev/vmlab-templates/windows-11"
        ));
        assert!(!repository_trusted(
            &defaults,
            "ghcr.io",
            "vmlabdev/vmlab-templates-evil/windows-11"
        ));
        assert!(!repository_trusted(
            &defaults,
            "evil.ghcr.io",
            "vmlabdev/vmlab-templates/windows-11"
        ));
    }

    /// A namespace entry trusts the repositories under it by name. A `..`
    /// segment is removed from the request path, so the text under the
    /// namespace is not the repository that answers (config review F2).
    #[test]
    fn a_dot_segment_does_not_inherit_a_namespace_trust() {
        let allowed = vec!["ghcr.io/vmlabdev/vmlab-templates/".to_string()];
        for repo in [
            "vmlabdev/vmlab-templates/../../other/tpl",
            "vmlabdev/vmlab-templates/./tpl",
            "vmlabdev/vmlab-templates//tpl",
            "vmlabdev/vmlab-templates/%2e%2e/%2e%2e/other/tpl",
            "vmlabdev/vmlab-templates/..\\..\\other\\tpl",
            "vmlabdev/vmlab-templates/tpl?x",
            "vmlabdev/vmlab-templates/tpl#x",
        ] {
            assert!(!repository_trusted(&allowed, "ghcr.io", repo), "{repo}");
        }
        assert!(repository_trusted(
            &allowed,
            "ghcr.io",
            "vmlabdev/vmlab-templates/tpl"
        ));
        // An exact entry does not trust an unnormalised spelling of itself.
        let exact = vec!["ghcr.io/org/../org/template".to_string()];
        assert!(!repository_trusted(
            &exact,
            "ghcr.io",
            "org/../org/template"
        ));
    }

    #[test]
    fn path_components_refuse_escape_and_ambiguous_names() {
        for bad in [
            "", ".", "..", "a..b", "../x", "/tmp/x", "a/b", "a\\b", "A", "-x", "é", "a\0b",
        ] {
            assert!(component(bad).is_err(), "{bad:?}");
        }
        assert!(component(&"a".repeat(129)).is_err());
        for good in ["x86_64", "win-11", "1.2.3", "a_b.c-d"] {
            component(good).unwrap();
        }
        component(&"a".repeat(128)).unwrap();
    }
}
