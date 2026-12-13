//! The content of the composed disk that needs no Apple file (AW11 in
//! part; card MC12d-w) against the reader and the checker: a made-up system
//! volume names its firmlinks, the composer reads them from it, and the
//! container of that system volume, the composed data volume and the empty
//! VM volume is accepted, with the agent and its launch description read
//! back byte for byte. Every name, list and byte is made up here (C2).

use super::super::check;
use super::super::container::Container;
use super::super::testing;
use super::super::volume::{
    self as rvolume, APFS_VOL_ROLE_DATA, APFS_VOL_ROLE_SYSTEM, APFS_VOL_ROLE_VM, S_IFDIR, S_IFMT,
    S_IFREG, Volume,
};
use super::content::{
    AGENT_PATH, FIRMLINKS_PATH, FIRST_BOOT, Firmlink, LAUNCH_DESCRIPTION, LAUNCH_PATH, data_files,
    data_path, data_volume, parse_firmlinks, read_firmlinks, vm_volume,
};
use super::files::{self, FileSpec, Naming};
use super::{ContainerSpec, Image, VolumeSpec, write};

const BS: u32 = 4096;
/// Two GiB: room for four volumes (page 32).
const BLOCKS: u64 = (2 << 30) / BS as u64;
const TIME: u64 = 1_700_000_000_000_000_000;
const GROUP: [u8; 16] = *b"group-of-system!";

/// A made-up firmlink list of the form FB1 names: not the list of any
/// release of macOS.
const FIRMLINKS: &[u8] = b"/Applications\tApplications\n\
/Library\tLibrary\n\
/System/Library/Made Up\tSystem/Library/Made Up\n\
/Users\tUsers\n\
/private\tprivate\n\
/usr/local\tusr/local\n\
\n";

