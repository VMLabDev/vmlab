use super::check::{Check, DeclaredDisk, DeclaredMachine, ImageFact, ImportFacts, Refused, check};
use super::*;
use crate::config::model::MacAddr;
use crate::labd::state::{SnapshotRecord, TimedOutRun};

const SHA_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SHA_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const SHA_C: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

/// A made-up lab of one VM on a template variant with an extra disk, and
/// one container.
fn manifest() -> BaseManifest {
    BaseManifest {
        format: FORMAT,
        vmlab: "0.49.0-alpha".into(),
        created: "2026-12-17T09:00:00Z".parse().unwrap(),
        lab: "example".into(),
        commit: Some("0123456789abcdef0123456789abcdef01234567".into()),
        snapshot: "base".into(),
        unpacked_bytes: 3 << 30,
        with_templates: false,
        machines: vec![
            BaseMachine {
                name: "dc".into(),
                kind: MachineKind::Vm,
                arch: "x86_64".into(),
                source: "x86_64/windows-server-2025@26100.1742.9#desktop".into(),
                disks: vec![
                    BaseDisk {
                        name: "disk0.qcow2".into(),
                        virtual_size: 64 << 30,
                    },
                    BaseDisk {
                        name: "disk-data.qcow2".into(),
                        virtual_size: 8 << 30,
                    },
                ],
                backing: Backing::Template(TemplateBacking {
                    reference: "x86_64/windows-server-2025@26100.1742.9".into(),
                    variant: Some("desktop".into()),
                    disks: vec![SHA_A.into(), SHA_B.into()],
                }),
            },
            BaseMachine {
                name: "web".into(),
                kind: MachineKind::Container,
                arch: "x86_64".into(),
                source: "docker.io/library/nginx:1".into(),
                disks: vec![BaseDisk {
                    name: "scratch.qcow2".into(),
                    virtual_size: 1 << 30,
                }],
                backing: Backing::Image(ImageBacking {
                    digest: format!("sha256:{SHA_C}"),
                }),
            },
        ],
        volumes: vec!["shared".into()],
    }
}

fn json(m: &BaseManifest) -> Vec<u8> {
    serde_json::to_vec(m).unwrap()
}

fn value() -> serde_json::Value {
    serde_json::to_value(manifest()).unwrap()
}

fn parse_value(v: &serde_json::Value) -> Result<BaseManifest, ParseError> {
    BaseManifest::parse(&serde_json::to_vec(v).unwrap())
}

fn invalid(v: &serde_json::Value) -> String {
    match parse_value(v) {
        Err(ParseError::Invalid { why, .. }) => why,
        other => panic!("expected an invalid manifest, got {other:?}"),
    }
}

#[test]
fn a_manifest_writes_and_reads_back() {
    let m = manifest();
    assert_eq!(BaseManifest::parse(&m.to_json()).unwrap(), m);
    let text = String::from_utf8(m.to_json()).unwrap();
    assert!(text.contains("\"kind\":\"vm\""), "{text}");
    assert!(text.contains("\"template\":{"), "{text}");
    assert!(text.contains("\"image\":{"), "{text}");
}

#[test]
fn a_field_a_later_vmlab_adds_without_a_new_format_is_read() {
    let mut v = value();
    v["later"] = serde_json::json!({"anything": 1});
    v["machines"][0]["later"] = serde_json::json!(true);
    assert_eq!(parse_value(&v).unwrap(), manifest());
}

#[test]
fn k1_refuses_another_format_and_names_who_wrote_it() {
    let mut v = value();
    v["format"] = 2.into();
    v["vmlab"] = "0.60.0".into();
    // Whatever else the new format changed is not read.
    v["machines"] = "a shape this vmlab does not know".into();
    let e = parse_value(&v).unwrap_err();
    assert_eq!(
        e,
        ParseError::UnknownFormat {
            format: 2,
            vmlab: Some("0.60.0".into())
        }
    );
    let text = e.to_string();
    assert!(text.contains("base format 2"), "{text}");
    assert!(text.contains("vmlab 0.60.0"), "{text}");
}

