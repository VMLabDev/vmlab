//! The content of the composed disk that needs no Apple file (AW11 in
//! part; card MC12d-w) against the reader and the checker: a made-up system
//! volume names its firmlinks, the composer reads them from it, and the
//! container of that system volume, the composed data volume and the empty
//! VM volume is accepted, with the agent and its launch description read
//! back byte for byte. The Preboot volume holds made-up boot objects of the
//! restore image's names and of their sizes' classes, read back byte for
//! byte. Every list and byte is made up here (C2).

use super::super::check;
use super::super::container::Container;
use super::super::testing;
use super::super::volume::{
    self as rvolume, APFS_VOL_ROLE_DATA, APFS_VOL_ROLE_PREBOOT, APFS_VOL_ROLE_SYSTEM,
    APFS_VOL_ROLE_VM, S_IFDIR, S_IFMT, S_IFREG, Volume,
};
use super::content::{
    AGENT_PATH, BootObject, DECMPFS_MAGIC, FIRMLINKS_PATH, FIRST_BOOT, Firmlink,
    LAUNCH_DESCRIPTION, LAUNCH_PATH, LOG_DIR, MAX_FIRMLINKS, data_files, data_path, data_volume,
    decompressed, group_dir, parse_firmlinks, preboot_files, preboot_volume, read_firmlinks,
    restore_objects, vm_volume,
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
        crypto_sw: false,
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

/// The first `<string>` after the key `key` of the launch description.
fn described(key: &str) -> &'static str {
    let at = LAUNCH_DESCRIPTION
        .find(&format!("<key>{key}</key>"))
        .unwrap_or_else(|| panic!("the launch description has no {key}"));
    let rest = &LAUNCH_DESCRIPTION[at..];
    let from = rest.find("<string>").unwrap() + "<string>".len();
    &rest[from..from + rest[from..].find("</string>").unwrap()]
}

/// What launchd asks of a daemon it loads at boot, from its open
/// documentation (launchd.plist(5), launchctl(1), and Apple's "Creating
/// Launch Daemons and Agents"), on the composed data volume (card MC14a):
/// the description lies in `/Library/LaunchDaemons` under its label's
/// name, is owned by root and is writable by nobody else, as is every
/// directory above it; the program is an absolute path to a file root
/// owns and can execute; and the directory of the log file is there,
/// since launchd makes the file and no directory.
#[test]
fn the_composed_data_volume_holds_what_launchd_asks_of_a_daemon() {
    let img = composed();
    let c = Container::open(&img).unwrap();
    let vols = volumes(&c);
    let data = &vols[1];
    let label = described("Label");
    assert_eq!(
        LAUNCH_PATH,
        format!("/Library/LaunchDaemons/{label}.plist"),
        "the file is named by its label"
    );
    let program = described("ProgramArguments");
    assert_eq!(program, AGENT_PATH, "the program is the agent");
    assert!(program.starts_with('/'), "an absolute path");

    // Root owns the description, the program and every directory above
    // them, and neither group nor others can write one.
    let stat = |path: &str| {
        let id = data
            .lookup(&c, path.trim_start_matches('/'))
            .unwrap_or_else(|e| panic!("{path}: {e}"));
        data.inode(&c, id).unwrap()
    };
    let root = data.inode(&c, data.root_dir(&c)).unwrap();
    assert_eq!((root.owner, root.group, root.mode & 0o022), (0, 0, 0));
    for path in [LAUNCH_PATH, AGENT_PATH, LOG_DIR] {
        let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
        for n in 1..=parts.len() {
            let at = parts[..n].join("/");
            let inode = stat(&at);
            assert_eq!((inode.owner, inode.group), (0, 0), "{at}: root:wheel");
            assert_eq!(inode.mode & 0o022, 0, "{at}: writable by root alone");
            if n < parts.len() {
                assert_eq!(inode.mode, S_IFDIR | 0o755, "{at}");
            }
        }
    }
    assert_eq!(stat(LAUNCH_PATH).mode, S_IFREG | 0o644);
    assert_eq!(stat(AGENT_PATH).mode, S_IFREG | 0o755);

    // The log file: `/var` is the system volume's link to `private/var`.
    let log = described("StandardErrorPath");
    let (dir, file) = log.rsplit_once('/').unwrap();
    assert_eq!(dir.replacen("/var", "/private/var", 1), LOG_DIR);
    assert_eq!(stat(LOG_DIR).mode, S_IFDIR | 0o755);
    assert!(
        data.lookup(&c, &format!("{}/{file}", LOG_DIR.trim_start_matches('/')))
            .is_err(),
        "launchd makes the log file"
    );
}

