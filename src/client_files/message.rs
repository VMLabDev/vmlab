//! The messages of a channel of the kind `files` (section 6.5 of
//! `docs/plans/server-mode/DESIGN.md`). The server asks, the client answers.
//!
//! They are bytes and not JSON, because the name of a file need not be text and
//! each access of a program can become a request. A number has its lowest byte
//! first. The content of a file is no part of a message: it follows the message
//! that has its length.

use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::path::{Path, PathBuf};

/// The content that one request or answer can have.
pub const CONTENT: usize = 1024 * 1024;

/// A path, or what a link says.
pub const PATH: usize = 4096;

/// A name in a folder.
const NAME: usize = 255;

/// What the lab file gives a path.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum Right {
    Read,
    /// Reading too.
    Write,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Time {
    pub seconds: i64,
    pub nanoseconds: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    File,
    Folder,
    Link,
    /// A socket, a pipe or a device. It is shown and never opened (F13).
    Socket,
    Pipe,
    CharacterDevice,
    BlockDevice,
}

impl FileKind {
    const ALL: [Self; 7] = [
        Self::File,
        Self::Folder,
        Self::Link,
        Self::Socket,
        Self::Pipe,
        Self::CharacterDevice,
        Self::BlockDevice,
    ];
}

/// What the client says of a file. It names no owner, because the server shows
/// its own account as the owner of all files (D9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Attributes {
    pub kind: FileKind,
    pub mode: u16,
    pub links: u32,
    pub size: u64,
    /// Of 512 bytes.
    pub blocks: u64,
    /// With `inode`, which file it is.
    pub device: u64,
    pub inode: u64,
    pub accessed: Time,
    pub modified: Time,
    pub changed: Time,
    /// Zero when the file system does not know it.
    pub created: Time,
}

