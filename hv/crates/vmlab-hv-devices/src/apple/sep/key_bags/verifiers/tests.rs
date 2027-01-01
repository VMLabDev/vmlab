//! The verifiers on requests that the tests build: each rule of the module's
//! text. The passwords and the users are made up. The sizes of the requests
//! are those of our boots (`card-3859.md`).

use super::super::super::fuzzing::request;
use super::*;

const SECRET: &[u8] = b"correct horse";
const OTHER: &[u8] = b"battery staple";
const USER_1: [u8; USER] = [1; USER];
const USER_2: [u8; USER] = [2; USER];
/// The size of the options in the requests of our boots.
const OPTIONS: [u8; 36] = [0; 36];

/// A file with a field for each source of a block. The names are made up.
const FILE: &str =
    "shut locked\nk block-kind\nu block-user\nz block-zero\ne block-zero-bytes\nn block-name\n";

fn with_data(mut bags: KeyBags) -> KeyBags {
    bags.give_session_data(SepSession::parse(FILE.as_bytes()).unwrap());
    bags
}

/// A body: eight bytes, the options, and `rest`.
fn body(rest: &[&[u8]]) -> Vec<u8> {
    [&[0; 8][..], &part(&OPTIONS), &rest.concat()].concat()
}

fn run(bags: &mut KeyBags, command: u8, body: &[u8]) -> Result<Vec<u8>, Fail> {
    let contexts = &mut Credentials::default();
    bags.run(command, &request(0, body), contexts)
        .expect("a command of the verifiers")
}

/// The part that an answer begins with.
fn first(answer: &[u8]) -> Vec<u8> {
    let size = u32::from_le_bytes(answer[..4].try_into().unwrap()) as usize;
    answer[4..][..size].to_vec()
}

fn new(bags: &mut KeyBags, secret: &[u8], user: &[u8]) -> Result<Vec<u8>, Fail> {
    let body = body(&[&[0; 4], &part(secret), &part(user)]);
    run(bags, NEW, &body).map(|answer| first(&answer))
}

fn check(bags: &mut KeyBags, secret: &[u8], token: &[u8], verifier: &[u8]) -> Result<(), Fail> {
    let rest = [
        &[0; 4][..],
        &part(secret),
        &part(verifier),
        &part(token),
        &[0; 4],
    ];
    run(bags, CHECK, &body(&rest)).map(|answer| assert_eq!(answer, [0; 8]))
}

fn change(bags: &mut KeyBags, old: &[u8], verifier: &[u8], secret: &[u8]) -> Result<Vec<u8>, Fail> {
    change_for(bags, old, verifier, &USER_1, secret)
}

fn change_for(
    bags: &mut KeyBags,
    old: &[u8],
    verifier: &[u8],
    user: &[u8],
    secret: &[u8],
) -> Result<Vec<u8>, Fail> {
    let rest = [&part(old)[..], &part(verifier), &part(user), &part(secret)];
    run(bags, CHANGE, &body(&rest)).map(|answer| first(&answer))
}

fn token(bags: &mut KeyBags, verifier: &[u8], secret: &[u8]) -> Result<Vec<u8>, Fail> {
    let rest = [&part(secret)[..], &part(verifier), &part(&USER_1)];
    run(bags, TOKEN, &body(&rest)).map(|answer| first(&answer))
}

const WRONG: Result<(), Fail> = Err(Fail::Status(WRONG_SECRET));
const REFUSED: Result<(), Fail> = Err(Fail::Status(FAILED));

/// A yes comes only for the right password of its own user.
#[test]
fn only_the_right_password_of_its_own_user_passes() {
    let mut bags = with_data(KeyBags::in_memory());
    let one = new(&mut bags, SECRET, &USER_1).unwrap();
    let two = new(&mut bags, OTHER, &USER_2).unwrap();
    assert_eq!(check(&mut bags, SECRET, &[], &one), Ok(()));
    assert_eq!(check(&mut bags, OTHER, &[], &two), Ok(()));
    assert_eq!(check(&mut bags, OTHER, &[], &one), WRONG);
    assert_eq!(check(&mut bags, SECRET, &[], &two), WRONG);
    for secret in [
        &b""[..],
        b"correct hors",
        b"correct horse\0",
        b"Correct horse",
    ] {
        assert_eq!(check(&mut bags, secret, &[], &one), WRONG);
    }
    // Two users with one password have nothing in common that shows it.
    let same = new(&mut bags, SECRET, &[3; USER]).unwrap();
    assert_ne!(one[Block::SALT..], same[Block::SALT..]);
}