#[test]
fn k1_does_not_repeat_a_version_with_a_control_character() {
    let mut v = value();
    v["format"] = 0.into();
    v["vmlab"] = "1.0\u{1b}[2J".into();
    assert_eq!(
        parse_value(&v).unwrap_err(),
        ParseError::UnknownFormat {
            format: 0,
            vmlab: None
        }
    );
}

#[test]
fn a_manifest_that_is_not_one_is_an_error() {
    for bytes in [
        &b""[..],
        b"[]",
        b"null",
        b"{}",
        b"{\"format\":1}",
        b"{\"format\":\"1\"}",
        b"{\"format\":-1}",
        b"{\"format\":1.5}",
        &[0xff, 0xfe][..],
    ] {
        assert!(BaseManifest::parse(bytes).is_err(), "{bytes:?}");
    }
    let long = vec![b' '; MAX_MANIFEST_BYTES + 1];
    assert!(matches!(
        BaseManifest::parse(&long),
        Err(ParseError::TooLarge { .. })
    ));
}

#[test]
fn every_name_that_becomes_a_path_is_checked() {
    let cases: Vec<(&str, serde_json::Value)> = vec![
        ("/machines/0/name", "../dc".into()),
        ("/machines/0/name", "dc/x".into()),
        ("/machines/0/name", "volumes".into()),
        ("/machines/0/name", "".into()),
        ("/machines/0/disks/0/name", "../disk0.qcow2".into()),
        ("/machines/0/disks/1/name", "disk-../x.qcow2".into()),
        ("/machines/0/disks/1/name", "disk-...qcow2".into()),
        ("/machines/0/disks/1/name", "disk0.qcow2".into()),
        ("/machines/0/disks/1/name", "tpm-state".into()),
        ("/machines/1/disks/0/name", "disk0.qcow2".into()),
        ("/volumes/0", "..".into()),
        ("/volumes/0", "a/b".into()),
        ("/volumes/0", "a\\b".into()),
    ];
    for (pointer, bad) in cases {
        let mut v = value();
        *v.pointer_mut(pointer).unwrap() = bad.clone();
        let why = invalid(&v);
        assert!(!why.is_empty(), "{pointer} = {bad}");
    }
}

#[test]
fn a_string_that_reaches_a_message_holds_no_control_character() {
    for pointer in [
        "/lab",
        "/commit",
        "/snapshot",
        "/vmlab",
        "/machines/0/source",
        "/machines/0/arch",
        "/machines/0/backing/template/reference",
        "/machines/0/backing/template/variant",
    ] {
        let mut v = value();
        *v.pointer_mut(pointer).unwrap() = "a\u{1b}]0;b\u{7}".into();
        invalid(&v);
    }
}

#[test]
fn the_shape_of_each_machine_is_checked() {
    let mut twice = value();
    twice["machines"][1]["name"] = "dc".into();
    assert!(invalid(&twice).contains("twice"));

    let mut kind = value();
    kind["machines"][1]["kind"] = "vm".into();
    invalid(&kind);

    let mut chain = value();
    chain["machines"][0]["backing"]["template"]["variant"] = serde_json::Value::Null;
    assert!(invalid(&chain).contains("2 disks, not 1"));

    let mut upper = value();
    upper["machines"][0]["backing"]["template"]["disks"][0] = SHA_A.to_uppercase().into();
    invalid(&upper);

    let mut digest = value();
    digest["machines"][1]["backing"]["image"]["digest"] = SHA_C.into();
    invalid(&digest);

    let mut reference = value();
    reference["machines"][0]["backing"]["template"]["reference"] = "windows".into();
    invalid(&reference);

    let mut size = value();
    size["machines"][0]["disks"][1]["virtual_size"] = 0.into();
    invalid(&size);

    let mut none = value();
    none["machines"] = serde_json::json!([]);
    invalid(&none);

    let mut date = value();
    date["created"] = "1969-12-31T23:59:59Z".into();
    invalid(&date);

    let mut volume = value();
    volume["volumes"] = serde_json::json!(["shared", "shared"]);
    invalid(&volume);
}

