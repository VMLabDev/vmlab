//! The pairing: its code, both of its messages (section 2.2 of the design) and
//! the parts of the command that `vmlab server pair` prints (section 4).
//!
//! The forms of the messages never change, like those of [`super::hello`].

use std::fmt;
use std::net::IpAddr;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt as _};

use super::accounts::ClientNumber;
use super::key::{NoRandom, random};
use super::limits;
use super::mux::printable;

const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";

/// Characters in the text of a [`Code`]: 128 bits with 5 in each.
const CODE_TEXT: usize = 26;

/// The one-time code of a pairing (A1). It is a secret, so `Debug` hides it,
/// and only [`Code::reveal`] and the messages have it.
#[derive(Clone, PartialEq, Eq)]
pub struct Code([u8; 16]);

impl Code {
    pub fn new() -> Result<Self, NoRandom> {
        random().map(Self)
    }

    /// What the port service keeps of it.
    pub fn hash(&self) -> CodeHash {
        CodeHash(Sha256::digest(self.0).into())
    }

    /// The text for the command: 26 characters of base32, which no shell
    /// changes.
    pub fn reveal(&self) -> String {
        // Two zero bits behind the 128 fill the last character.
        let bits = u128::from_be_bytes(self.0);
        let digit = |n: usize| match n {
            25 => (bits << 2) & 31,
            n => (bits >> (123 - 5 * n)) & 31,
        };
        (0..CODE_TEXT)
            .map(|n| char::from(ALPHABET[digit(n) as usize]))
            .collect()
    }
}

impl fmt::Debug for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Code(..)")
    }
}

/// The text does not show what was read: it can be a code with one mistake.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("this is not a code of a pairing: it has 26 characters from a to z and 2 to 7")]
pub struct NotACode;

impl FromStr for Code {
    type Err = NotACode;

    fn from_str(text: &str) -> Result<Self, NotACode> {
        if text.len() != CODE_TEXT {
            return Err(NotACode);
        }
        let mut bits = 0u128;
        for (n, byte) in text.bytes().enumerate() {
            let digit = ALPHABET.iter().position(|b| *b == byte).ok_or(NotACode)? as u128;
            if n < 25 {
                bits = bits << 5 | digit;
            } else if digit & 3 == 0 {
                bits = bits << 3 | digit >> 2;
            } else {
                return Err(NotACode);
            }
        }
        Ok(Self(bits.to_be_bytes()))
    }
}

impl Serialize for Code {
    fn serialize<S: serde::Serializer>(&self, out: S) -> Result<S::Ok, S::Error> {
        out.serialize_str(&self.reveal())
    }
}

impl<'de> Deserialize<'de> for Code {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let text = String::deserialize(from)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// The SHA-256 of a [`Code`].
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct CodeHash([u8; 32]);

/// The name of a client, as it is in the pairing message: 1 to 64 bytes, and
/// no character that could change the lines of a terminal.
pub fn is_client_name(name: &str) -> bool {
    let steers = |c: char| {
        c.is_control()
            || matches!(
                c,
                '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}'
            )
            || matches!(c, '\u{2066}'..='\u{2069}')
    };
    (1..=limits::CLIENT_NAME).contains(&name.len()) && !name.contains(steers)
}

/// What the client sends behind the purpose "pair" (A3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingMessage {
    pub code: Code,
    /// The name for the client. See [`is_client_name`].
    pub name: String,
}

impl PairingMessage {
    /// With its length in front.
    pub fn encode(&self) -> Vec<u8> {
        let mut content = self.code.0.to_vec();
        push_text(&mut content, &self.name);
        with_length(content)
    }

    /// Reads the content without its length. `None` when it is broken.
    pub fn parse(content: &[u8]) -> Option<Self> {
        let (code, rest) = content.split_first_chunk()?;
        let (name, rest) = split_text(rest)?;
        (rest.is_empty() && is_client_name(name)).then(|| Self {
            code: Code(*code),
            name: name.to_owned(),
        })
    }

    /// Reads the message. The inner `None` is a broken one: nothing over the
    /// limit is read.
    pub async fn read(stream: &mut (impl AsyncRead + Unpin)) -> std::io::Result<Option<Self>> {
        let content = read_content(stream, limits::PAIRING_MESSAGE).await?;
        Ok(content.and_then(|content| Self::parse(&content)))
    }
}

/// What the port service sends behind the answer "yes" (A4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingAnswer {
    pub number: ClientNumber,
    /// The name of the account that the client belongs to now.
    pub account: String,
    /// The name that the server has for itself.
    pub server: String,
}

impl PairingAnswer {
    /// With its length in front.
    pub fn encode(&self) -> Vec<u8> {
        let mut content = self.number.0.to_vec();
        push_text(&mut content, &self.account);
        push_text(&mut content, &self.server);
        with_length(content)
    }

