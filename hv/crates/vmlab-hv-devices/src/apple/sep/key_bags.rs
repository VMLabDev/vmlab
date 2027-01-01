//! The key bags of the SEP model's key store (card #3678; F3, F4a and F4b of
//! `card-3037.md`): a first login makes a bag from the user's password, and
//! the next login loads it and unlocks it with the same password.
//!
//! **Sources.** The life of a bag (make, save, load, set as the user's
//! session, unlock, unload) and the names of the bits of its state: Apple's
//! published `securityd_service` and `tests/secdmockaks` of
//! `Security-60420.140.26`. The statuses: the trace of a real SEP in
//! `card-3037.md`, section 4. The versions, sizes and places are those of the
//! requests that our own 27.3.1 boots send and of the answers that they go on
//! with (TR, `card-3678.md`).
//!
//! **What is ours (mark D).** The block of a bag ([`Block`]): the guest stores
//! it and gives it back, and reads nothing in it. The class keys in it are
//! sealed with AES-256-GCM under a key made of the password (PBKDF2) and of
//! the machine's root key, and the whole block has an HMAC under the root key.
//! So a block of another machine, or a changed one, is refused.
//!
//! **The keys of the keychain** (card #3704). [`WRAP`] seals a key of the
//! guest under a class key of a bag, and [`UNWRAP`] gives it back. The guest
//! stores what is sealed. The sizes and places are those of the trace of a
//! real SEP in `card-3037.md`, section 4, "Keys". A key of the classes that
//! need the unlocked user is there only while the bag is unlocked.
//!
//! **What the machine keeps** ([`State`]): one file of mode 600 with the root
//! key, and for each bag its generation and the count of wrong passwords since
//! the last right one. It goes with the disk: a disk without its file has no
//! bag that opens.
//!
//! **Rules.** Nothing is unlocked by default, and nothing that is loaded or
//! unlocked outlives a reset. A wrong password is counted before it is tried,
//! and the count is on its way into the file then: a host that loses its power
//! in that moment can lose it.
//! A request is answered on the thread of the virtual CPU that sends it, and
//! the guest's spinlocks give up after 125 ms (stop G2370). So no request
//! waits for the host's disk: a thread of its own writes the file
//! ([`Writer`]), and [`ROUNDS`] is small.
//! A form of a request that is not built fails ([`Bad::NotBuilt`]) and is
//! named once: no "done" for something that was not done (D5 of
//! `card-3021.md`). No secret goes into a log or an error, and each is cleared
//! from memory after its use.

#[cfg(test)]
mod tests;
// The fuzz target takes this file by its path, so the place has to be named.
#[path = "key_bags/verifiers.rs"]
pub mod verifiers;

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use aes_gcm::aead::rand_core::RngCore as _;
use aes_gcm::aead::{AeadInPlace as _, OsRng};
use aes_gcm::{Aes256Gcm, KeyInit as _, Nonce, Tag};
use aes_kw::KekAes256;
use hmac::{Hmac, Mac as _};
use sha2::{Digest as _, Sha256};
use vmlab_hv_proto::sep_session::{BlockSource, SepSession, Source};
use zeroize::{Zeroize as _, Zeroizing};

use super::credentials::{Credentials, Handle};
use super::key_store::{BODY, Bad, Request};

/// The commands of a bag's life (TR, `card-3037.md` section 4).
pub const MAKE: u8 = 0x01;
pub const SAVE: u8 = 0x02;
pub const LOAD: u8 = 0x03;
pub const SESSION_STATE: u8 = 0x04;
pub const UNLOAD: u8 = 0x05;
pub const NAME: u8 = 0x06;
pub const WRAP: u8 = 0x08;
pub const SET_SESSION: u8 = 0x0d;
pub const UNLOCK: u8 = 0x18;
pub const EXTENDED_STATE: u8 = 0x19;
pub const CHECK: u8 = 0x21;
pub const UNWRAP: u8 = 0x45;

/// The version in which 27.3.1 sends `command` (TR, our boots). No other one
/// is built. `None`: it is none of a bag's life.
pub fn version(command: u8) -> Option<u32> {
    Some(match command {
        MAKE => 4,
        SAVE | SESSION_STATE | SET_SESSION | CHECK => 1,
        LOAD | UNLOAD | NAME | WRAP | UNLOCK | EXTENDED_STATE | UNWRAP => 0,
        verifiers::NEW
        | verifiers::CHECK
        | verifiers::CHANGE
        | verifiers::TOKEN
        | verifiers::SIZE
        | verifiers::STATE => 0,
        _ => return None,
    })
}

/// The statuses of a refusal (TR, `card-3037.md` section 4).
pub const FAILED: u8 = 0xff;
pub const NO_SESSION: u8 = 0xfd;
pub const WRONG_SECRET: u8 = 0xfb;

/// No key for the class while the bag is locked.
pub const NO_PERMISSION: u8 = 0xfe;
/// A wrapped key that this bag and class did not make, or that was changed.
pub const NOT_OURS: u8 = 0xed;

