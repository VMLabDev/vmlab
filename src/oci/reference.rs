//! Parsing OCI references of the form `registry/owner/name[:tag]`
//! (PRD §6.4 addressing).
//!
//! vmlab **requires an explicit registry host** — there is no implicit
//! `docker.io` default. The first path segment is treated as the registry
//! host only when it looks like one: it contains a `.` (DNS name), a `:`
//! (host:port), or is exactly `localhost`. A bare `owner/name` is rejected
//! with a message asking for an explicit registry, so a tool that silently
//! reaches Docker Hub can never happen by accident.

use anyhow::{Result, bail};

/// A parsed registry reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    /// The registry host (e.g. `ghcr.io`, `localhost:5000`).
    pub host: String,
    /// The repository path under the host (e.g. `owner/name`). Always at
    /// least one segment; usually `owner/name`.
    pub repository: String,
    /// The tag (defaults to `latest` when omitted).
    pub tag: String,
}

const DEFAULT_TAG: &str = "latest";

impl Reference {
    /// Parse `[registry/]owner/name[:tag]`, requiring an explicit registry.
    pub fn parse(reference: &str) -> Result<Self> {
        if reference.is_empty() {
            bail!("empty registry reference");
        }

        // Split off the tag: the last ':' that is in the final path
        // segment (so `localhost:5000/x/y` keeps its port, but
        // `localhost:5000/x/y:1.2` splits the tag).
        let (path, tag) = match reference.rsplit_once('/') {
            Some((prefix, last)) => match last.split_once(':') {
                Some((name, tag)) => (format!("{prefix}/{name}"), tag.to_string()),
                None => (reference.to_string(), DEFAULT_TAG.to_string()),
            },
            None => {
                // No '/', so it cannot carry a registry + repository.
                bail!(
                    "reference `{reference}` has no registry — use an explicit host like \
                     `ghcr.io/owner/name[:tag]`"
                );
            }
        };

        let mut segments = path.splitn(2, '/');
        let host = segments.next().unwrap_or_default().to_string();
        let repository = match segments.next() {
            Some(rest) if !rest.is_empty() => rest.to_string(),
            _ => bail!("reference `{reference}` is missing a repository path"),
        };

        if !looks_like_registry_host(&host) {
            bail!(
                "reference `{reference}` has no explicit registry host (`{host}` does not look \
                 like one) — use e.g. `ghcr.io/{host}/{repository}` and never rely on a default \
                 registry"
            );
        }
        if !valid_host(&host) {
            bail!("invalid registry host");
        }
        if !valid_tag(&tag) {
            bail!("invalid registry tag");
        }
        if !repository_is_plain(&repository) {
            bail!(
                "reference `{reference}` has an invalid repository `{repository}`: each \
                 `/`-separated segment needs ASCII letters or digits with interior `.`, `_` or `-`"
            );
        }

        Ok(Reference {
            host,
            repository,
            tag,
        })
    }

    /// The repository with its host and without a tag
    /// (`host/owner/[group/]name`): who publishes what this reference names.
    pub fn source(&self) -> String {
        format!("{}/{}", self.host, self.repository)
    }

    /// The reference rendered back to canonical text.
    pub fn canonical(&self) -> String {
        format!("{}/{}:{}", self.host, self.repository, self.tag)
    }
}

/// Whether `segment` looks like a registry host: contains `.` or `:`, or is
/// exactly `localhost`.
fn looks_like_registry_host(segment: &str) -> bool {
    segment == "localhost" || segment.contains('.') || segment.contains(':')
}

fn valid_host(host: &str) -> bool {
    let name = match host.rsplit_once(':') {
        Some((name, port)) if !host.ends_with(']') => {
            if !port.bytes().all(|b| b.is_ascii_digit()) || !matches!(port.parse::<u16>(), Ok(1..))
            {
                return false;
            }
            name
        }
        _ => host,
    };
    if let Some(addr) = name.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return addr.parse::<std::net::Ipv6Addr>().is_ok();
    }
    name.len() <= 253
        && name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        // Refuse abbreviated or non-decimal IPv4 spellings rewritten by the URL parser.
        && reqwest::Url::parse(&format!("https://{name}"))
            .is_ok_and(|url| url.host_str().is_some_and(|s| s.eq_ignore_ascii_case(name)))
}

pub(crate) fn valid_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= 128
        && !tag.starts_with(['.', '-'])
        && tag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Whether `repository` reaches a registry as the path it is written as.
///
/// The repository goes into the request path as text
/// (`/v2/<repository>/manifests/<tag>`), and the URL parser removes `.` and
/// `..` segments, their percent-encoded spellings too, reads `\` as `/` and
/// ends the path at `?` or `#`. With any of those the repository that answers
/// is not the one the text names, and the text is what the trust list
/// (`host.trusted_template_repositories`) is matched against. So every
/// segment starts and ends with an ASCII letter or digit and allows
/// `.`, `_` and `-` inside.
pub(crate) fn repository_is_plain(repository: &str) -> bool {
    repository.split('/').all(|segment| {
        segment.starts_with(|c: char| c.is_ascii_alphanumeric())
            && segment.ends_with(|c: char| c.is_ascii_alphanumeric())
            && segment
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    })
}