#[test]
fn digests_write_and_read_back() {
    let mut d = Digests::default();
    for (path, size) in [
        ("base.json", 900),
        ("dc/disk0.qcow2", 1 << 30),
        ("dc/tpm-state/tpm2-00.permall", 9000),
        ("volumes/shared/a b.txt", 3),
    ] {
        d.insert(DigestEntry {
            path: path.into(),
            sha256: SHA_A.into(),
            size,
        });
    }
    let again = Digests::parse(&d.to_json()).unwrap();
    assert_eq!(again, d);
    assert_eq!(again.get("dc/disk0.qcow2").unwrap().size, 1 << 30);
    assert!(again.get("dc/disk1.qcow2").is_none());
    assert_eq!(again.entries().count(), 4);
}

#[test]
fn a_digest_entry_names_a_safe_relative_path_once() {
    let entry = |path: &str, sha: &str| serde_json::json!({"entries": [{"path": path, "sha256": sha, "size": 1}]});
    for (path, sha) in [
        ("/etc/passwd", SHA_A),
        ("../x", SHA_A),
        ("dc/../../x", SHA_A),
        ("dc//disk0.qcow2", SHA_A),
        ("dc/./disk0.qcow2", SHA_A),
        ("", SHA_A),
        ("dc/disk0.qcow2", "abc"),
        ("digests.json", SHA_A),
        ("dc/\u{0}x", SHA_A),
    ] {
        let bytes = serde_json::to_vec(&entry(path, sha)).unwrap();
        assert!(
            matches!(Digests::parse(&bytes), Err(ParseError::Invalid { .. })),
            "{path:?}"
        );
    }
    let twice = serde_json::json!({"entries": [
        {"path": "a", "sha256": SHA_A, "size": 1},
        {"path": "a", "sha256": SHA_B, "size": 2},
    ]});
    assert!(Digests::parse(&serde_json::to_vec(&twice).unwrap()).is_err());
    let deep = vec!["d"; 65].join("/");
    assert!(Digests::parse(&serde_json::to_vec(&entry(&deep, SHA_A)).unwrap()).is_err());
}

fn snapshot(online: bool) -> SnapshotRecord {
    SnapshotRecord {
        online,
        taken_at: "2026-12-17T08:00:00Z".parse().unwrap(),
        image_digest: None,
        freeze_point: None,
        frozen_in: None,
        hypervisor: Default::default(),
        machine_digest: None,
    }
}

fn frozen_record() -> MachineState {
    let mut r = MachineState {
        macs: vec![MacAddr([0x52, 0x54, 0, 1, 2, 3])],
        repaired_agent: Some("agent 1.2".into()),
        ..MachineState::default()
    };
    let mut point = snapshot(false);
    point.freeze_point = Some(3);
    r.snapshots.insert("base".into(), point);
    let mut early = snapshot(false);
    early.frozen_in = Some(1);
    r.snapshots.insert("early".into(), early);
    let mut online = snapshot(true);
    online.machine_digest = Some("ab".into());
    r.snapshots.insert("live".into(), online);
    r.pending_snapshots.insert("half".into());
    r.timed_out_run = Some(TimedOutRun {
        tree: "t".into(),
        playbook: "p".into(),
        play: "q".into(),
        at: "2026-12-17T08:00:00Z".parse().unwrap(),
    });
    r
}