/// The bits of a bag's state. No text gives their values: with these the
/// logins of our boots go on.
pub const LOCKED: u32 = 1;
pub const NO_SECRET: u32 = 1 << 1;
pub const UNLOCKED_SINCE_BOOT: u32 = 1 << 2;

/// What [`SESSION_STATE`] and [`UNLOCK`] are to do (TR, our boots): the guest
/// gives the password with 0, and nothing with the other one. No boot has
/// shown another form, so none is built: a lock among them, which fails.
const DO_UNLOCK: u32 = 0;
const DO_ASK: u32 = u32::MAX;

/// The rounds of PBKDF2 for a new bag: about 6 ms of one host CPU, measured
/// in our boots as 30 ms for 100 000. Who guesses passwords without the guest
/// needs the state file with the root key first.
pub const ROUNDS: u32 = 20_000;
/// The most handles and sessions at one time, and the most bags that the file
/// of a machine keeps: a guest cannot fill the host's memory or disk.
pub const MOST_HANDLES: usize = 64;
pub const MOST_BAGS: usize = 256;

/// The class keys of a bag, one for each of the four protection classes of
/// `bsd/sys/cprotect.h` of XNU, A to D.
const KEYS: usize = 4 * 32;
type Keys = Zeroizing<[u8; KEYS]>;
type HmacSha256 = Hmac<Sha256>;

/// The key that [`WRAP`] takes, and what it gives for it: 8 bytes more, with
/// which a change shows (RFC 3394, and the text at `ks_crypt` in Apple's
/// published `SecKeybagSupport.c` of `Security-60420.140.26`).
const PLAIN: usize = 32;
const WRAPPED: usize = PLAIN + 8;
/// The handle that stands for no user's bag: our boots of 27.3.1 wrap keys
/// with it before the first login, for the classes [`SYSTEM_CLASSES`] alone
/// (TR). Its keys come from the machine's root key, and no password protects
/// them.
const SYSTEM: i32 = -6;
const SYSTEM_CLASSES: std::ops::RangeInclusive<u32> = 10..=11;

/// Why a command failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fail {
    /// With this status, which the guest expects.
    Status(u8),
    /// The request is not good, or not built: [`FAILED`], named once.
    Bad(Bad),
}

impl From<Bad> for Fail {
    fn from(bad: Bad) -> Self {
        Self::Bad(bad)
    }
}

fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    OsRng.fill_bytes(&mut bytes);
    bytes
}

/// What the machine keeps of one bag.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Record {
    name: [u8; 16],
    /// A block of another generation is refused.
    generation: u64,
    /// Wrong passwords since the last right one.
    wrong: u32,
    /// The user of a verifier. A bag has none here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    user: Option<[u8; 16]>,
}

/// What the machine keeps.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    version: u32,
    root_key: [u8; 32],
    /// The bag that was made or unlocked last is the last one.
    bags: Vec<Record>,
    /// The verifiers of the users' passwords ([`verifiers`]). A file without
    /// one reads as before, by an older vmlab-hv too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    verifiers: Vec<Record>,
}

impl Drop for State {
    fn drop(&mut self) {
        self.root_key.zeroize();
    }
}

impl State {
    const VERSION: u32 = 1;

    fn new() -> Self {
        Self {
            version: Self::VERSION,
            root_key: random(),
            bags: Vec::new(),
            verifiers: Vec::new(),
        }
    }

    /// A key of its own for each `purpose`, from the root key.
    fn key(&self, purpose: &[u8]) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(
            mac(&self.root_key, &[purpose])
                .finalize()
                .into_bytes()
                .into(),
        )
    }

    fn record(&mut self, name: &[u8; 16]) -> Option<&mut Record> {
        let mut records = self.bags.iter_mut().chain(&mut self.verifiers);
        records.find(|record| record.name == *name)
    }

    /// Note that the right password came for `name`: no wrong one since then.
    fn unlocked(&mut self, name: &[u8; 16]) {
        if let Some(record) = self.record(name) {
            record.wrong = 0;
        }
        if let Some(at) = self.bags.iter().position(|bag| bag.name == *name) {
            self.bags[at..].rotate_left(1);
        }
    }

    fn load(path: &Path) -> std::io::Result<Self> {
        let text = Zeroizing::new(std::fs::read(path)?);
        // The error of serde can quote the text, which has the root key.
        serde_json::from_slice::<Self>(&text)
            .ok()
            .filter(|state| state.version == Self::VERSION)
            .ok_or_else(|| std::io::Error::other("it is no key store state of this version"))
    }

    fn text(&self) -> Text {
        Zeroizing::new(serde_json::to_vec(self).expect("numbers and bytes"))
    }
}

/// The state as the file has it, with the root key.
type Text = Zeroizing<Vec<u8>>;

