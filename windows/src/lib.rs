//! What `vmlab.exe` decides without asking Windows: the words for `wsl.exe`, the
//! variable with the folder, and the texts. All of it is UTF-16 in Windows, and is
//! text here, so that the tests run on each system.

/// Runs vmlab in WSL.
const VMLAB: &str = "/usr/local/bin/vmlab";

/// Hands the folder over, with the number of the contract (C6).
pub const VARIABLE: &str = "VMLAB_WINDOWS";
const CONTRACT: u32 = 1;

/// Names the variables that WSL takes over.
pub const WSLENV: &str = "WSLENV";

const INSTALLER: &str =
    "Run the line of the installer again:\n\n    irm https://vmlab.io/install.ps1 | iex";

/// The exit code when vmlab did not run.
pub const NOT_RUN: i32 = 127;

/// What the user reads when vmlab did not run.
#[derive(Debug, PartialEq, Eq)]
pub enum Problem {
    /// The file with the id is missing or damaged. With its path.
    NoDistribution(String),
    /// WSL does not know the id any more.
    Removed,
    NoWsl,
    /// `wsl.exe` did not start. With the error of Windows.
    NotStarted(String),
    /// It gave an exit code that no program in Linux has.
    Failed(i32),
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoDistribution(file) => write!(
                f,
                "vmlab does not know its distribution of WSL: {file} is missing or damaged. \
                 {INSTALLER}"
            ),
            Self::Removed => write!(
                f,
                "The distribution of WSL with vmlab in it was removed. {INSTALLER}"
            ),
            Self::NoWsl => write!(f, "WSL is not installed on this computer. {INSTALLER}"),
            Self::NotStarted(why) => write!(f, "Windows did not start WSL: {why}"),
            Self::Failed(code) => write!(f, "WSL did not run vmlab (exit code {code})."),
        }
    }
}

/// The id in the file that the installer wrote: `{` and `}` around a GUID.
pub fn distribution(file: &str) -> Option<&str> {
    let id = file.trim_start_matches('\u{feff}').trim();
    let inner = id.strip_prefix('{')?.strip_suffix('}')?;
    let parts: Vec<_> = inner.split('-').collect();
    let is_hex = |part: &&str| part.chars().all(|c| c.is_ascii_hexdigit());
    let lengths: Vec<_> = parts.iter().map(|part| part.len()).collect();
    (lengths == [8, 4, 4, 4, 12] && parts.iter().all(is_hex)).then_some(id)
}

/// The words for `wsl.exe`. `--exec` keeps the shell of WSL out of them (C2), and vmlab
/// goes to the folder itself: `--cd` runs the command in the home when WSL cannot
/// translate the folder (F1).
pub fn words<'a>(distribution: &'a str, words: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    let first = [
        "--distribution-id",
        distribution,
        "--cd",
        "/",
        "--exec",
        VMLAB,
    ];
    first.into_iter().chain(words).collect()
}

/// The words of the caller, without the path of this program before them. Windows cannot
/// start a program in a folder of WSL while WSL starts. Then PowerShell 5.1 looks for the
/// program that opens `vmlab.exe`, which is itself, and starts that with the path as a word.
pub fn own_words<T: AsRef<std::ffi::OsStr>>(
    program: &std::path::Path,
    words: impl IntoIterator<Item = T>,
) -> impl Iterator<Item = T> {
    let program = program.as_os_str().to_ascii_lowercase();
    let mut words = words.into_iter().peekable();
    words.next_if(|word| word.as_ref().to_ascii_lowercase() == program);
    words
}