/// A file by its path, or one that is open and can have lost its name (D11).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Path(PathBuf),
    Handle(u64),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct How {
    pub read: bool,
    pub write: bool,
    pub empty: bool,
    pub create: bool,
    /// Only a new one, with `create`.
    pub new: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Replace {
    Yes,
    No,
    /// Both names change their places.
    Exchange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    Now,
    At(Time),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Changes {
    pub size: Option<u64>,
    pub mode: Option<u16>,
    pub accessed: Option<When>,
    pub modified: Option<When>,
}

/// What the server can ask for. A path is absolute and the one of the client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// The list of allowed paths. It is only for good messages at the server
    /// (F11).
    Allowed,
    /// The lab in this folder is down, so the client can forget its paths (F9).
    /// `stamp` says which list the server means: a new one can be there already.
    Release {
        lab: PathBuf,
        stamp: u64,
    },
    Look(Target),
    List(PathBuf),
    ReadLink(PathBuf),
    Open {
        path: PathBuf,
        how: How,
        mode: u16,
    },
    Read {
        handle: u64,
        offset: u64,
        length: u32,
    },
    /// The content follows the message.
    Write {
        handle: u64,
        offset: u64,
        /// At the end of the file, wherever that is (D8).
        append: bool,
        length: u32,
    },
    Close(u64),
    Sync {
        handle: u64,
        /// Without the times of the file.
        content_only: bool,
    },
    SyncFolder(PathBuf),
    /// All of a file when it has at most this many bytes.
    Fetch {
        path: PathBuf,
        most: u32,
    },
    MakeFolder {
        path: PathBuf,
        mode: u16,
    },
    MakeLink {
        path: PathBuf,
        target: PathBuf,
    },
    /// Another name for the same file.
    AddName {
        from: PathBuf,
        to: PathBuf,
    },
    Remove(PathBuf),
    RemoveFolder(PathBuf),
    Rename {
        from: PathBuf,
        to: PathBuf,
        replace: Replace,
    },
    Change {
        target: Target,
        changes: Changes,
    },
    Space(PathBuf),
    /// The next content, or the next hole, from this place on.
    Seek {
        handle: u64,
        offset: u64,
        hole: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Space {
    pub block: u64,
    pub blocks: u64,
    pub free: u64,
    /// For the user of the client.
    pub available: u64,
    pub files: u64,
    pub free_files: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// The number that Linux has for the error.
    Error(u16),
    /// It is done, or the last part of a list was the one before.
    Done,
    /// Paths of one lab. More answers to the same request follow.
    Allowed {
        lab: PathBuf,
        stamp: u64,
        /// What `~` is at the client.
        home: PathBuf,
        paths: Vec<(PathBuf, Right)>,
    },
    Attributes(Attributes),
    /// A part of a list. More answers to the same request follow.
    Names(Vec<(OsString, Attributes)>),
    Link(PathBuf),
    Opened(u64, Attributes),
    /// The content follows the message.
    Content(u32),
    /// The same, or no content when the file is larger.
    Fetched(Attributes, Option<u32>),
    Space(Space),
    Offset(u64),
}

/// Builds a message.
struct Out(Vec<u8>);

impl Out {
    fn u8(&mut self, value: u8) {
        self.0.push(value);
    }

    fn u16(&mut self, value: u16) {
        self.0.extend(value.to_le_bytes());
    }

    fn u32(&mut self, value: u32) {
        self.0.extend(value.to_le_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.0.extend(value.to_le_bytes());
    }

    fn bytes(&mut self, bytes: &[u8]) {
        // Longer ones do not exist on Linux, and the reader refuses a cut one.
        let bytes = &bytes[..bytes.len().min(usize::from(u16::MAX))];
        self.u16(bytes.len() as u16);
        self.0.extend(bytes);
    }

    fn path(&mut self, path: &Path) {
        self.bytes(path.as_os_str().as_bytes());
    }

    fn time(&mut self, time: Time) {
        self.0.extend(time.seconds.to_le_bytes());
        self.u32(time.nanoseconds);
    }

    fn when(&mut self, when: Option<When>) {
        match when {
            None => self.u8(0),
            Some(When::Now) => self.u8(1),
            Some(When::At(time)) => {
                self.u8(2);
                self.time(time);
            }
        }
    }

    fn target(&mut self, target: &Target) {
        match target {
            Target::Path(path) => {
                self.u8(0);
                self.path(path);
            }
            Target::Handle(handle) => {
                self.u8(1);
                self.u64(*handle);
            }
        }
    }

    fn attributes(&mut self, of: &Attributes) {
        self.u8(of.kind as u8);
        self.u16(of.mode);
        self.u32(of.links);
        for value in [of.size, of.blocks, of.device, of.inode] {
            self.u64(value);
        }
        for time in [of.accessed, of.modified, of.changed, of.created] {
            self.time(time);
        }
    }
}

/// Takes a message apart. `None` means that it is broken.
struct In<'a>(&'a [u8]);

impl<'a> In<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(taken)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    fn u8(&mut self) -> Option<u8> {
        self.array::<1>().map(|[byte]| byte)
    }

    fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_le_bytes)
    }

    fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_le_bytes)
    }

    fn u64(&mut self) -> Option<u64> {
        self.array().map(u64::from_le_bytes)
    }

    fn flag(&mut self) -> Option<bool> {
        match self.u8()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    fn bytes(&mut self, most: usize) -> Option<&'a [u8]> {
        let length = usize::from(self.u16()?);
        (length <= most).then(|| self.take(length))?
    }

    fn path(&mut self) -> Option<PathBuf> {
        let bytes = self.bytes(PATH)?;
        Some(OsString::from_vec(bytes.to_vec()).into())
    }

    fn content(&mut self) -> Option<u32> {
        self.u32().filter(|length| *length as usize <= CONTENT)
    }

    fn time(&mut self) -> Option<Time> {
        Some(Time {
            seconds: self.array().map(i64::from_le_bytes)?,
            nanoseconds: self.u32().filter(|count| *count < 1_000_000_000)?,
        })
    }

    fn when(&mut self) -> Option<Option<When>> {
        Some(match self.u8()? {
            0 => None,
            1 => Some(When::Now),
            2 => Some(When::At(self.time()?)),
            _ => return None,
        })
    }

    fn target(&mut self) -> Option<Target> {
        Some(match self.u8()? {
            0 => Target::Path(self.path()?),
            1 => Target::Handle(self.u64()?),
            _ => return None,
        })
    }

    fn attributes(&mut self) -> Option<Attributes> {
        Some(Attributes {
            kind: *FileKind::ALL.get(usize::from(self.u8()?))?,
            mode: self.u16()?,
            links: self.u32()?,
            size: self.u64()?,
            blocks: self.u64()?,
            device: self.u64()?,
            inode: self.u64()?,
            accessed: self.time()?,
            modified: self.time()?,
            changed: self.time()?,
            created: self.time()?,
        })
    }

    /// Nothing may follow.
    fn end<T>(&self, value: T) -> Option<T> {
        self.0.is_empty().then_some(value)
    }
}