/// A firmlink list that covers the agent's files but not the directory of
/// its log is refused by that directory's name.
#[test]
fn a_firmlink_list_without_the_log_directory_is_refused() {
    let links = parse_firmlinks(b"/Library\tLibrary\n/Users\tUsers\n").unwrap();
    let e = data_files(&links, b"agent").unwrap_err();
    assert!(e.contains("no firmlink") && e.contains(LOG_DIR), "{e}");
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
    let links = parse_firmlinks(
        b"/Library\tLibrary\n/private\tprivate\n/Elsewhere\tLibrary/vmlab/vmlab-agent\n",
    )
    .unwrap();
    let e = data_files(&links, b"agent").unwrap_err();
    assert!(e.contains("where the agent's files go"), "{e}");
}

#[test]
fn two_firmlink_targets_the_data_volume_takes_as_one_are_refused() {
    let links =
        parse_firmlinks(b"/Library\tLibrary\n/private\tprivate\n/Users\tUsers\n/users\tusers\n")
            .unwrap();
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

/// A firmlink list in `com.apple.decmpfs` of `kind` with `data` after the
/// header, read back through the system volume.
fn compressed_list(
    kind: u32,
    size: u64,
    data: &[u8],
    fork: Option<&[u8]>,
) -> Result<Vec<Firmlink>, String> {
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
    let mut attr = DECMPFS_MAGIC.to_le_bytes().to_vec();
    attr.extend(kind.to_le_bytes());
    attr.extend(size.to_le_bytes());
    attr.extend_from_slice(data);
    // The list is the third inode of the tree (16, 17, 18).
    records.push(testing::xattr(18, "com.apple.decmpfs", &attr));
    if let Some(fork) = fork {
        records.push(testing::xattr(18, "com.apple.ResourceFork", fork));
    }
    let img = write(&spec(vec![VolumeSpec {
        normalization_insensitive: false,
        records: Some(records),
        ..VolumeSpec::new("System", APFS_VOL_ROLE_SYSTEM, [1; 16])
    }]))
    .unwrap();
    let c = Container::open(&img).unwrap();
    read_firmlinks(&c, &volumes(&c)[0])
}

/// FB14: a compressed firmlink list is read in each kind the attribute
/// holds, stored or compressed, and a kind in the resource fork, an
/// unknown one, a broken header and a wrong size are refused by name.
#[test]
fn a_compressed_firmlink_list_is_read() {
    const LIST: &[u8] = b"/Library\tLibrary\n/Users\tUsers\n";
    let want = parse_firmlinks(LIST).unwrap();
    let n = LIST.len() as u64;
    let zlib = {
        use std::io::Write;
        let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        e.write_all(LIST).unwrap();
        e.finish().unwrap()
    };
    // An LZVN payload: the fixture's one block without its header.
    let lzvn = include_bytes!("../../lzfse/fixtures/lzvn.lzfse");
    let raw = u32::from_le_bytes(lzvn[4..8].try_into().unwrap()) as usize;
    let payload = u32::from_le_bytes(lzvn[8..12].try_into().unwrap()) as usize;
    let lzvn_payload = &lzvn[12..12 + payload];
    let lzvn_out = super::super::super::lzfse::decode(lzvn, 1 << 22).unwrap();
    assert_eq!(lzvn_out.len(), raw);
    // A bare LZVN stream may end at its end opcode, or bytes may follow it.
    let bare = |payload: &[u8]| {
        decompressed(
            &[
                &DECMPFS_MAGIC.to_le_bytes()[..],
                &7u32.to_le_bytes(),
                &(raw as u64).to_le_bytes(),
                payload,
            ]
            .concat(),
            None,
            1 << 22,
        )
    };
    assert_eq!(bare(&lzvn_payload[..payload - 7]).unwrap(), lzvn_out);
    assert_eq!(bare(&[lzvn_payload, &[9; 44]].concat()).unwrap(), lzvn_out);
    assert!(bare(&lzvn_payload[..payload - 8]).is_err());
    assert_eq!(
        decompressed(
            &[
                &DECMPFS_MAGIC.to_le_bytes()[..],
                &7u32.to_le_bytes(),
                &(raw as u64).to_le_bytes(),
                lzvn_payload
            ]
            .concat(),
            None,
            1 << 22
        )
        .unwrap(),
        lzvn_out
    );

    let stored = |marker: u8| [&[marker][..], LIST].concat();
    for (kind, data) in [
        (1, LIST.to_vec()),
        (3, zlib),
        (3, stored(0xff)),
        (7, stored(0x06)),
        (11, super::super::super::testing::lzfse_raw(LIST)),
        (11, stored(0xff)),
    ] {
        assert_eq!(
            compressed_list(kind, n, &data, None).unwrap(),
            want,
            "kind {kind}"
        );
    }
    // In the resource fork: a table of offsets, then the chunks.
    let fork = |pieces: &[Vec<u8>]| {
        let mut at = 4 * (pieces.len() as u32 + 1);
        let mut out = at.to_le_bytes().to_vec();
        for p in pieces {
            at += p.len() as u32;
            out.extend(at.to_le_bytes());
        }
        for p in pieces {
            out.extend_from_slice(p);
        }
        out
    };
    for (kind, piece) in [
        (8, stored(0x06)),
        (12, stored(0xff)),
        (12, super::super::super::testing::lzfse_raw(LIST)),
    ] {
        let f = fork(&[piece]);
        assert_eq!(
            compressed_list(kind, n, &[], Some(&f)).unwrap(),
            want,
            "kind {kind}"
        );
    }
    // Two chunks: 64 KiB and the rest.
    let big: Vec<u8> = (0..70_000u32).map(|i| (i % 251) as u8).collect();
    let f = fork(&[
        [&[0x06][..], &big[..64 << 10]].concat(),
        [&[0x06][..], &big[64 << 10..]].concat(),
    ]);
    let attr = [
        &DECMPFS_MAGIC.to_le_bytes()[..],
        &8u32.to_le_bytes(),
        &(big.len() as u64).to_le_bytes(),
    ]
    .concat();
    assert_eq!(decompressed(&attr, Some(&f), 1 << 20).unwrap(), big);
    let mut short = f.clone();
    short.truncate(f.len() - 10);
    let e = decompressed(&attr, Some(&short), 1 << 20).unwrap_err();
    assert!(e.contains("chunk 1"), "{e}");
    let mut bad = f.clone();
    bad[0] = 4;
    let e = decompressed(&attr, Some(&bad), 1 << 20).unwrap_err();
    assert!(e.contains("chunk table"), "{e}");
    let e = decompressed(&attr, None, 1 << 20).unwrap_err();
    assert!(e.contains("no resource fork"), "{e}");
    for (kind, size, data, why) in [
        (4, n, LIST.to_vec(), "kind 4"),
        (2, n, LIST.to_vec(), "unknown decmpfs kind 2"),
        (1, n + 1, LIST.to_vec(), "decodes to"),
        (1, MAX_FIRMLINKS + 1, LIST.to_vec(), "more than"),
    ] {
        let e = compressed_list(kind, size, &data, None).unwrap_err();
        assert!(e.contains(why) && e.contains("FB14"), "{why}: {e}");
    }
    assert!(
        decompressed(b"made-up", None, 100)
            .unwrap_err()
            .contains("7 bytes")
    );
    assert!(
        decompressed(&[0; 20], None, 100)
            .unwrap_err()
            .contains("magic")
    );
}

/// N2 of #2223: each chunk of the resource fork is checked by itself, so
/// chunks whose lengths add up to the right total are still refused: one
/// that ends past the fork or not after its start, one longer than a
/// stored chunk takes, and a stored one of other than its 64 KiB.
#[test]
fn a_bad_chunk_of_the_resource_fork_is_refused_by_name() {
    let big: Vec<u8> = (0..70_000u32).map(|i| (i % 251) as u8).collect();
    let attr = [
        &DECMPFS_MAGIC.to_le_bytes()[..],
        &8u32.to_le_bytes(),
        &(big.len() as u64).to_le_bytes(),
    ]
    .concat();
    // A table of three offsets, from 12, and then the chunks.
    let fork = |ends: [u32; 2], pieces: &[&[u8]]| {
        let mut out = [12u32, ends[0], ends[1]]
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect::<Vec<u8>>();
        for p in pieces {
            out.extend_from_slice(p);
        }
        out
    };
    let stored = |bytes: &[u8]| [&[0x06][..], bytes].concat();
    let (a, b) = (stored(&big[..64 << 10]), stored(&big[64 << 10..]));
    let ends = |a: usize, b: usize| [12 + a as u32, (12 + a + b) as u32];
    let good = fork(ends(a.len(), b.len()), &[&a, &b]);
    assert_eq!(decompressed(&attr, Some(&good), 1 << 20).unwrap(), big);

    // Chunk 0 ends past the fork.
    let mut past = good.clone();
    past[4..8].copy_from_slice(&(good.len() as u32 + 1).to_le_bytes());
    // Chunk 1 ends at its start, and before it.
    let mut empty = good.clone();
    empty[8..12].copy_from_slice(&good[4..8]);
    let mut back = good.clone();
    back[8..12].copy_from_slice(&20u32.to_le_bytes());
    // Chunk 0 one byte longer than a stored chunk takes.
    let long = stored(&[&big[..64 << 10], &[0][..]].concat());
    let rest = stored(&big[(64 << 10) + 1..]);
    let too_long = fork(ends(long.len(), rest.len()), &[&long, &rest]);
    // Stored chunks of 64 KiB - 1 and the rest + 1: the total is right.
    let short = stored(&big[..(64 << 10) - 1]);
    let more = stored(&big[(64 << 10) - 1..]);
    let shifted = fork(ends(short.len(), more.len()), &[&short, &more]);
    for (f, why) in [
        (past, "chunk 0 of the resource fork ends at byte"),
        (empty, "chunk 1 of the resource fork ends at byte"),
        (back, "not after its start"),
        (too_long, "chunk 0 of the resource fork takes 65538 bytes"),
        (
            shifted,
            "chunk 0: a stored piece holds 65535 bytes, not 65536",
        ),
    ] {
        let e = decompressed(&attr, Some(&f), 1 << 20).unwrap_err();
        assert!(e.contains(why), "{why}: {e}");
    }
    // Kind 12 is checked the same way, its marker 0xff.
    let attr12 = [&attr[..4], &12u32.to_le_bytes(), &attr[8..]].concat();
    let short = [&[0xff][..], &big[..(64 << 10) - 1]].concat();
    let more = [&[0xff][..], &big[(64 << 10) - 1..]].concat();
    let f = fork(ends(short.len(), more.len()), &[&short, &more]);
    let e = decompressed(&attr12, Some(&f), 1 << 20).unwrap_err();
    assert!(e.contains("chunk 0: a stored piece holds 65535"), "{e}");
}

#[test]
fn every_first_boot_choice_is_named_once() {
    for (i, line) in FIRST_BOOT.iter().enumerate() {
        assert!(line.starts_with(&format!("FB{} ", i + 1)), "{line}");
    }
}

/// The names of the four files of MC14's boot set in the restore image,
/// each with a made-up size of its class: about 24 MiB, 36 KiB, 321 KiB and
/// 6 MiB (FB9).
const BOOT_OBJECTS: [(&str, usize); 4] = [
    ("kernelcache.release.mac13g", 24 * 1024 * 1024 + 11_123),
    ("Firmware/all_flash/DeviceTree.j274ap.im4p", 36 * 1024 + 5),
    ("Firmware/096-63007-081.dmg.trustcache", 321 * 1024 + 9),
    (
        "Firmware/all_flash/sep-firmware.j274.RELEASE.im4p",
        6 * 1024 * 1024 + 4_097,
    ),
];

/// Made-up bytes for the boot object `name` of `len` bytes, a different
/// run for each name.
fn object(name: &str, len: usize) -> Vec<u8> {
    let seed = name
        .bytes()
        .fold(7u32, |h, b| h.wrapping_mul(31) ^ u32::from(b));
    (0..len as u32)
        .map(|i| (i.wrapping_add(seed).wrapping_mul(2_654_435_761) >> 11) as u8)
        .collect()
}

/// The made-up user's image: its files by name.
fn user_files(names: &[(&str, usize)]) -> std::collections::HashMap<String, Vec<u8>> {
    names
        .iter()
        .map(|(n, l)| (n.to_string(), object(n, *l)))
        .collect()
}

fn boot_objects() -> Vec<BootObject> {
    restore_objects(BOOT_OBJECTS.iter().map(|(n, _)| *n))
}

#[test]
fn the_group_directory_is_the_groups_uuid() {
    assert_eq!(group_dir(GROUP), "67726F75-702D-6F66-2D73-797374656D21");
    let mut g = [0u8; 16];
    g[0] = 0xab;
    g[15] = 0x01;
    assert_eq!(group_dir(g), "AB000000-0000-0000-0000-000000000001");
}

#[test]
fn the_preboot_volume_is_accepted_and_its_objects_read_back() {
    let links = firmlinks_of(&user_image());
    let files = user_files(&BOOT_OBJECTS);
    let mut read = |n: &str| Ok(files.get(n).cloned());
    let img = write(&spec(vec![
        system(),
        data_volume("Macintosh HD - Data", [2; 16], GROUP, &links, &agent()).unwrap(),
        preboot_volume("Preboot", [4; 16], GROUP, &boot_objects(), &mut read).unwrap(),
        vm_volume("VM", [3; 16]),
    ]))
    .unwrap();
    let report = check::check(&img);
    assert!(report.accepted(), "{report}");
    assert!(
        !report.notes.iter().any(|n| n.contains("not judged")),
        "every block in use is reached: {report}"
    );

    let c = Container::open(&img).unwrap();
    let vols = volumes(&c);
    assert_eq!(vols.len(), 4);
    let pre = &vols[2];
    assert_eq!(pre.sb.role, APFS_VOL_ROLE_PREBOOT);
    assert_eq!(pre.sb.volume_group_id, [0; 16], "in no group (FB7)");
    assert!(pre.sb.case_insensitive());
    assert_eq!(vols[0].sb.volume_group_id, GROUP);
    assert_eq!(vols[1].sb.volume_group_id, GROUP);

    let top = group_dir(GROUP);
    let id = pre.lookup(&c, &top).unwrap();
    assert_eq!(pre.inode(&c, id).unwrap().mode, S_IFDIR | 0o755);
    for (name, len) in BOOT_OBJECTS {
        let path = format!("{top}/restore/{name}");
        let id = pre.lookup(&c, &path).unwrap();
        let inode = pre.inode(&c, id).unwrap();
        assert_eq!(inode.mode, S_IFREG | 0o644, "{path}");
        let bytes = pre.read_file(&c, id).unwrap();
        assert_eq!(bytes.len(), len, "{path}");
        assert!(bytes == object(name, len), "{path} differs");
    }
    // The other volumes hold none of it.
    assert!(vols[1].lookup(&c, &top).is_err());
}

#[test]
fn a_boot_object_the_image_lacks_is_refused_by_name() {
    let files = user_files(&[BOOT_OBJECTS[0], BOOT_OBJECTS[2]]);
    let mut read = |n: &str| Ok(files.get(n).cloned());
    let e = preboot_files(GROUP, &boot_objects(), &mut read).unwrap_err();
    for (name, _) in [BOOT_OBJECTS[1], BOOT_OBJECTS[3]] {
        assert!(e.contains(name), "{name}: {e}");
        assert!(e.contains(&format!("restore/{name}")), "{name}: {e}");
    }
    for (name, _) in [BOOT_OBJECTS[0], BOOT_OBJECTS[2]] {
        assert!(!e.contains(name), "{name} is there: {e}");
    }
    let e = preboot_files(GROUP, &boot_objects(), &mut |_| Err("cut short".into())).unwrap_err();
    assert!(
        e.contains("kernelcache.release.mac13g") && e.contains("cut short"),
        "{e}"
    );
}

#[test]
fn a_list_of_boot_objects_of_a_wrong_form_is_refused() {
    let one = |path: &str, source: &str| BootObject {
        path: path.into(),
        source: source.into(),
    };
    let mut read = |_: &str| Ok(Some(b"made-up".to_vec()));
    for (list, why) in [
        (vec![], "empty"),
        (vec![one("a/../b", "x")], "`..`"),
        (vec![one("/", "x")], "names the root"),
        (vec![one("a/b", "x"), one("a//b/", "y")], "named twice"),
        (
            vec![one("a/b", "x"), one("a/b/c", "y")],
            "a directory of another",
        ),
        (
            vec![one("a/b/c", "x"), one("a/b", "y")],
            "a directory of another",
        ),
    ] {
        let e = preboot_files(GROUP, &list, &mut read).unwrap_err();
        assert!(e.contains(why), "{list:?}: {e}");
    }
    let e = preboot_files([0; 16], &[one("a", "x")], &mut read).unwrap_err();
    assert!(e.contains("zeros"), "{e}");
}

#[test]
fn boot_objects_the_preboot_volume_takes_as_one_are_refused() {
    let list = [
        BootObject {
            path: "restore/Kernel".into(),
            source: "a".into(),
        },
        BootObject {
            path: "restore/kernel".into(),
            source: "b".into(),
        },
    ];
    let v = preboot_volume("Preboot", [4; 16], GROUP, &list, &mut |_| {
        Ok(Some(b"made-up".to_vec()))
    })
    .unwrap();
    let e = write(&spec(vec![v])).unwrap_err();
    assert!(e.contains("takes as the same"), "{e}");
}