/// A word in the letters of Windows, which need not be valid text, so that a program
/// reads it back from its command line. `None` when it is right as it is.
pub fn quote(word: &[u16]) -> Option<Vec<u16>> {
    const QUOTE: u16 = b'"' as u16;
    const BACKSLASH: u16 = b'\\' as u16;
    let needs = |c: &u16| [b' ', b'\t', b'\n', 0x0b, b'"'].map(u16::from).contains(c);
    if !word.is_empty() && !word.iter().any(needs) {
        return None;
    }
    let mut quoted = vec![QUOTE];
    let mut backslashes = 0;
    for &c in word {
        if c == BACKSLASH {
            backslashes += 1;
        } else {
            // Before a quote each one counts for two, and one more is for the quote.
            if c == QUOTE {
                quoted.extend(std::iter::repeat_n(BACKSLASH, backslashes + 1));
            }
            backslashes = 0;
        }
        quoted.push(c);
    }
    quoted.extend(std::iter::repeat_n(BACKSLASH, backslashes));
    quoted.push(QUOTE);
    Some(quoted)
}

/// `WSLENV` with our variable beside what the user has in it. `/u` hands it to Linux
/// and never back.
pub fn wslenv(own: Option<&str>) -> String {
    let others = own.unwrap_or_default().split(':').filter(|entry| {
        let name = entry.split('/').next().unwrap_or_default();
        !name.is_empty() && !name.eq_ignore_ascii_case(VARIABLE)
    });
    let ours = format!("{VARIABLE}/u");
    others.chain([ours.as_str()]).collect::<Vec<_>>().join(":")
}

/// What is in [`VARIABLE`], for a folder as Windows names it after it has followed
/// drives of `subst` and links (F2).
pub fn handed(folder: &str) -> String {
    let plain = match folder.strip_prefix(r"\\?\") {
        Some(real) => match real.strip_prefix(r"UNC\") {
            Some(share) => format!(r"\\{share}"),
            None => real.to_owned(),
        },
        None => folder.to_owned(),
    };
    format!("{CONTRACT}:{plain}")
}

