//! The open pairings (section 4 of the design). Without I/O and with the time
//! as a value. They are in memory only, so a restart ends all of them (A1).

use std::collections::HashMap;

use tokio::sync::oneshot;
use tokio::time::Instant;
use vmlab_link::accounts::{ClientName, ClientNumber, PairingEnd};
use vmlab_link::pairing::CodeHash;

use crate::limits;
use crate::list::{Account, List};

/// What the one who waits for the pairing gets.
pub type End = Result<ClientName, PairingEnd>;

pub struct Pairing {
    pub code: CodeHash,
    pub account: Account,
    /// The client that gets the new key, else there is a new client (A9).
    pub replace: Option<ClientNumber>,
    until: Instant,
    waiting: oneshot::Sender<End>,
}

impl Pairing {
    /// Tells it to the one who waits. Nobody may wait any more (A7).
    pub fn end(self, end: End) {
        let _ = self.waiting.send(end);
    }
}

/// At most one for each account (A6), by its uid.
#[derive(Default)]
pub struct Pairings(HashMap<u32, Pairing>);

impl Pairings {
    /// Opens a pairing and ends an older one of the account. Gives the end of
    /// the new one, and whether there was an older one.
    pub fn open(
        &mut self,
        code: CodeHash,
        account: Account,
        replace: Option<ClientNumber>,
        now: Instant,
    ) -> (oneshot::Receiver<End>, bool) {
        let replaced = self.stop(account.uid, PairingEnd::Replaced, now);
        let (waiting, end) = oneshot::channel();
        let pairing = Pairing {
            code,
            replace,
            until: now + limits::PAIRING,
            waiting,
            account,
        };
        self.0.insert(pairing.account.uid, pairing);
        (end, replaced)
    }

    /// Whether any pairing is open. Then keys that are not known may finish the
    /// handshake (C11).
    pub fn any(&self, now: Instant) -> bool {
        self.0.values().any(|pairing| now < pairing.until)
    }

    /// The pairing with this code. A code that is wrong, too old, used or
    /// taken back has none (A5).
    pub fn find(&self, code: CodeHash, now: Instant) -> Option<&Pairing> {
        self.0
            .values()
            .find(|pairing| pairing.code == code && now < pairing.until)
    }

    /// Uses the code up.
    pub fn take(&mut self, code: CodeHash, now: Instant) -> Option<Pairing> {
        let uid = self.find(code, now)?.account.uid;
        self.0.remove(&uid)
    }

    /// Ends the pairing of an account. `false` when none was open.
    pub fn stop(&mut self, uid: u32, why: PairingEnd, now: Instant) -> bool {
        let Some(pairing) = self.0.remove(&uid) else {
            return false;
        };
        let open = now < pairing.until;
        pairing.end(Err(if open { why } else { PairingEnd::Expired }));
        open
    }

    /// Ends all pairings: what they have given out is not right any more.
    pub fn stop_all(&mut self, why: PairingEnd) {
        for (_, pairing) in self.0.drain() {
            pairing.end(Err(why));
        }
    }

    /// Takes the pairing with this code away when its time is over. `false`
    /// when it is not here: a client is just using it, or it has ended.
    pub fn expire(&mut self, code: CodeHash, now: Instant) -> bool {
        let before = self.0.len();
        self.0.retain(|_, p| p.code != code || now < p.until);
        self.0.len() < before
    }

    /// Ends what a new list does not allow any more.
    pub fn adopt(&mut self, list: &List) {
        let allowed = |pairing: &Pairing| {
            list.account(pairing.account.uid) == Some(&pairing.account)
                && pairing.replace.is_none_or(|n| list.client(n).is_some())
        };
        for (_, pairing) in self.0.extract_if(|_, pairing| !allowed(pairing)) {
            pairing.end(Err(PairingEnd::Failed));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use vmlab_link::pairing::Code;

    use super::*;

    fn account(uid: u32) -> Account {
        Account {
            uid,
            name: format!("user{uid}"),
        }
    }

    fn code() -> CodeHash {
        Code::new().unwrap().hash()
    }

    #[test]
    fn a_code_holds_for_ten_minutes_and_one_time() {
        let mut pairings = Pairings::default();
        let start = Instant::now();
        let (first, second) = (code(), code());
        let _ = pairings.open(first, account(1), None, start);
        let _ = pairings.open(second, account(2), None, start);
        let late = start + Duration::from_millis(599_999);
        assert!(pairings.any(late));
        assert!(pairings.find(code(), late).is_none());
        // The code finds the account.
        assert_eq!(pairings.take(first, late).unwrap().account, account(1));
        assert!(pairings.take(first, late).is_none());

        let over = start + limits::PAIRING;
        assert!(!pairings.any(over));
        assert!(pairings.find(second, over).is_none());
        assert!(pairings.take(second, over).is_none());
        assert!(!pairings.expire(second, late));
        assert!(pairings.expire(second, over));
        assert!(!pairings.expire(second, over));
    }

    #[test]
    fn an_account_has_one_pairing_and_the_others_stay() {
        let mut pairings = Pairings::default();
        let now = Instant::now();
        let codes = [code(), code(), code()];
        let (mut old, replaced) = pairings.open(codes[0], account(1), None, now);
        assert!(!replaced);
        let (mut other, _) = pairings.open(codes[1], account(2), None, now);
        let (mut new, replaced) = pairings.open(codes[2], account(1), None, now);
        assert!(replaced);
        assert_eq!(old.try_recv(), Ok(Err(PairingEnd::Replaced)));
        assert!(pairings.find(codes[0], now).is_none());
        assert!(pairings.find(codes[1], now).is_some());

        assert!(pairings.stop(1, PairingEnd::Cancelled, now));
        assert!(!pairings.stop(1, PairingEnd::Cancelled, now));
        assert_eq!(new.try_recv(), Ok(Err(PairingEnd::Cancelled)));
        // One that is too old was not open any more.
        let over = now + limits::PAIRING;
        assert!(!pairings.stop(2, PairingEnd::Cancelled, over));
        assert_eq!(other.try_recv(), Ok(Err(PairingEnd::Expired)));
    }

    #[test]
    fn a_list_without_the_account_ends_its_pairing() {
        let mut pairings = Pairings::default();
        let now = Instant::now();
        let codes = [code(), code(), code()];
        let (mut gone, _) = pairings.open(codes[0], account(1), None, now);
        let _ = pairings.open(codes[1], account(2), None, now);
        // The client that should get the new key is not there any more.
        let replace = Some(ClientNumber([1; 16]));
        let _ = pairings.open(codes[2], account(3), replace, now);
        pairings.adopt(&List::new(vec![account(2), account(3)], Vec::new()));
        assert_eq!(gone.try_recv(), Ok(Err(PairingEnd::Failed)));
        let open = codes.map(|code| pairings.find(code, now).is_some());
        assert_eq!(open, [false, true, false]);
    }
}
