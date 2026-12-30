//! `scripts/macos-image-keys.pl` on a made-up Mac (card #3264): `uname`,
//! `curl`, `df` and `compression_tool` are stand-ins of the test, and the
//! restore image, the archives, their keys, the key files and the files with
//! the two values (card #3794) are made up (rule C2). What the script writes
//! goes through vmlab's own parser and opens the archives.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

use super::tests::wrapped;
use super::*;
use crate::config::host::HostConfig;
use crate::template::{apple_assets, macos};

const RELEASE: &str = "27.3.1";
const KEYS: [[u8; aea::KEY]; 2] = [[0x21; aea::KEY], [0x43; aea::KEY]];
const OUT: &str = "vmlab-image-keys-27.3.1.wcl";
const IMAGE: &str = "macos-27.3.1-restore.ipsw";

/// curl as the script calls it, with its options in a file. It answers from
/// the folder `www`: a file by the last part of the address, or the address
/// in `<file>.redirect`. `CUT` is how many bytes a download gives before the
/// connection ends. Each request is written down.
const CURL: &str = r#"#!/usr/bin/perl
use strict; use warnings;
my $mac = $ENV{MADE_UP_MAC};
open my $config, '<', $ARGV[-1] or die;
my ($text, %o) = "";
while (<$config>) { $text .= $_; $o{$1} = $2 if /^([\w-]+)(?: = "(.*)")?$/ }
open my $log, '>>', "$mac/requests" or die;
print $log "@ARGV[0 .. $#ARGV - 1]\n$text\n";
my ($name) = $o{url} =~ m{([^/]+)\z};
local $/;
if (open my $to, '<', "$mac/www/$name.redirect") { print "301 ", <$to>; exit 0 }
open my $file, '<:raw', "$mac/www/$name" or do { print "404 "; exit 0 };
my $bytes = <$file>;
my ($status, $mode, $end) = (200, '>:raw', 0);
if (defined $o{range}) {
    my ($first, $last) = split /-/, $o{range};
    ($status, $bytes) = (206, substr $bytes, $first, $last - $first + 1);
}
if (exists $o{'continue-at'}) {
    ($mode, $bytes) = ('>>:raw', substr $bytes, -s $o{output} || 0);
    ($bytes, $end) = (substr($bytes, 0, $ENV{CUT}), 18) if defined $ENV{CUT};
}
open my $out, $mode, $o{output} or die;
print $out $bytes;
close $out;
print "$status ";
exit $end;
"#;

/// compression_tool as the script calls it, for the one block of raw bytes
/// that [`packed`] makes.
const COMPRESSION_TOOL: &str = r#"#!/usr/bin/perl
use strict; use warnings;
"@ARGV[0 .. 2]" eq '-decode -a lzfse' or die;
my %o = @ARGV[3 .. 6];
local $/;
open my $in, '<:raw', $o{'-i'} or die;
my ($length, $rest) = unpack 'x4 V a*', <$in>;
open my $out, '>:raw', $o{'-o'} or die;
print $out substr $rest, 0, $length;
"#;

/// The made-up value of `dcp_interface` and that of `pmp_clpc_name`.
const NUMBER: u32 = 0x1234_5678;
const NAME: &str = "ZZZ";

/// A DER value of up to 64 KiB.
fn der(tag: u8, body: &[u8]) -> Vec<u8> {
    let length = u16::try_from(body.len()).unwrap().to_be_bytes();
    [&[tag, 0x82], &length[..], body].concat()
}

/// An Image4 payload with `body`.
fn im4p(body: &[u8]) -> Vec<u8> {
    let parts = [
        der(0x16, b"IM4P"),
        der(0x16, b"test"),
        der(0x16, b"made up"),
        der(0x04, body),
    ];
    der(0x30, &parts.concat())
}

/// `body` as an LZFSE stream of one raw block.
fn packed(body: &[u8]) -> Vec<u8> {
    let length = u32::try_from(body.len()).unwrap().to_le_bytes();
    [b"bvx-", &length[..], body, b"bvx$"].concat()
}

/// A Mach-O file with the load commands `commands`, then `body`.
fn mach_o(commands: &[Vec<u8>], body: &[u8]) -> Vec<u8> {
    let mut file = vec![0; 32];
    file[..4].copy_from_slice(b"\xcf\xfa\xed\xfe");
    file[16..20].copy_from_slice(&(commands.len() as u32).to_le_bytes());
    file.extend(commands.concat());
    file.extend(body);
    file
}