#[test]
fn the_reduced_record_keeps_the_identity_and_the_freeze_point_only() {
    let frozen = frozen_record();
    let r = reduced_record(&frozen, "base").unwrap();
    assert_eq!(r.macs, frozen.macs);
    assert_eq!(r.repaired_agent, frozen.repaired_agent);
    assert_eq!(r.snapshots.keys().collect::<Vec<_>>(), ["base"]);
    assert_eq!(r.snapshots["base"].freeze_point, Some(IMPORTED_GENERATION));
    assert_eq!(r.snapshots["base"].frozen_in, None);
    assert!(r.pending_snapshots.is_empty());
    assert!(r.timed_out_run.is_none());
    assert!(is_reduced(&r, "base"));
    assert!(!is_reduced(&frozen, "base"));
    assert!(!is_reduced(&r, "other"));
}

#[test]
fn the_reduced_record_refuses_a_missing_or_online_freeze_point() {
    let frozen = frozen_record();
    assert!(
        reduced_record(&frozen, "gone")
            .unwrap_err()
            .contains("\"gone\"")
    );
    assert!(
        reduced_record(&frozen, "live")
            .unwrap_err()
            .contains("online")
    );
}

#[test]
fn a_record_from_an_archive_with_more_is_not_reduced() {
    let mut r = reduced_record(&frozen_record(), "base").unwrap();
    r.snapshots.insert("extra".into(), snapshot(false));
    assert!(!is_reduced(&r, "base"));
    let mut r = reduced_record(&frozen_record(), "base").unwrap();
    r.snapshots.get_mut("base").unwrap().online = true;
    assert!(!is_reduced(&r, "base"));
}

fn facts() -> ImportFacts {
    let mut f = fuzzing::facts_of(&manifest());
    f.lab.free_bytes = 100 << 30;
    f
}

fn refused(m: &BaseManifest, f: &ImportFacts) -> Refused {
    check(&json(m), f).unwrap_err()
}

fn codes(r: &Refused) -> Vec<Check> {
    r.refusals.iter().map(|r| r.check).collect()
}

#[test]
fn a_lab_that_matches_accepts() {
    let a = check(&json(&manifest()), &facts()).unwrap();
    assert_eq!(a.manifest, manifest());
    assert!(a.notes.is_empty());
}

#[test]
fn another_version_of_the_same_format_is_one_line_and_no_refusal() {
    let mut f = facts();
    f.vmlab = "0.50.0".into();
    let a = check(&json(&manifest()), &f).unwrap();
    assert_eq!(a.notes.len(), 1);
    assert!(a.notes[0].contains("0.49.0-alpha") && a.notes[0].contains("0.50.0"));
}

#[test]
fn k1_is_the_one_refusal_of_an_unread_manifest() {
    let r = check(b"{\"format\":7,\"vmlab\":\"9.9\"}", &facts()).unwrap_err();
    assert_eq!(codes(&r), [Check::K1]);
    assert!(r.to_string().contains("vmlab 9.9"), "{r}");
}

#[test]
fn k2_names_what_stands_in_the_way() {
    let mut f = facts();
    f.lab.linked_worktree = true;
    f.lab.running = vec!["dc".into()];
    f.lab.frozen = true;
    f.lab.with_disks = vec!["dc".into(), "web".into()];
    let r = refused(&manifest(), &f);
    assert_eq!(codes(&r), [Check::K2; 4]);
    let text = r.to_string();
    for want in [
        "linked git worktree",
        "vmlab down",
        "vmlab worktree thaw",
        "vmlab destroy",
        "dc, web",
    ] {
        assert!(text.contains(want), "{want}: {text}");
    }
    assert!(r.commit_note.is_none());
}

#[test]
fn k2_refuses_a_volume_the_lab_and_the_archive_both_hold() {
    let mut f = facts();
    f.lab.with_volumes = vec!["shared".into(), "other".into()];
    let r = refused(&manifest(), &f);
    assert_eq!(codes(&r), [Check::K2]);
    let text = r.to_string();
    assert!(
        text.contains("(shared)") && text.contains("vmlab destroy"),
        "{text}"
    );
    assert!(!text.contains("other"), "{text}");
}

