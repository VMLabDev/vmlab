//! The key bags on requests that the tests build: the life of a bag at a
//! first login and at the next one, and each rule of the module's text. The
//! passwords and the sessions are made up. The lengths of the requests are
//! those of the trace in `card-3037.md`, section 4, and of our boots.

use super::super::fuzzing::request;
use super::*;

const SECRET: &[u8] = b"correct horse";
const SESSION: i32 = -1234;

/// The fields of a body.
#[derive(Default)]
struct Body(Vec<u8>);

impl Body {
    fn word(mut self, word: u32) -> Self {
        self.0.extend(word.to_le_bytes());
        self
    }
    fn handle(self, handle: i32) -> Self {
        self.word(handle.cast_unsigned())
    }
    fn long(self, long: u64) -> Self {
        self.word(long as u32).word((long >> 32) as u32)
    }
    fn part(mut self, bytes: &[u8]) -> Self {
        self.0.extend(part(bytes));
        self
    }
}

fn body() -> Body {
    Body::default().long(0)
}

fn run(bags: &mut KeyBags, command: u8, body: Body) -> Result<Vec<u8>, Fail> {
    let contexts = &mut Credentials::default();
    bags.run(
        command,
        &request(version(command).unwrap(), &body.0),
        contexts,
    )
    .expect("a command of the key bags")
}

fn make(bags: &mut KeyBags, secret: &[u8]) -> i32 {
    let made = run(bags, MAKE, body().long(0).part(secret)).unwrap();
    // The handle, and an empty part.
    assert_eq!((made.len(), &made[4..]), (8, &[0; 4][..]));
    i32::from_le_bytes(made[..4].try_into().unwrap())
}

fn save(bags: &mut KeyBags, handle: i32) -> Vec<u8> {
    let saved = run(bags, SAVE, body().handle(handle)).unwrap();
    let size = u32::from_le_bytes(saved[..4].try_into().unwrap()) as usize;
    assert_eq!(size, Block::SIZE);
    saved[4..][..size].to_vec()
}

fn load(bags: &mut KeyBags, block: &[u8]) -> Result<i32, Fail> {
    run(bags, LOAD, body().part(block)).map(|body| i32::from_le_bytes(body.try_into().unwrap()))
}

/// The state in the answer of the state command, which has no event.
fn state(bags: &mut KeyBags, handle: i32, what: u32, secret: &[u8]) -> Result<u32, Fail> {
    run(
        bags,
        SESSION_STATE,
        body().handle(handle).word(what).part(secret),
    )
    .map(|body| {
        assert_eq!((body.len(), &body[4..]), (12, &[0; 8][..]));
        u32::from_le_bytes(body[..4].try_into().unwrap())
    })
}

fn unlock(bags: &mut KeyBags, session: i32, what: u32, secret: &[u8]) -> Result<(), Fail> {
    run(
        bags,
        UNLOCK,
        body().handle(session).word(what).long(0).part(secret),
    )
    .map(|body| assert_eq!(body, [0; 16]))
}

fn check(bags: &mut KeyBags, session: i32, secret: &[u8]) -> Result<Vec<u8>, Fail> {
    run(bags, CHECK, body().handle(session).part(secret).part(&[]))
}

fn set_session(bags: &mut KeyBags, handle: i32) {
    let set = body().handle(handle).handle(SESSION).part(&[]);
    assert_eq!(run(bags, SET_SESSION, set), Ok(Vec::new()));
}

fn unload(bags: &mut KeyBags, handle: i32) -> Result<Vec<u8>, Fail> {
    run(bags, UNLOAD, body().handle(handle))
}

const WRONG: Result<(), Fail> = Err(Fail::Status(WRONG_SECRET));
const REFUSED: Result<i32, Fail> = Err(Fail::Status(FAILED));

/// Key bags with few rounds whose state is in the file `path`.
fn on_file(path: &Path) -> KeyBags {
    let writer = Writer::new(path.to_path_buf()).unwrap();
    KeyBags::with(State::new(), Some(writer), 2)
}

