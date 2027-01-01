//! The file of the setting `sep_session` of a macOS machine (phase macos-m1,
//! card #3694): which fields the security chip of the machine gives for the
//! state of a user's session, in their order, and where the value of each
//! comes from. The user supplies it. vmlab ships none.
//!
//! One line is one field: its name and one of the words of [`Source`]. Empty
//! lines and lines that begin with `#` are left out. A value never stands in
//! the file, and one field must have the source [`Source::Locked`], which the
//! model computes.
//!
//! One line can have the word [`PASSWORD_LABEL`] in place of a source (card
//! #3759). It is no field: its name is the text that goes into the key with
//! which the guest packs a password for the credential manager.
//!
//! A line can also name a field of another answer, the one about a block of a
//! user's password (card #3859), with one of the words of [`BlockSource`]. Such
//! a name can be the same as one of a session.
//!
//! vmlab checks the file when it reads the lab, and vmlab-hv when it starts
//! the machine. No error, `Debug` text or log shows a word of the file: an
//! error names the line and the rule.

use std::fmt;
use std::io::Read as _;
use std::path::Path;

/// The most bytes of the file.
pub const MOST_BYTES: usize = 4096;
/// The most fields.
pub const MOST_FIELDS: usize = 32;
/// The most characters of a name.
pub const MOST_NAME: usize = 32;

/// The word of the line that names the label of a packed password.
pub const PASSWORD_LABEL: &str = "password-label";

/// Where the value of a field comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The number 0.
    Zero,
    /// 1 while the key bag of the session is locked, else 0.
    Locked,
    /// The state bits of the key bag of the session.
    State,
    /// 16 zero bytes.
    ZeroBytes,
}

impl Source {
    /// Each source and its word in the file.
    pub const WORDS: [(&str, Source); 4] = [
        ("zero", Source::Zero),
        ("locked", Source::Locked),
        ("state", Source::State),
        ("zero-bytes", Source::ZeroBytes),
    ];

    fn word(self) -> &'static str {
        let (word, _) = Self::WORDS[self as usize];
        word
    }
}

/// Where the value of a field comes from in the answer about a block that the
/// key store made for the password of a user: a verifier or an access token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockSource {
    /// Which of the two it is.
    Kind,
    /// The 16 bytes that name the block.
    Name,
    /// The 16 bytes of the user that it was made for.
    User,
    /// The number 0.
    Zero,
    /// 8 zero bytes.
    ZeroBytes,
}

impl BlockSource {
    /// Each source and its word in the file.
    pub const WORDS: [(&str, BlockSource); 5] = [
        ("block-kind", BlockSource::Kind),
        ("block-name", BlockSource::Name),
        ("block-user", BlockSource::User),
        ("block-zero", BlockSource::Zero),
        ("block-zero-bytes", BlockSource::ZeroBytes),
    ];

    fn word(self) -> &'static str {
        let (word, _) = Self::WORDS[self as usize];
        word
    }
}

/// The checked content of the file. Its `Debug` shows nothing of it.
#[derive(Clone, PartialEq, Eq)]
pub struct SepSession {
    fields: Vec<(String, Source)>,
    block_fields: Vec<(String, BlockSource)>,
    password_label: Option<String>,
}

impl fmt::Debug for SepSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SepSession([redacted])")
    }
}

/// The rule that a file breaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    Size,
    Text,
    Words,
    NameLength,
    NameCharacters,
    NameTwice,
    LabelTwice,
    Source,
    Fields,
    NoField,
    NoLocked,
}

/// Why a file is refused: the line, from 1, where one line is at fault, and
/// the rule. It has no word of the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bad {
    pub line: Option<usize>,
    pub rule: Rule,
}

