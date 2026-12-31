//! The credential manager of the SEP model for macOS 27.3.1 (card #3759): the
//! contexts with which a program of the guest asks for the password of the
//! user and then asks if a rule is met.
//!
//! **Sources.** Our own boots of 27.3.1 (TR, `card-3759.md`, `card-3848.md`): the frame of a
//! request and of an answer, the numbers of the commands and their sizes. What
//! a context means here is a choice of ours (mark D).
//!
//! **Rules.** A context says that the user is there only after
//! [`Credentials::verified`], which the SEP model calls when the right password
//! has opened the key bag of that user (`key_bags.rs`). A password that the
//! guest puts into a context is kept for that check and proves nothing. No
//! command of the guest gives a context a proof. A context belongs to this
//! machine and this start: its handle is made at random, and a reset ends it.
//! There is no fingerprint reader. Nothing of a context goes into a log.
//!
//! **A password goes back only to its user** (card #3848): the dialog for an
//! administrator checks it by itself and reads it out of the context where a
//! program has put it. Only a program of the user of that context gets it, and
//! reading it gives no proof ([`Credentials::data`]).

#[cfg(test)]
pub mod tests;

use std::collections::BTreeSet;
use std::time::Instant;

use aes_gcm::aead::OsRng;
use aes_gcm::aead::consts::U16;
use aes_gcm::aead::rand_core::RngCore as _;
use aes_gcm::aead::{Aead as _, KeyInit as _};
use aes_gcm::aes::Aes256;
use hmac::{Hmac, Mac as _};
use sha2::Sha256;
use zeroize::Zeroizing;

/// The request number in the second byte of a message, with this frame. 13.5
/// sends another one.
pub const REQUEST: u8 = 4;
/// The head of a request: its version, its size, the number of the request.
pub const HEAD: usize = 0x1c;
/// The head of an answer, which gives back the number of the request.
pub const ANSWER_HEAD: usize = 0x0c;
/// The word before a command, and the bytes of both.
const MAGIC: [u8; 4] = *b"DRCS";
pub const COMMAND: usize = 8;

pub const DELETE: u8 = 0x02;
pub const VERIFY: u8 = 0x03;
pub const SHARE: u8 = 0x13;
pub const VERSION: u8 = 0x16;
pub const VARIABLE: u8 = 0x19;
pub const CREATE: u8 = 0x24;
pub const SET: u8 = 0x28;
pub const DATA: u8 = 0x29;

/// The variable with the room for contexts. Without it the guest takes it for
/// full, and ends a context that a program still uses.
const ROOM: u32 = 69;

/// The data of a context that the guest asks for: the seed of the key with
/// which it packs a password. The question for its size alone comes first.
pub const SEED: u32 = 0x0d;
pub const SEED_SIZE: usize = 32;
/// What a program sets in a context: a packed password. Its first byte is the
/// form of the packing, and the nonce, the text and the tag follow.
pub const PACKED: u32 = 7;
const FORM: u8 = 2;
const NONCE: usize = 16;
const TAG: usize = 16;
/// The age of the password: the first property of the data [`PACKED`], with the
/// number of a property in the upper half of the type (TR, card #3848).
pub const AGE: u32 = 1 << 16 | PACKED;
/// The one parameter of a question for the password: its type, its size and its
/// byte (TR).
pub const HOW: [u8; 9] = [14, 0, 0, 0, 1, 0, 0, 0, 1];

/// The bytes of a context's handle.
pub const HANDLE: usize = 16;
pub type Handle = [u8; HANDLE];
/// The most contexts at one time.
pub const MOST_CONTEXTS: usize = 256;
/// The longest password that a context keeps.
pub const MOST_SECRET: usize = 128;