    /// Reads the content without its length. `None` when it is broken. The
    /// texts are safe to print.
    pub fn parse(content: &[u8]) -> Option<Self> {
        let (number, rest) = content.split_first_chunk()?;
        let (account, rest) = split_text(rest)?;
        let (server, rest) = split_text(rest)?;
        rest.is_empty().then(|| Self {
            number: ClientNumber(*number),
            account: printable(account),
            server: printable(server),
        })
    }

    pub async fn read(stream: &mut (impl AsyncRead + Unpin)) -> std::io::Result<Option<Self>> {
        let content = read_content(stream, limits::PAIRING_ANSWER).await?;
        Ok(content.and_then(|content| Self::parse(&content)))
    }
}

fn push_text(content: &mut Vec<u8>, text: &str) {
    let text = &text[..text.floor_char_boundary(usize::from(u8::MAX))];
    content.push(text.len() as u8);
    content.extend_from_slice(text.as_bytes());
}

fn split_text(bytes: &[u8]) -> Option<(&str, &[u8])> {
    let (len, rest) = bytes.split_first()?;
    let (text, rest) = rest.split_at_checked(usize::from(*len))?;
    Some((std::str::from_utf8(text).ok()?, rest))
}

fn with_length(mut content: Vec<u8>) -> Vec<u8> {
    let mut bytes = (content.len() as u16).to_le_bytes().to_vec();
    bytes.append(&mut content);
    bytes
}

/// `most` counts the two bytes of the length too.
async fn read_content(
    stream: &mut (impl AsyncRead + Unpin),
    most: usize,
) -> std::io::Result<Option<Vec<u8>>> {
    let len = usize::from(stream.read_u16_le().await?);
    if len + 2 > most {
        return Ok(None);
    }
    let mut content = vec![0; len];
    stream.read_exact(&mut content).await?;
    Ok(Some(content))
}

/// Where a client finds the server. Its text can stand in the command of a
/// shell as it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ServerAddress {
    /// A name or an IP address, without brackets.
    pub host: String,
    pub port: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("this is not the address of a server: it is a name or an IP address, and `:` with a port")]
pub struct NotAnAddress;

impl ServerAddress {
    /// Reads `host`, `host:port`, `[v6]:port` or an IPv6 address alone.
    pub fn read(text: &str, default_port: u16) -> Result<Self, NotAnAddress> {
        let v6 = |host: &str| host.parse::<std::net::Ipv6Addr>().is_ok();
        let port = |text: &str| match text.parse() {
            Ok(port) if port != 0 && text.bytes().all(|b| b.is_ascii_digit()) => Ok(port),
            _ => Err(NotAnAddress),
        };
        let (host, port) = if let Some(rest) = text.strip_prefix('[') {
            match rest.split_once(']').ok_or(NotAnAddress)? {
                (host, "") if v6(host) => (host, default_port),
                (host, rest) if v6(host) => {
                    (host, port(rest.strip_prefix(':').ok_or(NotAnAddress)?)?)
                }
                _ => return Err(NotAnAddress),
            }
        } else if v6(text) {
            (text, default_port)
        } else {
            let (host, port) = match text.split_once(':') {
                Some((host, text)) => (host, port(text)?),
                None => (text, default_port),
            };
            let word = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_');
            let good = (1..=253).contains(&host.len()) && host.bytes().all(word);
            if !good || host.starts_with(['-', '.']) {
                return Err(NotAnAddress);
            }
            (host, port)
        };
        Ok(Self {
            host: host.to_owned(),
            port,
        })
    }
}

impl From<(IpAddr, u16)> for ServerAddress {
    fn from((address, port): (IpAddr, u16)) -> Self {
        Self {
            host: address.to_canonical().to_string(),
            port,
        }
    }
}

impl TryFrom<String> for ServerAddress {
    type Error = NotAnAddress;

    fn try_from(text: String) -> Result<Self, NotAnAddress> {
        text.parse()
    }
}

impl From<ServerAddress> for String {
    fn from(address: ServerAddress) -> Self {
        address.to_string()
    }
}

impl FromStr for ServerAddress {
    type Err = NotAnAddress;

    fn from_str(text: &str) -> Result<Self, NotAnAddress> {
        Self::read(text, limits::PORT)
    }
}

