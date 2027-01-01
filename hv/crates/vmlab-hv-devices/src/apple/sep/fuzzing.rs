//! The body of the fuzz target `apple_sep` (card #3044): a request of the
//! SEP's key store (`key_store.rs`) from a guest's buffers.
//! `fuzz/fuzz_targets/apple_sep.rs` compiles the two files by their paths
//! and calls [`one`]. The tests of `sep.rs` run it over a seeded mutator
//! too, so the merge bar fuzzes the reader.

use std::sync::{Arc, Mutex};

use vmlab_hv_proto::sep_session::{MOST_BYTES, MOST_FIELDS, MOST_NAME, SepSession, Source};

use super::credentials::{self, Credentials, HANDLE};
use super::key_bags::{
    CHECK, EXTENDED_STATE, KeyBags, LOAD, MAKE, SAVE, SESSION_STATE, SET_SESSION, UNLOCK, UNWRAP,
    WRAP, verifiers, version,
};
use super::key_store::{self, Bad, Buffer, PAGE, PARTS};

/// The bytes of an input before the request: the command, the size of the
/// message, and the input buffer's length.
pub const HEAD: usize = 5;

/// Run one input. It must neither panic nor hang, no access may be outside
/// the buffer that the guest set up, and a request that was read has the
/// size of its message and its parts inside. `true`: it was read.
pub fn one(data: &[u8]) -> bool {
    let Some((head, memory)) = data.split_first_chunk::<HEAD>() else {
        return false;
    };
    let command = head[0];
    let size = u16::from_le_bytes([head[1], head[2]]);
    let len = u32::from(u16::from_le_bytes([head[3], head[4]]));
    let base = 3 * PAGE;
    let buffer = Buffer {
        page: Some(3),
        len: Some(len),
    };
    let seen = Arc::new(Mutex::new(0));
    let guest: key_store::Read = {
        let (seen, memory) = (seen.clone(), memory.to_vec());
        Arc::new(move |at, bytes: &mut [u8]| {
            assert!(at >= base && at - base + bytes.len() as u64 <= u64::from(len));
            *seen.lock().unwrap() += 1;
            let from = (at - base) as usize;
            let Some(source) = memory.get(from..from + bytes.len()) else {
                return false;
            };
            bytes.copy_from_slice(source);
            true
        })
    };
    let request = key_store::read(buffer, command, size, &guest);
    assert_eq!(*seen.lock().unwrap() == 0, request == Err(Bad::PastBuffer));
    let Ok(request) = request else {
        return false;
    };
    assert_eq!(request.head()[..], memory[..key_store::REQUEST_HEAD]);
    for (_, offset) in PARTS.iter().filter(|part| part.0 == command) {
        let part = request.part(*offset).expect("a checked part");
        assert!(offset + 4 + part.len() <= usize::from(size));
    }
    true
}

/// The password of the fuzzed key bags.
const SECRET: &[u8] = b"made up";

/// A request with `body`, filled up to whole words as a guest does, behind a
/// head that says `version`.
pub fn request(version: u32, body: &[u8]) -> key_store::Request {
    let mut bytes = vec![0; key_store::VERSION];
    bytes.extend(version.to_le_bytes());
    bytes.extend(body);
    let size = bytes.len().max(key_store::REQUEST_HEAD + 8);
    bytes.resize(size.next_multiple_of(4), 0);
    let checksum = key_store::digest16(&bytes[0x14..]);
    bytes[0x04..0x14].copy_from_slice(&checksum);
    key_store::Request::parse(0, bytes).expect("a head and more")
}