/// The one condition of a rule: the password of the user was checked.
const CHECKED: u32 = 1;
/// The state of a condition in the answer about a rule.
const OPEN: u32 = 1;
const MET: u32 = 2;
/// The rules that the password of the user meets, by the names that the guest
/// sends (TR). Every other rule fails, with a proof too: those that ask for a
/// fingerprint are among them, and no reader is there.
const RULES: [&[u8]; 1] = [b"DeviceOwnerAuthentication"];

/// The parameter of a rule question that names the user it is about, and its
/// size (TR). No other one is known.
const USER: u32 = 4;
const USER_SIZE: u32 = 4;

/// Why a request fails.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Refusal {
    /// Its head or its size is not one that our boots have shown.
    Form,
    /// The command is not built.
    NotBuilt,
    /// No context has this handle: it never was, or it has ended.
    NoContext,
    /// The password of the user does not meet this rule.
    NoRule,
    /// The question about a rule has a parameter that is not known.
    Parameter,
    /// [`MOST_CONTEXTS`] are there.
    Full,
    /// The user's file does not name the label of a packed password.
    NoLabel,
    /// The password was not packed with the seed of the context.
    Packed,
    /// The context is for another user.
    OtherUser,
    /// No password is in the context, or it was told to forget it.
    NoPassword,
    /// The host gives no memory behind the buffers.
    NoBuffer,
}

/// The user number of a program that belongs to no user, and of a context that
/// is for no user in particular: the login window makes such ones (TR).
const NO_USER: u32 = u32::MAX;

/// The key for the passwords of one context: the extract step and the first
/// block of the expand step of HKDF, with the handle as the salt and the label
/// as the information.
fn key(seed: &[u8; SEED_SIZE], handle: &Handle, label: &str) -> Zeroizing<[u8; 32]> {
    let mac = |key: &[u8], text: &[&[u8]]| -> Zeroizing<[u8; 32]> {
        let mut mac = <Hmac<Sha256> as hmac::Mac>::new_from_slice(key).expect("a key of any size");
        text.iter().for_each(|part| mac.update(part));
        Zeroizing::new(mac.finalize().into_bytes().into())
    };
    mac(&mac(handle, &[seed])[..], &[label.as_bytes(), &[1]])
}

type Cipher = aes_gcm::AesGcm<Aes256, U16>;

/// The password that a program has packed for the context `handle`.
fn unpack(
    seed: &[u8; SEED_SIZE],
    handle: &Handle,
    label: &str,
    packed: &[u8],
) -> Result<Zeroizing<Vec<u8>>, Refusal> {
    let (form, packed) = packed.split_first().ok_or(Refusal::Form)?;
    if *form != FORM {
        return Err(Refusal::Form);
    }
    let (nonce, text) = packed.split_at_checked(NONCE).ok_or(Refusal::Form)?;
    let cipher = Cipher::new_from_slice(&key(seed, handle, label)[..]).expect("a key of 32 bytes");
    let password = cipher.decrypt(nonce.into(), text);
    password.map(Zeroizing::new).map_err(|_| Refusal::Packed)
}

/// A password that a program has set in a context.
struct Entered {
    password: Zeroizing<Vec<u8>>,
    at: Instant,
}

/// What a program sets in the context `handle`, with the seed that it asked
/// for: `password`, packed.
#[cfg(any(test, fuzzing))]
pub fn pack(seed: &[u8; SEED_SIZE], handle: &Handle, label: &str, password: &[u8]) -> Vec<u8> {
    let nonce = [7; NONCE];
    let cipher = Cipher::new_from_slice(&key(seed, handle, label)[..]).expect("a key of 32 bytes");
    let text = cipher
        .encrypt(&nonce.into(), password)
        .expect("a short text");
    [&[FORM], &nonce[..], &text].concat()
}

struct Context {
    handle: Handle,
    seed: Zeroizing<[u8; SEED_SIZE]>,
    /// The user it is for.
    user: u32,
    entered: Option<Entered>,
    /// The user whose password was checked.
    proof: Option<u32>,
}