#[test]
fn k3_lists_every_machine_that_differs_and_names_the_commit() {
    let mut f = facts();
    f.declared.retain(|d| d.name != "web");
    f.declared[0].source = "x86_64/windows-server-2025@26100.1742.9".into();
    let r = refused(&manifest(), &f);
    assert_eq!(codes(&r), [Check::K3, Check::K3]);
    let text = r.to_string();
    assert!(
        text.contains("\"x86_64/windows-server-2025@26100.1742.9#desktop\""),
        "{text}"
    );
    assert!(text.contains("declares no machine"), "{text}");
    assert!(
        r.commit_note
            .as_deref()
            .unwrap()
            .contains("0123456789abcdef0123456789abcdef01234567")
    );
}

#[test]
fn k3_refuses_another_kind() {
    let mut f = facts();
    f.declared[1].kind = MachineKind::Vm;
    let r = refused(&manifest(), &f);
    assert_eq!(codes(&r), [Check::K3]);
    assert!(r.to_string().contains("declares a vm"));
}

#[test]
fn a_machine_only_the_lab_file_declares_is_no_mismatch() {
    let mut f = facts();
    f.declared.push(DeclaredMachine {
        name: "new".into(),
        kind: MachineKind::Vm,
        source: "x86_64/alpine@3".into(),
        disks: vec![],
        refusals: vec!["refused, and not in the archive".into()],
    });
    assert!(check(&json(&manifest()), &f).is_ok());
}

#[test]
fn k4_refuses_an_undeclared_disk_and_another_size() {
    let mut f = facts();
    f.declared[0].disks = vec![DeclaredDisk {
        name: "disk0.qcow2".into(),
        virtual_size: Some(32 << 30),
    }];
    let r = refused(&manifest(), &f);
    assert_eq!(codes(&r), [Check::K4, Check::K4]);
    let text = r.to_string();
    assert!(text.contains("disk-data.qcow2"), "{text}");
    assert!(
        text.contains("64.0 GiB") && text.contains("32.0 GiB"),
        "{text}"
    );
    assert!(r.commit_note.is_some());
}

#[test]
fn k4_takes_a_size_the_lab_file_does_not_fix() {
    let mut f = facts();
    f.declared[0].disks[0].virtual_size = None;
    assert!(check(&json(&manifest()), &f).is_ok());
}

#[test]
fn k5_names_a_missing_template_and_how_to_get_it() {
    let mut f = facts();
    f.store.templates.clear();
    let r = refused(&manifest(), &f);
    assert_eq!(codes(&r), [Check::K5]);
    let text = r.to_string();
    assert!(
        text.contains("x86_64/windows-server-2025@26100.1742.9#desktop"),
        "{text}"
    );
    assert!(text.contains("vmlab template pull") && text.contains("vmlab template import"));
}

#[test]
fn k5_names_a_template_built_here_with_other_bytes_as_such() {
    let mut f = facts();
    let fact = f.store.templates.values_mut().next().unwrap();
    fact.disks[0] = SHA_C.into();
    fact.local = true;
    let r = refused(&manifest(), &f);
    assert_eq!(codes(&r), [Check::K5]);
    assert!(
        r.to_string()
            .contains("built or imported on this machine with other bytes")
    );

    let fact = f.store.templates.values_mut().next().unwrap();
    fact.local = false;
    let r = refused(&manifest(), &f);
    assert!(r.to_string().contains("other bytes"));
    assert!(!r.to_string().contains("on this machine"));
}