/// A Mach-O file at `at` of its container, with the one section `name`.
fn one_section(at: usize, name: &str, body: &[u8]) -> Vec<u8> {
    let mut command = vec![0; 72 + 80];
    command[..4].copy_from_slice(&0x19u32.to_le_bytes());
    command[4..8].copy_from_slice(&(72 + 80u32).to_le_bytes());
    command[64..68].copy_from_slice(&1u32.to_le_bytes());
    command[72..72 + name.len()].copy_from_slice(name.as_bytes());
    command[112..120].copy_from_slice(&(body.len() as u64).to_le_bytes());
    let start = (at + 32 + command.len()) as u32;
    command[120..124].copy_from_slice(&start.to_le_bytes());
    mach_o(&[command], body)
}

/// A kernel whose three drivers have the strings `names`, with a table of
/// short names in each of them.
fn kernel(names: &[&str]) -> Vec<u8> {
    let mut strings = String::from("a made-up line\0AAA\0BBB\0another made-up line\0");
    for name in names {
        strings += &format!("{name}\0a line behind it\0");
    }
    let drivers = ["AppleT8103CLPCv3", "ApplePMGR", "AppleARMPlatform"];
    let id = |driver: &str| format!("com.apple.driver.{driver}\0");
    let head = 32 + drivers.iter().map(|d| 32 + id(d).len()).sum::<usize>();
    let (mut commands, mut body) = (Vec::new(), Vec::new());
    for driver in drivers {
        let (id, at) = (id(driver), head + body.len());
        let mut command = vec![0; 32];
        command[..4].copy_from_slice(&0x8000_0035u32.to_le_bytes());
        command[4..8].copy_from_slice(&(32 + id.len() as u32).to_le_bytes());
        command[16..24].copy_from_slice(&(at as u64).to_le_bytes());
        command[24..28].copy_from_slice(&32u32.to_le_bytes());
        command.extend(id.as_bytes());
        commands.push(command);
        body.extend(one_section(at, "__cstring", strings.as_bytes()));
    }
    mach_o(&commands, &body)
}

/// A device tree whose power manager has an event for each of `names`.
fn device_tree(names: &[&str]) -> Vec<u8> {
    let node = |children: u32, properties: &[(&str, Vec<u8>)]| {
        let mut node = (properties.len() as u32).to_le_bytes().to_vec();
        node.extend(children.to_le_bytes());
        for (name, value) in properties {
            let mut field = name.as_bytes().to_vec();
            field.resize(32, 0);
            node.extend(field);
            node.extend((value.len() as u32).to_le_bytes());
            node.extend(value);
            node.resize(node.len().next_multiple_of(4), 0);
        }
        node
    };
    let events: String = ["AAA", "BBB"]
        .iter()
        .chain(names)
        .map(|name| format!("\x01\0M{name}\0"))
        .collect();
    [
        node(1, &[("name", b"device-tree\0".to_vec())]),
        node(
            0,
            &[
                ("name", b"pmgr\0".to_vec()),
                ("events", events.into_bytes()),
            ],
        ),
    ]
    .concat()
}

/// A display firmware that sends each of `numbers`, and two numbers more
/// that it does not send: one goes to another function, and one is
/// overwritten before the call.
fn firmware(numbers: &[u32]) -> Vec<u8> {
    const NOP: u32 = 0xd503_201f;
    const RET: u32 = 0xd65f_03c0;
    // The function that sends starts at word 0, the other one at word 2.
    let mut code = vec![0xd370_7c28, RET, NOP, RET];
    let pair = |n: u32| {
        [
            0x5280_0001 | (n & 0xffff) << 5,
            0x72a0_0001 | (n >> 16) << 5,
        ]
    };
    let call = |code: &mut Vec<u32>, to: usize| {
        let by = (to as u32).wrapping_sub(code.len() as u32);
        code.push(0x9400_0000 | (by & 0x03ff_ffff));
    };
    code.extend(pair(0x1111_2222));
    call(&mut code, 2);
    code.extend(pair(0x3333_4444));
    code.push(0x5280_0001);
    call(&mut code, 0);
    for number in numbers {
        code.extend(pair(*number));
        // A branch over the next two words, to the call.
        code.extend([0x3400_0000 | 3 << 5, NOP, RET]);
        call(&mut code, 0);
    }
    let code: Vec<u8> = code.iter().flat_map(|word| word.to_le_bytes()).collect();
    one_section(0, "__text", &code)
}