/// The block has no password, and with a byte changed, of another size, of
/// another machine or of a bag it is refused, with the right password too.
#[test]
fn a_changed_or_a_foreign_verifier_is_refused() {
    let mut bags = with_data(KeyBags::in_memory());
    let verifier = new(&mut bags, SECRET, &USER_1).unwrap();
    assert!(!verifier.windows(SECRET.len()).any(|bytes| bytes == SECRET));
    for at in 0..verifier.len() {
        let mut changed = verifier.clone();
        changed[at] ^= 1;
        assert_eq!(
            check(&mut bags, SECRET, &[], &changed),
            REFUSED,
            "byte {at}"
        );
    }
    assert_eq!(check(&mut bags, SECRET, &[], &verifier[1..]), REFUSED);
    assert_eq!(check(&mut bags, SECRET, &[], &[]), REFUSED);
    let mut other = with_data(KeyBags::in_memory());
    assert_eq!(check(&mut other, SECRET, &[], &verifier), REFUSED);
    // A bag with the same password is no verifier, and the other way round.
    let bag = Block::seal(&bags.state, Block::MAGIC, random(), 1, 2, SECRET);
    assert_eq!(check(&mut bags, SECRET, &[], &bag.0), REFUSED);
    let load = [&[0; 8][..], &part(&verifier)].concat();
    assert_eq!(run(&mut bags, LOAD, &load), Err(Fail::Status(FAILED)));
    // None of these was a guess.
    assert_eq!(bags.state.verifiers[0].wrong, 0);
}

/// Each wrong password is counted for its own verifier, in the file before the
/// answer is used, and a restart does not forget it.
#[test]
fn wrong_passwords_are_counted_for_each_verifier_and_outlive_a_restart() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("sep-state");
    let mut bags = with_data(KeyBags::open(path.clone()).unwrap());
    bags.rounds = 2;
    let one = new(&mut bags, SECRET, &USER_1).unwrap();
    let two = new(&mut bags, OTHER, &USER_2).unwrap();
    let wrong = |bags: &KeyBags| [0, 1].map(|at| bags.state.verifiers[at].wrong);
    for tries in 1..=3 {
        assert_eq!(check(&mut bags, b"no", &[], &one), WRONG);
        assert_eq!(wrong(&bags), [tries, 0]);
    }
    assert!(change(&mut bags, b"no", &one, OTHER).is_err());
    assert!(token(&mut bags, &one, b"no").is_err());
    assert_eq!(wrong(&bags), [5, 0]);
    // No password is no guess.
    assert_eq!(check(&mut bags, &[], &[], &one), WRONG);
    assert_eq!(wrong(&bags), [5, 0]);
    drop(bags);
    let mut bags = with_data(KeyBags::open(path).unwrap());
    assert_eq!(wrong(&bags), [5, 0]);
    assert_eq!(check(&mut bags, OTHER, &[], &two), Ok(()));
    assert_eq!(wrong(&bags), [5, 0]);
    assert_eq!(check(&mut bags, SECRET, &[], &one), Ok(()));
    assert_eq!(wrong(&bags), [0, 0]);
    // A restart of the guest alone unloads the bags and keeps the verifiers.
    bags.unload_all();
    assert_eq!(check(&mut bags, SECRET, &[], &one), Ok(()));
}

/// After a change only the new password and the new block are good.
#[test]
fn a_changed_password_replaces_the_old_one() {
    let mut bags = with_data(KeyBags::in_memory());
    let old = new(&mut bags, SECRET, &USER_1).unwrap();
    let access = token(&mut bags, &old, SECRET).unwrap();
    let wrong = Err(Fail::Status(WRONG_SECRET));
    assert_eq!(change(&mut bags, OTHER, &old, OTHER), wrong);
    assert_eq!(change(&mut bags, &[], &old, OTHER), wrong);
    assert_eq!(check(&mut bags, SECRET, &[], &old), Ok(()));
    let new = change(&mut bags, SECRET, &old, OTHER).unwrap();
    assert_eq!(check(&mut bags, SECRET, &[], &new), WRONG);
    assert_eq!(check(&mut bags, OTHER, &[], &new), Ok(()));
    // The token goes on with the verifier, and the old block does not.
    assert_eq!(check(&mut bags, OTHER, &access, &new), Ok(()));
    for secret in [SECRET, OTHER] {
        assert_eq!(check(&mut bags, secret, &[], &old), REFUSED);
    }
    assert!(change(&mut bags, SECRET, &old, SECRET).is_err());
    assert_eq!(bags.state.verifiers.len(), 1);
}

