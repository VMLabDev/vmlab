//! What the build does in the guest: the scripts, which
//! `hv/scripts/macos-m1-base.py` runs too, the hash of the password, and the
//! judgement of the guest's load.

use std::collections::HashMap;

use base64::Engine as _;
use hmac::{Hmac, Mac as _};

/// One script of the guest. Its text is in the error of a command that got
/// no answer, so it holds no value of a template: the user is an argument,
/// and the password goes over the standard input.
#[derive(Debug, Clone, Copy)]
pub(super) struct Script {
    pub name: &'static str,
    pub text: &'static str,
    /// The most seconds that it takes.
    pub seconds: u64,
}

macro_rules! script {
    ($file:literal, $name:literal, $seconds:literal) => {
        Script {
            name: $name,
            text: include_str!(concat!("guest/", $file, ".sh")),
            seconds: $seconds,
        }
    };
}

pub(super) const AWAKE: Script = script!("awake", "no sleep", 120);
pub(super) const SAMPLE: Script = script!("sample", "sample", 60);
pub(super) const REPORTS: Script = script!("reports", "reports", 120);
/// The steps of the account, in their order.
pub(super) const ACCOUNT: [Script; 4] = [
    script!("account-record", "record", 240),
    script!("account-password", "password", 240),
    script!("account-home", "home", 300),
    script!("account-check", "check", 240),
];
pub(super) const LOGGED_IN: Script = script!("login-done", "login", 60);
pub(super) const DESKTOP: Script = script!("desktop", "desktop", 60);
/// The window for the type of the USB keyboard: whether its program runs,
/// how it comes to the front, and whether macOS has its answer.
pub(super) const KEYBOARD_RUNS: Script = script!("keyboard-runs", "keyboard window", 60);
pub(super) const KEYBOARD_FRONT: Script = script!("keyboard-front", "keyboard front", 60);
pub(super) const KEYBOARD_DONE: Script = script!("keyboard-done", "keyboard type", 60);
/// Turns the automatic updates of 27.3.1 off, which its setup leaves on in
/// part.
pub(super) const UPDATES_OFF: Script = script!("updates-off", "no updates", 120);
/// Empties the store of finished icons. With the argument `again` the Dock
/// asks for them anew.
pub(super) const ICONS_EMPTY: Script = script!("icons-empty", "icons", 120);
/// Opens a program once, prints the place of its front window, and quits it
/// (card #3772).
pub(super) const APP_OPEN: Script = script!("app-open", "program open", 90);
pub(super) const APP_WINDOW: Script = script!("app-window", "program window", 60);
pub(super) const APP_CLOSE: Script = script!("app-close", "program close", 60);
/// The answers of that window (card #3032): Return for its first page, the
/// key right of the left Shift, the key left of the right Shift, and Return
/// for the type that macOS found. Each is a text to type.
pub(super) const KEYBOARD_KEYS: [&str; 4] = ["\n", "z", "/", "\n"];

impl Script {
    /// The command that runs it with `arguments`.
    pub(super) fn argv(&self, arguments: &[&str]) -> Vec<String> {
        ["/bin/sh", "-c", self.text, "sh"]
            .iter()
            .chain(arguments)
            .map(|word| word.to_string())
            .collect()
    }
}

/// The rounds of the hash of a password: those of a record that macOS makes
/// are of this order, and the check of a login stays fast.
const ROUNDS: u32 = 60_000;

/// The ShadowHashData of a directory record for `password`, in base64: a
/// property list with a PBKDF2 hash with SHA-512 (TB9).
pub(super) fn record_hash(password: &str, salt: &[u8; 32]) -> String {
    let mut entropy = [0; 128];
    for (number, block) in (1u32..).zip(entropy.as_chunks_mut::<64>().0) {
        *block = pbkdf2_block(password.as_bytes(), salt, number);
    }
    base64::engine::general_purpose::STANDARD.encode(record(&entropy, salt))
}

/// One block of PBKDF2 (RFC 8018, 5.2) with HMAC-SHA-512.
fn pbkdf2_block(password: &[u8], salt: &[u8], number: u32) -> [u8; 64] {
    let keyed = Hmac::<sha2_10::Sha512>::new_from_slice(password).expect("a key of any length");
    let mut mac = keyed.clone();
    mac.update(salt);
    mac.update(&number.to_be_bytes());
    let mut last: [u8; 64] = mac.finalize().into_bytes().into();
    let mut sum = last;
    for _ in 1..ROUNDS {
        let mut mac = keyed.clone();
        mac.update(&last);
        last = mac.finalize().into_bytes().into();
        for (sum, byte) in sum.iter_mut().zip(last) {
            *sum ^= byte;
        }
    }
    sum
}