impl Context {
    /// The password of this context for a program of the user `asker`. Nobody
    /// else gets it: neither a program with no user, nor any program when the
    /// context is for no user in particular.
    fn entered_for(&self, asker: u32) -> Result<&Entered, Refusal> {
        if self.user == NO_USER || self.user != asker {
            return Err(Refusal::OtherUser);
        }
        self.entered.as_ref().ok_or(Refusal::NoPassword)
    }

    /// Whether the password was checked of each user that a question names: the
    /// one of the program that asks, `asker`, and those of its parameters. A
    /// question that names nobody gets no yes.
    fn proves(&self, asker: u32, named: &[u32]) -> bool {
        let asker = (asker != NO_USER).then_some(asker);
        let mut users = asker.iter().chain(named).peekable();
        users.peek().is_some() && users.all(|user| self.proof == Some(*user))
    }
}

/// The contexts of one machine, in one start.
#[derive(Default)]
pub struct Credentials {
    contexts: Vec<Context>,
    made: u32,
    /// The label of a packed password, which the user's file names.
    label: Option<String>,
    /// The commands that failed, each with its reason: named once.
    refused: BTreeSet<(u8, Refusal)>,
}

/// The command of a request, and the answer to it.
type Answer = (u8, Zeroizing<Vec<u8>>);

/// A request behind its head.
struct Request<'a> {
    number: [u8; 4],
    user: u32,
    command: u8,
    body: &'a [u8],
}

fn word(bytes: &[u8], at: usize) -> Result<u32, Refusal> {
    let word = bytes.get(at..).and_then(|rest| rest.first_chunk());
    word.map(|word| u32::from_le_bytes(*word))
        .ok_or(Refusal::Form)
}

fn handle(body: &[u8]) -> Result<Handle, Refusal> {
    body.first_chunk().copied().ok_or(Refusal::Form)
}

/// The users that the parameters of a question about a rule name. `bytes` is
/// the question behind the handle.
///
/// Every byte has to be known: one that is skipped could say for whom or for
/// what the answer is.
fn users(bytes: &[u8]) -> Result<Vec<u32>, Refusal> {
    let end = bytes.iter().position(|byte| *byte == 0);
    let (name, rest) = bytes.split_at(end.ok_or(Refusal::Form)?);
    if !RULES.contains(&name) {
        return Err(Refusal::NoRule);
    }
    // The end of the name, "only asked in advance", and a word that was 0
    // in every question (TR).
    let (head, mut rest) = rest.split_first_chunk::<6>().ok_or(Refusal::Form)?;
    if head[1] > 1 || head[2..] != [0; 4] {
        return Err(Refusal::Parameter);
    }
    let mut next = || {
        let (word, behind) = rest.split_first_chunk().ok_or(Refusal::Form)?;
        rest = behind;
        Ok(u32::from_le_bytes(*word))
    };
    let mut users = Vec::new();
    for _ in 0..next()? {
        if (next()?, next()?) != (USER, USER_SIZE) {
            return Err(Refusal::Parameter);
        }
        users.push(next()?);
    }
    match rest {
        [] => Ok(users),
        _ => Err(Refusal::Form),
    }
}

impl<'a> Request<'a> {
    fn parse(bytes: &'a [u8]) -> Result<Self, Refusal> {
        let head = bytes.first_chunk::<HEAD>().ok_or(Refusal::Form)?;
        if head[0] == 0 || usize::from(u16::from_le_bytes([head[2], head[3]])) != HEAD {
            return Err(Refusal::Form);
        }
        let rest = &bytes[HEAD..];
        let command = rest.first_chunk::<COMMAND>().ok_or(Refusal::Form)?;
        if command[..4] != MAGIC {
            return Err(Refusal::Form);
        }
        Ok(Self {
            number: [head[4], head[5], head[6], head[7]],
            user: word(head, 0x0c)?,
            command: command[4],
            body: &rest[COMMAND..],
        })
    }
}