/// A first login, a restart and the next login, each in the guest's order.
#[test]
fn a_first_login_makes_a_bag_and_the_next_login_unlocks_it() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("sep-state");
    let mut bags = KeyBags::open(path.clone()).unwrap();
    // No bag is loaded: the password cannot be checked.
    assert_eq!(check(&mut bags, SESSION, SECRET), Err(Fail::Status(FAILED)));
    let handle = make(&mut bags, SECRET);
    let block = save(&mut bags, handle);
    set_session(&mut bags, handle);
    assert_eq!(state(&mut bags, SESSION, DO_ASK, &[]), Ok(LOCKED));
    assert_eq!(
        state(&mut bags, SESSION, DO_UNLOCK, SECRET),
        Ok(UNLOCKED_SINCE_BOOT)
    );
    // The handle goes, and the session keeps the bag, unlocked.
    assert_eq!(unload(&mut bags, handle), Ok(Vec::new()));
    assert_eq!(unload(&mut bags, handle), Err(Fail::Status(NO_SESSION)));
    assert_eq!(bags.is_unlocked(SESSION), Some(true));
    assert_eq!(unlock(&mut bags, SESSION, DO_UNLOCK, SECRET), Ok(()));
    assert_eq!(check(&mut bags, SESSION, SECRET), Ok(vec![0; 8]));

    // A restart: the same file, and nothing is loaded.
    drop(bags);
    let mut bags = KeyBags::open(path).unwrap();
    assert_eq!(
        state(&mut bags, SESSION, DO_ASK, &[]),
        Err(Fail::Status(NO_SESSION))
    );
    let handle = load(&mut bags, &block).unwrap();
    set_session(&mut bags, handle);
    unload(&mut bags, handle).unwrap();
    assert_eq!(state(&mut bags, SESSION, DO_ASK, &[]), Ok(LOCKED));
    assert_eq!(unlock(&mut bags, SESSION, DO_UNLOCK, b"wrong"), WRONG);
    assert_eq!(bags.is_unlocked(SESSION), Some(false));
    assert_eq!(unlock(&mut bags, SESSION, DO_UNLOCK, SECRET), Ok(()));
    // The bag is the one that was saved.
    assert_eq!(save(&mut bags, SESSION), block);
}

#[test]
fn a_bag_that_was_made_or_loaded_is_locked() {
    let mut bags = KeyBags::in_memory();
    let made = make(&mut bags, SECRET);
    let block = save(&mut bags, made);
    let loaded = load(&mut bags, &block).unwrap();
    assert_ne!(made, loaded);
    for handle in [made, loaded] {
        assert_eq!(bags.is_unlocked(handle), Some(false));
        assert_eq!(state(&mut bags, handle, DO_ASK, &[]), Ok(LOCKED));
    }
}

/// Only the right password unlocks, by each of the three commands that take
/// one, and each wrong one is counted, in the file too, until a right one.
#[test]
fn a_wrong_password_leaves_the_bag_locked_and_is_counted() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("sep-state");
    let mut bags = on_file(&path);
    let handle = make(&mut bags, SECRET);
    set_session(&mut bags, handle);
    let wrong = |bags: &KeyBags| {
        bags.writer.as_ref().unwrap().settle();
        State::load(&path).unwrap().bags[0].wrong
    };
    let long = [b'a'; 300];
    let mut tries = 0;
    for secret in [
        &b"correct hors"[..],
        b"correct horsf",
        b"correct horse\0",
        &long,
    ] {
        assert_eq!(unlock(&mut bags, SESSION, DO_UNLOCK, secret), WRONG);
        assert_eq!(
            state(&mut bags, SESSION, DO_UNLOCK, secret),
            Err(Fail::Status(WRONG_SECRET))
        );
        assert_eq!(
            check(&mut bags, SESSION, secret),
            Err(Fail::Status(WRONG_SECRET))
        );
        tries += 3;
        assert_eq!(wrong(&bags), tries);
        assert_eq!(bags.is_unlocked(SESSION), Some(false));
    }
    // An empty password asks whether one is needed: it fails, uncounted.
    assert_eq!(unlock(&mut bags, SESSION, DO_UNLOCK, &[]), WRONG);
    assert_eq!(wrong(&bags), tries);
    assert_eq!(unlock(&mut bags, SESSION, DO_UNLOCK, SECRET), Ok(()));
    assert_eq!(wrong(&bags), 0);
    // A wrong password does not lock an unlocked bag.
    assert_eq!(unlock(&mut bags, SESSION, DO_UNLOCK, b"no"), WRONG);
    assert_eq!((bags.is_unlocked(SESSION), wrong(&bags)), (Some(true), 1));
}

#[test]
fn a_bag_with_an_empty_password_says_so_and_takes_no_other() {
    let mut bags = KeyBags::in_memory();
    let handle = make(&mut bags, &[]);
    assert_eq!(
        state(&mut bags, handle, DO_ASK, &[]),
        Ok(LOCKED | NO_SECRET)
    );
    assert_eq!(unlock(&mut bags, handle, DO_UNLOCK, SECRET), WRONG);
    assert_eq!(unlock(&mut bags, handle, DO_UNLOCK, &[]), Ok(()));
}

