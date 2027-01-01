//! The verifiers on requests that the tests build: each rule of the module's
//! text. The passwords and the users are made up. The sizes of the requests
//! are those of our boots (`card-3859.md`).

use super::super::super::fuzzing::request;
use super::*;

const SECRET: &[u8] = b"correct horse";
const USER_1: [u8; USER] = [1; USER];
const USER_2: [u8; USER] = [2; USER];
/// The size of the options in the requests of our boots.
const OPTIONS: [u8; 36] = [0; 36];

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

/// A request that is not known whole makes nothing, and the number of
/// verifiers has a limit that takes none of another user.
#[test]
fn a_verifier_is_made_only_from_a_request_that_is_known_whole() {
    let mut bags = KeyBags::in_memory();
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
    assert!(run(&mut bags, NEW, &good).is_ok());
    let record = bags.state.verifiers[0].clone();
    bags.state.verifiers.resize(MOST_VERIFIERS, record);
    bags.state.verifiers[1..]
        .iter_mut()
        .for_each(|one| one.user = None);
    let full = Err(Fail::Bad(Bad::TooMany));
    assert_eq!(new(&mut bags, SECRET, &USER_2), full);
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
