//! The build manifest of a macOS restore image (`BuildManifest.plist`, phase
//! macos-m1, card #3258): which file of the image a board boots, by the key
//! of its build identities, and the digest that Apple recorded for it.
//!
//! The boot set of 13.5 is a table in [`super::macos`]. A later version
//! needs none: the image names its files here, each with a digest, so
//! nothing of its content is in the repository and a changed file is still
//! refused by its name.
//!
//! The file is an XML property list. This reads the subset that Apple's
//! tools write (`plutil -convert xml1`): `dict`, `array`, `key`, `string`,
//! `data`, `integer`, `real`, `date`, `true` and `false`.

use std::collections::BTreeMap;

use anyhow::{Context, Result, bail, ensure};

/// The member of a restore image that holds the build manifest.
pub const MEMBER: &str = "BuildManifest.plist";
/// The most bytes of a build manifest that are read. The one of 27.3.1 has
/// 36,513,175 (card #3258), for 198 build identities.
pub const MAX: u64 = 128 << 20;
/// The deepest nesting that is read.
const DEPTH: usize = 32;

/// One value of a property list. A number and a date keep their text.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Value {
    Dict(BTreeMap<String, Value>),
    Array(Vec<Value>),
    Text(String),
    Data(Vec<u8>),
    Bool(bool),
}

impl Value {
    fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Dict(d) => d.get(key),
            _ => None,
        }
    }

    fn text(&self) -> Option<&str> {
        match self {
            Value::Text(t) => Some(t),
            _ => None,
        }
    }
}

/// The tokens of the XML text: a tag without its brackets, and the text
/// before the next tag.
struct Reader<'a> {
    rest: &'a str,
}

impl<'a> Reader<'a> {
    /// The next tag that is no comment, declaration or document type.
    fn tag(&mut self) -> Result<&'a str> {
        loop {
            let at = self.rest.find('<').context("the property list is cut")?;
            let rest = &self.rest[at + 1..];
            let close = if rest.starts_with("!--") { "-->" } else { ">" };
            let end = rest.find(close).context("a tag is not closed")?;
            self.rest = &rest[end + close.len()..];
            if !rest.starts_with(['!', '?']) {
                return Ok(rest[..end].trim());
            }
        }
    }

    /// The text up to the closing tag of `name`.
    fn text(&mut self, name: &str) -> Result<&'a str> {
        let at = self.rest.find('<').context("the property list is cut")?;
        let text = &self.rest[..at];
        self.rest = &self.rest[at..];
        let tag = self.tag()?;
        ensure!(
            tag.strip_prefix('/') == Some(name),
            "<{name}> holds <{tag}>"
        );
        Ok(text)
    }

    /// The value that the tag `tag` opens.
    fn value(&mut self, tag: &str, depth: usize) -> Result<Value> {
        ensure!(depth < DEPTH, "nested deeper than {DEPTH}");
        Ok(match tag {
            "dict" => {
                let mut dict = BTreeMap::new();
                loop {
                    match self.tag()? {
                        "/dict" => break Value::Dict(dict),
                        "key" => {
                            let key = unescape(self.text("key")?)?;
                            let tag = self.tag()?;
                            let value = self.value(tag, depth + 1)?;
                            ensure!(!dict.contains_key(&key), "the key {key:?} is there twice");
                            dict.insert(key, value);
                        }
                        other => bail!("<{other}> in a dict where a key is"),
                    }
                }
            }
            "array" => {
                let mut array = Vec::new();
                loop {
                    match self.tag()? {
                        "/array" => break Value::Array(array),
                        tag => array.push(self.value(tag, depth + 1)?),
                    }
                }
            }
            "string" | "integer" | "real" | "date" => Value::Text(unescape(self.text(tag)?)?),
            "data" => {
                let text: String = self.text(tag)?.split_whitespace().collect();
                Value::Data(
                    vmlab_hv_firmware::apple::udif::base64(&text)
                        .map_err(|e| anyhow::anyhow!("a data value: {e}"))?,
                )
            }
            "dict/" => Value::Dict(BTreeMap::new()),
            "array/" => Value::Array(Vec::new()),
            "string/" => Value::Text(String::new()),
            "data/" => Value::Data(Vec::new()),
            "true/" => Value::Bool(true),
            "false/" => Value::Bool(false),
            other => bail!("<{other}> is no value that is read"),
        })
    }
}