/// A block with any byte changed, one of another size, one of another
/// machine, an old one and one that the state does not know are refused.
#[test]
fn a_changed_an_old_or_a_foreign_block_is_refused() {
    let mut bags = KeyBags::in_memory();
    let handle = make(&mut bags, SECRET);
    let block = save(&mut bags, handle);
    for at in 0..block.len() {
        let mut changed = block.clone();
        changed[at] ^= 1;
        assert_eq!(load(&mut bags, &changed), REFUSED, "byte {at}");
    }
    assert_eq!(load(&mut bags, &block[1..]), REFUSED);
    assert_eq!(load(&mut bags, &[&block[..], &[0]].concat()), REFUSED);
    assert_eq!(load(&mut bags, &[]), REFUSED);
    assert_eq!(load(&mut KeyBags::in_memory(), &block), REFUSED);
    assert!(load(&mut bags, &block).is_ok());
    // The state says that a later block of this bag was made.
    bags.state.bags[0].generation += 1;
    assert_eq!(load(&mut bags, &block), REFUSED);
    bags.state.bags.clear();
    assert_eq!(load(&mut bags, &block), REFUSED);
}

#[test]
fn nothing_stays_loaded_after_a_restart() {
    let mut bags = KeyBags::in_memory();
    let handle = make(&mut bags, SECRET);
    let block = save(&mut bags, handle);
    unlock(&mut bags, handle, DO_UNLOCK, SECRET).unwrap();
    bags.unload_all();
    assert_eq!(bags.is_unlocked(handle), None);
    let handle = load(&mut bags, &block).unwrap();
    assert_eq!(state(&mut bags, handle, DO_ASK, &[]), Ok(LOCKED));
}

/// The file has mode 600, keeps its root key, and one that cannot be read is
/// an error that says nothing of it: a new root key would lose the bags.
#[test]
fn the_state_file_is_private_and_a_bad_one_is_not_replaced() {
    use std::os::unix::fs::PermissionsExt as _;
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("sep-state");
    let root_key = KeyBags::open(path.clone()).unwrap().state.root_key;
    let mode = || std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(), 0o600);
    let mut bags = KeyBags::open(path.clone()).unwrap();
    assert_eq!(bags.state.root_key, root_key);
    make(&mut bags, SECRET);
    // The end of the machine waits for the last write.
    drop(bags);
    assert_eq!(State::load(&path).unwrap().bags.len(), 1);
    assert_eq!(mode(), 0o600);
    let other = KeyBags::open(folder.path().join("other")).unwrap();
    assert_ne!(other.state.root_key, root_key);

    let text = std::fs::read_to_string(&path).unwrap();
    let bad = text.replacen("\"version\":1", "\"version\":2", 1);
    assert_ne!(text, bad);
    for bad in [&bad, &text[..text.len() - 1], ""] {
        std::fs::write(&path, bad).unwrap();
        let error = KeyBags::open(path.clone()).err().unwrap().to_string();
        assert_eq!(error, "it is no key store state of this version");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), bad);
    }
}

/// After a write that failed no bag is made and no password is tried, until
/// the folder is there again.
#[test]
fn a_command_whose_state_cannot_be_kept_fails() {
    let folder = tempfile::tempdir().unwrap();
    let home = folder.path().join("vm");
    std::fs::create_dir(&home).unwrap();
    let mut bags = on_file(&home.join("sep-state"));
    let handle = make(&mut bags, SECRET);
    let settle = |bags: &KeyBags| bags.writer.as_ref().unwrap().settle();
    settle(&bags);
    std::fs::remove_dir_all(&home).unwrap();
    // The first one starts the write that fails.
    assert_eq!(unlock(&mut bags, handle, DO_UNLOCK, b"no"), WRONG);
    settle(&bags);
    assert_eq!(
        unlock(&mut bags, handle, DO_UNLOCK, SECRET),
        Err(Fail::Status(FAILED))
    );
    assert_eq!(bags.is_unlocked(handle), Some(false));
    settle(&bags);
    let request = body().long(0).part(SECRET);
    assert_eq!(run(&mut bags, MAKE, request), Err(Fail::Status(FAILED)));
    assert_eq!(bags.state.bags.len(), 1);

    std::fs::create_dir(&home).unwrap();
    settle(&bags);
    let _ = unlock(&mut bags, handle, DO_UNLOCK, SECRET);
    settle(&bags);
    assert_eq!(unlock(&mut bags, handle, DO_UNLOCK, SECRET), Ok(()));
}