/// Replace the file at `path` with `text` in one step, readable by its owner
/// only. The sync comes last: whoever reads the file has the new text at
/// once, and only a host that loses its power can lose it.
fn save(path: &Path, text: &Text) -> std::io::Result<()> {
    let folder = path.parent().unwrap_or(Path::new("."));
    // A temporary file has mode 600 from the start.
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(text)?;
    let file = file.persist(path).map_err(|error| error.error)?;
    file.sync_all()?;
    std::fs::File::open(folder)?.sync_all()
}

/// The thread that writes the state file, so that no request waits for it.
struct Writer {
    shared: Arc<(Mutex<Work>, Condvar)>,
    thread: Option<std::thread::JoinHandle<()>>,
}

#[derive(Default)]
struct Work {
    /// The newest state that is not written. An older one is not needed.
    next: Option<Text>,
    writes: bool,
    /// The last write failed.
    failed: bool,
    closed: bool,
}

fn hold(work: &Mutex<Work>) -> MutexGuard<'_, Work> {
    work.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Writer {
    fn new(path: PathBuf) -> std::io::Result<Self> {
        let shared = Arc::new((Mutex::new(Work::default()), Condvar::new()));
        let work = shared.clone();
        let thread = std::thread::Builder::new()
            .name("sep-state".into())
            .spawn(move || Self::run(&path, &work))?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    fn run(path: &Path, (work, changed): &(Mutex<Work>, Condvar)) {
        let mut held = hold(work);
        loop {
            let Some(text) = held.next.take() else {
                if held.closed {
                    return;
                }
                held = changed
                    .wait(held)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                continue;
            };
            held.writes = true;
            drop(held);
            let result = save(path, &text);
            if let Err(error) = &result {
                log::warn!("apple/sep: the state of the key store is not kept: {error}");
            }
            held = hold(work);
            held.writes = false;
            held.failed = result.is_err();
            changed.notify_all();
        }
    }

    /// Have `text` written. `false`: the last write failed.
    fn write(&self, text: Text) -> bool {
        let (work, changed) = &*self.shared;
        let mut held = hold(work);
        held.next = Some(text);
        changed.notify_all();
        !held.failed
    }

    /// Wait until everything is written.
    #[cfg(test)]
    fn settle(&self) {
        let (work, changed) = &*self.shared;
        let mut held = hold(work);
        while held.writes || held.next.is_some() {
            held = changed.wait(held).unwrap();
        }
    }
}

impl Drop for Writer {
    /// The last state is in the file before the machine is gone.
    fn drop(&mut self) {
        hold(&self.shared.0).closed = true;
        self.shared.1.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn mac(key: &[u8; 32], parts: &[&[u8]]) -> HmacSha256 {
    let mut mac = <HmacSha256 as hmac::Mac>::new_from_slice(key).expect("a key of any size");
    for part in parts {
        mac.update(part);
    }
    mac
}

/// The block of a bag: what the guest stores in its file system. Its fields
/// follow one another, numbers with the low byte first.
#[derive(Clone, PartialEq, Eq)]
struct Block([u8; Self::SIZE]);

impl Block {
    /// Names the format and its version: a bag.
    const MAGIC: [u8; 8] = *b"vmlabKB1";
    const NAME: usize = 8;
    const GENERATION: usize = 24;
    const ROUNDS: usize = 32;
    /// 1: the bag was made with an empty password.
    const EMPTY: usize = 36;
    const SALT: usize = 40;
    const NONCE: usize = 56;
    const SEALED: usize = 68;
    const SEAL_TAG: usize = Self::SEALED + KEYS;
    const MAC: usize = Self::SEAL_TAG + 16;
    const SIZE: usize = Self::MAC + 32;

    fn field<const N: usize>(&self, at: usize) -> [u8; N] {
        self.0[at..at + N].try_into().expect("a field of the block")
    }

    fn set(&mut self, at: usize, bytes: &[u8]) {
        self.0[at..at + bytes.len()].copy_from_slice(bytes);
    }

    fn name(&self) -> [u8; 16] {
        self.field(Self::NAME)
    }

    fn generation(&self) -> u64 {
        u64::from_le_bytes(self.field(Self::GENERATION))
    }

    fn cipher(&self, state: &State, secret: &[u8]) -> Aes256Gcm {
        // HMAC fills a short key with zeros, so `x` and `x\0` are one key to
        // it: the hash of the password goes in, which differs.
        let hashed: Zeroizing<[u8; 32]> = Zeroizing::new(Sha256::digest(secret).into());
        let mut stretched = Zeroizing::new([0u8; 32]);
        pbkdf2::pbkdf2_hmac::<Sha256>(
            &hashed[..],
            &self.0[Self::SALT..Self::NONCE],
            u32::from_le_bytes(self.field(Self::ROUNDS)),
            &mut stretched[..],
        );
        let key: Zeroizing<[u8; 32]> = Zeroizing::new(
            mac(&state.key(b"wrap"), &[&stretched[..]])
                .finalize()
                .into_bytes()
                .into(),
        );
        Aes256Gcm::new((&*key).into())
    }

    /// A new block of the format `magic` that seals new keys under `secret`.
    fn seal(
        state: &State,
        magic: [u8; 8],
        name: [u8; 16],
        generation: u64,
        rounds: u32,
        secret: &[u8],
    ) -> Self {
        let keys: Keys = Zeroizing::new(random());
        Self::seal_keys(state, magic, name, generation, rounds, secret, keys)
    }

    /// A block of the format `magic` that seals `keys` under `secret`.
    fn seal_keys(
        state: &State,
        magic: [u8; 8],
        name: [u8; 16],
        generation: u64,
        rounds: u32,
        secret: &[u8],
        mut keys: Keys,
    ) -> Self {
        let mut block = Self([0; Self::SIZE]);
        block.set(0, &magic);
        block.set(Self::NAME, &name);
        block.set(Self::GENERATION, &generation.to_le_bytes());
        block.set(Self::ROUNDS, &rounds.to_le_bytes());
        block.set(Self::EMPTY, &u32::from(secret.is_empty()).to_le_bytes());
        block.set(Self::SALT, &random::<16>());
        block.set(Self::NONCE, &random::<12>());
        let cipher = block.cipher(state, secret);
        let (head, _) = block.0.split_at(Self::SEALED);
        let tag = cipher
            .encrypt_in_place_detached(Nonce::from_slice(&head[Self::NONCE..]), head, &mut keys[..])
            .expect("128 bytes are not too long for AES-GCM");
        block.set(Self::SEALED, &keys[..]);
        block.set(Self::SEAL_TAG, &tag);
        let tag = mac(&state.key(b"block"), &[&block.0[..Self::MAC]]);
        block.set(Self::MAC, &tag.finalize().into_bytes());
        block
    }

    /// The block of the format `magic` in `bytes`, if this machine made it and
    /// nothing changed it.
    fn check(state: &State, magic: [u8; 8], bytes: &[u8]) -> Option<Self> {
        let block = Self(bytes.try_into().ok()?);
        // The comparison of `verify_slice` takes the same time for each input.
        mac(&state.key(b"block"), &[&block.0[..Self::MAC]])
            .verify_slice(&block.0[Self::MAC..])
            .ok()?;
        (block.field(0) == magic).then_some(block)
    }

    /// The class keys, if `secret` is the right one.
    fn open(&self, state: &State, secret: &[u8]) -> Option<Keys> {
        let mut keys: Keys = Zeroizing::new(self.field(Self::SEALED));
        self.cipher(state, secret)
            .decrypt_in_place_detached(
                Nonce::from_slice(&self.0[Self::NONCE..Self::SEALED]),
                &self.0[..Self::SEALED],
                &mut keys[..],
                Tag::from_slice(&self.0[Self::SEAL_TAG..Self::MAC]),
            )
            .ok()?;
        Some(keys)
    }
}

/// A bag that the guest made or loaded.
struct Bag {
    block: Block,
    /// The class keys while the bag is unlocked.
    keys: Option<Keys>,
    unlocked_since_boot: bool,
}

impl Bag {
    fn new(block: Block) -> Self {
        Self {
            block,
            keys: None,
            unlocked_since_boot: false,
        }
    }

    fn state(&self) -> u32 {
        let mut state = 0;
        if self.keys.is_none() {
            state |= LOCKED;
        }
        if self.block.field(Block::EMPTY) != [0; 4] {
            state |= NO_SECRET;
        }
        if self.unlocked_since_boot {
            state |= UNLOCKED_SINCE_BOOT;
        }
        state
    }
}

/// The fields of a request's body, in their order.
struct Fields<'a> {
    request: &'a Request,
    at: usize,
}

impl<'a> Fields<'a> {
    fn new(request: &'a Request) -> Self {
        Self { request, at: BODY }
    }

    fn word(&mut self) -> Result<u32, Bad> {
        let word = self.request.bytes().get(self.at..self.at + 4);
        self.at += 4;
        word.and_then(|word| word.try_into().ok())
            .map(u32::from_le_bytes)
            .ok_or(Bad::Part)
    }

    fn long(&mut self) -> Result<u64, Bad> {
        Ok(u64::from(self.word()?) | u64::from(self.word()?) << 32)
    }

    fn handle(&mut self) -> Result<i32, Bad> {
        Ok(self.word()?.cast_signed())
    }

    fn part(&mut self) -> Result<&'a [u8], Bad> {
        let part = self.request.part(self.at)?;
        self.at += 4 + part.len().next_multiple_of(4);
        Ok(part)
    }

    /// The request is known to its last byte, or it is not built.
    fn end(&self) -> Result<(), Bad> {
        match self.request.bytes().len() {
            size if size == self.at => Ok(()),
            _ => Err(Bad::NotBuilt),
        }
    }
}

/// When the keys of a class can be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    /// While the bag is unlocked.
    Unlocked,
    /// As [`Self::Unlocked`], for a bag that has a password.
    WithSecret,
    /// From the first unlock after a restart on. Nothing locks a bag again
    /// but a restart, so this is [`Self::Unlocked`] too, with another key.
    SinceUnlock,
    /// Always.
    Always,
}