impl fmt::Display for Bad {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(line) = self.line {
            write!(f, "line {line}: ")?;
        }
        match self.rule {
            Rule::Size => write!(f, "the file has at most {MOST_BYTES} bytes"),
            Rule::Text => f.write_str("the file is plain text"),
            Rule::Words => f.write_str("a line is a name, a space and a source"),
            Rule::NameLength => write!(f, "a name has at most {MOST_NAME} characters"),
            Rule::NameCharacters => f.write_str("a name has only the characters A-Z a-z 0-9 _ -"),
            Rule::NameTwice => f.write_str("a name is there only once"),
            Rule::LabelTwice => write!(f, "`{PASSWORD_LABEL}` is there only once"),
            Rule::Source => {
                let words = Source::WORDS.map(|(word, _)| word).join(", ");
                let blocks = BlockSource::WORDS.map(|(word, _)| word).join(", ");
                write!(f, "a source is one of {words}, {blocks}, {PASSWORD_LABEL}")
            }
            Rule::Fields => write!(f, "the file has at most {MOST_FIELDS} fields"),
            Rule::NoField => f.write_str("the file has at least one field"),
            Rule::NoLocked => f.write_str("one field of the file has the source `locked`"),
        }
    }
}

impl std::error::Error for Bad {}

impl SepSession {
    /// The fields in `bytes`, the content of a file.
    pub fn parse(bytes: &[u8]) -> Result<Self, Bad> {
        let whole = |rule| Bad { line: None, rule };
        if bytes.len() > MOST_BYTES {
            return Err(whole(Rule::Size));
        }
        let mut fields: Vec<(String, Source)> = Vec::new();
        let mut block_fields: Vec<(String, BlockSource)> = Vec::new();
        let mut password_label = None;
        for (index, line) in bytes.split(|byte| *byte == b'\n').enumerate() {
            let bad = |rule| Bad {
                line: Some(index + 1),
                rule,
            };
            let line = std::str::from_utf8(line).map_err(|_| bad(Rule::Text))?;
            if line.trim_start().starts_with('#') {
                continue;
            }
            let mut words = line.split_ascii_whitespace();
            let Some(name) = words.next() else {
                continue;
            };
            let (Some(source), None) = (words.next(), words.next()) else {
                return Err(bad(Rule::Words));
            };
            if !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
            {
                return Err(bad(Rule::NameCharacters));
            }
            if name.len() > MOST_NAME {
                return Err(bad(Rule::NameLength));
            }
            if source == PASSWORD_LABEL {
                if password_label.replace(name.to_string()).is_some() {
                    return Err(bad(Rule::LabelTwice));
                }
                continue;
            }
            let mut words = BlockSource::WORDS.into_iter();
            if let Some((_, source)) = words.find(|(word, _)| *word == source) {
                if block_fields.iter().any(|(other, _)| other == name) {
                    return Err(bad(Rule::NameTwice));
                }
                if block_fields.len() == MOST_FIELDS {
                    return Err(bad(Rule::Fields));
                }
                block_fields.push((name.to_string(), source));
                continue;
            }
            if fields.iter().any(|(other, _)| other == name) {
                return Err(bad(Rule::NameTwice));
            }
            let (_, source) = Source::WORDS
                .into_iter()
                .find(|(word, _)| *word == source)
                .ok_or(bad(Rule::Source))?;
            if fields.len() == MOST_FIELDS {
                return Err(bad(Rule::Fields));
            }
            fields.push((name.to_string(), source));
        }
        if fields.is_empty() {
            return Err(whole(Rule::NoField));
        }
        if !fields.iter().any(|(_, source)| *source == Source::Locked) {
            return Err(whole(Rule::NoLocked));
        }
        Ok(Self {
            fields,
            block_fields,
            password_label,
        })
    }