/// What is not built fails and says so, and what is no command of a bag's
/// life is left to the rest of the key store.
#[test]
fn a_form_that_is_not_built_fails() {
    let mut bags = KeyBags::in_memory();
    let handle = make(&mut bags, SECRET);
    let not_built = Err(Fail::Bad(Bad::NotBuilt));
    let ask = body().handle(handle).word(2).part(SECRET);
    assert_eq!(run(&mut bags, SESSION_STATE, ask), not_built);
    let ask = body().handle(handle).word(2).long(0).part(SECRET);
    assert_eq!(run(&mut bags, UNLOCK, ask), not_built);
    // A session above 0 would take the place of a handle.
    let set = body().handle(handle).handle(handle + 1).part(&[]);
    assert_eq!(run(&mut bags, SET_SESSION, set), not_built);
    for command in [
        MAKE,
        SAVE,
        LOAD,
        UNLOAD,
        NAME,
        SET_SESSION,
        UNLOCK,
        EXTENDED_STATE,
        CHECK,
        WRAP,
        UNWRAP,
    ] {
        assert_eq!(
            bags.run(command, &request(9, &[0; 64]), &mut Credentials::default()),
            Some(not_built.clone())
        );
        let short = request(version(command).unwrap(), &[0xff; 12]);
        let short = bags.run(command, &short, &mut Credentials::default());
        assert!(matches!(short, Some(Err(_))), "{command:#x}");
    }
    for command in [0x07, 0x23, 0x24, 0x49] {
        let unknown = bags.run(command, &request(0, &[0; 64]), &mut Credentials::default());
        assert_eq!(unknown, None);
    }
    assert_eq!(bags.is_unlocked(handle), Some(false));
}

/// A key of the guest, made up.
const KEY: [u8; PLAIN] = [0x5a; PLAIN];
/// The classes of a user's bag: those that need the password, and the others.
const WITH_PASSWORD: [u32; 5] = [6, 7, 9, 10, 12];
const ALWAYS: [u32; 2] = [8, 11];
const SHUT: Result<Vec<u8>, Fail> = Err(Fail::Status(NO_PERMISSION));
const CHANGED: Result<Vec<u8>, Fail> = Err(Fail::Status(NOT_OURS));

fn wrap(bags: &mut KeyBags, handle: i32, class: u32) -> Result<Vec<u8>, Fail> {
    let ask = body().handle(handle).word(class).part(&KEY).word(0);
    // The size that the requests of our boots have, without the head.
    assert_eq!(ask.0.len(), 144 - BODY);
    run(bags, WRAP, ask).map(|body| {
        assert_eq!(body.len(), 136 - BODY);
        assert_eq!(body[..4], (WRAPPED as u32).to_le_bytes());
        assert_eq!(body[4 + WRAPPED..], class.to_le_bytes());
        body[4..][..WRAPPED].to_vec()
    })
}

fn unwrap(bags: &mut KeyBags, handle: i32, class: u32, key: &[u8]) -> Result<Vec<u8>, Fail> {
    let ask = body().handle(handle).word(class).part(key).part(&[]);
    run(bags, UNWRAP, ask).map(|body| {
        assert_eq!(body[..4], (PLAIN as u32).to_le_bytes());
        assert_eq!(body[4 + PLAIN..][..4], [0; 4]);
        assert_eq!(body[8 + PLAIN..], class.to_le_bytes());
        body[4..][..PLAIN].to_vec()
    })
}

/// Card #3704: a class that needs the unlocked user gives no key before the
/// right password, and does right after it, also over a restart with the same
/// state file and block.
#[test]
fn a_wrapped_key_comes_back_only_after_the_right_password() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("sep-state");
    let mut bags = KeyBags::open(path.clone()).unwrap();
    let handle = make(&mut bags, SECRET);
    let block = save(&mut bags, handle);
    set_session(&mut bags, handle);
    for class in WITH_PASSWORD {
        assert_eq!(wrap(&mut bags, SESSION, class), SHUT, "{class}");
    }
    assert_eq!(unlock(&mut bags, SESSION, DO_UNLOCK, b"wrong"), WRONG);
    assert_eq!(wrap(&mut bags, SESSION, 6), SHUT);
    assert_eq!(unlock(&mut bags, SESSION, DO_UNLOCK, SECRET), Ok(()));
    let wrapped = [&WITH_PASSWORD[..], &ALWAYS].concat().into_iter();
    let wrapped: Vec<_> = wrapped
        .map(|class| (class, wrap(&mut bags, SESSION, class).unwrap()))
        .collect();
    let back = |bags: &mut KeyBags| {
        for (class, key) in &wrapped {
            assert_eq!(unwrap(bags, SESSION, *class, key), Ok(KEY.to_vec()));
        }
    };
    back(&mut bags);

    // A restart: the same file, and the block that the guest has saved.
    drop(bags);
    let mut bags = KeyBags::open(path.clone()).unwrap();
    let gone = Err(Fail::Status(NO_SESSION));
    assert_eq!(unwrap(&mut bags, SESSION, 6, &wrapped[0].1), gone);
    let handle = load(&mut bags, &block).unwrap();
    set_session(&mut bags, handle);
    for (class, key) in &wrapped {
        let expect = match WITH_PASSWORD.contains(class) {
            true => SHUT,
            false => Ok(KEY.to_vec()),
        };
        assert_eq!(unwrap(&mut bags, SESSION, *class, key), expect, "{class}");
    }
    assert_eq!(unlock(&mut bags, SESSION, DO_UNLOCK, b"wrong"), WRONG);
    assert_eq!(unwrap(&mut bags, SESSION, 6, &wrapped[0].1), SHUT);
    assert_eq!(unlock(&mut bags, SESSION, DO_UNLOCK, SECRET), Ok(()));
    back(&mut bags);
}