/// The three files of a restore image with the two values, by their keys in
/// the build manifest: `names` fit `pmp_clpc_name`, and `numbers` fit
/// `dcp_interface`.
fn value_files(names: &[&str], numbers: &[u32]) -> [(&'static str, Vec<u8>); 3] {
    [
        ("KernelCache", im4p(&packed(&kernel(names)))),
        ("DeviceTree", im4p(&device_tree(names))),
        ("DCP", im4p(&firmware(numbers))),
    ]
}

/// A made-up Mac: its programs, the servers of Apple, and the folder that
/// the script runs in.
struct Mac {
    dir: tempfile::TempDir,
    /// The script with the size and the SHA-256 of the made-up image.
    script: PathBuf,
    archives: [Vec<u8>; 2],
    image: Vec<u8>,
}

/// What a run gave: whether it ended well, and all that it printed.
struct Ran {
    ok: bool,
    said: String,
}

impl Mac {
    /// A Mac with an image whose first archive names the key file `url`, and
    /// which has one value for each of the two fields.
    fn new(url: &str) -> Mac {
        Mac::with_values(url, &value_files(&[NAME], &[NUMBER]))
    }

    /// [`Mac::new`] with the files `values` in the image.
    fn with_values(url: &str, values: &[(&str, Vec<u8>)]) -> Mac {
        let noise: Vec<u8> = (0..1u32 << 20)
            .map(|i| (i.wrapping_mul(i) >> 7) as u8)
            .collect();
        let (os, os_pem) = wrapped(&noise, KEYS[0], url);
        let sys_url = "https://wkms-public.apple.com/fcs-keys/sys";
        let (sys, sys_pem) = wrapped(b"a made-up cryptex", KEYS[1], sys_url);
        let app = b"a made-up App image".to_vec();
        let mut files: Vec<(&str, &str, &[u8], &[u8])> = vec![
            ("OS", "os.dmg.aea", &os, &os),
            ("Cryptex1,SystemOS", "sys.dmg.aea", &sys, &sys),
            ("Cryptex1,AppOS", "app.dmg", &app, &app),
        ];
        files.extend(
            values
                .iter()
                .map(|(key, body)| (*key, *key, &body[..], &body[..])),
        );
        let image = macos::tests::manifest_ipsw(&files);
        let mac = Mac::with(image, [os, sys]);
        let cdn = "https://made-up.cdn-apple.com/";
        for (name, pem) in [("os", os_pem), ("sys", sys_pem)] {
            mac.file(
                &format!("www/{name}.redirect"),
                format!("{cdn}{name}.pem").as_bytes(),
            );
            mac.file(&format!("www/{name}.pem"), &pem);
        }
        mac
    }

    fn with(image: Vec<u8>, archives: [Vec<u8>; 2]) -> Mac {
        let dir = tempfile::tempdir().unwrap();
        for folder in ["bin", "www", "run", "tmp"] {
            std::fs::create_dir(dir.path().join(folder)).unwrap();
        }
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join(SCRIPT);
        let mut script = std::fs::read_to_string(source).unwrap();
        for release in [
            apple_assets::RESTORE_IMAGE,
            apple_assets::RESTORE_IMAGE_27_3_1,
        ] {
            let asset = apple_assets::entry(release).unwrap();
            script = script
                .replace(&asset.size.to_string(), &image.len().to_string())
                .replace(&asset.sha256, &hex::encode(Sha256::digest(&image)));
        }
        let mac = Mac {
            script: dir.path().join("script.pl"),
            dir,
            archives,
            image,
        };
        mac.file("script.pl", script.as_bytes());
        mac.program("uname", "#!/bin/sh\necho Darwin\n");
        mac.program("curl", CURL);
        mac.program("compression_tool", COMPRESSION_TOOL);
        mac.free_space(1 << 40);
        mac.file("www/UniversalMac_27.3.1_26C91_Restore.ipsw", &mac.image);
        mac.file("www/UniversalMac_13.5_22G74_Restore.ipsw", &mac.image);
        mac
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn file(&self, name: &str, bytes: &[u8]) {
        std::fs::write(self.path(name), bytes).unwrap();
    }

    /// A program of the Mac. Another process writes it: a file that this
    /// one has open for writing, or a child that a test beside this one just
    /// forked, cannot be started (ETXTBSY).
    fn program(&self, name: &str, text: &str) {
        let write = "printf %s \"$1\" > \"$2\" && chmod 755 \"$2\"";
        let done = Command::new("sh")
            .args(["-c", write, "sh", text])
            .arg(self.path("bin").join(name))
            .status();
        assert!(done.unwrap().success());
    }

    fn free_space(&self, bytes: u64) {
        let kib = bytes / 1024;
        self.program(
            "df",
            &format!(
                "#!/bin/sh\necho 'Filesystem 1024-blocks Used Available Capacity Mounted on'\n\
                 echo '/dev/disk3s5 999999999 1 {kib} 6% /System/Volumes/Data'\n"
            ),
        );
    }

    fn run(&self, args: &[&str], cut: Option<usize>) -> Ran {
        let path = std::env::var("PATH").unwrap();
        let mut command = Command::new("perl");
        command
            .arg(&self.script)
            .args(args)
            .current_dir(self.path("run"))
            .env("PATH", format!("{}:{path}", self.path("bin").display()))
            .env("TMPDIR", self.path("tmp"))
            .env("MADE_UP_MAC", self.dir.path())
            .env_remove("CUT");
        if let Some(cut) = cut {
            command.env("CUT", cut.to_string());
        }
        let out = command.output().unwrap();
        let said = [out.stdout, out.stderr].concat();
        let said = String::from_utf8(said).unwrap();
        // No run prints a key or a value, or leaves a file of its own behind.
        assert!(!said.contains(NAME) && !said.contains(&format!("{NUMBER:x}")));
        for key in KEYS {
            assert!(!said.contains(&base64(&key)) && !said.contains(&hex::encode(key)));
        }
        assert_eq!(std::fs::read_dir(self.path("tmp")).unwrap().count(), 0);
        Ran {
            ok: out.status.success(),
            said,
        }
    }

    /// A run that must fail with the words `want` and leave no file with
    /// keys.
    fn refuses(&self, args: &[&str], want: &str) {
        let ran = self.run(args, None);
        assert!(!ran.ok && ran.said.contains(want), "{want}: {}", ran.said);
        assert!(!self.path("run").join(OUT).exists(), "{want}");
    }

    /// The addresses of the requests so far, each with its range.
    fn requests(&self) -> Vec<(String, Option<(u64, u64)>)> {
        let text = std::fs::read_to_string(self.path("requests")).unwrap_or_default();
        let value = |request: &str, name: &str| {
            let start = format!("{name} = \"");
            let line = request.lines().find_map(|l| l.strip_prefix(&start));
            line.map(|l| l.trim_end_matches('"').to_string())
        };
        text.split_terminator("\n\n")
            .map(|request| {
                // Nothing of a user's own settings, no name of a program,
                // and https alone.
                assert!(request.starts_with("-q"), "{request}");
                assert_eq!(value(request, "user-agent").as_deref(), Some(""));
                assert_eq!(value(request, "proto").as_deref(), Some("=https"));
                for option in [
                    "cookie", "header", "referer", "user ", "location", "insecure",
                ] {
                    let has = request.lines().any(|l| l.starts_with(option));
                    assert!(!has, "{request}");
                }
                let range = value(request, "range").map(|r| {
                    let (first, last) = r.split_once('-').unwrap();
                    (first.parse().unwrap(), last.parse().unwrap())
                });
                (value(request, "url").unwrap(), range)
            })
            .collect()
    }

    /// The file `name` that the script wrote is private, loads as a host
    /// configuration, and its keys open the archives.
    fn check_keys(&self, name: &str) {
        let host = self.written(name);
        assert_eq!(host.apple.image_keys.len(), 2);
        let keys = Keys {
            release: Version::V27_3_1,
            host: &host.apple,
        };
        let [system, os] = &self.archives;
        keys.check(&[(SYSTEM, system), (OS_CRYPTEX, os)]).unwrap();
    }

    /// The file `name` that the script wrote, as vmlab reads it. It is
    /// private.
    fn written(&self, name: &str) -> HostConfig {
        let path = self.path("run").join(name);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        HostConfig::parse(&std::fs::read_to_string(&path).unwrap(), name).unwrap()
    }

    /// Whether the file `name` has the made-up `pmp_clpc_name` and the
    /// made-up `dcp_interface`. Another value in it fails the test.
    fn values(&self, name: &str) -> (bool, bool) {
        let apple = self.written(name).apple;
        let pmp = apple.pmp_clpc_name.as_ref().map(|n| n.expose() == NAME);
        let dcp = apple
            .dcp_interface
            .as_ref()
            .map(|v| v.number() == Some(NUMBER));
        assert!(pmp != Some(false) && dcp != Some(false));
        (pmp.is_some(), dcp.is_some())
    }
}

fn base64(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

const OS_URL: &str = "https://wkms-public.apple.com/fcs-keys/os";

/// The whole way: a download that is cut leaves no keys and goes on in the
/// next run, the image is checked, and each key is one request and its
/// redirect. A run whose output file exists changes nothing and asks for
/// nothing, and an image that is there is taken after the same check.
#[test]
fn the_script_gets_the_image_and_a_config_that_opens_it() {
    let mac = Mac::new(OS_URL);
    let run = mac.path("run");
    let ran = mac.run(&[RELEASE], Some(5000));
    assert!(
        !ran.ok && ran.said.contains("Run the script again"),
        "{}",
        ran.said
    );
    assert!(!run.join(OUT).exists() && !run.join(IMAGE).exists());
    assert_eq!(
        std::fs::metadata(run.join(format!("{IMAGE}.part")))
            .unwrap()
            .len(),
        5000
    );

    let ran = mac.run(&[RELEASE], None);
    assert!(ran.ok, "{}", ran.said);
    let left = format!("{} bytes are left", mac.image.len() - 5000);
    assert!(ran.said.contains(&left), "{}", ran.said);
    assert!(std::fs::read(run.join(IMAGE)).unwrap() == mac.image);
    mac.check_keys(OUT);
    assert_eq!(std::fs::read_dir(&run).unwrap().count(), 2);
    let requests = mac.requests();
    let asked: Vec<&str> = requests.iter().map(|r| r.0.as_str()).collect();
    assert!(asked[0] == asked[1] && asked[0].ends_with("_Restore.ipsw"));
    assert_eq!(
        asked[2..],
        [
            OS_URL,
            "https://made-up.cdn-apple.com/os.pem",
            "https://wkms-public.apple.com/fcs-keys/sys",
            "https://made-up.cdn-apple.com/sys.pem",
        ]
    );

    let before = std::fs::read(run.join(OUT)).unwrap();
    for args in [&[RELEASE][..], &["--keys-only", RELEASE]] {
        let ran = mac.run(args, None);
        assert!(
            !ran.ok && ran.said.contains("overwrites no file"),
            "{}",
            ran.said
        );
    }
    assert!(std::fs::read(run.join(OUT)).unwrap() == before);
    assert_eq!(mac.requests().len(), requests.len());

    let ran = mac.run(&["--out", "again.wcl", RELEASE], None);
    assert!(
        ran.ok && ran.said.contains("is there already"),
        "{}",
        ran.said
    );
    mac.check_keys("again.wcl");
    assert_eq!(mac.requests().len(), requests.len() + 4);

    let mut changed = mac.image.clone();
    changed[1000] ^= 1;
    std::fs::write(run.join(IMAGE), &changed).unwrap();
    let ran = mac.run(&["--out", "third.wcl", RELEASE], None);
    assert!(
        !ran.ok && ran.said.contains("published SHA-256"),
        "{}",
        ran.said
    );
    assert!(std::fs::read(run.join(IMAGE)).unwrap() == changed);
    std::fs::write(run.join(IMAGE), &changed[1..]).unwrap();
    let ran = mac.run(&["--out", "third.wcl", RELEASE], None);
    assert!(
        !ran.ok && ran.said.contains("the published image has"),
        "{}",
        ran.said
    );
    assert!(!run.join("third.wcl").exists());
}

/// A run for the keys alone reads small parts of the image from the server
/// and writes no image.
#[test]
fn a_run_for_the_keys_alone_reads_a_small_part_of_the_image() {
    let mac = Mac::new(OS_URL);
    let ran = mac.run(&["--keys-only", RELEASE], None);
    assert!(ran.ok, "{}", ran.said);
    mac.check_keys(OUT);
    assert_eq!(std::fs::read_dir(mac.path("run")).unwrap().count(), 1);
    let requests = mac.requests();
    let (image, keys): (Vec<_>, Vec<_>) = requests
        .iter()
        .partition(|r| r.0.ends_with("_Restore.ipsw"));
    assert_eq!(keys.len(), 4);
    let read: u64 = image
        .iter()
        .map(|r| r.1.expect("a request for the whole image"))
        .map(|(first, last)| last - first + 1)
        .sum();
    assert!(read < mac.image.len() as u64 / 2, "{read}");
    assert!(
        ran.said.contains(&format!("Read {read} of the")),
        "{}",
        ran.said
    );
}

/// Each refusal has its reason, leaves no file with keys, and sends no
/// request that it should not send.
#[test]
fn the_script_refuses_by_name_and_writes_nothing() {
    let keys_only = &["--keys-only", RELEASE][..];
    let mac = Mac::new(OS_URL);
    mac.refuses(&["--keys-only", "1.0"], "The releases are 13.5, 27.3.1");
    mac.refuses(&[], "usage:");
    mac.free_space(mac.image.len() as u64);
    mac.refuses(&[RELEASE], "to spare");
    mac.program("uname", "#!/bin/sh\necho Linux\n");
    mac.refuses(&[RELEASE], "needs a Mac");
    assert!(mac.requests().is_empty());
    mac.program("uname", "#!/bin/sh\necho Darwin\n");

    for (to, want) in [
        ("http://made-up.cdn-apple.com/secret", "not by https"),
        ("https://example.com/secret", "not one of Apple's"),
        ("https://notapple.com/secret", "not one of Apple's"),
        ("https://x-cdn-apple.com/secret", "not one of Apple's"),
        ("https://apple.com.example/secret", "not one of Apple's"),
        ("https://user@x.apple.com/secret", "not one of Apple's"),
        ("https://x.apple.com:444/secret", "not one of Apple's"),
        (OS_URL, "redirects more than 5 times"),
        ("https://made-up.apple.com/absent", "answered 404"),
        // A key file, and one of another archive.
        ("https://made-up.apple.com/script.pl", "is no key file"),
        ("https://made-up.apple.com/sys.pem", "does not open system"),
    ] {
        mac.file("www/os.redirect", to.as_bytes());
        mac.file("www/script.pl", b"<html>secret</html>");
        mac.refuses(keys_only, want);
    }
    assert!(mac.requests().iter().all(|r| !r.0.ends_with("secret")));

    for url in [
        "http://wkms-public.apple.com/fcs-keys/os",
        "https://wkms-public.apple.com.example/os",
        "https://user@wkms-public.apple.com/os",
        "https://wkms-public.apple.com:444/os",
        "https://wkms-public.apple.com/os?id=1",
        "https://wkms-public.apple.com/os\"\nurl = \"https://example.com/",
    ] {
        let mac = Mac::new(url);
        mac.refuses(keys_only, "No request was made");
        let all = mac.requests();
        assert!(
            all.iter().all(|r| r.0.ends_with("_Restore.ipsw")),
            "{url:?}"
        );
    }
}

/// The image of 13.5 has no encrypted part and needs no `dcp_interface`:
/// the file has `pmp_clpc_name` alone, or there is none when that is not
/// found either. No request goes to the key server.
#[test]
fn the_image_of_13_5_gives_the_name_alone() {
    let plain = b"a made-up plain image".to_vec();
    for names in [&[NAME][..], &[]] {
        let values = value_files(names, &[]);
        let mut files: Vec<(&str, &str, &[u8], &[u8])> = vec![("OS", "os.dmg", &plain, &plain)];
        files.extend(
            values
                .iter()
                .map(|(key, body)| (*key, *key, &body[..], &body[..])),
        );
        let mac = Mac::with(
            macos::tests::manifest_ipsw(&files),
            [Vec::new(), Vec::new()],
        );
        let ran = mac.run(&["--keys-only", "13.5"], None);
        assert!(
            ran.ok && ran.said.contains("no encrypted image"),
            "{}",
            ran.said
        );
        assert!(!ran.said.contains("dcp_interface"), "{}", ran.said);
        let out = "vmlab-image-keys-13.5.wcl";
        if names.is_empty() {
            assert!(ran.said.contains("No file was written"), "{}", ran.said);
            assert!(ran.said.contains("four of its eight CPUs"), "{}", ran.said);
            assert_eq!(std::fs::read_dir(mac.path("run")).unwrap().count(), 0);
        } else {
            assert!(ran.said.contains("Wrote pmp_clpc_name to"), "{}", ran.said);
            assert_eq!(mac.values(out), (true, false));
            assert!(mac.written(out).apple.image_keys.is_empty());
        }
        assert!(
            mac.requests()
                .iter()
                .all(|r| r.0.ends_with("_Restore.ipsw"))
        );
    }
}

/// Card #3794: a field is written when exactly one value fits. Without
/// `pmp_clpc_name` the run warns and ends well, without `dcp_interface` it
/// ends with an error, and the keys are written each time.
#[test]
fn a_value_that_is_not_found_one_time_is_named_and_not_guessed() {
    let pmp = "pmp_clpc_name: ";
    let dcp = "dcp_interface: ";
    let (cpus, display) = ("four of its eight CPUs", "has no display");
    let one = || value_files(&[NAME], &[NUMBER]);
    let mut damaged = one();
    damaged[2].1 = im4p(b"no program");
    for (values, found, wants) in [
        (
            one().to_vec(),
            (true, true),
            ["Wrote pmp_clpc_name and dcp_interface", "keep one"],
        ),
        (
            value_files(&[], &[NUMBER]).to_vec(),
            (false, true),
            [pmp, cpus],
        ),
        (
            value_files(&[NAME, "YYY"], &[NUMBER]).to_vec(),
            (false, true),
            ["pmp_clpc_name: 2 values fit", cpus],
        ),
        (
            value_files(&[NAME], &[]).to_vec(),
            (true, false),
            ["dcp_interface: not found", display],
        ),
        (
            value_files(&[NAME], &[NUMBER, 0x0abc_def0]).to_vec(),
            (true, false),
            ["dcp_interface: 2 values fit", display],
        ),
        // The same number two times is one value.
        (
            value_files(&[NAME], &[NUMBER, NUMBER]).to_vec(),
            (true, true),
            ["Wrote pmp_clpc_name and dcp_interface", "keep one"],
        ),
        (damaged.to_vec(), (true, false), ["is damaged", display]),
        (
            one()[..2].to_vec(),
            (true, false),
            ["names no DCP", display],
        ),
        (
            one()[1..].to_vec(),
            (false, true),
            ["names no KernelCache", cpus],
        ),
    ] {
        let mac = Mac::with_values(OS_URL, &values);
        let ran = mac.run(&["--keys-only", RELEASE], None);
        assert_eq!(ran.ok, found.1, "{}", ran.said);
        for want in wants {
            assert!(ran.said.contains(want), "{want}: {}", ran.said);
        }
        assert_eq!(ran.said.contains(pmp), !found.0, "{}", ran.said);
        assert_eq!(ran.said.contains(dcp), !found.1, "{}", ran.said);
        mac.check_keys(OUT);
        assert_eq!(mac.values(OUT), found);
    }
}

/// The table of the releases in the script is the manifest's, and its table
/// of the images is [`IMAGES`].
#[test]
fn the_tables_of_the_script_are_those_of_the_build() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let script = std::fs::read_to_string(root.join(SCRIPT)).unwrap();
    let manifest = std::fs::read_to_string(root.join("hv/apple-assets/MANIFEST.toml")).unwrap();
    let manifest: toml::Value = toml::from_str(&manifest).unwrap();
    let assets = manifest["asset"].as_array().unwrap();
    for asset in assets {
        let text = |field: &str| asset[field].as_str().unwrap();
        let entry = format!(
            "    '{}' => {{\n        url => '{}',\n        size => {},\n        sha256 => '{}',\n    }},\n",
            text("version"),
            text("url"),
            asset["size"].as_integer().unwrap(),
            text("sha256")
        );
        assert!(script.contains(&entry), "{entry}");
    }
    assert_eq!(script.matches("        url => ").count(), assets.len());
    let images: String = IMAGES
        .iter()
        .map(|(key, name)| format!("    ['{key}', '{name}'],\n"))
        .collect();
    assert!(script.contains(&format!("my @IMAGES = (\n{images});\n")));
}