impl Class {
    /// The class of the number `class` in Apple's published
    /// `SecKeybagSupport.h` of `Security-58286.200.222`: from 6 on `ak`,
    /// `ck`, `dk`, `aku`, `cku`, `dku` and `akpu`.
    fn new(class: u32) -> Option<Self> {
        Some(match class {
            6 | 9 => Self::Unlocked,
            7 | 10 => Self::SinceUnlock,
            8 | 11 => Self::Always,
            12 => Self::WithSecret,
            _ => return None,
        })
    }
}

/// The key bags of one machine.
pub struct KeyBags {
    state: State,
    /// Where the state is kept. `None`: nowhere, for a test.
    writer: Option<Writer>,
    rounds: u32,
    bags: BTreeMap<u32, Bag>,
    /// The handles, above 0, and the sessions, below it: which bag each is.
    handles: BTreeMap<i32, u32>,
    /// The number of the last bag, and of its first handle.
    last: u32,
    /// What [`EXTENDED_STATE`] gives, from the user's file (card #3694).
    session_data: Option<SepSession>,
}

impl KeyBags {
    /// The key bags whose state is in the file `path`, which is made with a
    /// root key of its own when it is not there.
    pub fn open(path: PathBuf) -> std::io::Result<Self> {
        let state = match State::load(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let state = State::new();
                save(&path, &state.text())?;
                state
            }
            state => state?,
        };
        Ok(Self::with(state, Some(Writer::new(path)?), ROUNDS))
    }

    /// Key bags that no file keeps, with few rounds: for the tests and the
    /// fuzz target.
    #[cfg(any(test, fuzzing))]
    pub fn in_memory() -> Self {
        Self::with(State::new(), None, 2)
    }

    /// Whether `handle` names an unlocked bag. `None`: it names none.
    #[cfg(any(test, fuzzing))]
    pub fn is_unlocked(&self, handle: i32) -> Option<bool> {
        let bag = self.bags.get(self.handles.get(&handle)?)?;
        Some(bag.keys.is_some())
    }

    fn with(state: State, writer: Option<Writer>, rounds: u32) -> Self {
        Self {
            state,
            writer,
            rounds,
            bags: BTreeMap::new(),
            handles: BTreeMap::new(),
            last: 0,
            session_data: None,
        }
    }

    /// Answer [`EXTENDED_STATE`] with the fields of `data`.
    pub fn give_session_data(&mut self, data: SepSession) {
        self.session_data = Some(data);
    }

    /// The label of a packed password that the user's file names.
    pub fn password_label(&self) -> Option<&str> {
        self.session_data.as_ref()?.password_label()
    }

    /// Forget every bag that is loaded, as a restart does.
    pub fn unload_all(&mut self) {
        self.bags.clear();
        self.handles.clear();
        self.last = 0;
    }

    /// Keep the state in its file. After a write that failed, a command that
    /// changes the state fails, until a later write is good again.
    fn keep(&self) -> Result<(), Fail> {
        match &self.writer {
            Some(writer) if !writer.write(self.state.text()) => Err(Fail::Status(FAILED)),
            _ => Ok(()),
        }
    }

    fn bag(&mut self, handle: i32) -> Result<&mut Bag, Fail> {
        self.handles
            .get(&handle)
            .and_then(|number| self.bags.get_mut(number))
            .ok_or(Fail::Status(NO_SESSION))
    }

    /// Give `block` a new handle.
    fn add(&mut self, block: Block) -> Result<i32, Fail> {
        if self.handles.len() >= MOST_HANDLES {
            return Err(Bad::TooMany.into());
        }
        self.last += 1;
        let handle = i32::try_from(self.last).map_err(|_| Bad::TooMany)?;
        self.bags.insert(self.last, Bag::new(block));
        self.handles.insert(handle, self.last);
        Ok(handle)
    }

    /// Drop the bags that no handle and no session names.
    fn sweep(&mut self) {
        let handles = &self.handles;
        self.bags
            .retain(|number, _| handles.values().any(|named| named == number));
    }

    /// The class keys of `handle`'s bag, if `secret` is right. The try is
    /// counted, and on its way into the file, before it is made.
    fn try_secret(&mut self, handle: i32, secret: &[u8]) -> Result<Keys, Fail> {
        let block = self.bag(handle)?.block.clone();
        // An empty secret for a bag that has one is no guess: the guest asks
        // so whether a password is needed (`card-3037.md`, section 3).
        if secret.is_empty() && block.field(Block::EMPTY) == [0; 4] {
            return Err(Fail::Status(WRONG_SECRET));
        }
        self.open_block(&block, secret)
    }

    /// The keys in `block`, if `secret` is right. The try is counted, and on
    /// its way into the file, before it is made.
    fn open_block(&mut self, block: &Block, secret: &[u8]) -> Result<Keys, Fail> {
        let name = block.name();
        let record = self.state.record(&name).ok_or(Fail::Status(FAILED))?;
        record.wrong = record.wrong.saturating_add(1);
        self.keep()?;
        let keys = block
            .open(&self.state, secret)
            .ok_or(Fail::Status(WRONG_SECRET))?;
        self.state.unlocked(&name);
        self.keep()?;
        Ok(keys)
    }

    fn unlock(&mut self, handle: i32, secret: &[u8]) -> Result<(), Fail> {
        let keys = self.try_secret(handle, secret)?;
        let bag = self.bag(handle)?;
        bag.keys = Some(keys);
        bag.unlocked_since_boot = true;
        Ok(())
    }

    /// What the model answers to `command`, behind the head: `None` for a
    /// command that is none of a bag's life.
    /// `contexts` are those of the credential manager, one of which a check of
    /// the password can name.
    pub fn run(
        &mut self,
        command: u8,
        request: &Request,
        contexts: &mut Credentials,
    ) -> Option<Result<Vec<u8>, Fail>> {
        if request.version() != Some(version(command)?) {
            return Some(Err(Bad::NotBuilt.into()));
        }
        Some(match command {
            MAKE => self.make(request),
            SAVE => self.save(request),
            LOAD => self.load(request),
            SESSION_STATE => self.session_state(request),
            UNLOAD => self.unload(request),
            NAME => self.name(request),
            SET_SESSION => self.set_session(request),
            UNLOCK => self.unlock_session(request),
            EXTENDED_STATE => self.extended_state(request),
            CHECK => self.check(request, contexts),
            WRAP => self.wrap(request),
            UNWRAP => self.unwrap(request),
            verifiers::NEW => self.new_verifier(request),
            verifiers::CHECK => self.check_verifier(request),
            verifiers::CHANGE => self.change_verifier(request),
            verifiers::TOKEN => self.new_token(request),
            // Without the fields of a block the guest gets the answer from before
            // card #3859, which has no size.
            verifiers::SIZE if self.block_data().is_err() => return None,
            verifiers::SIZE => self.block_size(request),
            verifiers::STATE => self.block_state(request),
            _ => return None,
        })
    }

    fn make(&mut self, request: &Request) -> Result<Vec<u8>, Fail> {
        let mut fields = Fields::new(request);
        // Flags, the type of the bag and its flags: the guest gives no choice
        // that the model can take or refuse.
        let _ = (fields.long()?, fields.word()?, fields.word()?);
        let secret = fields.part()?;
        if self.handles.len() >= MOST_HANDLES {
            return Err(Bad::TooMany.into());
        }
        let name = random();
        let block = Block::seal(&self.state, Block::MAGIC, name, 1, self.rounds, secret);
        // The guest never says that it threw a bag away. So the one that was
        // not made or unlocked for the longest time makes room, but none that
        // is loaded. There is always one: fewer are loaded than are kept.
        let old = self.state.bags.iter().position(|record| {
            let mut loaded = self.bags.values();
            !loaded.any(|bag| bag.block.name() == record.name)
        });
        let old = old.filter(|_| self.state.bags.len() >= MOST_BAGS);
        let old = old.map(|at| (at, self.state.bags.remove(at)));
        self.state.bags.push(Record {
            name,
            generation: 1,
            wrong: 0,
            user: None,
        });
        if let Err(fail) = self.keep() {
            self.state.bags.pop();
            if let Some((at, record)) = old {
                self.state.bags.insert(at, record);
            }
            return Err(fail);
        }
        let mut body = self.add(block)?.to_le_bytes().to_vec();
        // An empty part.
        body.extend([0; 4]);
        Ok(body)
    }

    fn save(&mut self, request: &Request) -> Result<Vec<u8>, Fail> {
        let mut fields = Fields::new(request);
        fields.long()?;
        let handle = fields.handle()?;
        Ok(part(&self.bag(handle)?.block.0))
    }

    fn load(&mut self, request: &Request) -> Result<Vec<u8>, Fail> {
        let mut fields = Fields::new(request);
        fields.long()?;
        let block = fields.part()?;
        let block = Block::check(&self.state, Block::MAGIC, block).ok_or(Fail::Status(FAILED))?;
        let generation = block.generation();
        self.state
            .record(&block.name())
            .filter(|record| record.generation == generation)
            .ok_or(Fail::Status(FAILED))?;
        Ok(self.add(block)?.to_le_bytes().to_vec())
    }

    fn unload(&mut self, request: &Request) -> Result<Vec<u8>, Fail> {
        let mut fields = Fields::new(request);
        fields.long()?;
        self.handles
            .remove(&fields.handle()?)
            .ok_or(Fail::Status(NO_SESSION))?;
        self.sweep();
        Ok(Vec::new())
    }

    fn name(&mut self, request: &Request) -> Result<Vec<u8>, Fail> {
        let mut fields = Fields::new(request);
        fields.long()?;
        let handle = fields.handle()?;
        Ok(part(&self.bag(handle)?.block.name()))
    }

    fn set_session(&mut self, request: &Request) -> Result<Vec<u8>, Fail> {
        let mut fields = Fields::new(request);
        fields.long()?;
        let (handle, session) = (fields.handle()?, fields.handle()?);
        // A session is a user's number, negated.
        if session >= 0 {
            return Err(Bad::NotBuilt.into());
        }
        let number = *self.handles.get(&handle).ok_or(Fail::Status(NO_SESSION))?;
        if self.handles.len() >= MOST_HANDLES && !self.handles.contains_key(&session) {
            return Err(Bad::TooMany.into());
        }
        self.handles.insert(session, number);
        self.sweep();
        Ok(Vec::new())
    }

    fn session_state(&mut self, request: &Request) -> Result<Vec<u8>, Fail> {
        let mut fields = Fields::new(request);
        fields.long()?;
        let (handle, what, secret) = (fields.handle()?, fields.word()?, fields.part()?);
        note(SESSION_STATE, what, secret);
        self.bag(handle)?;
        match what {
            DO_ASK => {}
            DO_UNLOCK => self.unlock(handle, secret)?,
            _ => return Err(Bad::NotBuilt.into()),
        }
        let mut body = self.bag(handle)?.state().to_le_bytes().to_vec();
        // The value of the event is not known: 0 (`card-3678.md`).
        body.extend([0; 8]);
        Ok(body)
    }

    fn unlock_session(&mut self, request: &Request) -> Result<Vec<u8>, Fail> {
        let mut fields = Fields::new(request);
        fields.long()?;
        let (session, what) = (fields.handle()?, fields.word()?);
        fields.long()?;
        let secret = fields.part()?;
        note(UNLOCK, what, secret);
        self.bag(session)?;
        if what != DO_UNLOCK {
            return Err(Bad::NotBuilt.into());
        }
        self.unlock(session, secret)?;
        // The value of the event is not known: 0 (`card-3678.md`).
        Ok(vec![0; 16])
    }

    /// The fields that the user's file names, with values of the model alone:
    /// a locked bag is never called unlocked. Without the file a session that
    /// is there has no answer, and not the one of a session that is not.
    fn extended_state(&mut self, request: &Request) -> Result<Vec<u8>, Fail> {
        let mut fields = Fields::new(request);
        fields.long()?;
        let bag = self.bag(fields.handle()?)?;
        let (locked, state) = (u32::from(bag.keys.is_none()), bag.state());
        let data = self.session_data.as_ref().ok_or(Bad::NoSessionData)?;
        let mut set = Vec::new();
        for (name, source) in data.fields() {
            let value = match source {
                Source::Zero => der_number(0),
                Source::Locked => der_number(locked),
                Source::State => der_number(state),
                Source::ZeroBytes => der(DER_BYTES, &[0; 16]),
            };
            let field = [der(DER_TEXT, name.as_bytes()), value].concat();
            set.extend(der(DER_SEQUENCE, &field));
        }
        Ok(part(&der(DER_SET, &set)))
    }

    /// Check the password of a session's user. The request has the password, or
    /// the handle of the context of the credential manager that holds it (TR).
    /// It can name a second context, the one that a program asks a rule of.
    /// Only here does that one get its proof, and only for the right password.
    fn check(&mut self, request: &Request, contexts: &mut Credentials) -> Result<Vec<u8>, Fail> {
        let mut fields = Fields::new(request);
        fields.long()?;
        let (session, secret, context) = (fields.handle()?, fields.part()?, fields.part()?);
        let context: Option<Handle> = match context {
            [] => None,
            handle => Some(handle.try_into().map_err(|_| Bad::NotBuilt)?),
        };
        // The trace of a real SEP has this status at each login (`card-3037.md`,
        // section 3). That the reason is the missing bag is inferred.
        self.bag(session).map_err(|_| Fail::Status(FAILED))?;
        // A handle is random, so no password is taken for one.
        let held = secret.try_into().ok();
        let held = held.and_then(|handle: Handle| contexts.password(&handle).ok());
        let secret = match &held {
            Some(password) => password.as_deref().map_or(&[][..], Vec::as_slice),
            None => secret,
        };
        let Some(context) = context else {
            self.try_secret(session, secret)?;
            return Ok(vec![0; 8]);
        };
        // The number of a session is the user's, negated. Another handle names
        // no user, so it proves nothing.
        if session >= 0 {
            return Err(Bad::NotBuilt.into());
        }
        // No password is not the right one, for a user without one neither.
        let done = match secret {
            [] => Err(Fail::Status(WRONG_SECRET)),
            secret => self.try_secret(session, secret).map(drop),
        };
        if let Err(fail) = done {
            contexts.failed(&context);
            return Err(fail);
        }
        contexts
            .verified(&context, session.unsigned_abs())
            .map_err(|_| Fail::Status(FAILED))?;
        Ok(vec![0; 8])
    }
}