/// A wrapped key with any byte changed, of another size, of another class or
/// of another bag is refused, and says nothing of the key.
#[test]
fn a_changed_or_foreign_wrapped_key_is_refused() {
    let mut bags = KeyBags::in_memory();
    let open = |bags: &mut KeyBags| {
        let handle = make(bags, SECRET);
        unlock(bags, handle, DO_UNLOCK, SECRET).unwrap();
        handle
    };
    let (handle, other) = (open(&mut bags), open(&mut bags));
    let classes = [&WITH_PASSWORD[..], &ALWAYS].concat();
    for &class in &classes {
        let wrapped = wrap(&mut bags, handle, class).unwrap();
        assert_ne!(wrapped[..PLAIN], KEY);
        for at in 0..wrapped.len() {
            let mut changed = wrapped.clone();
            changed[at] ^= 1;
            assert_eq!(unwrap(&mut bags, handle, class, &changed), CHANGED);
        }
        for size in [0, 8, 24, 32, 39] {
            let cut = &wrapped[..size];
            assert_eq!(unwrap(&mut bags, handle, class, cut), CHANGED);
        }
        assert_eq!(unwrap(&mut bags, other, class, &wrapped), CHANGED);
        for &different in classes.iter().filter(|&&other| other != class) {
            assert_eq!(unwrap(&mut bags, handle, different, &wrapped), CHANGED);
        }
    }
}

/// The handle of the system has a key for its two classes without a user, and
/// only on this machine. A bag's keys are never those.
#[test]
fn the_keys_of_the_system_need_no_user_and_open_no_bag() {
    let mut bags = KeyBags::in_memory();
    let handle = make(&mut bags, SECRET);
    unlock(&mut bags, handle, DO_UNLOCK, SECRET).unwrap();
    for class in SYSTEM_CLASSES {
        let wrapped = wrap(&mut bags, SYSTEM, class).unwrap();
        assert_eq!(unwrap(&mut bags, SYSTEM, class, &wrapped), Ok(KEY.to_vec()));
        assert_eq!(unwrap(&mut bags, handle, class, &wrapped), CHANGED);
        let of_the_user = wrap(&mut bags, handle, class).unwrap();
        assert_eq!(unwrap(&mut bags, SYSTEM, class, &of_the_user), CHANGED);
        let mut elsewhere = KeyBags::in_memory();
        assert_eq!(unwrap(&mut elsewhere, SYSTEM, class, &wrapped), CHANGED);
    }
    let not_built = Err(Fail::Bad(Bad::NotBuilt));
    for class in WITH_PASSWORD.into_iter().filter(|class| *class != 10) {
        assert_eq!(wrap(&mut bags, SYSTEM, class), not_built, "{class}");
    }
    for class in [0, 5, 13, u32::MAX] {
        assert_eq!(wrap(&mut bags, handle, class), not_built, "{class}");
    }
}

/// A bag without a password has no key for the class that needs one.
#[test]
fn a_bag_without_a_password_has_no_key_for_the_class_that_needs_one() {
    let mut bags = KeyBags::in_memory();
    let handle = make(&mut bags, &[]);
    unlock(&mut bags, handle, DO_UNLOCK, &[]).unwrap();
    assert_eq!(wrap(&mut bags, handle, 12), Err(Fail::Status(NO_SESSION)));
    assert!(wrap(&mut bags, handle, 6).is_ok());
}

