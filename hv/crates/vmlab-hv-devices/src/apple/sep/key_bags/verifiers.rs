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

#[cfg(test)]
#[path = "verifiers/tests.rs"]
mod tests;

use super::*;

/// Make a verifier from a password.
pub const NEW: u8 = 0x42;
/// Check a password with its verifier.
pub const CHECK: u8 = 0x41;

/// The format of the block of a verifier.
const VERIFIER: [u8; 8] = *b"vmlabVF1";
/// The most verifiers that the file of a machine keeps. Then a new one is
/// refused: to drop another one would take the password of its user.
pub const MOST_VERIFIERS: usize = 256;

/// The bytes with which the guest names a user.
const USER: usize = 16;
type User = [u8; USER];

impl KeyBags {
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
        if !token.is_empty() {
            return Err(Bad::NotBuilt.into());
        }
        self.open_verifier(&block, secret)?;
        // No key goes out, and a state of 0.
        Ok(vec![0; 8])
    }
}

impl Fields<'_> {
    /// The part with the 16 bytes of a user.
    fn user(&mut self) -> Result<User, Bad> {
        self.part()?.try_into().map_err(|_| Bad::NotBuilt)
    }
}
