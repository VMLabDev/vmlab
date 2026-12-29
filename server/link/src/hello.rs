//! The first bytes of a connection and the check of the version (sections 2.2
//! and 2.3 of the design). These forms never change, so that two builds of any
//! age can tell each other what is wrong.

use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};

use super::limits;
use super::mux::{Side, printable};

/// The versions of the protocol that this build speaks (C12): the frames, the
/// kinds of channels and their messages.
pub const LOWEST_VERSION: u16 = 1;
pub const HIGHEST_VERSION: u16 = 1;

const MAGIC: &[u8; 8] = b"VMLABSRV";

/// The first message of a client: 8 fixed bytes and the purpose.
pub const GREETING: usize = 9;

/// What a client wants from the port service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Connect,
    Pair,
    /// Of a newer client.
    Other(u8),
}

impl Purpose {
    pub fn greeting(self) -> [u8; GREETING] {
        let mut bytes = [0; GREETING];
        bytes[..8].copy_from_slice(MAGIC);
        bytes[8] = match self {
            Purpose::Connect => 1,
            Purpose::Pair => 2,
            Purpose::Other(other) => other,
        };
        bytes
    }

    /// `None` when this is no vmlab client.
    pub fn from_greeting(bytes: &[u8; GREETING]) -> Option<Self> {
        let purpose = bytes.strip_prefix(MAGIC)?;
        Some(match purpose[0] {
            1 => Purpose::Connect,
            2 => Purpose::Pair,
            other => Purpose::Other(other),
        })
    }
}

/// The answer of the port service, one byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Yes,
    NoLinkDaemon,
    TooMany,
    UnknownKey,
    UnknownPurpose,
    BadCode,
    PairedAlready,
    TooManyClients,
    /// Of a newer service.
    Other(u8),
}

impl Answer {
    const ALL: [Answer; 8] = [
        Answer::Yes,
        Answer::NoLinkDaemon,
        Answer::TooMany,
        Answer::UnknownKey,
        Answer::UnknownPurpose,
        Answer::BadCode,
        Answer::PairedAlready,
        Answer::TooManyClients,
    ];

    pub fn byte(self) -> u8 {
        match self {
            Answer::Yes => 0,
            Answer::NoLinkDaemon => 1,
            Answer::TooMany => 2,
            Answer::UnknownKey => 3,
            Answer::UnknownPurpose => 4,
            Answer::BadCode => 5,
            Answer::PairedAlready => 6,
            Answer::TooManyClients => 7,
            Answer::Other(byte) => byte,
        }
    }

    pub fn from_byte(byte: u8) -> Self {
        Self::ALL
            .into_iter()
            .find(|answer| answer.byte() == byte)
            .unwrap_or(Answer::Other(byte))
    }

    /// What the client tells its user (section 2.2 of the design). `None` for
    /// "yes".
    pub fn refusal(self) -> Option<&'static str> {
        Some(match self {
            Answer::Yes => return None,
            Answer::NoLinkDaemon => "The daemon of your account does not run on the server.",
            Answer::TooMany => "The server has too many connections. Try again later.",
            Answer::UnknownKey => {
                "This server does not know this machine. It was removed there, or the server was \
                 set up again. Pair it again."
            }
            Answer::UnknownPurpose => {
                "The server does not know this request. Update vmlab on the server."
            }
            Answer::BadCode => {
                "The code is wrong, too old or used. Run `vmlab server pair` on the server again."
            }
            Answer::PairedAlready => "This key is paired already.",
            Answer::TooManyClients => {
                "The account has too many clients. Remove a client on the server first: \
                 vmlab server remove <client>"
            }
            Answer::Other(_) => {
                "This vmlab does not know the answer of the server. Update vmlab on this machine."
            }
        })
    }
}

/// What client and link daemon tell each other first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hello {
    pub lowest: u16,
    pub highest: u16,
    /// The build of the side, for messages only.
    pub build: String,
    /// Says if a client is the same program as before (W3). The client has one,
    /// and the server has none.
    pub session: Option<[u8; 16]>,
}

impl Hello {
    /// The hello of this build.
    pub fn new(build: &str, session: Option<[u8; 16]>) -> Self {
        Self {
            lowest: LOWEST_VERSION,
            highest: HIGHEST_VERSION,
            build: build.to_owned(),
            session,
        }
    }

    /// With its length in front.
    pub fn encode(&self) -> Vec<u8> {
        let build = &self.build[..self.build.floor_char_boundary(usize::from(u8::MAX))];
        let mut content = Vec::new();
        content.extend_from_slice(&self.lowest.to_le_bytes());
        content.extend_from_slice(&self.highest.to_le_bytes());
        content.push(build.len() as u8);
        content.extend_from_slice(build.as_bytes());
        content.extend_from_slice(self.session.as_ref().map_or(&[], |s| &s[..]));
        let mut bytes = (content.len() as u16).to_le_bytes().to_vec();
        bytes.append(&mut content);
        bytes
    }