/// Render `reference` with `version` as its tag (`host/repository:version`),
/// replacing any tag already present. vmlab publishes each template version as
/// a tag under a per-template repository (`host/owner/[group/]name:VERSION`),
/// so a single package holds every version of a template (PRD §6.4).
pub fn with_version_tag(reference: &str, version: &str) -> Result<String> {
    let r = Reference::parse(reference)?;
    if !valid_tag(version) {
        bail!("invalid registry version tag");
    }
    Ok(format!("{}/{}:{}", r.host, r.repository, version))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_host_is_a_name_or_address_with_an_optional_port() {
        for host in [
            "a@b.io",
            "a?b.io",
            "a#b.io",
            "a\\b.io",
            "a b.io",
            "%61.io",
            "a..io",
            "-a.io",
            "a-.io",
            "a.io:",
            "a.io:0",
            "a.io:+1",
            "a.io:65536",
            "a.io:x",
            "a.io:1:2",
            "127.1",
            "[bad:host]",
            "::1",
        ] {
            assert!(Reference::parse(&format!("{host}/a/b")).is_err(), "{host}");
        }
        for host in [
            "REG-1.example",
            "reg:5000",
            "127.0.0.1",
            "[::1]",
            "[::1]:5000",
        ] {
            assert_eq!(Reference::parse(&format!("{host}/a/b")).unwrap().host, host);
        }
    }

    #[test]
    fn repository_separators_are_interior() {
        for repo in ["_a/b", "a./b", "a/-b", "a/b_"] {
            assert!(
                Reference::parse(&format!("ghcr.io/{repo}")).is_err(),
                "{repo}"
            );
        }
    }

    #[test]
    fn tags_are_bounded_path_components() {
        for tag in ["", ".a", "-a", "a:b", "a?", "a#", "a%20", "a\\b", "a ", "é"] {
            assert!(
                Reference::parse(&format!("ghcr.io/a:{tag}")).is_err(),
                "{tag}"
            );
            assert!(with_version_tag("ghcr.io/a", tag).is_err());
        }
        let tag = format!("_A.{}", "-".repeat(125));
        assert!(Reference::parse(&format!("ghcr.io/a:{tag}")).is_ok());
        assert!(Reference::parse(&format!("ghcr.io/a:{tag}x")).is_err());
    }

    #[test]
    fn version_becomes_the_tag() {
        // the resolved version is set as the tag (any tag on the target ignored).
        assert_eq!(
            with_version_tag("ghcr.io/o/vmlab-templates/n", "1.2.3").unwrap(),
            "ghcr.io/o/vmlab-templates/n:1.2.3"
        );
        assert_eq!(
            with_version_tag("ghcr.io/o/n:ignored", "1.2.3").unwrap(),
            "ghcr.io/o/n:1.2.3"
        );
        // a host:port is not mistaken for a tag.
        assert_eq!(
            with_version_tag("localhost:5000/o/n", "1.2.3").unwrap(),
            "localhost:5000/o/n:1.2.3"
        );
    }

    #[test]
    fn parses_ghcr_with_tag() {
        let r = Reference::parse("ghcr.io/owner/name:1.2").unwrap();
        assert_eq!(r.host, "ghcr.io");
        assert_eq!(r.repository, "owner/name");
        assert_eq!(r.tag, "1.2");
        assert_eq!(r.canonical(), "ghcr.io/owner/name:1.2");
    }

    #[test]
    fn defaults_tag_to_latest() {
        let r = Reference::parse("ghcr.io/owner/name").unwrap();
        assert_eq!(r.tag, "latest");
    }

    #[test]
    fn localhost_with_port_and_tag() {
        let r = Reference::parse("localhost:5000/x/y:dev").unwrap();
        assert_eq!(r.host, "localhost:5000");
        assert_eq!(r.repository, "x/y");
        assert_eq!(r.tag, "dev");
    }

    #[test]
    fn localhost_with_port_no_tag() {
        let r = Reference::parse("localhost:5000/x/y").unwrap();
        assert_eq!(r.host, "localhost:5000");
        assert_eq!(r.repository, "x/y");
        assert_eq!(r.tag, "latest");
    }

    #[test]
    fn bare_localhost_ok() {
        let r = Reference::parse("localhost/x/y").unwrap();
        assert_eq!(r.host, "localhost");
        assert_eq!(r.repository, "x/y");
    }

    #[test]
    fn deep_repository_path() {
        let r = Reference::parse("harbor.example.com/team/project/image:v3").unwrap();
        assert_eq!(r.host, "harbor.example.com");
        assert_eq!(r.repository, "team/project/image");
        assert_eq!(r.tag, "v3");
    }

    /// The repository goes into the request path as written, and the URL
    /// parser removes dot segments from it, so a reference with one would
    /// name another repository than its text says (config review F2).
    #[test]
    fn a_repository_with_a_dot_segment_is_rejected() {
        for bad in [
            "ghcr.io/a/../b:1",
            "ghcr.io/a/./b:1",
            "ghcr.io/../b:1",
            "ghcr.io/a/..:1",
            "ghcr.io/a//b:1",
            "ghcr.io/a/b/:1",
            "ghcr.io/a/%2e%2e/b:1",
            "ghcr.io/a\\..\\b/c:1",
            "ghcr.io/a/b?x:1",
            "ghcr.io/a/b#x:1",
            "ghcr.io/a/b c:1",
        ] {
            let err = Reference::parse(bad).expect_err(bad);
            assert!(err.to_string().contains("repository"), "{bad}: {err}");
        }
        for good in [
            "ghcr.io/a/b:1",
            "ghcr.io/VMLabDev/vmlab-templates/windows-11:1",
            "ghcr.io/a/b.c_d-e/f..g:1",
        ] {
            Reference::parse(good).expect(good);
        }
    }

    #[test]
    fn bare_owner_name_rejected() {
        let err = Reference::parse("owner/name:1.2").unwrap_err();
        assert!(err.to_string().contains("explicit registry"), "{err}");
    }

    #[test]
    fn single_segment_rejected() {
        let err = Reference::parse("name").unwrap_err();
        assert!(err.to_string().contains("no registry"), "{err}");
    }

    #[test]
    fn empty_rejected() {
        assert!(Reference::parse("").is_err());
        assert!(Reference::parse("   ").is_err());
    }
}