/// The fields of an answer to [`EXTENDED_STATE`]: each name, the tag of its
/// value and the value.
fn extended(bags: &mut KeyBags, session: i32) -> Result<Vec<(String, u8, Vec<u8>)>, Fail> {
    /// The first element of `bytes`, and what is behind it.
    fn element(bytes: &[u8]) -> (u8, &[u8], &[u8]) {
        let (head, size) = match bytes[1] {
            0x81 => (3, usize::from(bytes[2])),
            0x82 => (4, usize::from(bytes[2]) << 8 | usize::from(bytes[3])),
            short => (2, usize::from(short)),
        };
        // The short form is used where it can be.
        assert!(head == 2 && size < 0x80 || size >= [0x80, 0x100][head - 3]);
        let (content, rest) = bytes[head..].split_at(size);
        (bytes[0], content, rest)
    }
    let ask = body().handle(session).word(0);
    let answer = run(bags, EXTENDED_STATE, ask)?;
    let (size, der) = answer.split_first_chunk::<4>().unwrap();
    let size = u32::from_le_bytes(*size) as usize;
    assert_eq!(der.len(), size.next_multiple_of(4));
    let (tag, mut set, rest) = element(&der[..size]);
    assert_eq!((tag, rest.len()), (DER_SET, 0));
    let mut fields = Vec::new();
    while !set.is_empty() {
        let (tag, field, others) = element(set);
        assert_eq!(tag, DER_SEQUENCE);
        let (tag, name, value) = element(field);
        assert_eq!(tag, DER_TEXT);
        let (tag, value, rest) = element(value);
        assert!(rest.is_empty());
        let name = String::from_utf8(name.to_vec()).unwrap();
        fields.push((name, tag, value.to_vec()));
        set = others;
    }
    Ok(fields)
}

/// Card #3694: the state of a session has the fields of the user's file, in
/// their order, and what the model knows of the bag: locked before the
/// password and after a wrong one, unlocked after the right one, and locked
/// again after a restart. The names are made up.
#[test]
fn the_state_of_a_session_has_the_fields_of_the_users_file() {
    let mut bags = KeyBags::in_memory();
    let handle = make(&mut bags, SECRET);
    let block = save(&mut bags, handle);
    set_session(&mut bags, handle);
    // Without the file the request fails, for a session that is there.
    let no_data = Err(Fail::Bad(Bad::NoSessionData));
    let no_session = Err(Fail::Status(NO_SESSION));
    assert_eq!(extended(&mut bags, SESSION), no_data);
    assert_eq!(extended(&mut bags, SESSION + 1), no_session);

    let file = b"first zero\nis-shut locked\nflags state\nlast zero-bytes";
    bags.give_session_data(SepSession::parse(file).unwrap());
    let fields = |locked, state| {
        Ok(vec![
            ("first".to_string(), DER_NUMBER, vec![0]),
            ("is-shut".to_string(), DER_NUMBER, vec![locked]),
            ("flags".to_string(), DER_NUMBER, vec![state]),
            ("last".to_string(), DER_BYTES, vec![0; 16]),
        ])
    };
    let shut = fields(1, LOCKED as u8);
    assert_eq!(extended(&mut bags, SESSION), shut);
    assert_eq!(unlock(&mut bags, SESSION, DO_UNLOCK, b"wrong"), WRONG);
    assert_eq!(extended(&mut bags, SESSION), shut);
    assert_eq!(unlock(&mut bags, SESSION, DO_UNLOCK, SECRET), Ok(()));
    let open = fields(0, UNLOCKED_SINCE_BOOT as u8);
    assert_eq!(extended(&mut bags, SESSION), open);

    // The data is of the machine and outlives a restart, the bag does not.
    bags.unload_all();
    assert_eq!(extended(&mut bags, SESSION), no_session);
    let handle = load(&mut bags, &block).unwrap();
    assert_eq!(extended(&mut bags, handle), shut);

    // The longest file that is taken.
    let long: String = (10..42)
        .map(|n| {
            format!(
                "{}{n} {}\n",
                "n".repeat(30),
                if n == 10 { "locked" } else { "zero-bytes" }
            )
        })
        .collect();
    bags.give_session_data(SepSession::parse(long.as_bytes()).unwrap());
    assert_eq!(extended(&mut bags, handle).unwrap().len(), 32);
}

/// A number has the fewest bytes that keep its sign bit 0.
#[test]
fn a_number_of_an_answer_is_as_short_as_it_can_be() {
    for (number, bytes) in [
        (0, &[0][..]),
        (0x7f, &[0x7f]),
        (0x80, &[0, 0x80]),
        (0x7fff, &[0x7f, 0xff]),
        (0x8000, &[0, 0x80, 0]),
        (u32::MAX, &[0, 0xff, 0xff, 0xff, 0xff]),
    ] {
        let element = [&[DER_NUMBER, bytes.len() as u8], bytes].concat();
        assert_eq!(der_number(number), element, "{number:#x}");
    }
}