/// The binary property list `{"SALTED-SHA512-PBKDF2": {"entropy": ...,
/// "iterations": ..., "salt": ...}}`. Its form is that of Apple's open
/// `CFBinaryPList.c`: the objects, their offsets, and a trailer. All sizes
/// here are fixed, so each offset fits in one byte.
fn record(entropy: &[u8; 128], salt: &[u8; 32]) -> Vec<u8> {
    let short = |text: &str| [&[0x50 | text.len() as u8], text.as_bytes()].concat();
    let long = |kind: u8, bytes: &[u8]| [&[kind, 0x10, bytes.len() as u8], bytes].concat();
    let rounds = u16::try_from(ROUNDS).expect("two bytes").to_be_bytes();
    let objects = [
        vec![0xd1, 1, 2],
        long(0x5f, b"SALTED-SHA512-PBKDF2"),
        vec![0xd3, 3, 4, 5, 6, 7, 8],
        short("entropy"),
        short("iterations"),
        short("salt"),
        long(0x4f, entropy),
        [&[0x11], &rounds[..]].concat(),
        long(0x4f, salt),
    ];
    let mut out = b"bplist00".to_vec();
    let mut offsets = Vec::new();
    for object in &objects {
        offsets.push(u8::try_from(out.len()).expect("a short list"));
        out.extend(object);
    }
    let table = out.len() as u64;
    out.extend(&offsets);
    // Six bytes of no use here, then the sizes of an offset and of a
    // reference, the number of objects, the top one and the table's place.
    out.extend([0, 0, 0, 0, 0, 0, 1, 1]);
    for word in [objects.len() as u64, 0, table] {
        out.extend(word.to_be_bytes());
    }
    out
}

/// The work of macOS is over after this many samples in a row in which no
/// process name used [`BUSY`] of one CPU, but for those of [`STEADY`].
pub(super) const QUIET: usize = 4;
pub(super) const BUSY: f64 = 0.25;
/// The names that use a CPU for longer than the build waits: the window
/// server draws all the time, ReportCrash reports a service that ends again
/// and again (stop G140), and the rest is Spotlight, which did not end in
/// 1,630 s (card #2962).
const STEADY: [&str; 8] = [
    "WindowServer",
    "ReportCrash",
    "mds",
    "mds_stores",
    "mdworker",
    "mdworker_shared",
    "mdsync",
    "mdbulkimport",
];

/// What [`SAMPLE`] printed: the clock of the guest, and the CPU seconds of
/// each process by its number and command.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Sample {
    clock: i64,
    processes: HashMap<(String, String), f64>,
}

impl Sample {
    /// `None` for an output that is not one of [`SAMPLE`].
    pub(super) fn parse(text: &str) -> Option<Sample> {
        let mut lines = text.lines();
        let clock = lines.next()?.trim().parse().ok()?;
        // The heads of the columns.
        lines.next()?;
        let mut processes = HashMap::new();
        for line in lines {
            let word = |text: &str| {
                let text = text.trim_start().to_string();
                let end = text.find(char::is_whitespace).unwrap_or(text.len());
                (text[..end].to_string(), text[end..].to_string())
            };
            let (pid, rest) = word(line);
            let (time, command) = word(&rest);
            if let Some(seconds) = cpu_seconds(&time)
                && !command.trim().is_empty()
            {
                processes.insert((pid, command.trim().to_string()), seconds);
            }
        }
        Some(Sample { clock, processes })
    }

    pub(super) fn processes(&self) -> usize {
        self.processes.len()
    }

    /// What the processes used since `before`, but for [`STEADY`]. Those of
    /// one name count together, and the time of one that ended in between is
    /// not seen.
    pub(super) fn load_since(&self, before: &Sample) -> Load {
        let seconds = self.clock - before.clock;
        if seconds <= 0 {
            return Load {
                name: String::new(),
                cpus: f64::INFINITY,
                all: f64::INFINITY,
            };
        }
        let mut names = HashMap::<&str, f64>::new();
        for (key, cpu) in &self.processes {
            let name = key.1.rsplit('/').next().unwrap_or_default();
            if !STEADY.contains(&name) {
                *names.entry(name).or_default() += cpu - before.processes.get(key).unwrap_or(&0.0);
            }
        }
        let cpus = |used: f64| (used / seconds as f64 * 100.0).round() / 100.0;
        let all = cpus(names.values().sum());
        let busiest = names.into_iter().max_by(|a, b| a.1.total_cmp(&b.1));
        let (name, most) = busiest.unwrap_or_default();
        Load {
            name: name.to_string(),
            cpus: cpus(most),
            all,
        }
    }
}

/// The CPU time between two samples: 1.0 is one whole CPU.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Load {
    /// The process name that used the most, and how much.
    pub name: String,
    pub cpus: f64,
    /// What all of them used.
    pub all: f64,
}