    /// Reads the content of the hello that `from` sent, without its length.
    pub fn parse(content: &[u8], from: Side) -> Option<Self> {
        let (lowest, rest) = content.split_first_chunk()?;
        let (highest, rest) = rest.split_first_chunk()?;
        let (len, rest) = rest.split_first()?;
        let (build, rest) = rest.split_at_checked(usize::from(*len))?;
        let hello = Self {
            lowest: u16::from_le_bytes(*lowest),
            highest: u16::from_le_bytes(*highest),
            build: printable(std::str::from_utf8(build).ok()?),
            session: match from {
                Side::Client => Some(rest.try_into().ok()?),
                Side::Server => rest.is_empty().then_some(None)?,
            },
        };
        (hello.lowest <= hello.highest).then_some(hello)
    }
}

/// Client and server have no version in common (C13). Both sides find it by
/// themselves, and both name the same side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mismatch {
    pub client_build: String,
    pub server_build: String,
    /// The side to update: the one whose highest version is the lower one.
    pub update: Side,
}

impl Mismatch {
    /// The text for the user of the client, who gave the server its name.
    pub fn message(&self, server: &str) -> String {
        let place = match self.update {
            Side::Client => "on this machine",
            Side::Server => "on the server",
        };
        format!(
            "This vmlab ({}) and the vmlab on the server \"{server}\" ({}) cannot talk to each \
             other.\nUpdate vmlab {place}.",
            self.client_build, self.server_build
        )
    }
}

/// The highest version that both sides speak.
pub fn common_version(client: &Hello, server: &Hello) -> Result<u16, Mismatch> {
    let highest = client.highest.min(server.highest);
    if highest >= client.lowest.max(server.lowest) {
        return Ok(highest);
    }
    Err(Mismatch {
        client_build: client.build.clone(),
        server_build: server.build.clone(),
        update: if client.highest < server.highest {
            Side::Client
        } else {
            Side::Server
        },
    })
}

#[derive(Debug, thiserror::Error)]
pub enum HelloError {
    #[error("the other side did not say its version in time")]
    Timeout,
    #[error("the other side did not say its version correctly")]
    Broken,
    #[error("the connection was lost: {0}")]
    Io(#[from] std::io::Error),
    /// [`Mismatch::message`] has the text for the user.
    #[error("the two vmlab have no version of the protocol in common")]
    Version(Mismatch),
}

/// Exchanges the hellos. Gives the version to speak and the hello of the other
/// side.
pub async fn exchange<S>(
    stream: &mut S,
    side: Side,
    own: &Hello,
) -> Result<(u16, Hello), HelloError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    exchange_within(stream, side, own, limits::HANDSHAKE_TIME).await
}