/// A guest does not fill the host's memory with handles.
#[test]
fn the_number_of_handles_has_a_limit() {
    let mut bags = KeyBags::in_memory();
    let handle = make(&mut bags, SECRET);
    let block = save(&mut bags, handle);
    for _ in 1..MOST_HANDLES {
        load(&mut bags, &block).unwrap();
    }
    assert_eq!(load(&mut bags, &block), Err(Fail::Bad(Bad::TooMany)));
    let set = body().handle(handle).handle(SESSION).part(&[]);
    assert_eq!(
        run(&mut bags, SET_SESSION, set),
        Err(Fail::Bad(Bad::TooMany))
    );
    unload(&mut bags, handle).unwrap();
    assert!(load(&mut bags, &block).is_ok());
}

/// Card #3704: a machine makes bags without an end. The one that was not used
/// for the longest time makes room, and never one that is loaded.
#[test]
fn an_old_bag_makes_room_for_a_new_one_when_the_file_is_full() {
    let mut bags = KeyBags::in_memory();
    let saved = |bags: &mut KeyBags, keep: bool| {
        let handle = make(bags, SECRET);
        let block = save(bags, handle);
        if !keep {
            unload(bags, handle).unwrap();
        }
        (handle, block)
    };
    let (loaded, loaded_block) = saved(&mut bags, true);
    let (used, used_block) = saved(&mut bags, true);
    let (_, old_block) = saved(&mut bags, false);
    for _ in 3..MOST_BAGS {
        saved(&mut bags, false);
    }
    // The second bag was unlocked last, and no handle names it any more.
    unlock(&mut bags, used, DO_UNLOCK, SECRET).unwrap();
    unload(&mut bags, used).unwrap();
    for _ in 0..MOST_BAGS - 2 {
        assert!(
            load(&mut bags, &used_block)
                .map(|again| unload(&mut bags, again))
                .is_ok()
        );
        saved(&mut bags, false);
        assert_eq!(bags.state.bags.len(), MOST_BAGS);
    }
    assert_eq!(load(&mut bags, &old_block), REFUSED);
    // One more, and the second bag is the oldest one.
    saved(&mut bags, false);
    assert_eq!(load(&mut bags, &used_block), REFUSED);
    assert_eq!(unlock(&mut bags, loaded, DO_UNLOCK, SECRET), Ok(()));
    assert!(load(&mut bags, &loaded_block).is_ok());
}

/// The body of the fuzz target over a seeded mutator.
#[test]
fn the_fuzz_body_of_the_key_bags_holds_on_seeded_requests() {
    let mut mutator = crate::apple::agx::fuzzing::Mutator::new(0x3678);
    for _ in 0..3_000 {
        let mut input = Vec::new();
        while input.len() < 400 {
            let step = mutator.step();
            // Mostly a command of the list, a low version, and a body of
            // small words, so that sizes and handles are often good.
            // Some bodies end inside a word.
            let cut = (step >> 40) as u8 % 5;
            input.extend([(step % 10) as u8, (step >> 8) as u8 % 3, 64 - cut]);
            for word in 0..16 {
                let low = (step >> word) as u32 % 4;
                input.extend(if word % 5 == 4 { u32::MAX } else { low }.to_le_bytes());
            }
            input.truncate(input.len() - usize::from(cut));
        }
        super::super::fuzzing::key_bags(&input);
    }
}

/// The body of the fuzz target for the user's file, over changed files.
#[test]
fn the_fuzz_body_of_the_session_file_holds_on_seeded_files() {
    let file = b"# made up\nalpha zero\nbeta locked\ngamma state\ndelta zero-bytes\n";
    let mut mutator = crate::apple::agx::fuzzing::Mutator::new(0x3694);
    let mut taken = 0;
    for _ in 0..3_000 {
        let mut input = file.to_vec();
        for _ in 0..mutator.step() % 4 {
            let step = mutator.step();
            let at = (step >> 8) as usize % input.len();
            match step % 3 {
                0 => input[at] = (step >> 40) as u8,
                1 => drop(input.remove(at)),
                _ => input.insert(at, input[(step >> 24) as usize % input.len()]),
            }
        }
        taken += u32::from(super::super::fuzzing::session_file(&input));
    }
    assert!((100..3_000).contains(&taken), "{taken}");
}