/// The seconds of a TIME of `ps`: `[[days-]hours:]minutes:seconds`.
fn cpu_seconds(text: &str) -> Option<f64> {
    let (days, rest) = match text.split_once('-') {
        Some((days, rest)) => (days.parse::<f64>().ok()?, rest),
        None => (0.0, text),
    };
    let mut seconds = 0.0;
    for part in rest.split(':') {
        seconds = seconds * 60.0 + part.parse::<f64>().ok()?;
    }
    Some(seconds + 86400.0 * days)
}

/// Whether the work is over, by the load between each two samples so far.
pub(super) fn settled(loads: &[f64]) -> bool {
    loads.len() >= QUIET && loads[loads.len() - QUIET..].iter().all(|load| *load < BUSY)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The samples of the tests of `hv/scripts/macos-m1-base.py`.
    /// Stop G3360: the guest did not show its new settings right after its
    /// agent answered, and the build threw its boot away.
    #[test]
    fn the_sleep_is_turned_off_by_a_later_try() {
        use std::os::unix::fs::PermissionsExt as _;
        for (late, code) in [(0, 0), (2, 0), (99, 1)] {
            let dir = tempfile::tempdir().unwrap();
            let tool = |name: &str, text: &str| {
                let path = dir.path().join(name);
                std::fs::write(&path, format!("#!/bin/sh\n{text}\n")).unwrap();
                let mode = std::fs::Permissions::from_mode(0o755);
                std::fs::set_permissions(&path, mode).unwrap();
            };
            tool("sleep", "echo waited >> waits");
            tool(
                "pmset",
                &format!(
                    "[ \"$1\" = -g ] || exit 0\n\
                     [ $(cat waits 2>/dev/null | wc -l) -ge {late} ] && off=1 || off=0\n\
                     echo \" SleepDisabled $off\"; echo \" sleep 0\""
                ),
            );
            let path = std::env::var("PATH").unwrap();
            let argv = AWAKE.argv(&[]);
            let end = std::process::Command::new(&argv[0])
                .args(&argv[1..])
                .current_dir(dir.path())
                .env("PATH", format!("{}:{path}", dir.path().display()))
                .status()
                .unwrap();
            assert_eq!(end.code(), Some(code), "{late}");
        }
    }

    #[test]
    fn a_time_of_ps_is_its_seconds() {
        assert_eq!(cpu_seconds("1:02.50"), Some(62.5));
        assert_eq!(cpu_seconds("2:00:01"), Some(7201.0));
        assert_eq!(cpu_seconds("1-00:00:01"), Some(86401.0));
        assert_eq!(cpu_seconds("TIME"), None);
    }

    #[test]
    fn the_load_is_that_of_the_busiest_name_but_for_the_steady_ones() {
        let sample = |text| Sample::parse(text).unwrap();
        let before = sample(
            "100\nPID TIME COMM\n1 0:10.00 /a/one\n2 0:05.00 a name\n4 0:00.00 WindowServer\n",
        );
        let after = sample(
            "120\nPID TIME COMM\n1 0:14.00 /a/one\n2 0:09.00 a name\n3 0:02.00 /b/one\n\
             4 0:20.00 /c/WindowServer\n",
        );
        let load = after.load_since(&before);
        assert_eq!((&load.name[..], load.cpus, load.all), ("one", 0.3, 0.5));
        assert_eq!(before.load_since(&before).cpus, f64::INFINITY);
        let empty = |clock| Sample {
            clock,
            processes: HashMap::new(),
        };
        assert_eq!(empty(2).load_since(&empty(1)).cpus, 0.0);
        assert_eq!(after.processes(), 4);
        assert_eq!(Sample::parse("no clock\n"), None);
    }

    #[test]
    fn the_work_is_over_only_after_quiet_samples_in_a_row() {
        let quiet = vec![0.1; QUIET - 1];
        let with = |more: &[f64]| [more, &quiet].concat();
        assert!(!settled(&quiet));
        assert!(!settled(&with(&[0.1, BUSY])));
        assert!(settled(&with(&[9.0, 0.1])));
    }

    /// The hash is the one that Python's `hashlib.pbkdf2_hmac` and
    /// `plistlib` make of the same made-up password and salt, which is what
    /// `record_hash` of `hv/scripts/macos-m1-base.py` gives the guest.
    #[test]
    fn the_record_is_the_one_of_the_script() {
        use sha2_10::Digest as _;
        let made = record_hash("vmlab123!", &std::array::from_fn(|i| i as u8));
        assert_eq!(
            hex::encode(sha2_10::Sha256::digest(made)),
            "b76acfc7ee60fa28087452ae447a5f3d373ccd0c60165853545be847bff21f08"
        );
    }
}
