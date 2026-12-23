//! The KVM TSC frequency from `vmlab-hv --probe`, without booting a guest.

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use tokio::process::Command;
use vmlab_hv_proto::host::HostFacts;

pub(crate) async fn probe_host_hz(binary: &Path) -> Result<u64> {
    parse_host_hz(&probe_host(binary).await?)
}

pub(crate) async fn probe_host(binary: &Path) -> Result<Vec<u8>> {
    let output = tokio::time::timeout(
        Duration::from_secs(20),
        Command::new(binary)
            .arg("--probe")
            .kill_on_drop(true)
            .output(),
    )
    .await
    .context("vmlab-hv host probe timed out after 20s")?
    .with_context(|| format!("starting {} --probe", binary.display()))?;
    if !output.status.success() {
        bail!(
            "{} --probe failed ({}): {}",
            binary.display(),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(output.stdout)
}

/// Why the host behind `binary` cannot keep a pinned TSC steady, and what to
/// do about it; `None` for a host that offers a stable invariant TSC. A probe
/// that fails is a reason too: then nothing vouches for the TSC.
pub(crate) async fn pinned_problem(binary: &Path) -> Option<String> {
    let facts = probe_host(binary).await.and_then(|bytes| {
        serde_json::from_slice::<HostFacts>(&bytes).context("invalid vmlab-hv host facts")
    });
    match facts {
        Ok(facts) => unsteady(&facts),
        Err(error) => Some(unchecked(&format!("{error:#}"))),
    }
}

fn unsteady(facts: &HostFacts) -> Option<String> {
    if !facts.kvm {
        return Some(unchecked("KVM is unavailable"));
    }
    if facts.offers_invariant_tsc() {
        return None;
    }
    Some(if facts.invariant_tsc {
        "KVM does not report the TSC of this host as stable, so the guest can see clock errors. \
         See `dmesg` for the reason; the clock source in \
         /sys/devices/system/clocksource/clocksource0/current_clocksource must be tsc or \
         hyperv_clocksource_tsc_page. Linux trusts a TSC that it marked unstable again only \
         after a reboot of the host"
            .into()
    } else {
        "the CPU of this host has no invariant TSC, so the guest can see clock errors. Run the \
         VM on a host whose CPU has one"
            .into()
    })
}

fn unchecked(why: &str) -> String {
    format!(
        "the TSC of this host could not be checked ({why}), so the guest can see clock errors if \
         it is not stable. Run `vmlab-hv --probe` on the host: it must print \
         \"invariant_tsc\":true and \"stable_tsc\":true"
    )
}

fn parse_host_hz(bytes: &[u8]) -> Result<u64> {
    let facts: HostFacts = serde_json::from_slice(bytes).context("invalid vmlab-hv host facts")?;
    if !facts.kvm {
        bail!("vmlab-hv host probe: KVM is unavailable");
    }
    if !facts.offers_invariant_tsc() {
        bail!(
            "vmlab-hv host probe: tsc = \"host\" requires an invariant, stable host TSC \
             (invariant_tsc is {}, stable_tsc is {})",
            facts.invariant_tsc,
            facts.stable_tsc
        );
    }
    let khz = facts
        .tsc_khz
        .filter(|khz| *khz > 0)
        .context("vmlab-hv host probe: KVM reports no TSC frequency")?;
    Ok(u64::from(khz) * 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_probe_parsing_converts_khz_to_hz() {
        assert_eq!(
            parse_host_hz(
                br#"{"kvm":true,"tsc_khz":4291956,"invariant_tsc":true,"stable_tsc":true}"#
            )
            .unwrap(),
            4_291_956_000
        );
    }

    #[test]
    fn host_probe_parsing_refuses_unusable_facts() {
        let good = serde_json::json!({"kvm":true,"tsc_khz":4291956,"invariant_tsc":true,"stable_tsc":true});
        for (key, bad) in [
            ("kvm", serde_json::json!(false)),
            ("invariant_tsc", serde_json::json!(false)),
            ("stable_tsc", serde_json::json!(false)),
            ("tsc_khz", serde_json::json!(null)),
            ("tsc_khz", serde_json::json!(0)),
            ("tsc_khz", serde_json::json!(-1)),
            ("tsc_khz", serde_json::json!(u64::MAX)),
        ] {
            let mut value = good.clone();
            value[key] = bad;
            assert!(
                parse_host_hz(&serde_json::to_vec(&value).unwrap()).is_err(),
                "{value}"
            );
        }
        for bad in [b"not JSON".as_slice(), b"{}", b"{\"kvm\":true}"] {
            assert!(parse_host_hz(bad).is_err());
        }
    }

    #[test]
    fn the_pin_needs_the_cpuid_bit_and_a_stable_tsc() {
        for (invariant, stable) in [(true, true), (true, false), (false, true), (false, false)] {
            // A frequency alone does not make the TSC usable.
            let facts = serde_json::json!({
                "kvm": true, "tsc_khz": 4_291_956, "invariant_tsc": invariant, "stable_tsc": stable
            });
            let hz = parse_host_hz(&serde_json::to_vec(&facts).unwrap());
            assert_eq!(hz.is_ok(), invariant && stable, "{facts}: {hz:?}");
            if let Err(error) = hz {
                let expected = format!("invariant_tsc is {invariant}, stable_tsc is {stable}");
                assert!(error.to_string().contains(&expected), "{error}");
            }
        }
    }

    #[tokio::test]
    async fn host_probe_uses_the_selected_binary_and_probe_argument() {
        let binary = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tsc-probe");
        assert_eq!(probe_host_hz(&binary).await.unwrap(), 4_291_956_000);
    }

    #[tokio::test]
    async fn a_pinned_host_is_a_problem_unless_its_tsc_is_invariant_and_stable() {
        let facts = |kvm, invariant_tsc, stable_tsc| HostFacts {
            kvm,
            tsc_khz: Some(4_291_956),
            invariant_tsc,
            stable_tsc,
        };
        assert_eq!(unsteady(&facts(true, true, true)), None);
        for (facts, says) in [
            (facts(false, true, false), "KVM is unavailable"),
            (facts(true, true, false), "a reboot of the host"),
            (facts(true, false, true), "no invariant TSC"),
            (facts(true, false, false), "no invariant TSC"),
        ] {
            let problem = unsteady(&facts).unwrap();
            assert!(problem.contains(says), "{facts:?}: {problem}");
        }
        let failed = pinned_problem(Path::new("/no/vmlab-hv")).await.unwrap();
        assert!(failed.contains("could not be checked"), "{failed}");
        assert!(failed.contains("/no/vmlab-hv"), "{failed}");
    }

    #[tokio::test]
    async fn host_probe_reports_process_failures() {
        let error = probe_host_hz(Path::new("/bin/false")).await.unwrap_err();
        assert!(error.to_string().contains("--probe failed"), "{error:#}");
        assert!(probe_host_hz(Path::new("/no/vmlab-hv")).await.is_err());
    }
}
