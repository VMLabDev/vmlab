//! The verifiers of the users' passwords (card #3859): macOS 27.3.1 has the
//! key store make one from the password of a new user, keeps its block, and
//! asks the key store with it if a password is right.
//!
//! **Sources.** The sizes, the places and the order of the fields are those of
//! the requests that our own 27.3.1 boots send (TR, `card-3859.md`). What a
//! block holds is a choice of ours (mark D).
//!
//! **Rules.** The password is not kept: the block of a verifier ([`Block`])
//! seals keys under it and under the root key of the machine, so the block
//! opens nothing without the password and without this machine. A yes comes
//! only after the block was opened with the password. A wrong password is
//! counted before it is tried, as for a bag. The machine keeps a record of the
//! one verifier of each user, with the number of its last block. A new one of
//! the same user takes its place, and the older block is refused from then on.
//!
//! [`CHANGE`] takes a verifier and its password, and a user with a new
//! password. For the user of the verifier it changes the password. For another
//! one it makes a verifier that has the same keys: that is how the guest lets a
//! second user open what the first one opens, and the password of the first is
//! what it costs.
//!
//! **An access token** ([`TOKEN`]) is a key that is sealed under the keys of a
//! verifier, and only a password of these keys opens it. No command gives it
//! out.
//!
//! **Without the fields of a block** in the user's file [`STATE`] has no answer.
//! The guest asks it before each check of a password once it has a block, and
//! also for the first user. So no block is made then, and the guest goes on as
//! it does on a machine that refuses [`NEW`].

#[cfg(test)]
#[path = "verifiers/tests.rs"]
mod tests;

use super::*;

/// Make a verifier from a password.
pub const NEW: u8 = 0x42;
/// Check a password with its verifier.
pub const CHECK: u8 = 0x41;
/// Change the password of a verifier.
pub const CHANGE: u8 = 0x43;
/// Make an access token.
pub const TOKEN: u8 = 0x40;
/// How many bytes a block has: the guest asks before it makes one, and keeps
/// room for so many (TR, stop G3540).
pub const SIZE: u8 = 0x44;
/// What a block is: a question that needs no password and gives no key.
pub const STATE: u8 = 0x48;

/// The format of the block of a verifier, and of a token.
const VERIFIER: [u8; 8] = *b"vmlabVF1";
const ACCESS: [u8; 8] = *b"vmlabAT1";
/// The most verifiers that the file of a machine keeps. Then a new one is
/// refused: to drop another one would take the password of its user.
pub const MOST_VERIFIERS: usize = 256;

/// The bytes with which the guest names a user.
const USER: usize = 16;
type User = [u8; USER];
/// What a block is, in the numbers of the guest (TR: the last word of its
/// requests [`SIZE`]).
const KIND_TOKEN: u32 = 1;
const KIND_VERIFIER: u32 = 2;

impl KeyBags {
    /// The user's file, if it names each field of the answer about a block.
    pub(super) fn block_data(&self) -> Result<&SepSession, Bad> {
        let data = self.session_data.as_ref();
        data.filter(|data| data.has_block_fields())
            .ok_or(Bad::NoBlockData)
    }

    /// The block of a verifier in `bytes`: made by this machine, unchanged,
    /// the last one of its verifier, and of one that is not deleted.
    fn verifier(&mut self, bytes: &[u8]) -> Result<Block, Fail> {
        let block = Block::check(&self.state, VERIFIER, bytes).ok_or(Fail::Status(FAILED))?;
        let (name, generation) = (block.name(), block.generation());
        let mut records = self.state.verifiers.iter();
        records
            .any(|record| record.name == name && record.generation == generation)
            .then_some(block)
            .ok_or(Fail::Status(FAILED))
    }

    /// The keys of a verifier, if `secret` is its password.
    fn open_verifier(&mut self, block: &Block, secret: &[u8]) -> Result<Keys, Fail> {
        // No password is not the right one, and no guess.
        if secret.is_empty() {
            return Err(Fail::Status(WRONG_SECRET));
        }
        self.open_block(block, secret)
    }

    /// Keep a record of the verifier `name` of `user`, whose last block has the
    /// number `generation`, in the place of the one that the user had.
    fn set_verifier(&mut self, name: [u8; 16], user: User, generation: u64) -> Result<(), Fail> {
        let before = self.state.verifiers.clone();
        let verifiers = &mut self.state.verifiers;
        verifiers.retain(|record| record.user != Some(user));
        if verifiers.len() >= MOST_VERIFIERS {
            self.state.verifiers = before;
            return Err(Bad::TooMany.into());
        }
        verifiers.push(Record {
            name,
            generation,
            wrong: 0,
            user: Some(user),
        });
        self.keep().inspect_err(|_| self.state.verifiers = before)
    }