async fn exchange_within<S>(
    stream: &mut S,
    side: Side,
    own: &Hello,
    time: Duration,
) -> Result<(u16, Hello), HelloError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (from, other) = tokio::time::timeout(time, async {
        // Small enough for any socket buffer, so both sides can send first.
        stream.write_all(&own.encode()).await?;
        stream.flush().await?;
        let len = usize::from(stream.read_u16_le().await?);
        if len > limits::HELLO {
            return Err(HelloError::Broken);
        }
        let mut content = vec![0; len];
        stream.read_exact(&mut content).await?;
        let from = match side {
            Side::Client => Side::Server,
            Side::Server => Side::Client,
        };
        let hello = Hello::parse(&content, from).ok_or(HelloError::Broken)?;
        Ok((from, hello))
    })
    .await
    .map_err(|_| HelloError::Timeout)??;
    let version = match from {
        Side::Server => common_version(own, &other),
        Side::Client => common_version(&other, own),
    }
    .map_err(HelloError::Version)?;
    Ok((version, other))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hello(lowest: u16, highest: u16, build: &str) -> Hello {
        Hello {
            lowest,
            highest,
            build: build.into(),
            session: None,
        }
    }

    #[test]
    fn the_highest_common_version_is_taken() {
        let version = |a: (u16, u16), b: (u16, u16)| {
            common_version(&hello(a.0, a.1, "a"), &hello(b.0, b.1, "b")).ok()
        };
        assert_eq!(version((1, 1), (1, 1)), Some(1));
        assert_eq!(version((1, 3), (2, 5)), Some(3));
        assert_eq!(version((2, 5), (1, 3)), Some(3));
        assert_eq!(version((1, 2), (3, 4)), None);
    }

    #[test]
    fn the_message_names_the_side_to_update() {
        let old = hello(1, 2, "0.52.0");
        let new = hello(3, 4, "0.61.0");
        assert_eq!(
            common_version(&old, &new).unwrap_err().message("lab"),
            "This vmlab (0.52.0) and the vmlab on the server \"lab\" (0.61.0) cannot talk to each \
             other.\nUpdate vmlab on this machine."
        );
        assert_eq!(
            common_version(&new, &old).unwrap_err().message("lab"),
            "This vmlab (0.61.0) and the vmlab on the server \"lab\" (0.52.0) cannot talk to each \
             other.\nUpdate vmlab on the server."
        );
    }

    #[test]
    fn the_first_bytes_have_their_fixed_form() {
        assert_eq!(&Purpose::Connect.greeting(), b"VMLABSRV\x01");
        assert_eq!(&Purpose::Pair.greeting(), b"VMLABSRV\x02");
        for byte in 0..=u8::MAX {
            let mut greeting = *b"VMLABSRV\x00";
            greeting[8] = byte;
            let purpose = Purpose::from_greeting(&greeting).unwrap();
            assert_eq!(purpose.greeting(), greeting);
            assert_eq!(Answer::from_byte(byte).byte(), byte);
        }
        assert_eq!(Purpose::from_greeting(b"GET / HTT"), None);

        let client = Hello {
            session: Some([9; 16]),
            ..hello(1, 0x0203, "0.1")
        };
        let mut bytes = vec![24, 0, 1, 0, 3, 2, 3, b'0', b'.', b'1'];
        bytes.extend([9; 16]);
        assert_eq!(client.encode(), bytes);
        assert_eq!(Hello::parse(&bytes[2..], Side::Client), Some(client));
        assert_eq!(Hello::parse(&bytes[2..], Side::Server), None);
        assert_eq!(Hello::parse(&bytes[2..25], Side::Client), None);
        let server = hello(1, 1, "x\x1b[2J");
        let read = Hello::parse(&server.encode()[2..], Side::Server).unwrap();
        assert_eq!(read.build, "x\u{fffd}[2J");
        assert_eq!(
            Hello::parse(&hello(2, 1, "").encode()[2..], Side::Server),
            None
        );
    }

    #[test]
    fn each_refusal_says_what_to_do() {
        assert_eq!(Answer::Yes.refusal(), None);
        for (byte, part) in [
            (1, "does not run on the server"),
            (2, "Try again later"),
            (3, "Pair it again"),
            (4, "Update vmlab on the server"),
            (5, "wrong, too old or used"),
            (6, "paired already"),
            (7, "Remove a client on the server first"),
            (8, "Update vmlab on this machine"),
        ] {
            let text = Answer::from_byte(byte).refusal().unwrap();
            assert!(text.contains(part), "{byte}: {text}");
        }
    }

    #[test]
    fn the_longest_hello_fits_its_limit() {
        let long = Hello::new(&"ä".repeat(400), Some([1; 16]));
        let bytes = long.encode();
        assert!(bytes.len() - 2 <= limits::HELLO);
        assert!(Hello::parse(&bytes[2..], Side::Client).is_some());
    }

    #[tokio::test]
    async fn both_sides_agree_on_a_version_or_on_the_side_to_update() {
        let session = Some([5; 16]);
        let (mut a, mut b) = tokio::io::duplex(2048);
        let client = Hello::new("1", session);
        let server = Hello::new("2", None);
        let (at_client, at_server) = tokio::join!(
            exchange(&mut a, Side::Client, &client),
            exchange(&mut b, Side::Server, &server)
        );
        assert_eq!(at_client.unwrap(), (1, server));
        assert_eq!(at_server.unwrap(), (1, client));

        let (mut a, mut b) = tokio::io::duplex(2048);
        let client = Hello {
            session,
            ..hello(1, 1, "1")
        };
        let server = hello(2, 3, "2");
        let (at_client, at_server) = tokio::join!(
            exchange(&mut a, Side::Client, &client),
            exchange(&mut b, Side::Server, &server)
        );
        let (HelloError::Version(a), HelloError::Version(b)) =
            (at_client.unwrap_err(), at_server.unwrap_err())
        else {
            panic!("the versions fit");
        };
        assert_eq!(a, b);
        assert_eq!(a.update, Side::Client);
    }

    #[tokio::test(start_paused = true)]
    async fn a_hello_that_is_broken_or_does_not_come_ends_the_connection() {
        let own = Hello::new("1", None);
        let (mut a, mut b) = tokio::io::duplex(2048);
        b.write_all(&(limits::HELLO as u16 + 1).to_le_bytes())
            .await
            .unwrap();
        let result = exchange(&mut a, Side::Server, &own).await;
        assert!(matches!(result, Err(HelloError::Broken)));

        let (mut a, _b) = tokio::io::duplex(2048);
        let result = exchange(&mut a, Side::Server, &own).await;
        assert!(matches!(result, Err(HelloError::Timeout)));

        let (mut a, b) = tokio::io::duplex(2048);
        drop(b);
        let result = exchange(&mut a, Side::Server, &own).await;
        assert!(matches!(result, Err(HelloError::Io(_))));
    }
}