impl fmt::Display for ServerAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.host.contains(':') {
            write!(f, "[{}]:{}", self.host, self.port)
        } else {
            write!(f, "{}:{}", self.host, self.port)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_reads_back_from_its_text_and_is_not_in_debug() {
        for bytes in [[0; 16], [0xff; 16], *b"0123456789abcdef"] {
            let code = Code(bytes);
            let text = code.reveal();
            assert_eq!(text.len(), CODE_TEXT);
            assert_eq!(text.parse(), Ok(code.clone()));
            assert_eq!(format!("{code:?}"), "Code(..)");
        }
        assert_eq!(Code([0xff; 16]).reveal(), "7".repeat(25) + "4");
        let text = Code::new().unwrap().reveal();
        assert_ne!(text, Code::new().unwrap().reveal());
        for bad in [
            "",
            &text[1..],
            &text.to_uppercase(),
            &format!("{text}a"),
            // Bits that belong to no byte.
            &format!("{}b", &text[..25]),
            &format!("1{}", &text[1..]),
        ] {
            let error = bad.parse::<Code>().unwrap_err();
            assert!(bad.is_empty() || !error.to_string().contains(bad));
        }
    }

    #[test]
    fn the_messages_have_their_fixed_form() {
        let message = PairingMessage {
            code: Code([7; 16]),
            name: "läp".into(),
        };
        let mut bytes = vec![21, 0];
        bytes.extend([7; 16]);
        bytes.extend([4, b'l', 0xc3, 0xa4, b'p']);
        assert_eq!(message.encode(), bytes);
        assert_eq!(PairingMessage::parse(&bytes[2..]), Some(message));

        let answer = PairingAnswer {
            number: ClientNumber([9; 16]),
            account: "al".into(),
            server: "lab".into(),
        };
        let mut bytes = vec![23, 0];
        bytes.extend([9; 16]);
        bytes.extend(b"\x02al\x03lab");
        assert_eq!(answer.encode(), bytes);
        assert_eq!(PairingAnswer::parse(&bytes[2..]), Some(answer));
        bytes[20] = 0x1b;
        let read = PairingAnswer::parse(&bytes[2..]).unwrap();
        assert_eq!(read.account, "a\u{fffd}");
    }

    #[test]
    fn a_broken_message_is_none() {
        let good = |name: &str| {
            let code = Code([7; 16]);
            let name = name.to_owned();
            PairingMessage { code, name }.encode()[2..].to_vec()
        };
        assert!(PairingMessage::parse(&good("a")).is_some());
        assert!(PairingMessage::parse(&good("a")[..17]).is_none());
        assert!(PairingMessage::parse(&[good("a"), vec![0]].concat()).is_none());
        for name in ["", "a\nb", "\u{202e}a", &"x".repeat(65)] {
            assert!(PairingMessage::parse(&good(name)).is_none(), "{name:?}");
        }
        let mut no_text = good("ab");
        no_text[17] = 0xff;
        assert!(PairingMessage::parse(&no_text).is_none());
    }

    #[tokio::test]
    async fn the_longest_messages_fit_their_limits_and_longer_ones_are_not_read() {
        let message = PairingMessage {
            code: Code([1; 16]),
            name: "x".repeat(limits::CLIENT_NAME),
        };
        let bytes = message.encode();
        assert_eq!(bytes.len(), limits::PAIRING_MESSAGE);
        let read = PairingMessage::read(&mut &bytes[..]).await.unwrap();
        assert_eq!(read, Some(message));
        let long = (limits::PAIRING_MESSAGE as u16 - 1).to_le_bytes();
        assert_eq!(PairingMessage::read(&mut &long[..]).await.unwrap(), None);

        let answer = PairingAnswer {
            number: ClientNumber([1; 16]),
            account: "a".repeat(300),
            server: "b".repeat(300),
        };
        let bytes = answer.encode();
        assert_eq!(bytes.len(), limits::PAIRING_ANSWER);
        let read = PairingAnswer::read(&mut &bytes[..]).await.unwrap().unwrap();
        assert_eq!((read.account.len(), read.server.len()), (255, 255));
        assert!(PairingAnswer::read(&mut &bytes[..100]).await.is_err());
    }

    #[test]
    fn an_address_reads_back_from_its_text() {
        for (text, host, port, shown) in [
            ("192.0.2.10", "192.0.2.10", 8655, "192.0.2.10:8655"),
            ("lab.example:9000", "lab.example", 9000, "lab.example:9000"),
            ("2001:db8::1", "2001:db8::1", 8655, "[2001:db8::1]:8655"),
            ("[2001:db8::1]", "2001:db8::1", 8655, "[2001:db8::1]:8655"),
            ("[2001:db8::1]:1", "2001:db8::1", 1, "[2001:db8::1]:1"),
        ] {
            let address: ServerAddress = text.parse().unwrap();
            assert_eq!((&*address.host, address.port), (host, port));
            assert_eq!(address.to_string(), shown);
            assert_eq!(shown.parse(), Ok(address));
        }
        for bad in [
            "",
            ":1",
            "a:",
            "a:0",
            "a:+1",
            "a:70000",
            "a:1:2",
            "a b",
            "a;b",
            "$(a)",
            "-a",
            "[::1",
            "[a]:1",
            "[::1]1",
            "fe80::1%eth0",
        ] {
            assert_eq!(bad.parse::<ServerAddress>(), Err(NotAnAddress), "{bad}");
        }
    }
}