/// Run `data` as a sequence of requests of the key bags (card #3678): for
/// each a command, a version, the size of its body and the body. None may
/// panic, and none may unlock the bag that stands there with [`SECRET`] or use
/// a key of a locked bag that needs the password (card #3704). The
/// state of that bag's session says so too (card #3694).
pub fn key_bags(mut data: &[u8]) {
    let mut bags = KeyBags::in_memory();
    let mut contexts = Credentials::default();
    bags.give_session_data(SepSession::parse(b"shut locked").expect("a good file"));
    let secret = [&(SECRET.len() as u32).to_le_bytes(), SECRET, &[0]].concat();
    let make = [&[0; 16], &secret[..], &[0; 8]].concat();
    let made = bags
        .run(MAKE, &request(4, &make), &mut contexts)
        .unwrap()
        .unwrap();
    assert_eq!(made[..4], 1i32.to_le_bytes());
    let locked = |bags: &mut KeyBags| match bags.is_unlocked(1) {
        Some(unlocked) => !unlocked,
        // The guest took the handle away.
        None => true,
    };
    let known = data.windows(SECRET.len()).any(|bytes| bytes == SECRET);
    const COMMANDS: [u8; 10] = [
        LOAD,
        SAVE,
        SESSION_STATE,
        SET_SESSION,
        UNLOCK,
        CHECK,
        MAKE,
        EXTENDED_STATE,
        WRAP,
        UNWRAP,
    ];
    let asked = request(0, &[&[0; 8][..], &1i32.to_le_bytes()].concat());
    for _ in 0..32 {
        let Some(([command, other, size], rest)) = data.split_first_chunk::<3>() else {
            break;
        };
        let (body, rest) = rest.split_at(rest.len().min(usize::from(*size)));
        data = rest;
        let command = COMMANDS
            .get(usize::from(*command))
            .copied()
            .unwrap_or(*command);
        // Mostly the version of the command.
        let version = match (*other, version(command)) {
            (0..0xf0, Some(version)) => version,
            _ => u32::from(*other % 8),
        };
        let keys = matches!(command, WRAP | UNWRAP);
        let word = |at: usize| Some(i32::from_le_bytes(*body.get(at..)?.first_chunk()?));
        let shut = keys && word(8).and_then(|handle| bags.is_unlocked(handle)) == Some(false);
        let done = matches!(
            bags.run(command, &request(version, body), &mut contexts),
            Some(Ok(_))
        );
        // A locked bag has keys for the two classes that are always there.
        if shut && done {
            assert!(matches!(word(12), Some(8 | 11)));
        }
        assert!(known || locked(&mut bags));
        // The number of the one field is the last byte before the padding.
        let said = bags
            .run(EXTENDED_STATE, &asked, &mut contexts)
            .unwrap()
            .ok();
        let said = said.map(|body| body[3 + usize::from(body[0])] == 0);
        assert_eq!(said, bags.is_unlocked(1));
    }
}

/// Run `data` as a life of users with passwords (card #3859): for each step an
/// action, the user that it is about, the size of a text and the text, which is
/// the password that is given. Beside the key store stands a list with the
/// password of each user. A verifier says yes exactly for the password of its
/// own user, and never when its block is an old one, or has a byte changed.
/// `data` is a request of each command as it is, too.
pub fn users(mut data: &[u8]) {
    let mut bags = KeyBags::in_memory();
    let fields = b"shut locked\nk block-kind\nn block-name\nu block-user\nz block-zero\n\
        e block-zero-bytes";
    bags.give_session_data(SepSession::parse(fields).expect("a good file"));
    let mut contexts = Credentials::default();
    let commands = [
        verifiers::NEW,
        verifiers::CHECK,
        verifiers::CHANGE,
        verifiers::TOKEN,
        verifiers::SIZE,
        verifiers::STATE,
    ];
    let mut ask = |command: u8, body: &[u8]| -> Option<Vec<u8>> {
        let answer = bags.run(command, &request(0, body), &mut contexts);
        answer.expect("a command of the verifiers").ok()
    };
    for command in commands {
        // No verifier is there, so none can say yes. A size needs none.
        let done = ask(command, data).is_some();
        assert!(!done || matches!(command, verifiers::NEW | verifiers::SIZE));
    }
    let part = |bytes: &[u8]| {
        let mut part = (bytes.len() as u32).to_le_bytes().to_vec();
        part.extend(bytes);
        part.resize(part.len().next_multiple_of(4), 0);
        part
    };
    let body = |rest: &[&[u8]]| [&[0; 8][..], &part(&[0; 36]), &rest.concat()].concat();
    let first = |answer: &[u8]| {
        let size = u32::from_le_bytes(answer[..4].try_into().unwrap());
        answer[4..][..size as usize].to_vec()
    };
    struct User {
        id: [u8; 16],
        password: Vec<u8>,
        verifier: Vec<u8>,
        old: Option<Vec<u8>>,
        token: Option<Vec<u8>>,
    }
    let mut users: Vec<User> = Vec::new();
    for step in 0..24u8 {
        let id = [step; 16];
        let Some(([action, which, size], rest)) = data.split_first_chunk::<3>() else {
            break;
        };
        let (text, rest) = rest.split_at(rest.len().min(usize::from(*size % 20)));
        data = rest;
        let check = |password: &[u8], token: &[u8], verifier: &[u8]| {
            body(&[
                &[0; 4],
                &part(password),
                &part(verifier),
                &part(token),
                &[0; 4],
            ])
        };
        let there = users.len().max(1);
        let Some(user) = users.get_mut(usize::from(*which) % there) else {
            let made = ask(verifiers::NEW, &body(&[&[0; 4], &part(text), &part(&id)]));
            assert_eq!(made.is_some(), !text.is_empty());
            users.extend(made.map(|made| User {
                id,
                password: text.to_vec(),
                verifier: first(&made),
                old: None,
                token: None,
            }));
            continue;
        };
        let right = !text.is_empty() && text == user.password;
        match action % 8 {
            0 => {
                let made = ask(verifiers::NEW, &body(&[&[0; 4], &part(text), &part(&id)]));
                assert_eq!(made.is_some(), !text.is_empty());
                users.extend(made.map(|made| User {
                    id,
                    password: text.to_vec(),
                    verifier: first(&made),
                    old: None,
                    token: None,
                }));
            }
            // The text is the old password, then the right one is.
            1 | 2 => {
                let old = if *action % 8 == 1 {
                    text
                } else {
                    &user.password
                };
                let right = right || *action % 8 == 2;
                let new = [text, b"+"].concat();
                let parts = [part(old), part(&user.verifier), part(&user.id), part(&new)];
                let made = ask(verifiers::CHANGE, &body(&[&parts.concat()]));
                assert_eq!(made.is_some(), right);
                if let Some(made) = made {
                    user.old = Some(std::mem::replace(&mut user.verifier, first(&made)));
                    user.password = new;
                }
            }
            3 => {
                let parts = [part(text), part(&user.verifier), part(&user.id)];
                let made = ask(verifiers::TOKEN, &body(&[&parts.concat()]));
                assert_eq!(made.is_some(), right);
                user.token = made.map(|made| first(&made)).or(user.token.take());
            }
            4 => {
                let mut changed = user.verifier.clone();
                let at = usize::from(*which) * 2 % changed.len();
                changed[at] ^= 1 << (size % 8);
                let asked = check(&user.password, &[], &changed);
                assert_eq!(ask(verifiers::CHECK, &asked), None);
                assert_eq!(ask(verifiers::STATE, &body(&[&part(&changed)])), None);
            }
            5 => {
                if let Some(old) = &user.old {
                    for password in [&user.password, text] {
                        let asked = check(password, &[], old);
                        assert_eq!(ask(verifiers::CHECK, &asked), None);
                    }
                }
            }
            _ => {
                let token = user.token.clone().unwrap_or_default();
                let asked = check(text, &token, &user.verifier);
                assert_eq!(ask(verifiers::CHECK, &asked).is_some(), right);
                let asked = check(&user.password, &token, &user.verifier);
                assert!(ask(verifiers::CHECK, &asked).is_some());
                let asked = body(&[&part(&user.verifier)]);
                assert!(ask(verifiers::STATE, &asked).is_some());
            }
        }
    }
}