impl Request {
    /// The message. `number` comes back in each answer to it.
    #[allow(dead_code)] // The mount of the link daemon asks. So far the tests do.
    pub fn encode(&self, number: u64) -> Vec<u8> {
        let mut out = Out(Vec::with_capacity(64));
        out.u64(number);
        match self {
            Request::Allowed => out.u8(1),
            Request::Release { lab, stamp } => {
                out.u8(2);
                out.path(lab);
                out.u64(*stamp);
            }
            Request::Look(target) => {
                out.u8(3);
                out.target(target);
            }
            Request::List(path) => {
                out.u8(4);
                out.path(path);
            }
            Request::ReadLink(path) => {
                out.u8(5);
                out.path(path);
            }
            Request::Open { path, how, mode } => {
                out.u8(6);
                out.path(path);
                let bits = [how.read, how.write, how.empty, how.create, how.new];
                let bits = bits.into_iter().rev();
                out.u8(bits.fold(0, |all, bit| all << 1 | u8::from(bit)));
                out.u16(*mode);
            }
            Request::Read {
                handle,
                offset,
                length,
            } => {
                out.u8(7);
                out.u64(*handle);
                out.u64(*offset);
                out.u32(*length);
            }
            Request::Write {
                handle,
                offset,
                append,
                length,
            } => {
                out.u8(8);
                out.u64(*handle);
                out.u64(*offset);
                out.u8((*append).into());
                out.u32(*length);
            }
            Request::Close(handle) => {
                out.u8(9);
                out.u64(*handle);
            }
            Request::Sync {
                handle,
                content_only,
            } => {
                out.u8(10);
                out.u64(*handle);
                out.u8((*content_only).into());
            }
            Request::SyncFolder(path) => {
                out.u8(11);
                out.path(path);
            }
            Request::Fetch { path, most } => {
                out.u8(12);
                out.path(path);
                out.u32(*most);
            }
            Request::MakeFolder { path, mode } => {
                out.u8(13);
                out.path(path);
                out.u16(*mode);
            }
            Request::MakeLink { path, target } => {
                out.u8(14);
                out.path(path);
                out.path(target);
            }
            Request::AddName { from, to } => {
                out.u8(15);
                out.path(from);
                out.path(to);
            }
            Request::Remove(path) => {
                out.u8(16);
                out.path(path);
            }
            Request::RemoveFolder(path) => {
                out.u8(17);
                out.path(path);
            }
            Request::Rename { from, to, replace } => {
                out.u8(18);
                out.path(from);
                out.path(to);
                out.u8(*replace as u8);
            }
            Request::Change { target, changes } => {
                out.u8(19);
                out.target(target);
                out.u8(changes.size.is_some().into());
                changes.size.iter().for_each(|size| out.u64(*size));
                out.u8(changes.mode.is_some().into());
                changes.mode.iter().for_each(|mode| out.u16(*mode));
                out.when(changes.accessed);
                out.when(changes.modified);
            }
            Request::Space(path) => {
                out.u8(20);
                out.path(path);
            }
            Request::Seek {
                handle,
                offset,
                hole,
            } => {
                out.u8(21);
                out.u64(*handle);
                out.u64(*offset);
                out.u8((*hole).into());
            }
        }
        out.0
    }

    /// The request and its number. `None` when the message is broken.
    pub fn decode(message: &[u8]) -> Option<(u64, Self)> {
        let mut from = In(message);
        let number = from.u64()?;
        let request = match from.u8()? {
            1 => Request::Allowed,
            2 => Request::Release {
                lab: from.path()?,
                stamp: from.u64()?,
            },
            3 => Request::Look(from.target()?),
            4 => Request::List(from.path()?),
            5 => Request::ReadLink(from.path()?),
            6 => Request::Open {
                path: from.path()?,
                how: {
                    let bits = from.u8().filter(|bits| *bits < 1 << 5)?;
                    let bit = |place: u8| bits >> place & 1 == 1;
                    How {
                        read: bit(0),
                        write: bit(1),
                        empty: bit(2),
                        create: bit(3),
                        new: bit(4),
                    }
                },
                mode: from.u16()?,
            },
            7 => Request::Read {
                handle: from.u64()?,
                offset: from.u64()?,
                length: from.content()?,
            },
            8 => Request::Write {
                handle: from.u64()?,
                offset: from.u64()?,
                append: from.flag()?,
                length: from.content()?,
            },
            9 => Request::Close(from.u64()?),
            10 => Request::Sync {
                handle: from.u64()?,
                content_only: from.flag()?,
            },
            11 => Request::SyncFolder(from.path()?),
            12 => Request::Fetch {
                path: from.path()?,
                most: from.content()?,
            },
            13 => Request::MakeFolder {
                path: from.path()?,
                mode: from.u16()?,
            },
            14 => Request::MakeLink {
                path: from.path()?,
                target: from.path()?,
            },
            15 => Request::AddName {
                from: from.path()?,
                to: from.path()?,
            },
            16 => Request::Remove(from.path()?),
            17 => Request::RemoveFolder(from.path()?),
            18 => Request::Rename {
                from: from.path()?,
                to: from.path()?,
                replace: match from.u8()? {
                    0 => Replace::Yes,
                    1 => Replace::No,
                    2 => Replace::Exchange,
                    _ => return None,
                },
            },
            19 => Request::Change {
                target: from.target()?,
                changes: Changes {
                    size: match from.flag()? {
                        true => Some(from.u64()?),
                        false => None,
                    },
                    mode: match from.flag()? {
                        true => Some(from.u16()?),
                        false => None,
                    },
                    accessed: from.when()?,
                    modified: from.when()?,
                },
            },
            20 => Request::Space(from.path()?),
            21 => Request::Seek {
                handle: from.u64()?,
                offset: from.u64()?,
                hole: from.flag()?,
            },
            _ => return None,
        };
        from.end((number, request))
    }