    /// Read and check the file at `path`. The error does not name the path.
    pub fn read(path: &Path) -> std::io::Result<Self> {
        // Only a regular file: a pipe would hold up whoever reads the lab.
        if !std::fs::metadata(path)?.is_file() {
            return Err(std::io::Error::other("it is not a file"));
        }
        let mut bytes = Vec::new();
        std::fs::File::open(path)?
            .take(MOST_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        Self::parse(&bytes).map_err(std::io::Error::other)
    }

    /// The fields in their order.
    pub fn fields(&self) -> impl Iterator<Item = (&str, Source)> {
        self.fields
            .iter()
            .map(|(name, source)| (name.as_str(), *source))
    }

    /// The fields of the answer about a block, in their order.
    pub fn block_fields(&self) -> impl Iterator<Item = (&str, BlockSource)> {
        self.block_fields
            .iter()
            .map(|(name, source)| (name.as_str(), *source))
    }

    /// Whether the file names a field for each [`BlockSource`]. With fewer of
    /// them the key store makes no block.
    pub fn has_block_fields(&self) -> bool {
        let mut words = BlockSource::WORDS.iter();
        words.all(|(_, source)| self.block_fields.iter().any(|(_, one)| one == source))
    }

    /// The label of a packed password, if the file has one.
    pub fn password_label(&self) -> Option<&str> {
        self.password_label.as_deref()
    }

    /// The fields and the label as a file has them, without comments: what
    /// vmlab keeps beside a disk.
    pub fn text(&self) -> String {
        let label = self.password_label.iter();
        let blocks = self.block_fields();
        self.fields()
            .map(|(name, source)| format!("{name} {}\n", source.word()))
            .chain(blocks.map(|(name, source)| format!("{name} {}\n", source.word())))
            .chain(label.map(|name| format!("{name} {PASSWORD_LABEL}\n")))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Each name in these tests is made up.
    const GOOD: &str =
        "# made up\nalpha zero\n\n  beta\tlocked \r\ngamma-1 state\nDelta_2 zero-bytes";

    fn refused(text: &str) -> (Option<usize>, Rule) {
        let bad = SepSession::parse(text.as_bytes()).unwrap_err();
        (bad.line, bad.rule)
    }

    #[test]
    fn a_file_gives_its_fields_in_their_order() {
        let session = SepSession::parse(GOOD.as_bytes()).unwrap();
        let fields: Vec<_> = session.fields().collect();
        assert_eq!(
            fields,
            [
                ("alpha", Source::Zero),
                ("beta", Source::Locked),
                ("gamma-1", Source::State),
                ("Delta_2", Source::ZeroBytes),
            ]
        );
        let text = session.text();
        assert!(!text.contains("made up"));
        assert_eq!(SepSession::parse(text.as_bytes()).unwrap(), session);
        for (at, (word, source)) in Source::WORDS.into_iter().enumerate() {
            assert_eq!((source as usize, source.word()), (at, word));
        }
    }

    /// Each rule, with the line at fault.
    #[test]
    fn a_file_that_breaks_a_rule_is_refused_with_its_line() {
        let long = "a".repeat(MOST_NAME);
        assert!(SepSession::parse(format!("{long} locked").as_bytes()).is_ok());
        assert_eq!(
            refused(&format!("x zero\n{long}a locked")),
            (Some(2), Rule::NameLength)
        );
        for bad in [
            "a.b locked",
            "\u{e9}t\u{e9} locked",
            "a\0 locked",
            "\"a\" locked",
        ] {
            assert_eq!(refused(bad), (Some(1), Rule::NameCharacters), "{bad:?}");
        }
        assert_eq!(refused("a zero\n\na locked"), (Some(3), Rule::NameTwice));
        assert_eq!(refused("a\nb locked"), (Some(1), Rule::Words));
        assert_eq!(refused("b locked\na zero zero"), (Some(2), Rule::Words));
        // No value stands in the file, for the locked state least of all.
        for source in ["0", "1", "unlocked", "Locked", "locked=0", "#"] {
            let line = format!("# x\na {source}");
            assert_eq!(refused(&line), (Some(2), Rule::Source), "{source}");
        }
        assert_eq!(refused("a zero\nb state"), (None, Rule::NoLocked));
        for empty in ["", "\n\n", "# a locked"] {
            assert_eq!(refused(empty), (None, Rule::NoField));
        }
        let mut many: String = (1..MOST_FIELDS).map(|n| format!("n{n} zero\n")).collect();
        many += "last locked\n";
        assert!(SepSession::parse(many.as_bytes()).is_ok());
        let line = Some(MOST_FIELDS + 1);
        assert_eq!(refused(&(many + "more zero")), (line, Rule::Fields));

        let mut full = format!("a locked\n#{}", "x".repeat(MOST_BYTES));
        full.truncate(MOST_BYTES);
        assert!(SepSession::parse(full.as_bytes()).is_ok());
        assert_eq!(refused(&(full + "x")), (None, Rule::Size));
        let bad = SepSession::parse(b"a locked\nb \xff").unwrap_err();
        assert_eq!((bad.line, bad.rule), (Some(2), Rule::Text));
    }

    /// The label is no field of a session, and a file can be without it.
    #[test]
    fn a_file_can_name_the_label_of_a_packed_password() {
        let session = SepSession::parse(b"made-up password-label\na locked").unwrap();
        assert_eq!(session.password_label(), Some("made-up"));
        assert_eq!(session.fields().count(), 1);
        assert_eq!(session.text(), "a locked\nmade-up password-label\n");
        assert_eq!(
            SepSession::parse(session.text().as_bytes()).as_ref(),
            Ok(&session)
        );
        let without = SepSession::parse(b"a locked").unwrap();
        assert_eq!(without.password_label(), None);
        assert_ne!(without, session);

        let two = "a locked\nb password-label\nc password-label";
        assert_eq!(refused(two), (Some(3), Rule::LabelTwice));
        assert_eq!(refused("b password-label"), (None, Rule::NoField));
        assert_eq!(
            refused("b.c password-label"),
            (Some(1), Rule::NameCharacters)
        );
    }

    /// The fields of a block are no fields of a session, and may have their
    /// names. A file can be without them.
    #[test]
    fn a_file_can_name_the_fields_of_a_block() {
        let text = "a locked\na block-kind\nb block-zero-bytes\n";
        let session = SepSession::parse(text.as_bytes()).unwrap();
        let fields: Vec<_> = session.block_fields().collect();
        let both = [("a", BlockSource::Kind), ("b", BlockSource::ZeroBytes)];
        assert_eq!(fields, both);
        assert_eq!(session.fields().count(), 1);
        assert_eq!(session.text(), text);
        assert!(!session.has_block_fields());
        let all: Vec<_> = BlockSource::WORDS
            .iter()
            .map(|(word, _)| format!("n-{word} {word}\n"))
            .collect();
        let has = |lines: &[String]| {
            let text = lines.concat() + "a locked\n";
            SepSession::parse(text.as_bytes())
                .unwrap()
                .has_block_fields()
        };
        assert!(has(&all));
        for at in 0..all.len() {
            let mut some = all.clone();
            some.remove(at);
            assert!(!has(&some), "without line {at}");
        }
        let without = SepSession::parse(b"a locked").unwrap();
        assert_eq!(without.block_fields().count(), 0);
        for (at, (word, source)) in BlockSource::WORDS.into_iter().enumerate() {
            assert_eq!((source as usize, source.word()), (at, word));
        }
        let twice = "a locked\nb block-kind\nb block-name";
        assert_eq!(refused(twice), (Some(3), Rule::NameTwice));
        assert_eq!(refused("b block-kind"), (None, Rule::NoField));
        let names = (0..MOST_FIELDS).map(|n| format!("n{n} block-zero\n"));
        let many = names.collect::<String>() + "a locked\n";
        assert!(SepSession::parse(many.as_bytes()).is_ok());
        let line = Some(MOST_FIELDS + 2);
        assert_eq!(refused(&(many + "b block-zero")), (line, Rule::Fields));
    }

    /// No error and no `Debug` text has a word of the file.
    #[test]
    fn nothing_of_the_file_is_shown() {
        let session = SepSession::parse(b"sesame locked").unwrap();
        assert_eq!(format!("{session:?}"), "SepSession([redacted])");
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("file");
        for text in [
            "sesame",
            "sesame! locked",
            "sesame sesame",
            "sesame zero",
            "sesame zero\nsesame locked",
        ] {
            std::fs::write(&path, text).unwrap();
            let error = SepSession::read(&path).unwrap_err();
            for shown in [format!("{error}"), format!("{error:?}")] {
                assert!(!shown.contains("sesame"), "{shown}");
            }
        }
        let error = |path: &Path| SepSession::read(path).unwrap_err().to_string();
        std::fs::write(&path, "a zero\nb never").unwrap();
        assert_eq!(
            error(&path),
            "line 2: a source is one of zero, locked, state, zero-bytes, block-kind, block-name, \
             block-user, block-zero, block-zero-bytes, password-label"
        );
        std::fs::write(&path, "a locked\n".repeat(MOST_BYTES)).unwrap();
        assert_eq!(error(&path), "the file has at most 4096 bytes");
        assert_eq!(error(folder.path()), "it is not a file");
        std::fs::write(&path, GOOD).unwrap();
        assert!(SepSession::read(&path).is_ok());
    }
}