/// Check `data` as the user's file for the state of a session (card #3694).
/// A file that is taken keeps the limits, has a locked state, and reads back
/// the same from its text. `true`: it was taken.
pub fn session_file(data: &[u8]) -> bool {
    let Ok(session) = SepSession::parse(data) else {
        return false;
    };
    assert!(data.len() <= MOST_BYTES);
    assert!((1..=MOST_FIELDS).contains(&session.fields().count()));
    assert!(
        session
            .fields()
            .all(|(name, _)| (1..=MOST_NAME).contains(&name.len()))
    );
    assert!(session.fields().any(|(_, source)| source == Source::Locked));
    let again = SepSession::parse(session.text().as_bytes());
    assert_eq!(again.as_ref(), Ok(&session));
    true
}

/// Run `data` as a sequence of requests of the credential manager (card
/// #3759), with checks of a password between them. For each a command, the
/// context that it names and the rest of its body. None may panic, the number
/// of contexts has its limit, and a rule is met only after a check of the right
/// password and for the user of it, 501. 0xff is a check of what `data` has,
/// 0xfe one of the right password. 0xfd sets a password in the context, which
/// only a program of the context's user may read, and only from there (card
/// #3848). The top bit of the context's number says that a program with no user
/// asks.
pub fn contexts(mut data: &[u8]) {
    let mut bags = KeyBags::in_memory();
    let mut all = Credentials::default();
    const LABEL: &str = "a-label";
    all.set_label(Some(LABEL.into()));
    let secret = [&(SECRET.len() as u32).to_le_bytes(), SECRET, &[0]].concat();
    let make = [&[0; 16], &secret[..], &[0; 8]].concat();
    bags.run(MAKE, &request(4, &make), &mut all)
        .unwrap()
        .unwrap();
    const SESSION: i32 = -501;
    let set = [&[0; 8][..], &1i32.to_le_bytes(), &SESSION.to_le_bytes()].concat();
    let set = bags.run(SET_SESSION, &request(1, &set), &mut all);
    assert!(matches!(set, Some(Ok(_))));
    let known = data.windows(SECRET.len()).any(|bytes| bytes == SECRET);
    let mut proven = std::collections::BTreeSet::new();
    // The user of each context, and the password that was set there.
    type Held = (u32, Option<([u8; 32], Vec<u8>)>);
    let mut held = std::collections::BTreeMap::<[u8; HANDLE], Held>::new();
    // The frame as it is: whatever is in it.
    let _ = all.answer(data);
    let mut handles: Vec<[u8; HANDLE]> = Vec::new();
    for _ in 0..64 {
        let Some(([command, which, size], rest)) = data.split_first_chunk::<3>() else {
            break;
        };
        let (body, rest) = rest.split_at(rest.len().min(usize::from(*size)));
        data = rest;
        let handle = handles.get(usize::from(*which & 0x7f)).copied();
        let body = if *command == 0xfe { SECRET } else { body };
        if *command >= 0xfe {
            // A check of what `body` has, or of what the context has.
            let mut check = [&[0; 8][..], &SESSION.to_le_bytes()].concat();
            check.extend((body.len() as u32).to_le_bytes());
            check.extend(body);
            check.resize(check.len().next_multiple_of(4), 0);
            check.extend((HANDLE as u32).to_le_bytes());
            check.extend(handle.unwrap_or_default());
            let done = bags.run(CHECK, &request(1, &check), &mut all);
            let done = matches!(done, Some(Ok(_)));
            assert!(known || !done || *command == 0xfe);
            proven.extend(handle.filter(|_| done));
            continue;
        }
        let nobody = *which & 0x80 != 0;
        let asker = if nobody { u32::MAX } else { 501 };
        let build = |command: u8, body: &[u8]| {
            let mut bytes = vec![1, 0, credentials::HEAD as u8, 0];
            bytes.resize(0x0c, 0);
            bytes.extend(asker.to_le_bytes());
            bytes.resize(credentials::HEAD, 0);
            bytes.extend(*b"DRCS");
            bytes.extend([command, 0, 0, 0]);
            bytes.extend(handle.iter().flatten());
            bytes.extend(body);
            bytes
        };
        if *command == 0xfd {
            let Some(handle) = handle else { continue };
            let seed = [&credentials::SEED.to_le_bytes()[..], &[0; 5]].concat();
            let Ok((_, seed)) = all.answer(&build(credentials::DATA, &seed)) else {
                continue;
            };
            let seed: [u8; 32] = seed[credentials::ANSWER_HEAD..].try_into().unwrap();
            let password = &body[..body.len().min(credentials::MOST_SECRET)];
            let packed = credentials::pack(&seed, &handle, LABEL, password);
            let kind = credentials::PACKED.to_le_bytes();
            let size = (packed.len() as u32).to_le_bytes();
            let set = [&kind[..], &size, &packed].concat();
            all.answer(&build(credentials::SET, &set)).unwrap();
            held.get_mut(&handle).expect("a context").1 = Some((seed, password.to_vec()));
            continue;
        }
        let kind = body.first_chunk().map(|kind| u32::from_le_bytes(*kind));
        let Ok((_, answer)) = all.answer(&build(*command, body)) else {
            continue;
        };
        let answer = &answer[credentials::ANSWER_HEAD..];
        match *command {
            credentials::CREATE => {
                let made = *answer.first_chunk().expect("a handle");
                handles.push(made);
                // What the request has for the user: a handle may stand first.
                let user = handle.map_or(kind, |handle| {
                    Some(u32::from_le_bytes(*handle.first_chunk().unwrap()))
                });
                held.insert(made, (user.expect("a user"), None));
                assert!(handles.len() <= credentials::MOST_CONTEXTS + 64);
            }
            credentials::DELETE => drop(handle.and_then(|handle| held.remove(&handle))),
            // What is set has the good form only by the way above. This one can
            // only forget the password.
            credentials::SET => held.get_mut(&handle.unwrap()).unwrap().1 = None,
            credentials::DATA if kind != Some(credentials::SEED) => {
                let handle = handle.expect("a context");
                let (user, password) = &held[&handle];
                assert!(*user == 501 && !nobody);
                let (seed, password) = password.as_ref().expect("a password");
                assert_eq!(kind, Some(credentials::PACKED));
                if body[4] == 0 {
                    let there = credentials::unpack(seed, &handle, LABEL, answer);
                    assert_eq!(&there.unwrap()[..], &password[..]);
                }
            }
            credentials::VERIFY if answer[..4] != [0; 4] => {
                assert!(handle.is_some_and(|handle| proven.contains(&handle)));
                // Ten bytes, the end of the name up to the count, and then only
                // parameters that name the user. A program with no user needs
                // one.
                let end = body.iter().position(|byte| *byte == 0).expect("a name");
                let user = [4u32, 4, 501].map(u32::to_le_bytes).concat();
                let parameters = &body[end + 10..];
                assert_eq!(parameters.len() % user.len(), 0);
                assert!(parameters.chunks(user.len()).all(|one| one == user));
                assert!(!nobody || !parameters.is_empty());
            }
            _ => {}
        }
    }
}