impl Credentials {
    /// The answer to the request in `bytes`, head and all. It can hold a
    /// password, so it is cleared behind its use.
    pub fn answer(&mut self, bytes: &[u8]) -> Result<Answer, (u8, Refusal)> {
        let request = Request::parse(bytes).map_err(|refusal| (0, refusal))?;
        let body = self.run(&request);
        let body = Zeroizing::new(body.map_err(|refusal| (request.command, refusal))?);
        // All of its room at once: a buffer that grows leaves a copy behind.
        let mut answer = Zeroizing::new(Vec::with_capacity(ANSWER_HEAD + body.len()));
        answer.extend([1, 0, ANSWER_HEAD as u8, 0]);
        answer.extend(request.number);
        answer.resize(ANSWER_HEAD, 0);
        answer.extend(&body[..]);
        Ok((request.command, answer))
    }

    /// Note a refusal. `true`: it is the first one of its kind.
    pub fn refuse(&mut self, command: u8, refusal: Refusal) -> bool {
        self.refused.insert((command, refusal))
    }

    /// Set the label of a packed password. Without it none is taken.
    pub fn set_label(&mut self, label: Option<String>) {
        self.label = label;
    }

    /// End every context, as a restart does.
    pub fn clear(&mut self) {
        self.contexts.clear();
    }

    fn context(&mut self, handle: &Handle) -> Result<&mut Context, Refusal> {
        self.contexts
            .iter_mut()
            .find(|context| context.handle == *handle)
            .ok_or(Refusal::NoContext)
    }

    fn run(&mut self, request: &Request) -> Result<Vec<u8>, Refusal> {
        let body = request.body;
        match request.command {
            CREATE => self.create(word(body, 0)?),
            // The library of the guest makes no context without this answer.
            VERSION => Ok(vec![2]),
            VARIABLE if word(body, 0)? == ROOM => Ok(self.room()),
            DELETE => {
                let handle = handle(body)?;
                self.context(&handle)?;
                self.contexts.retain(|context| context.handle != handle);
                Ok(Vec::new())
            }
            // The guest asks before it gives the handle to another program.
            SHARE => {
                self.context(&handle(body)?)?;
                Ok(Vec::new())
            }
            DATA => self.data(body, request.user),
            SET => self.set(body),
            VERIFY => self.verify(body, request.user),
            _ => Err(Refusal::NotBuilt),
        }
    }

    /// The most contexts, and how many there are: all, those that the guest may
    /// end by itself, and the others. Then eight counts by age, the youngest
    /// last: the model does not count the age.
    fn room(&self) -> Vec<u8> {
        let there = (self.contexts.len() as u16).to_le_bytes();
        let mut room = (MOST_CONTEXTS as u32).to_le_bytes().to_vec();
        room.extend([there, there].concat());
        room.extend([0; 16]);
        room.extend(there);
        room
    }

    fn create(&mut self, user: u32) -> Result<Vec<u8>, Refusal> {
        if self.contexts.len() >= MOST_CONTEXTS {
            return Err(Refusal::Full);
        }
        let mut handle = [0; HANDLE];
        OsRng.fill_bytes(&mut handle);
        let mut seed = Zeroizing::new([0; SEED_SIZE]);
        OsRng.fill_bytes(&mut seed[..]);
        self.made = self.made.wrapping_add(1);
        self.contexts.push(Context {
            handle,
            seed,
            user,
            entered: None,
            proof: None,
        });
        // The byte behind the handle is how much the guest is to log: nothing.
        let mut answer = handle.to_vec();
        answer.push(0);
        answer.extend(self.made.to_le_bytes());
        Ok(answer)
    }