    pub(super) fn new_verifier(&mut self, request: &Request) -> Result<Vec<u8>, Fail> {
        let mut fields = Fields::new(request);
        fields.long()?;
        let (_options, zero) = (fields.part()?, fields.word()?);
        let (secret, user) = (fields.part()?, fields.user()?);
        fields.end()?;
        if zero != 0 || secret.is_empty() {
            return Err(Bad::NotBuilt.into());
        }
        self.block_data()?;
        let name = random();
        let block = Block::seal(&self.state, VERIFIER, name, 1, self.rounds, secret);
        self.set_verifier(name, user, 1)?;
        Ok(part(&block.0))
    }

    pub(super) fn check_verifier(&mut self, request: &Request) -> Result<Vec<u8>, Fail> {
        let mut fields = Fields::new(request);
        fields.long()?;
        let (_options, _what) = (fields.part()?, fields.word()?);
        let (secret, verifier, token) = (fields.part()?, fields.part()?, fields.part()?);
        // Empty or 16 bytes.
        let _last = fields.part()?;
        fields.end()?;
        let block = self.verifier(verifier)?;
        let keys = self.open_verifier(&block, secret)?;
        if !token.is_empty() {
            self.token(token)?.open(&keys).ok_or(Fail::Status(FAILED))?;
        }
        // No key goes out, and a state of 0.
        Ok(vec![0; 8])
    }

    pub(super) fn change_verifier(&mut self, request: &Request) -> Result<Vec<u8>, Fail> {
        let mut fields = Fields::new(request);
        fields.long()?;
        let _options = fields.part()?;
        let (secret, verifier) = (fields.part()?, fields.part()?);
        let (user, new) = (fields.user()?, fields.part()?);
        fields.end()?;
        if new.is_empty() {
            return Err(Bad::NotBuilt.into());
        }
        self.block_data()?;
        let block = self.verifier(verifier)?;
        let keys = self.open_verifier(&block, secret)?;
        let mut records = self.state.verifiers.iter();
        let same = records.any(|one| one.name == block.name() && one.user == Some(user));
        let (name, generation) = match same {
            true => (block.name(), block.generation() + 1),
            false => (random(), 1),
        };
        let rounds = self.rounds;
        let new = Block::seal_keys(&self.state, VERIFIER, name, generation, rounds, new, keys);
        self.set_verifier(name, user, generation)?;
        Ok(part(&new.0))
    }

    pub(super) fn new_token(&mut self, request: &Request) -> Result<Vec<u8>, Fail> {
        let mut fields = Fields::new(request);
        fields.long()?;
        let _options = fields.part()?;
        let (secret, verifier) = (fields.part()?, fields.part()?);
        let user = fields.user()?;
        fields.end()?;
        // A token that goes with no verifier is not built.
        if verifier.is_empty() {
            return Err(Bad::NotBuilt.into());
        }
        self.block_data()?;
        let block = self.verifier(verifier)?;
        let keys = self.open_verifier(&block, secret)?;
        let token = Token::seal(&self.state, user, &keys);
        // The token, and a part and a state that are empty.
        Ok([part(&token.0), vec![0; 8]].concat())
    }

    /// The token in `bytes`, if this machine made it and nothing changed it.
    fn token(&self, bytes: &[u8]) -> Result<Token, Fail> {
        Token::check(&self.state, bytes).ok_or(Fail::Status(FAILED))
    }

    /// The size of the blocks of a kind.
    pub(super) fn block_size(&mut self, request: &Request) -> Result<Vec<u8>, Fail> {
        let mut fields = Fields::new(request);
        fields.long()?;
        let (_options, kind) = (fields.part()?, fields.word()?);
        fields.end()?;
        let size = match kind {
            KIND_TOKEN => Token::SIZE,
            KIND_VERIFIER => Block::SIZE,
            _ => return Err(Bad::NotBuilt.into()),
        };
        Ok((size as u64).to_le_bytes().to_vec())
    }