/// A second user gets a verifier from the one and the password of the first.
/// Each has their own password then, and the keys are the same.
#[test]
fn a_second_user_needs_the_password_of_the_first_and_gets_one_of_their_own() {
    let mut bags = with_data(KeyBags::in_memory());
    let one = new(&mut bags, SECRET, &USER_1).unwrap();
    let access = token(&mut bags, &one, SECRET).unwrap();
    for wrong in [&b"no"[..], b"", OTHER] {
        assert!(change_for(&mut bags, wrong, &one, &USER_2, OTHER).is_err());
    }
    assert_eq!(bags.state.verifiers.len(), 1);
    let two = change_for(&mut bags, SECRET, &one, &USER_2, OTHER).unwrap();
    assert_eq!(check(&mut bags, SECRET, &access, &one), Ok(()));
    assert_eq!(check(&mut bags, OTHER, &access, &two), Ok(()));
    assert_eq!(check(&mut bags, OTHER, &access, &one), WRONG);
    assert_eq!(check(&mut bags, SECRET, &access, &two), WRONG);
    // Each has a count of their own.
    let wrong: Vec<u32> = bags.state.verifiers.iter().map(|one| one.wrong).collect();
    assert_eq!(wrong, [1, 1]);
    // A new one of the second user ends the older one, and not the first's.
    let again = change_for(&mut bags, SECRET, &one, &USER_2, b"third").unwrap();
    assert_eq!(check(&mut bags, OTHER, &access, &two), REFUSED);
    assert_eq!(check(&mut bags, b"third", &access, &again), Ok(()));
    assert_eq!(check(&mut bags, SECRET, &access, &one), Ok(()));
    assert_eq!(bags.state.verifiers.len(), 2);
    let fresh = new(&mut bags, OTHER, &USER_2).unwrap();
    assert_eq!(check(&mut bags, b"third", &access, &again), REFUSED);
    // It has other keys, so it does not open the token of the first user.
    assert_eq!(check(&mut bags, OTHER, &[], &fresh), Ok(()));
    assert_eq!(check(&mut bags, OTHER, &access, &fresh), REFUSED);
}

/// The guest keeps room for a block by this answer (stop G3540).
#[test]
fn the_size_of_a_block_is_the_one_that_is_made() {
    let mut bags = with_data(KeyBags::in_memory());
    let one = new(&mut bags, SECRET, &USER_1).unwrap();
    let access = token(&mut bags, &one, SECRET).unwrap();
    let mut ask = |kind: u32| run(&mut bags, SIZE, &body(&[&kind.to_le_bytes()]));
    for (kind, block) in [(KIND_TOKEN, &access), (KIND_VERIFIER, &one)] {
        assert_eq!(ask(kind), Ok((block.len() as u64).to_le_bytes().to_vec()));
    }
    for kind in [0, 3, u32::MAX] {
        assert_eq!(ask(kind), Err(Fail::Bad(Bad::NotBuilt)));
    }
}

/// The state of a block says what it is and whose, and nothing of a changed
/// one.
#[test]
fn the_state_of_a_block_has_the_fields_of_the_users_file() {
    let mut bags = with_data(KeyBags::in_memory());
    let one = new(&mut bags, SECRET, &USER_1).unwrap();
    let access = token(&mut bags, &one, SECRET).unwrap();
    let ask = |bags: &mut KeyBags, block: &[u8]| {
        run(bags, STATE, &body(&[&part(block)])).map(|answer| first(&answer))
    };
    let field = |name: &str, value: Vec<u8>| {
        der(
            DER_SEQUENCE,
            &[der(DER_TEXT, name.as_bytes()), value].concat(),
        )
    };
    let set = |kind: u32, name: &[u8]| {
        let fields = [
            field("k", der_number(kind)),
            field("u", der(DER_BYTES, &USER_1)),
            field("z", der_number(0)),
            field("e", der(DER_BYTES, &[0; 8])),
            field("n", der(DER_BYTES, name)),
        ];
        der(DER_SET, &fields.concat())
    };
    assert_eq!(ask(&mut bags, &one), Ok(set(KIND_VERIFIER, &one[8..24])));
    assert_eq!(ask(&mut bags, &access), Ok(set(KIND_TOKEN, &access[8..24])));
    for block in [&one, &access] {
        for at in 0..block.len() {
            let mut changed = block.clone();
            changed[at] ^= 1;
            let refused = Err(Fail::Status(FAILED));
            assert_eq!(ask(&mut bags, &changed), refused, "byte {at}");
        }
    }
}