impl KeyBags {
    /// The cipher that wraps the keys of `class` with the bag of `handle`.
    /// Each number of a class has a key of its own.
    fn class_cipher(&mut self, handle: i32, class: u32) -> Result<KekAes256, Fail> {
        let known = Class::new(class).ok_or(Bad::NotBuilt)?;
        let key: Zeroizing<[u8; 32]> = if handle == SYSTEM {
            if !SYSTEM_CLASSES.contains(&class) {
                return Err(Bad::NotBuilt.into());
            }
            self.state.key(b"system keys")
        } else {
            let always = self.state.key(b"always");
            let bag = self.bag(handle)?;
            let part = |at: usize| {
                let keys = bag.keys.as_ref().ok_or(Fail::Status(NO_PERMISSION))?;
                let key = keys[at * 32..][..32].try_into().expect("32 bytes");
                Ok::<_, Fail>(Zeroizing::new(key))
            };
            match known {
                Class::Always => Zeroizing::new(
                    mac(&always, &[&bag.block.name()])
                        .finalize()
                        .into_bytes()
                        .into(),
                ),
                Class::WithSecret if bag.block.field(Block::EMPTY) != [0; 4] => {
                    return Err(Fail::Status(NO_SESSION));
                }
                Class::Unlocked | Class::WithSecret => part(0)?,
                Class::SinceUnlock => part(2)?,
            }
        };
        let key: Zeroizing<[u8; 32]> = Zeroizing::new(
            mac(&key, &[b"class", &class.to_le_bytes()])
                .finalize()
                .into_bytes()
                .into(),
        );
        Ok(KekAes256::from(*key))
    }

