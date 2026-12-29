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
    bags.run(command, &request(version(command).unwrap(), &body.0))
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
    let ask = body().handle(handle).word(0);
    assert_eq!(run(&mut bags, EXTENDED_STATE, ask), not_built);
    let ask = body().handle(SESSION).word(0);
    assert_eq!(
        run(&mut bags, EXTENDED_STATE, ask),
        Err(Fail::Status(NO_SESSION))
    );
    // A session above 0 would take the place of a handle.
    let set = body().handle(handle).handle(handle + 1).part(&[]);
    assert_eq!(run(&mut bags, SET_SESSION, set), not_built);
    for command in [MAKE, SAVE, LOAD, UNLOAD, NAME, SET_SESSION, UNLOCK, CHECK] {
        assert_eq!(
            bags.run(command, &request(9, &[0; 64])),
            Some(not_built.clone())
        );
        let short = bags.run(command, &request(version(command).unwrap(), &[0xff; 12]));
        assert!(matches!(short, Some(Err(_))), "{command:#x}");
    }
    for command in [0x07, 0x08, 0x45, 0x49] {
        assert_eq!(bags.run(command, &request(0, &[0; 64])), None);
    }
    assert_eq!(bags.is_unlocked(handle), Some(false));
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
            input.extend([(step % 8) as u8, (step >> 8) as u8 % 3, 64 - cut]);
            for word in 0..16 {
                let low = (step >> word) as u32 % 4;
                input.extend(if word % 5 == 4 { u32::MAX } else { low }.to_le_bytes());
            }
            input.truncate(input.len() - usize::from(cut));
        }
        super::super::fuzzing::key_bags(&input);
    }
}