    /// The data of a context, or its size alone: the seed, the password that a
    /// program has set there, and the age of that password. The guest checks the
    /// password itself: that it can read it proves nothing.
    fn data(&mut self, body: &[u8], asker: u32) -> Result<Vec<u8>, Refusal> {
        let context = self.context(&handle(body)?)?;
        let kind = word(body, HANDLE)?;
        let (alone, parameters) = match body.get(HANDLE + 4..) {
            Some([alone, parameters @ ..]) => (*alone, parameters),
            _ => return Err(Refusal::Form),
        };
        let one = [&1u32.to_le_bytes()[..], &HOW].concat();
        let data = match kind {
            SEED => context.seed.to_vec(),
            AGE | PACKED => {
                let known = if kind == AGE { &[0; 4][..] } else { &one };
                if alone > 1 || parameters != known {
                    return Err(Refusal::Parameter);
                }
                let entered = context.entered_for(asker)?;
                match kind {
                    AGE => entered.at.elapsed().as_secs().to_le_bytes().to_vec(),
                    _ => entered.password.to_vec(),
                }
            }
            _ => return Err(Refusal::NotBuilt),
        };
        Ok(match alone {
            0 => data,
            _ => (data.len() as u32).to_le_bytes().to_vec(),
        })
    }

    /// Take the password that a program has packed with the seed of the context.
    /// It proves nothing before the check.
    fn set(&mut self, body: &[u8]) -> Result<Vec<u8>, Refusal> {
        let label = self.label.clone();
        let handle = handle(body)?;
        let context = self.context(&handle)?;
        if word(body, HANDLE)? != PACKED {
            return Err(Refusal::NotBuilt);
        }
        let size = word(body, HANDLE + 4)? as usize;
        // The program tells the context to forget the password (TR).
        if size == 0 {
            context.entered = None;
            return Ok(Vec::new());
        }
        if size > 1 + NONCE + MOST_SECRET + TAG {
            return Err(Refusal::Form);
        }
        let packed = body.get(HANDLE + 8..).and_then(|rest| rest.get(..size));
        let packed = packed.ok_or(Refusal::Form)?;
        let label = label.ok_or(Refusal::NoLabel)?;
        context.entered = Some(Entered {
            password: unpack(&context.seed, &handle, &label, packed)?,
            at: Instant::now(),
        });
        Ok(Vec::new())
    }

    /// The answer to "is the rule met": yes only with a proof of each user
    /// that the question names, and only for one of [`RULES`]. Else what is
    /// missing: the check of the password.
    fn verify(&mut self, body: &[u8], asker: u32) -> Result<Vec<u8>, Refusal> {
        let context = self.context(&handle(body)?)?;
        let users = users(&body[HANDLE..])?;
        let yes = context.proves(asker, &users);
        let mut answer = u32::from(yes).to_le_bytes().to_vec();
        // The state of the one condition: met, or not yet. The last word but one
        // is the size of its data, one word: without it the guest drops the
        // answer (TR).
        for word in [CHECKED, if yes { MET } else { OPEN }, 0, 4, 0] {
            answer.extend(word.to_le_bytes());
        }
        Ok(answer)
    }

    /// The password in the context `handle`, for a check that names the context
    /// in the place of the password.
    pub fn password(&mut self, handle: &Handle) -> Result<Option<Zeroizing<Vec<u8>>>, Refusal> {
        let entered = self.context(handle)?.entered.as_ref();
        Ok(entered.map(|entered| entered.password.clone()))
    }

    /// The right password has opened the key bag of `user`: the context
    /// `handle` proves this from now on. One that is for another user does not.
    pub fn verified(&mut self, handle: &Handle, user: u32) -> Result<(), Refusal> {
        let context = self.context(handle)?;
        if ![user, NO_USER].contains(&context.user) {
            return Err(Refusal::OtherUser);
        }
        context.proof = Some(user);
        Ok(())
    }

    /// A wrong password: what the context has proved before is over.
    pub fn failed(&mut self, handle: &Handle) {
        if let Ok(context) = self.context(handle) {
            context.proof = None;
        }
    }
}