    /// A key of the guest, wrapped: only this bag can give it back. The
    /// answer ends with the class (`aks_wrap_key` in Apple's published
    /// `mockaks.m`).
    fn wrap(&mut self, request: &Request) -> Result<Vec<u8>, Fail> {
        let mut fields = Fields::new(request);
        // Flags whose meaning no text gives.
        fields.long()?;
        let (handle, class) = (fields.handle()?, fields.word()?);
        let (key, last) = (fields.part()?, fields.word()?);
        if key.len() != PLAIN || last != 0 {
            return Err(Bad::NotBuilt.into());
        }
        let mut wrapped = [0; WRAPPED];
        self.class_cipher(handle, class)?
            .wrap(key, &mut wrapped)
            .map_err(|_| Bad::NotBuilt)?;
        let mut body = part(&wrapped);
        body.extend(class.to_le_bytes());
        Ok(body)
    }

    /// The key in what [`Self::wrap`] gave.
    fn unwrap(&mut self, request: &Request) -> Result<Vec<u8>, Fail> {
        let mut fields = Fields::new(request);
        fields.long()?;
        let (handle, class) = (fields.handle()?, fields.word()?);
        let (wrapped, last) = (fields.part()?, fields.part()?);
        if !last.is_empty() {
            return Err(Bad::NotBuilt.into());
        }
        let cipher = self.class_cipher(handle, class)?;
        let mut key = Zeroizing::new([0; PLAIN]);
        if wrapped.len() != WRAPPED || cipher.unwrap(wrapped, &mut key[..]).is_err() {
            return Err(Fail::Status(NOT_OURS));
        }
        let mut body = part(&key[..]);
        // An empty part, and the class.
        body.extend([0; 4]);
        body.extend(class.to_le_bytes());
        Ok(body)
    }
}