    /// How many bytes follow the message.
    pub fn content(&self) -> usize {
        match self {
            Request::Write { length, .. } => *length as usize,
            _ => 0,
        }
    }
}

impl Answer {
    pub fn encode(&self, number: u64) -> Vec<u8> {
        let mut out = Out(Vec::with_capacity(128));
        out.u64(number);
        match self {
            Answer::Error(error) => {
                out.u8(0);
                out.u16(*error);
            }
            Answer::Done => out.u8(1),
            Answer::Allowed {
                lab,
                stamp,
                home,
                paths,
            } => {
                out.u8(2);
                out.path(lab);
                out.u64(*stamp);
                out.path(home);
                out.u32(paths.len() as u32);
                for (path, right) in paths {
                    out.path(path);
                    out.u8((*right == Right::Write).into());
                }
            }
            Answer::Attributes(attributes) => {
                out.u8(3);
                out.attributes(attributes);
            }
            Answer::Names(names) => {
                out.u8(4);
                out.u32(names.len() as u32);
                for (name, attributes) in names {
                    out.bytes(name.as_bytes());
                    out.attributes(attributes);
                }
            }
            Answer::Link(target) => {
                out.u8(5);
                out.path(target);
            }
            Answer::Opened(handle, attributes) => {
                out.u8(6);
                out.u64(*handle);
                out.attributes(attributes);
            }
            Answer::Content(length) => {
                out.u8(7);
                out.u32(*length);
            }
            Answer::Fetched(attributes, content) => {
                out.u8(8);
                out.attributes(attributes);
                out.u8(content.is_some().into());
                content.iter().for_each(|length| out.u32(*length));
            }
            Answer::Space(space) => {
                out.u8(9);
                for value in [
                    space.block,
                    space.blocks,
                    space.free,
                    space.available,
                    space.files,
                    space.free_files,
                ] {
                    out.u64(value);
                }
            }
            Answer::Offset(offset) => {
                out.u8(10);
                out.u64(*offset);
            }
        }
        out.0
    }

    /// The answer and the number of its request. `None` when the message is
    /// broken.
    #[allow(dead_code)] // As `Request::encode`.
    pub fn decode(message: &[u8]) -> Option<(u64, Self)> {
        let mut from = In(message);
        let number = from.u64()?;
        let answer = match from.u8()? {
            0 => Answer::Error(from.u16()?),
            1 => Answer::Done,
            2 => Answer::Allowed {
                lab: from.path()?,
                stamp: from.u64()?,
                home: from.path()?,
                paths: {
                    let count = from.u32()?;
                    let path = |_| {
                        let path = from.path()?;
                        let right = if from.flag()? {
                            Right::Write
                        } else {
                            Right::Read
                        };
                        Some((path, right))
                    };
                    (0..count).map(path).collect::<Option<_>>()?
                },
            },
            3 => Answer::Attributes(from.attributes()?),
            4 => {
                let count = from.u32()?;
                let name = |_| {
                    let name = from.bytes(NAME)?;
                    Some((OsString::from_vec(name.to_vec()), from.attributes()?))
                };
                Answer::Names((0..count).map(name).collect::<Option<_>>()?)
            }
            5 => Answer::Link(from.path()?),
            6 => Answer::Opened(from.u64()?, from.attributes()?),
            7 => Answer::Content(from.content()?),
            8 => Answer::Fetched(
                from.attributes()?,
                match from.flag()? {
                    true => Some(from.content()?),
                    false => None,
                },
            ),
            9 => Answer::Space(Space {
                block: from.u64()?,
                blocks: from.u64()?,
                free: from.u64()?,
                available: from.u64()?,
                files: from.u64()?,
                free_files: from.u64()?,
            }),
            10 => Answer::Offset(from.u64()?),
            _ => return None,
        };
        from.end((number, answer))
    }

    /// How many bytes follow the message.
    #[allow(dead_code)] // As `Request::encode`.
    pub fn content(&self) -> usize {
        match self {
            Answer::Content(length) | Answer::Fetched(_, Some(length)) => *length as usize,
            _ => 0,
        }
    }

    /// More answers to the same request follow this one.
    #[allow(dead_code)] // As `Request::encode`.
    pub fn is_part(&self) -> bool {
        matches!(self, Answer::Allowed { .. } | Answer::Names(_))
    }
}