/// Without a field for each source the guest could not ask what a block is, and
/// it asks before each check of a password, of the first user too. So it gets no
/// block, and no size for one: the answers from before card #3859.
#[test]
fn a_file_without_each_field_of_a_block_makes_no_block() {
    let lines: Vec<&str> = FILE.lines().collect();
    let mut files = vec![None, Some("shut locked\nx zero\nl password-label".into())];
    files.extend((1..lines.len()).map(|at| {
        let mut some = lines.clone();
        some.remove(at);
        Some(some.join("\n"))
    }));
    files.push(Some(lines[..2].join("\n")));
    let none = Err(Fail::Bad(Bad::NoBlockData));
    for file in files {
        // A machine that made blocks with the whole file, and then lost it.
        let mut bags = with_data(KeyBags::in_memory());
        let one = new(&mut bags, SECRET, &USER_1).unwrap();
        bags.session_data = file.map(|text: String| SepSession::parse(text.as_bytes()).unwrap());
        assert_eq!(new(&mut bags, SECRET, &USER_2), none);
        assert_eq!(token(&mut bags, &one, SECRET), none);
        assert_eq!(change(&mut bags, SECRET, &one, OTHER), none);
        assert_eq!(change_for(&mut bags, SECRET, &one, &USER_2, OTHER), none);
        assert_eq!(run(&mut bags, STATE, &body(&[&part(&one)])), none);
        let size = request(0, &body(&[&KIND_VERIFIER.to_le_bytes()]));
        assert_eq!(bags.run(SIZE, &size, &mut Credentials::default()), None);
        // Nothing was made, and a check is as strict as ever.
        assert_eq!(bags.state.verifiers.len(), 1);
        assert_eq!(check(&mut bags, OTHER, &[], &one), WRONG);
        assert_eq!(check(&mut bags, SECRET, &[], &one), Ok(()));
    }
}

/// A token is made and opened only with the password of its own verifier.
#[test]
fn a_token_needs_the_password_of_its_own_verifier() {
    let mut bags = with_data(KeyBags::in_memory());
    let one = new(&mut bags, SECRET, &USER_1).unwrap();
    let two = new(&mut bags, SECRET, &USER_2).unwrap();
    assert!(token(&mut bags, &one, OTHER).is_err());
    assert!(token(&mut bags, &one, &[]).is_err());
    let access = token(&mut bags, &one, SECRET).unwrap();
    assert_eq!(check(&mut bags, SECRET, &access, &one), Ok(()));
    assert_eq!(check(&mut bags, OTHER, &access, &one), WRONG);
    assert_eq!(check(&mut bags, SECRET, &access, &two), REFUSED);
    for at in 0..access.len() {
        let mut changed = access.clone();
        changed[at] ^= 1;
        assert_eq!(
            check(&mut bags, SECRET, &changed, &one),
            REFUSED,
            "byte {at}"
        );
    }
    assert_eq!(check(&mut bags, SECRET, &access[1..], &one), REFUSED);
}

/// A request that is not known whole makes nothing, and the number of
/// verifiers has a limit that takes none of another user.
#[test]
fn a_verifier_is_made_only_from_a_request_that_is_known_whole() {
    let mut bags = with_data(KeyBags::in_memory());
    let not_built = Err(Fail::Bad(Bad::NotBuilt));
    assert_eq!(new(&mut bags, &[], &USER_1), not_built);
    assert_eq!(new(&mut bags, SECRET, &USER_1[1..]), not_built);
    let good = body(&[&[0; 4], &part(SECRET), &part(&USER_1)]);
    let mut number = good.clone();
    number[48] = 1;
    assert_eq!(run(&mut bags, NEW, &number), not_built);
    assert_eq!(
        run(&mut bags, NEW, &[&good[..], &[0; 4]].concat()),
        not_built
    );
    assert!(run(&mut bags, NEW, &good[..good.len() - 4]).is_err());
    assert!(bags.state.verifiers.is_empty());
    let verifier = first(&run(&mut bags, NEW, &good).unwrap());
    let record = bags.state.verifiers[0].clone();
    bags.state.verifiers.resize(MOST_VERIFIERS, record);
    bags.state.verifiers[1..]
        .iter_mut()
        .for_each(|one| one.user = None);
    let full = Err(Fail::Bad(Bad::TooMany));
    assert_eq!(new(&mut bags, SECRET, &USER_2), full);
    assert_eq!(check(&mut bags, SECRET, &[], &verifier), Ok(()));
}

/// A state file without a verifier is the one that an older vmlab-hv wrote,
/// and one from before this card reads.
#[test]
fn a_state_file_without_a_verifier_is_as_before() {
    let state = State::new();
    let text = String::from_utf8(state.text().to_vec()).unwrap();
    assert!(!text.contains("verifiers"));
    assert!(serde_json::from_str::<State>(&text).is_ok());
}

#[test]
fn the_fuzz_body_of_the_users_holds_on_seeded_requests() {
    let mut mutator = crate::apple::agx::fuzzing::Mutator::new(0x3859);
    for _ in 0..3_000 {
        let mut input = Vec::new();
        while input.len() < 300 {
            let step = mutator.step();
            // Three short passwords, so that the right one comes often.
            let text = vec![b'a' + (step >> 24) as u8 % 3; (step >> 32) as usize % 3];
            input.extend([step as u8, (step >> 8) as u8 % 4, text.len() as u8]);
            input.extend(text);
        }
        super::super::super::fuzzing::users(&input);
    }
}