/// `text` with XML's five named entities replaced.
fn unescape(text: &str) -> Result<String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let end = rest[at..].find(';').context("an entity is not closed")? + at;
        out.push(match &rest[at + 1..end] {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            other => bail!("the entity &{other}; is not read"),
        });
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// A file that the build manifest selects for a board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selected {
    /// The path of the file in the restore image.
    pub member: String,
    /// The SHA-384 of the file.
    pub digest: [u8; 48],
}

/// What the build manifest selects for one board: each key with its file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Board {
    device_class: String,
    files: BTreeMap<String, Vec<Selected>>,
}

impl Board {
    /// The files of the board `device_class` (`j274ap`) in the build
    /// manifest `xml`. A key without a path or a SHA-384 selects no file
    /// and is left out.
    pub fn read(xml: &str, device_class: &str) -> Result<Board> {
        let mut reader = Reader { rest: xml };
        let tag = reader.tag()?;
        ensure!(
            tag == "plist" || tag.starts_with("plist "),
            "the build manifest is no XML property list"
        );
        let tag = reader.tag()?;
        let root = reader.value(tag, 0)?;
        let Some(Value::Array(identities)) = root.get("BuildIdentities") else {
            bail!("the build manifest has no BuildIdentities");
        };
        let mut files: BTreeMap<String, Vec<Selected>> = BTreeMap::new();
        let mut found = false;
        for identity in identities {
            let class = identity.get("Info").and_then(|i| i.get("DeviceClass"));
            if class.and_then(Value::text) != Some(device_class) {
                continue;
            }
            found = true;
            let Some(Value::Dict(manifest)) = identity.get("Manifest") else {
                bail!("a build identity of {device_class} has no Manifest");
            };
            for (key, entry) in manifest {
                let path = entry.get("Info").and_then(|i| i.get("Path"));
                let (Some(Value::Text(member)), Some(Value::Data(digest))) =
                    (path, entry.get("Digest"))
                else {
                    continue;
                };
                let Ok(digest) = <[u8; 48]>::try_from(digest.as_slice()) else {
                    continue;
                };
                let one = Selected {
                    member: member.clone(),
                    digest,
                };
                let all = files.entry(key.clone()).or_default();
                if !all.contains(&one) {
                    all.push(one);
                }
            }
        }
        ensure!(
            found,
            "the build manifest has no build identity of {device_class}"
        );
        Ok(Board {
            device_class: device_class.into(),
            files,
        })
    }

    /// Whether a build identity of the board selects a file for `key`.
    pub fn has(&self, key: &str) -> bool {
        self.files.contains_key(key)
    }