    /// The fields that the user's file names, for a block that is good. Without
    /// them there is no answer.
    pub(super) fn block_state(&mut self, request: &Request) -> Result<Vec<u8>, Fail> {
        let mut fields = Fields::new(request);
        fields.long()?;
        let (_options, block) = (fields.part()?, fields.part()?);
        fields.end()?;
        let (kind, name, user) = match self.token(block) {
            Ok(token) => (
                KIND_TOKEN,
                token.field(Token::NAME),
                token.field(Token::USER),
            ),
            Err(_) => {
                let name = self.verifier(block)?.name();
                let user = self.state.record(&name).and_then(|record| record.user);
                (KIND_VERIFIER, name, user.ok_or(Fail::Status(FAILED))?)
            }
        };
        let data = self.block_data()?;
        let mut set = Vec::new();
        for (label, source) in data.block_fields() {
            let value = match source {
                BlockSource::Kind => der_number(kind),
                BlockSource::Name => der(DER_BYTES, &name),
                BlockSource::User => der(DER_BYTES, &user),
                BlockSource::Zero => der_number(0),
                BlockSource::ZeroBytes => der(DER_BYTES, &[0; 8]),
            };
            let field = [der(DER_TEXT, label.as_bytes()), value].concat();
            set.extend(der(DER_SEQUENCE, &field));
        }
        Ok(part(&der(DER_SET, &set)))
    }
}

/// The block of an access token: its format, a name, the user that it was made
/// for, a key that is sealed under the keys of a verifier, and an HMAC under the
/// root key over all of it.
struct Token([u8; Self::SIZE]);

impl Token {
    const NAME: usize = 8;
    const USER: usize = Self::NAME + 16;
    const NONCE: usize = Self::USER + USER;
    const SEALED: usize = Self::NONCE + 12;
    const TAG: usize = Self::SEALED + 32;
    const MAC: usize = Self::TAG + 16;
    const SIZE: usize = Self::MAC + 32;

    fn field<const N: usize>(&self, at: usize) -> [u8; N] {
        self.0[at..at + N].try_into().expect("a field of the token")
    }

    fn mac(&self, state: &State) -> HmacSha256 {
        mac(&state.key(b"access token"), &[&self.0[..Self::MAC]])
    }

    fn cipher(keys: &Keys) -> Aes256Gcm {
        let key: Zeroizing<[u8; 32]> = Zeroizing::new(
            mac(keys[..32].try_into().expect("32 bytes"), &[b"token"])
                .finalize()
                .into_bytes()
                .into(),
        );
        Aes256Gcm::new((&*key).into())
    }

    fn seal(state: &State, user: User, keys: &Keys) -> Self {
        let mut token = Self([0; Self::SIZE]);
        let head = [&ACCESS[..], &random::<16>(), &user, &random::<12>()].concat();
        token.0[..Self::SEALED].copy_from_slice(&head);
        let mut key: Zeroizing<[u8; 32]> = Zeroizing::new(random());
        let nonce = Nonce::from_slice(&head[Self::NONCE..]);
        let tag = Self::cipher(keys)
            .encrypt_in_place_detached(nonce, &head, &mut key[..])
            .expect("32 bytes are not too long for AES-GCM");
        token.0[Self::SEALED..Self::TAG].copy_from_slice(&key[..]);
        token.0[Self::TAG..Self::MAC].copy_from_slice(&tag);
        let tag = token.mac(state).finalize().into_bytes();
        token.0[Self::MAC..].copy_from_slice(&tag);
        token
    }

    fn check(state: &State, bytes: &[u8]) -> Option<Self> {
        let token = Self(bytes.try_into().ok()?);
        token.mac(state).verify_slice(&token.0[Self::MAC..]).ok()?;
        (token.field(0) == ACCESS).then_some(token)
    }

    /// Whether `keys` open it.
    fn open(&self, keys: &Keys) -> Option<()> {
        let mut key: Zeroizing<[u8; 32]> = Zeroizing::new(self.field(Self::SEALED));
        let head = &self.0[..Self::SEALED];
        let nonce = Nonce::from_slice(&head[Self::NONCE..]);
        let tag = Tag::from_slice(&self.0[Self::TAG..Self::MAC]);
        Self::cipher(keys)
            .decrypt_in_place_detached(nonce, head, &mut key[..], tag)
            .ok()
    }
}

impl Fields<'_> {
    /// The part with the 16 bytes of a user.
    fn user(&mut self) -> Result<User, Bad> {
        self.part()?.try_into().map_err(|_| Bad::NotBuilt)
    }
}