/// Card #3759: a check of the password that names a context of the credential
/// manager. Only the right password of the context's user proves something.
#[test]
fn only_the_right_password_of_the_user_gives_a_context_its_proof() {
    use super::super::credentials::{self, Credentials, tests as contexts};
    const USER: i32 = -contexts::USER.cast_signed();
    let mut bags = KeyBags::in_memory();
    let mut all = Credentials::default();
    let check =
        |bags: &mut KeyBags, all: &mut Credentials, session, secret: &[u8], context: &[u8]| {
            let body = body().handle(session).part(secret).part(context);
            bags.run(CHECK, &request(1, &body.0), all).unwrap()
        };
    let context = contexts::create(&mut all);
    // No bag of the user is loaded.
    assert_eq!(
        check(&mut bags, &mut all, USER, SECRET, &context),
        Err(Fail::Status(FAILED))
    );
    let handle = make(&mut bags, SECRET);
    let set = body().handle(handle).handle(USER).part(&[]);
    assert_eq!(run(&mut bags, SET_SESSION, set), Ok(vec![]));

    let met = |all: &mut Credentials, context| contexts::rule(all, context).unwrap().0;
    let wrong = Err(Fail::Status(WRONG_SECRET));
    // A wrong and a missing password, in the request and in the context.
    for secret in [&b"incorrect horse"[..], b""] {
        assert_eq!(check(&mut bags, &mut all, USER, secret, &context), wrong);
        assert!(!met(&mut all, &context));
    }
    all.set_label(Some(contexts::LABEL.into()));
    // What was entered is in a context of its own, which the check names in the
    // place of the password.
    let enter = |all: &mut Credentials, password: &[u8]| {
        let own = contexts::create(all);
        let body = contexts::packed(all, &own, password);
        contexts::run(all, credentials::SET, &body).unwrap();
        own
    };
    let mistyped = enter(&mut all, b"incorrect horse");
    let nothing = contexts::create(&mut all);
    let ended = enter(&mut all, SECRET);
    contexts::run(&mut all, credentials::DELETE, &ended).unwrap();
    // A program told this context to forget the right one (card #3848).
    let forgot = contexts::entered(&mut all, contexts::USER);
    let empty = [&forgot[..], &credentials::PACKED.to_le_bytes(), &[0; 17]].concat();
    contexts::run(&mut all, credentials::SET, &empty).unwrap();
    for own in [mistyped, nothing, ended, forgot, [0; 16]] {
        assert_eq!(check(&mut bags, &mut all, USER, &own, &context), wrong);
        assert!(!met(&mut all, &context));
    }
    // The right one without the context: nothing for the context.
    assert_eq!(
        check(&mut bags, &mut all, USER, SECRET, b""),
        Ok(vec![0; 8])
    );
    assert!(!met(&mut all, &context));
    // A handle that is no user's session, and a name of another size.
    for (session, name) in [(handle, &context[..]), (USER, &context[1..])] {
        let failed = check(&mut bags, &mut all, session, SECRET, name);
        assert_eq!(failed, Err(Bad::NotBuilt.into()));
    }
    assert!(!met(&mut all, &context));

    // The right one, in the request, and then in the context.
    assert_eq!(
        check(&mut bags, &mut all, USER, SECRET, &context),
        Ok(vec![0; 8])
    );
    assert!(met(&mut all, &context));
    assert_eq!(check(&mut bags, &mut all, USER, b"wrong", &context), wrong);
    assert!(!met(&mut all, &context));
    let own = enter(&mut all, SECRET);
    assert!(!met(&mut all, &context));
    assert_eq!(
        check(&mut bags, &mut all, USER, &own, &context),
        Ok(vec![0; 8])
    );
    // The context that was named is proven, and not the one with the password.
    assert!(met(&mut all, &context) && !met(&mut all, &own));

    // The user has no password: none is not taken for the right one.
    const OTHER: i32 = USER - 1;
    let handle = make(&mut bags, b"");
    let set = body().handle(handle).handle(OTHER).part(&[]);
    assert_eq!(run(&mut bags, SET_SESSION, set), Ok(vec![]));
    let free = contexts::create(&mut all);
    for secret in [&b""[..], &nothing] {
        assert_eq!(check(&mut bags, &mut all, OTHER, secret, &free), wrong);
    }
    // The right password of a user, for the context of another one.
    let handle = make(&mut bags, b"of another user");
    let set = body().handle(handle).handle(OTHER - 1).part(&[]);
    assert_eq!(run(&mut bags, SET_SESSION, set), Ok(vec![]));
    let foreign = check(&mut bags, &mut all, OTHER - 1, b"of another user", &free);
    assert_eq!(foreign, Err(Fail::Status(FAILED)));
    assert!(!met(&mut all, &free));

    // The context has ended.
    contexts::run(&mut all, credentials::DELETE, &context).unwrap();
    let ended = check(&mut bags, &mut all, USER, SECRET, &context);
    assert_eq!(ended, Err(Fail::Status(FAILED)));
}
