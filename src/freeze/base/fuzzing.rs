//! The body of the fuzz target `worktree_base` (`fuzz/`, through
//! `vmlab::fuzzing`): one input read as a `base.json` and as a
//! `digests.json`, then through the checks K1 to K7. The tests of the main
//! crate run it over the seeds of `fuzz/corpus/worktree_base/`, so the merge
//! bar builds it.
//!
//! The oracle, beyond no panic and no hang:
//! - a manifest or a digests list that parses writes out and reads back the
//!   same;
//! - a manifest that parses is accepted against the facts it describes
//!   itself, and refused by K3 against a lab that declares nothing;
//! - an input that does not parse is refused by K1 alone.

use std::collections::BTreeMap;

use super::check::{
    Check, DeclaredDisk, DeclaredMachine, ImageFact, ImportFacts, LabFacts, StoreFacts,
    TemplateFact, check,
};
use super::{Backing, BaseManifest, Digests};

pub fn one(data: &[u8]) {
    match BaseManifest::parse(data) {
        Ok(manifest) => {
            let again: BaseManifest = serde_json::from_slice(&manifest.to_json())
                .expect("a parsed manifest reads back");
            again.validate().expect("and is valid again");
            assert_eq!(again, manifest, "a manifest round trip");

            let accepted = check(data, &facts_of(&manifest))
                .expect("a manifest is accepted against the facts it describes");
            assert_eq!(accepted.manifest, manifest);

            let refused = check(data, &ImportFacts::default())
                .expect_err("a lab that declares nothing refuses every archive");
            assert!(refused.refusals.iter().any(|r| r.check == Check::K3));
            assert!(refused.refusals.iter().all(|r| r.check != Check::K1));
            let _ = refused.to_string();
        }
        Err(e) => {
            let _ = e.to_string();
            let refused = check(data, &ImportFacts::default()).expect_err("an unread manifest");
            assert_eq!(refused.refusals.len(), 1);
            assert_eq!(refused.refusals[0].check, Check::K1);
        }
    }

    if let Ok(digests) = Digests::parse(data) {
        let again = Digests::parse(&digests.to_json()).expect("a parsed digests list reads back");
        assert_eq!(again, digests, "a digests round trip");
        for e in digests.entries() {
            assert_eq!(digests.get(&e.path), Some(e));
        }
    }
}

/// The facts of a lab and a store that match `manifest` exactly.
pub fn facts_of(manifest: &BaseManifest) -> ImportFacts {
    let mut store = StoreFacts::default();
    for m in &manifest.machines {
        match &m.backing {
            Backing::Template(t) => {
                store.templates.insert(
                    (t.reference.clone(), t.variant.clone()),
                    TemplateFact {
                        disks: t.disks.clone(),
                        local: false,
                    },
                );
            }
            Backing::Image(i) => {
                store.images.insert(i.digest.clone(), ImageFact::Cached);
            }
        }
    }
    ImportFacts {
        vmlab: manifest.vmlab.clone(),
        lab: LabFacts {
            free_bytes: u64::MAX,
            ..LabFacts::default()
        },
        declared: manifest
            .machines
            .iter()
            .map(|m| DeclaredMachine {
                name: m.name.clone(),
                kind: m.kind,
                source: m.source.clone(),
                disks: m
                    .disks
                    .iter()
                    .map(|d| DeclaredDisk {
                        name: d.name.clone(),
                        virtual_size: Some(d.virtual_size),
                    })
                    .collect(),
                refusals: Vec::new(),
            })
            .collect(),
        store: StoreFacts {
            templates: store.templates,
            images: store.images.into_iter().collect::<BTreeMap<_, _>>(),
        },
    }
}