/// Made-up bytes for the agent, longer than one extent of many blocks.
fn agent() -> Vec<u8> {
    (0..300 * 1024 + 7)
        .map(|i: u32| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect()
}

fn spec(volumes: Vec<VolumeSpec>) -> ContainerSpec {
    ContainerSpec {
        block_size: BS,
        block_count: BLOCKS,
        uuid: *b"made-up-by-tests",
        volumes,
        time: TIME,
    }
}

/// The made-up system volume: a few directories and the firmlink list.
fn system() -> VolumeSpec {
    VolumeSpec {
        group: Some(GROUP),
        case_insensitive: true,
        files: vec![
            FileSpec::dir("System"),
            FileSpec::dir("System/Library"),
            FileSpec::dir("usr"),
            FileSpec::dir("usr/share"),
            FileSpec::with_data(FIRMLINKS_PATH, FIRMLINKS),
        ],
        ..VolumeSpec::new("Macintosh HD", APFS_VOL_ROLE_SYSTEM, [1; 16])
    }
}

fn volumes(c: &Container<'_>) -> Vec<Volume> {
    rvolume::volumes(c)
        .unwrap()
        .into_iter()
        .map(Result::unwrap)
        .collect()
}

/// The made-up container of the user's image, which holds the system
/// volume alone, so in no group.
fn user_image() -> Image {
    write(&spec(vec![VolumeSpec {
        group: None,
        ..system()
    }]))
    .unwrap()
}

/// The firmlinks as the composer reads them from the written system volume.
fn firmlinks_of(img: &Image) -> Vec<Firmlink> {
    let c = Container::open(img).unwrap();
    let vols = volumes(&c);
    read_firmlinks(&c, &vols[0]).unwrap()
}

/// The composed container: the system volume, its data volume and the VM
/// volume.
fn composed() -> Image {
    let links = firmlinks_of(&user_image());
    write(&spec(vec![
        system(),
        data_volume("Macintosh HD - Data", [2; 16], GROUP, &links, &agent()).unwrap(),
        vm_volume("VM", [3; 16]),
    ]))
    .unwrap()
}

#[test]
fn the_firmlinks_are_read_from_the_system_volume() {
    let links = firmlinks_of(&user_image());
    let pairs: Vec<(&str, &str)> = links
        .iter()
        .map(|f| (f.system.as_str(), f.data.as_str()))
        .collect();
    assert_eq!(
        pairs,
        [
            ("/Applications", "Applications"),
            ("/Library", "Library"),
            ("/System/Library/Made Up", "System/Library/Made Up"),
            ("/Users", "Users"),
            ("/private", "private"),
            ("/usr/local", "usr/local"),
        ]
    );
}

#[test]
fn the_composed_container_is_accepted_and_reads_back() {
    let img = composed();
    let report = check::check(&img);
    assert!(report.accepted(), "{report}");
    assert!(
        !report.notes.iter().any(|n| n.contains("not judged")),
        "every block in use is reached: {report}"
    );

    let c = Container::open(&img).unwrap();
    let vols = volumes(&c);
    assert_eq!(vols.len(), 3);
    let (sys, data, vm) = (&vols[0], &vols[1], &vols[2]);
    assert_eq!(sys.sb.role, APFS_VOL_ROLE_SYSTEM);
    assert_eq!(data.sb.role, APFS_VOL_ROLE_DATA);
    assert_eq!(vm.sb.role, APFS_VOL_ROLE_VM);
    assert_eq!(data.sb.volume_group_id, GROUP);
    assert!(data.sb.case_insensitive());

    // The agent and its launch description, byte for byte.
    let at = data.lookup(&c, "Library/vmlab/vmlab-agent").unwrap();
    let inode = data.inode(&c, at).unwrap();
    assert_eq!(inode.mode, S_IFREG | 0o755);
    assert_eq!(data.read_file(&c, at).unwrap(), agent());
    let at = data
        .lookup(&c, "Library/LaunchDaemons/dev.vmlab.agent.plist")
        .unwrap();
    assert_eq!(data.inode(&c, at).unwrap().mode, S_IFREG | 0o644);
    assert_eq!(
        data.read_file(&c, at).unwrap(),
        LAUNCH_DESCRIPTION.as_bytes()
    );
    // Found the way the booted system names it, through the firmlink.
    assert_eq!(
        data.lookup(&c, "library/VMLAB/vmlab-agent").unwrap(),
        data.lookup(&c, "Library/vmlab/vmlab-agent").unwrap()
    );

    // Each firmlink target is a directory, with those above it.
    for path in [
        "Applications",
        "Library",
        "System",
        "System/Library",
        "System/Library/Made Up",
        "Users",
        "private",
        "usr",
        "usr/local",
    ] {
        let id = data.lookup(&c, path).unwrap();
        assert_eq!(data.inode(&c, id).unwrap().mode, S_IFDIR | 0o755, "{path}");
    }

    // The VM volume holds the root and the private directory only.
    let root = vm.inode(&c, vm.root_dir(&c)).unwrap();
    assert_eq!(root.mode & S_IFMT, S_IFDIR);
    assert_eq!(root.nchildren_or_nlink, 0);
}

#[test]
fn the_launch_description_is_the_intel_installers() {
    let script = include_str!("../../../../../../../src/template/bootstrap/macos-install.sh");
    let start = "cat > \"$data/Library/LaunchDaemons/dev.vmlab.agent.plist\" <<'EOF'\n";
    let body = &script[script.find(start).expect("the installer's agent plist") + start.len()..];
    let body = &body[..body.find("EOF\n").expect("the end of the plist")];
    assert_eq!(body, LAUNCH_DESCRIPTION);
    assert!(script.contains(&format!("\"$data{AGENT_PATH}\"")));
    assert!(LAUNCH_DESCRIPTION.contains(&format!("<string>{AGENT_PATH}</string>")));
    assert!(LAUNCH_PATH.ends_with("dev.vmlab.agent.plist"));
}

#[test]
fn a_firmlink_list_of_a_wrong_form_is_refused() {
    for (text, why) in [
        (&b"/Users Users\n"[..], "no tab"),
        (b"Users\tUsers\n", "not absolute"),
        (b"/Users\t/Users\n", "not relative"),
        (b"/Users\t../Users\n", "`..`"),
        (b"/\tUsers\n", "names the root"),
        (b"/Users\tUsers\n/Users/\tOther\n", "named twice"),
        (b"/Users\tUs\xffers\n", "not UTF-8"),
    ] {
        let e = parse_firmlinks(text).unwrap_err();
        assert!(e.contains(why), "{text:?}: {e}");
    }
    assert!(parse_firmlinks(b"").unwrap().is_empty());
}

#[test]
fn a_system_path_goes_under_the_longest_firmlink_that_covers_it() {
    let links = parse_firmlinks(b"/Library\tL\n/Library/vmlab\tV/x\n/Libraryx\tN\n").unwrap();
    assert_eq!(data_path(&links, AGENT_PATH).unwrap(), "V/x/vmlab-agent");
    assert_eq!(
        data_path(&links, LAUNCH_PATH).unwrap(),
        "L/LaunchDaemons/dev.vmlab.agent.plist"
    );
    let none = parse_firmlinks(b"/Users\tUsers\n/Libraryx\tN\n").unwrap();
    let e = data_files(&none, b"agent").unwrap_err();
    assert!(e.contains("no firmlink"), "{e}");
}

#[test]
fn a_firmlink_onto_the_agents_file_is_refused() {
    let links = parse_firmlinks(b"/Library\tLibrary\n/Elsewhere\tLibrary/vmlab/vmlab-agent\n")
        .unwrap();
    let e = data_files(&links, b"agent").unwrap_err();
    assert!(e.contains("where the agent's files go"), "{e}");
}

#[test]
fn two_firmlink_targets_the_data_volume_takes_as_one_are_refused() {
    let links = parse_firmlinks(b"/Library\tLibrary\n/Users\tUsers\n/users\tusers\n").unwrap();
    let v = data_volume("Data", [2; 16], GROUP, &links, b"agent").unwrap();
    let e = write(&spec(vec![
        VolumeSpec {
            group: Some(GROUP),
            ..VolumeSpec::new("System", APFS_VOL_ROLE_SYSTEM, [1; 16])
        },
        v,
    ]))
    .unwrap_err();
    assert!(e.contains("takes as the same"), "{e}");
}

#[test]
fn a_compressed_firmlink_list_is_refused() {
    let naming = Naming {
        case_insensitive: false,
        hashed: false,
    };
    let tree = [
        FileSpec::dir("usr"),
        FileSpec::dir("usr/share"),
        FileSpec::file(FIRMLINKS_PATH),
    ];
    let mut records = files::records(&tree, naming, TIME).unwrap();
    // The list is the third inode of the tree (16, 17, 18).
    records.push(testing::xattr(18, "com.apple.decmpfs", b"made-up"));
    let img = write(&spec(vec![VolumeSpec {
        normalization_insensitive: false,
        records: Some(records),
        ..VolumeSpec::new("System", APFS_VOL_ROLE_SYSTEM, [1; 16])
    }]))
    .unwrap();
    let c = Container::open(&img).unwrap();
    let e = read_firmlinks(&c, &volumes(&c)[0]).unwrap_err();
    assert!(e.contains("compressed"), "{e}");
}

#[test]
fn every_first_boot_choice_is_named_once() {
    for (i, line) in FIRST_BOOT.iter().enumerate() {
        assert!(line.starts_with(&format!("FB{} ", i + 1)), "{line}");
    }
}