    /// The one file that the board's build identities select for `key`. An
    /// erase, an update and an install of macOS are identities of their
    /// own, and where they differ no choice is made for the user.
    pub fn file(&self, key: &str) -> Result<&Selected> {
        match self.files.get(key).map(Vec::as_slice) {
            None | Some([]) => bail!(
                "the build manifest selects no {key} for {}",
                self.device_class
            ),
            Some([one]) => Ok(one),
            Some(several) => bail!(
                "the build identities of {} select {} different files for {key}",
                self.device_class,
                several.len()
            ),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Standard base64 with padding, for made-up digests.
    pub(crate) fn base64(bytes: &[u8]) -> String {
        const SET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        bytes
            .chunks(3)
            .map(|c| {
                let n = c.iter().fold(0u32, |n, b| (n << 8) | u32::from(*b)) << (8 * (3 - c.len()));
                (0..4)
                    .map(|i| {
                        if i > c.len() {
                            '='
                        } else {
                            char::from(SET[(n >> (18 - 6 * i)) as usize & 63])
                        }
                    })
                    .collect::<String>()
            })
            .collect()
    }

    /// A file of a made-up build manifest: its key, path and digest.
    type MadeUpFile<'a> = (&'a str, &'a str, Vec<u8>);

    /// A made-up build manifest: each identity by its device class and its
    /// files.
    pub(crate) fn made_up(identities: &[(&str, Vec<MadeUpFile>)]) -> String {
        let mut xml = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD \
             PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist \
             version=\"1.0\">\n<dict>\n<key>BuildIdentities</key>\n<array>\n",
        );
        for (class, files) in identities {
            xml.push_str("<dict><key>Info</key><dict><key>DeviceClass</key><string>");
            xml.push_str(class);
            xml.push_str("</string><key>A &amp; B</key><true/></dict><key>Manifest</key><dict>");
            for (key, path, digest) in files {
                xml.push_str(&format!(
                    "<key>{key}</key><dict><key>Digest</key><data>\n\t{}\n\t</data><key>Info</key>\
                     <dict><key>Path</key><string>{path}</string><key>N</key><integer>1</integer>\
                     <key>E</key><array/></dict></dict>",
                    base64(digest)
                ));
            }
            // A key that selects no file, as `ftap` in the real ones.
            xml.push_str("<key>ftap</key><dict><key>Info</key><dict/></dict></dict></dict>\n");
        }
        xml.push_str("</array><!-- a <comment> --></dict>\n</plist>\n");
        xml
    }

    #[test]
    fn the_files_of_a_board_are_read_from_its_identities_only() {
        let xml = made_up(&[
            ("j999ap", vec![("KernelCache", "other", vec![9; 48])]),
            (
                "j274ap",
                vec![
                    ("KernelCache", "kernel", (0..48).collect()),
                    ("SEP", "sep", vec![2; 48]),
                    ("Short", "short", vec![3; 20]),
                ],
            ),
            (
                "j274ap",
                vec![("KernelCache", "kernel", (0..48).collect::<Vec<u8>>())],
            ),
        ]);
        let board = Board::read(&xml, "j274ap").unwrap();
        let kernel = board.file("KernelCache").unwrap();
        assert_eq!(kernel.member, "kernel");
        assert!(kernel.digest.iter().copied().eq(0..48));
        assert_eq!(board.file("SEP").unwrap().member, "sep");
        for key in ["ftap", "Short", "OS"] {
            assert!(!board.has(key), "{key}");
            let err = format!("{:#}", board.file(key).unwrap_err());
            assert!(err.contains(key) && err.contains("j274ap"), "{err}");
        }
        let err = format!("{:#}", Board::read(&xml, "j1ap").unwrap_err());
        assert!(err.contains("j1ap"), "{err}");
    }

    #[test]
    fn identities_that_select_different_files_are_refused_by_the_key() {
        let xml = made_up(&[
            ("j274ap", vec![("OS", "a", vec![1; 48])]),
            ("j274ap", vec![("OS", "b", vec![1; 48])]),
        ]);
        let err = Board::read(&xml, "j274ap")
            .unwrap()
            .file("OS")
            .unwrap_err()
            .to_string();
        assert!(err.contains("2 different files for OS"), "{err}");
    }

    #[test]
    fn a_text_that_is_no_property_list_is_refused() {
        let good = made_up(&[("j274ap", vec![("OS", "a", vec![1; 48])])]);
        let deep = format!("<plist>{}", "<array>".repeat(DEPTH + 1));
        for bad in [
            "",
            "bplist00",
            "<plist><dict><string>x</string></dict></plist>",
            "<plist><dict><key>a</key><what/></dict></plist>",
            "<plist><dict><key>a</key><string>&bad;</string></dict></plist>",
            "<plist><dict><key>a</key><string>b<true/></string></dict></plist>",
            "<plist><dict><key>a</key><true/><key>a</key><true/></dict></plist>",
            "<plist><dict/></plist>",
            &good[..good.len() / 2],
            &deep,
        ] {
            assert!(Board::read(bad, "j274ap").is_err(), "{bad}");
        }
    }
}