#[test]
fn k5_compares_digests_without_case_or_prefix() {
    let mut f = facts();
    let fact = f.store.templates.values_mut().next().unwrap();
    fact.disks = vec![format!("sha256:{}", SHA_A.to_uppercase()), SHA_B.into()];
    assert!(check(&json(&manifest()), &f).is_ok());
    fact_variant_missing(&mut f);
    assert_eq!(codes(&refused(&manifest(), &f)), [Check::K5]);
}

/// A store that holds the base and not the variant's overlay.
fn fact_variant_missing(f: &mut ImportFacts) {
    let fact = f.store.templates.values_mut().next().unwrap();
    fact.disks.truncate(1);
}

#[test]
fn k5_takes_a_pullable_image_and_refuses_one_that_is_not() {
    let digest = format!("sha256:{SHA_C}");
    let mut f = facts();
    f.store.images.insert(digest.clone(), ImageFact::Pullable);
    assert!(check(&json(&manifest()), &f).is_ok());
    f.store.images.insert(
        digest.clone(),
        ImageFact::Unavailable("the registry is offline".into()),
    );
    let r = refused(&manifest(), &f);
    assert_eq!(codes(&r), [Check::K5]);
    assert!(r.to_string().contains("the registry is offline"));
    f.store.images.clear();
    assert_eq!(codes(&refused(&manifest(), &f)), [Check::K5]);
}

#[test]
fn k6_repeats_what_vmlab_refuses_on_up() {
    let mut f = facts();
    f.declared[0].refusals = vec!["vm \"dc\": accel = \"tcg\" is not delivered".into()];
    let r = refused(&manifest(), &f);
    assert_eq!(codes(&r), [Check::K6]);
    assert!(r.to_string().contains("accel = \"tcg\""));
}

#[test]
fn k7_names_the_space_needed() {
    let mut f = facts();
    f.lab.free_bytes = 1 << 30;
    let r = refused(&manifest(), &f);
    assert_eq!(codes(&r), [Check::K7]);
    let text = r.to_string();
    assert!(text.contains("3.0 GiB"), "{text}");
    assert!(
        text.contains("free at least 2147483648 bytes (2.0 GiB) more"),
        "{text}"
    );
}

#[test]
fn every_difference_is_listed_in_the_order_of_the_checks() {
    let mut f = facts();
    f.lab.free_bytes = 0;
    f.store.templates.clear();
    f.declared[1].refusals = vec!["no".into()];
    f.declared[0].kind = MachineKind::Container;
    f.lab.running = vec!["web".into()];
    let r = refused(&manifest(), &f);
    assert_eq!(
        codes(&r),
        [Check::K2, Check::K3, Check::K5, Check::K6, Check::K7]
    );
}

#[test]
fn the_fuzz_body_holds_on_its_seeds() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fuzz/corpus/worktree_base");
    let mut seeds = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let bytes = std::fs::read(entry.unwrap().path()).unwrap();
        fuzzing::one(&bytes);
        seeds += 1;
    }
    assert!(seeds >= 3, "{}", dir.display());
    fuzzing::one(&json(&manifest()));
    let mut digests = Digests::default();
    digests.insert(DigestEntry {
        path: "dc/disk0.qcow2".into(),
        sha256: SHA_A.into(),
        size: 1,
    });
    fuzzing::one(&digests.to_json());
    for bytes in [&b""[..], b"{", b"{\"format\":1}", b"{\"entries\":[]}"] {
        fuzzing::one(bytes);
    }
}

#[test]
fn the_seeds_hold_a_valid_manifest_and_digests_list() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fuzz/corpus/worktree_base");
    let manifest = std::fs::read(dir.join("manifest")).unwrap();
    assert!(BaseManifest::parse(&manifest).is_ok());
    let digests = std::fs::read(dir.join("digests")).unwrap();
    assert!(Digests::parse(&digests).is_ok());
    let other = std::fs::read(dir.join("other-format")).unwrap();
    assert!(matches!(
        BaseManifest::parse(&other),
        Err(ParseError::UnknownFormat { .. })
    ));
}