/// Which form of `command` the guest sent, and nothing of the password.
fn note(command: u8, what: u32, secret: &[u8]) {
    let given = if secret.is_empty() { "no" } else { "a" };
    log::debug!("apple/sep: the key store command {command:#x}: form {what:#x}, {given} password");
}

/// The tags of DER (ITU-T X.690) that an answer has.
const DER_NUMBER: u8 = 0x02;
const DER_BYTES: u8 = 0x04;
const DER_TEXT: u8 = 0x0c;
const DER_SEQUENCE: u8 = 0x30;
const DER_SET: u8 = 0x31;

/// An element of DER. The limits of the user's file keep it below 64 KiB.
fn der(tag: u8, content: &[u8]) -> Vec<u8> {
    let size = (content.len() as u16).to_be_bytes();
    let mut element = match content.len() {
        0..0x80 => vec![tag, size[1]],
        0x80..0x100 => vec![tag, 0x81, size[1]],
        _ => vec![tag, 0x82, size[0], size[1]],
    };
    element.extend(content);
    element
}

/// A number, in as few bytes as it needs with a sign bit of 0.
fn der_number(number: u32) -> Vec<u8> {
    let bytes = u64::from(number).to_be_bytes();
    let size = (u32::BITS - number.leading_zeros()) as usize / 8 + 1;
    der(DER_NUMBER, &bytes[bytes.len() - size..])
}

/// A part: its size, then its bytes, padded to 4.
fn part(bytes: &[u8]) -> Vec<u8> {
    // Room for all of it: a key in `bytes` is not left behind by a move.
    let mut part = Vec::with_capacity(bytes.len() + 16);
    part.extend((bytes.len() as u32).to_le_bytes());
    part.extend(bytes);
    part.resize(part.len().next_multiple_of(4), 0);
    part
}