/// The exit code for the caller. Programs in Linux have 0 to 255, and the others are
/// errors of `wsl.exe`, which has said already what is wrong.
pub fn exit_code(wsl: Option<i32>) -> Result<i32, Problem> {
    match wsl.unwrap_or(-1) {
        code @ 0..=255 => Ok(code),
        code => Err(Problem::Failed(code)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quoted(word: &str) -> String {
        quote(&word.encode_utf16().collect::<Vec<_>>())
            .map(|quoted| String::from_utf16_lossy(&quoted))
            .unwrap_or_else(|| word.to_owned())
    }

    /// How a program of Windows reads its command line: `CommandLineToArgvW` after the
    /// first word.
    fn read(line: &str) -> Vec<String> {
        let mut words = Vec::new();
        let mut rest = line.chars().peekable();
        loop {
            while rest.next_if(|c| " \t".contains(*c)).is_some() {}
            if rest.peek().is_none() {
                return words;
            }
            let (mut word, mut quoted) = (String::new(), false);
            loop {
                let mut backslashes = 0;
                while rest.next_if_eq(&'\\').is_some() {
                    backslashes += 1;
                }
                if rest.peek() == Some(&'"') {
                    word.push_str(&"\\".repeat(backslashes / 2));
                    rest.next();
                    if backslashes % 2 == 1 {
                        word.push('"');
                    } else {
                        quoted = !quoted;
                    }
                    continue;
                }
                word.push_str(&"\\".repeat(backslashes));
                match rest.next_if(|c| quoted || !" \t".contains(*c)) {
                    Some(c) => word.push(c),
                    None => break,
                }
            }
            words.push(word);
        }
    }

    /// The 36 words of section 11 of the design.
    const WORDS: [&str; 36] = [
        "plain",
        "two words",
        "",
        "a\"b",
        "\"quoted\"",
        r"back\slash",
        r"end\",
        r"end space\ ",
        r"C:\Users\me\my lab\",
        "$HOME",
        "$(id)",
        "`id`",
        "a;b",
        "a|b",
        "a&b",
        "a>b",
        "*",
        "?",
        "~",
        "%PATH%",
        "!x!",
        "^",
        "^^",
        "ü",
        "日本語",
        "😀",
        "it's",
        "tab\tx",
        "--",
        "-d",
        "--exec",
        "(x)",
        "#c",
        r"\\srv\share",
        "a\\\"b",
        r#"a\\"b"#,
    ];

    #[test]
    fn c2_the_path_of_the_program_is_no_word() {
        let program = std::path::Path::new(r"C:\Users\ann\vmlab\vmlab.exe");
        let words = |words: &[&'static str]| -> Vec<&str> {
            own_words(program, words.iter().copied()).collect()
        };
        assert_eq!(words(&["up"]), ["up"]);
        assert_eq!(words(&[r"c:\users\ann\vmlab\VMLAB.exe", "up"]), ["up"]);
        let later = ["cp", r"C:\Users\ann\vmlab\vmlab.exe", "win:"];
        assert_eq!(words(&later), later);
        assert_eq!(words(&[]), [""; 0]);
    }

    #[test]
    fn c2_each_word_comes_back_as_it_was() {
        for word in WORDS {
            let line = [quoted(word), quoted("last")].join(" ");
            assert_eq!(read(&line), [word, "last"], "{line}");
        }
        let line: Vec<_> = WORDS.iter().map(|word| quoted(word)).collect();
        assert_eq!(read(&line.join(" ")), WORDS);
    }

    #[test]
    fn c2_half_a_letter_of_windows_passes_too() {
        assert_eq!(quote(&[0xd800]), None);
        let quoted = quote(&[0xd800, u16::from(b' ')]).unwrap();
        assert_eq!(quoted[1..3], [0xd800, u16::from(b' ')]);
    }

    #[test]
    fn c2_the_words_of_the_user_come_after_exec() {
        let id = "{12345678-1234-1234-1234-123456789abc}";
        assert_eq!(
            words(id, ["--cd", "up"]),
            [
                "--distribution-id",
                id,
                "--cd",
                "/",
                "--exec",
                "/usr/local/bin/vmlab",
                "--cd",
                "up"
            ]
        );
    }

    #[test]
    fn c5_only_an_id_is_taken_from_the_file() {
        let id = "{12345678-1234-1234-1234-123456789abc}";
        for file in [
            id.to_owned(),
            format!("{id}\r\n"),
            format!("\u{feff}{id}\n"),
        ] {
            assert_eq!(distribution(&file), Some(id), "{file:?}");
        }
        for file in [
            "",
            "vmlab",
            "{}",
            "{12345678-1234-1234-1234-123456789abc} --exec sh",
        ] {
            assert_eq!(distribution(file), None, "{file:?}");
        }
    }

    #[test]
    fn c6_entries_of_the_user_stay() {
        assert_eq!(wslenv(None), "VMLAB_WINDOWS/u");
        assert_eq!(wslenv(Some("")), "VMLAB_WINDOWS/u");
        assert_eq!(
            wslenv(Some("GOPATH/l:VMLAB_SERVER:USERPROFILE/pu")),
            "GOPATH/l:VMLAB_SERVER:USERPROFILE/pu:VMLAB_WINDOWS/u"
        );
        // One of ours with another flag would change the folder.
        assert_eq!(wslenv(Some("vmlab_windows/p:A")), "A:VMLAB_WINDOWS/u");
    }

    #[test]
    fn f2_the_folder_is_handed_over_without_the_prefix_of_windows() {
        for (folder, want) in [
            (r"\\?\C:\a b\ü", r"1:C:\a b\ü"),
            (
                r"\\?\UNC\wsl.localhost\vmlab\home",
                r"1:\\wsl.localhost\vmlab\home",
            ),
            (r"C:\日本語", r"1:C:\日本語"),
        ] {
            assert_eq!(handed(folder), want);
        }
    }

    #[test]
    fn c4_only_codes_of_linux_pass() {
        assert_eq!(exit_code(Some(0)), Ok(0));
        assert_eq!(exit_code(Some(255)), Ok(255));
        assert_eq!(exit_code(Some(-1)), Err(Problem::Failed(-1)));
        assert!(exit_code(None).is_err());
    }
}
