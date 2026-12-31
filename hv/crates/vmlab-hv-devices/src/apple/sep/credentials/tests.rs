//! The contexts on requests that the tests build. The passwords, the users and
//! the names of the rules are made up. The sizes of the frame are those of the
//! requests of our 27.3.1 boots (`card-3759.md`).

use super::*;

pub const USER: u32 = 501;

/// A request of `command` with `body`, as the program of [`USER`] sends it.
pub fn request(command: u8, body: &[u8]) -> Vec<u8> {
    let mut bytes = vec![1, 0, HEAD as u8, 0, 7, 0, 0, 0];
    bytes.resize(0x0c, 0);
    bytes.extend(USER.to_le_bytes());
    bytes.resize(HEAD, 0);
    bytes.extend(MAGIC);
    bytes.extend([command, 0, 0, 0]);
    bytes.extend(body);
    bytes
}

pub fn run(all: &mut Credentials, command: u8, body: &[u8]) -> Result<Vec<u8>, Refusal> {
    let answer = all.answer(&request(command, body));
    answer
        .map(|(named, answer)| {
            assert_eq!(named, command);
            // A version, the size of the head and the number of the request.
            assert_eq!(answer[..ANSWER_HEAD], [1, 0, 12, 0, 7, 0, 0, 0, 0, 0, 0, 0]);
            answer[ANSWER_HEAD..].to_vec()
        })
        .map_err(|(_, refusal)| refusal)
}

pub fn create(all: &mut Credentials) -> Handle {
    let answer = run(all, CREATE, &USER.to_le_bytes()).unwrap();
    assert_eq!(answer.len(), 0x15);
    *answer.first_chunk().unwrap()
}

/// Whether the rule is met, and the state of its condition.
pub fn rule(all: &mut Credentials, handle: &Handle) -> Result<(bool, u32), Refusal> {
    ask(all, USER, &question(handle, &[]))
}

/// A question about the first rule, with its parameters: a type and the data.
fn question(handle: &Handle, parameters: &[(u32, &[u8])]) -> Vec<u8> {
    let mut body = [&handle[..], RULES[0], &[0, 1, 0, 0, 0, 0]].concat();
    body.extend((parameters.len() as u32).to_le_bytes());
    for (kind, data) in parameters {
        body.extend(kind.to_le_bytes());
        body.extend((data.len() as u32).to_le_bytes());
        body.extend(*data);
    }
    body
}

/// Ask it as a program of the user `asker`.
fn ask(all: &mut Credentials, asker: u32, body: &[u8]) -> Result<(bool, u32), Refusal> {
    let mut bytes = request(VERIFY, body);
    bytes[0x0c..0x10].copy_from_slice(&asker.to_le_bytes());
    let answer = all.answer(&bytes).map_err(|(_, refusal)| refusal)?.1;
    let answer = &answer[ANSWER_HEAD..];
    assert_eq!((answer.len(), word(answer, 4)), (24, Ok(CHECKED)));
    Ok((answer[0] != 0, word(answer, 8).unwrap()))
}

/// The parameter of the type 4 names a user, and so does the program that
/// asks. The proof has to be of each of them.
#[test]
fn a_rule_is_met_only_for_the_user_that_the_question_names() {
    let mut all = Credentials::default();
    let handle = create(&mut all);
    let (same, other) = (USER.to_le_bytes(), (USER + 1).to_le_bytes());
    let nobody = NO_USER.to_le_bytes();
    let same = (super::USER, &same[..]);
    let other = (super::USER, &other[..]);
    let nobody = (super::USER, &nobody[..]);
    let (yes, no) = (Ok((true, MET)), Ok((false, OPEN)));

    // Before the check nobody gets a yes, and after it only the user does.
    for proven in [no, yes] {
        for (asker, parameters, answer) in [
            (USER, &[][..], proven),
            (USER, &[same], proven),
            (USER, &[same, same], proven),
            (USER, &[other], no),
            (USER, &[same, other], no),
            (USER, &[other, same], no),
            (USER, &[nobody], no),
            (USER + 1, &[], no),
            (USER + 1, &[same], no),
            (USER + 1, &[other], no),
            // A program with no user: only the parameter names one.
            (NO_USER, &[same], proven),
            (NO_USER, &[], no),
            (NO_USER, &[other], no),
            (NO_USER, &[nobody], no),
        ] {
            let body = question(&handle, parameters);
            assert_eq!(
                ask(&mut all, asker, &body),
                answer,
                "{asker} {parameters:?}"
            );
        }
        all.verified(&handle, USER).unwrap();
    }
}

#[test]
fn a_question_about_a_rule_that_is_not_known_whole_fails() {
    let mut all = Credentials::default();
    let handle = create(&mut all);
    all.verified(&handle, USER).unwrap();
    let user = USER.to_le_bytes();
    let good = question(&handle, &[(super::USER, &user)]);
    assert_eq!(ask(&mut all, USER, &good), Ok((true, MET)));

    // Another parameter, alone and beside the known one, and another size.
    let parameter = Err(Refusal::Parameter);
    for kind in (0..0x20).filter(|kind| *kind != super::USER) {
        for parameters in [
            &[(kind, &user[..])][..],
            &[(super::USER, &user), (kind, &user)],
        ] {
            let body = question(&handle, parameters);
            assert_eq!(ask(&mut all, USER, &body), parameter, "{kind}");
        }
    }
    for data in [&[][..], &user[..3], &[user, [0; 4]].concat()] {
        let body = question(&handle, &[(super::USER, data)]);
        assert_eq!(ask(&mut all, USER, &body), parameter);
    }
    // The byte and the word before the count.
    let flag = HANDLE + RULES[0].len() + 1;
    for at in flag..flag + 5 {
        let mut bad = good.clone();
        bad[at] = 2;
        assert_eq!(ask(&mut all, USER, &bad), parameter, "{at}");
    }
    // Cut short at each place, with bytes behind it, and with another count.
    for at in 0..good.len() {
        assert!(ask(&mut all, USER, &good[..at]).is_err(), "{at}");
    }
    let form = Err(Refusal::Form);
    assert_eq!(ask(&mut all, USER, &[&good[..], &[0]].concat()), form);
    for count in [0, 2, u32::MAX] {
        let mut bad = good.clone();
        bad[flag + 5..][..4].copy_from_slice(&count.to_le_bytes());
        assert_eq!(ask(&mut all, USER, &bad), form, "{count}");
    }
}

#[test]
fn a_rule_that_is_not_on_the_list_is_never_met() {
    let mut all = Credentials::default();
    let handle = create(&mut all);
    for _ in 0..2 {
        let longer = [RULES[0], b"WithFinger"].concat();
        for name in [&longer, &RULES[0][1..], b"", b"a rule"] {
            let body = [&handle[..], name, &[0; 10]].concat();
            assert_eq!(run(&mut all, VERIFY, &body), Err(Refusal::NoRule));
        }
        all.verified(&handle, USER).unwrap();
    }
}

#[test]
fn a_context_of_another_user_proves_nothing() {
    let mut all = Credentials::default();
    let handle = create(&mut all);
    assert_eq!(all.verified(&handle, USER + 1), Err(Refusal::OtherUser));
    assert_eq!(rule(&mut all, &handle), Ok((false, OPEN)));

    // A context for no user in particular, with the password of another one.
    let answer = run(&mut all, CREATE, &NO_USER.to_le_bytes()).unwrap();
    let handle = *answer.first_chunk().unwrap();
    all.verified(&handle, USER + 1).unwrap();
    assert_eq!(rule(&mut all, &handle), Ok((false, OPEN)));
    all.verified(&handle, USER).unwrap();
    assert_eq!(rule(&mut all, &handle), Ok((true, MET)));
}

#[test]
fn only_a_check_of_the_password_proves_something() {
    let mut all = Credentials::default();
    let handle = create(&mut all);
    assert_eq!(rule(&mut all, &handle), Ok((false, OPEN)));
    // A password that was entered proves nothing, right or wrong.
    all.set_label(Some(LABEL.into()));
    let body = packed(&mut all, &handle, b"made up");
    assert_eq!(run(&mut all, SET, &body), Ok(vec![]));
    assert_eq!(rule(&mut all, &handle), Ok((false, OPEN)));
    // A program cannot set a proof, nor anything else.
    for kind in (0..0x20).filter(|kind| *kind != PACKED) {
        let mut other = body.clone();
        other[HANDLE..][..4].copy_from_slice(&kind.to_le_bytes());
        assert_eq!(run(&mut all, SET, &other), Err(Refusal::NotBuilt));
    }
    assert_eq!(rule(&mut all, &handle), Ok((false, OPEN)));

    all.verified(&handle, USER).unwrap();
    assert_eq!(rule(&mut all, &handle), Ok((true, MET)));
    // A wrong password after it: the proof is over.
    all.failed(&handle);
    assert_eq!(rule(&mut all, &handle), Ok((false, OPEN)));
}

#[test]
fn a_proof_is_of_one_context_and_ends_with_it() {
    let mut all = Credentials::default();
    let (one, other) = (create(&mut all), create(&mut all));
    assert_ne!(one, other);
    all.verified(&one, USER).unwrap();
    assert_eq!(rule(&mut all, &other), Ok((false, OPEN)));

    assert_eq!(run(&mut all, DELETE, &one), Ok(vec![]));
    let ended = Err(Refusal::NoContext);
    assert_eq!(rule(&mut all, &one), ended);
    assert_eq!(all.verified(&one, USER), Err(Refusal::NoContext));
    assert_eq!(all.password(&one), Err(Refusal::NoContext));
    assert_eq!(run(&mut all, DELETE, &one), Err(Refusal::NoContext));
    // One that never was.
    assert_eq!(rule(&mut all, &[0; HANDLE]), ended);

    // A restart ends the other one too.
    all.verified(&other, USER).unwrap();
    all.clear();
    assert_eq!(rule(&mut all, &other), ended);
}

#[test]
fn the_number_of_contexts_has_a_limit() {
    let mut all = Credentials::default();
    let first = create(&mut all);
    for _ in 1..MOST_CONTEXTS {
        create(&mut all);
    }
    assert_eq!(
        run(&mut all, CREATE, &USER.to_le_bytes()),
        Err(Refusal::Full)
    );
    assert!(all.refuse(CREATE, Refusal::Full));
    assert!(!all.refuse(CREATE, Refusal::Full));
    run(&mut all, DELETE, &first).unwrap();
    create(&mut all);
}

/// The guest ends contexts in use when it reads that there is no room.
#[test]
fn the_room_for_contexts_is_told() {
    let mut all = Credentials::default();
    create(&mut all);
    create(&mut all);
    let room = run(&mut all, VARIABLE, &ROOM.to_le_bytes()).unwrap();
    assert_eq!((room.len(), word(&room, 0)), (26, Ok(MOST_CONTEXTS as u32)));
    let counts: Vec<u8> = room[4..].iter().copied().step_by(2).collect();
    assert_eq!(counts, [2, 2, 0, 0, 0, 0, 0, 0, 0, 0, 2]);
    let other = run(&mut all, VARIABLE, &7u32.to_le_bytes());
    assert_eq!(other, Err(Refusal::NotBuilt));
}

#[test]
fn a_request_with_another_frame_or_an_unknown_command_fails() {
    let mut all = Credentials::default();
    let good = request(VERSION, &[0]);
    assert!(all.answer(&good).is_ok());
    // The version of the head, its size, and the word before the command.
    for at in [0, 2, 3, HEAD] {
        let mut bad = good.clone();
        bad[at] ^= if at == 0 { 1 } else { 0x40 };
        assert_eq!(all.answer(&bad), Err((0, Refusal::Form)), "{at:#x}");
    }
    for size in 0..HEAD + COMMAND {
        assert_eq!(all.answer(&good[..size]), Err((0, Refusal::Form)));
    }
    for command in [0x00, 0x01, 0x05, 0x0a, 0x33, 0xff] {
        assert_eq!(run(&mut all, command, &[0; 64]), Err(Refusal::NotBuilt));
    }
    for command in [DELETE, VERIFY, SHARE, SET, DATA] {
        assert_eq!(run(&mut all, command, &[0; 15]), Err(Refusal::Form));
    }
}

/// The body of the fuzz target over a seeded mutator.
#[test]
fn the_fuzz_body_of_the_contexts_holds_on_seeded_requests() {
    const COMMANDS: [u8; 12] = [
        CREATE, DELETE, VERIFY, SET, DATA, DATA, SHARE, VERSION, VARIABLE, 0xfd, 0xfe, 0xff,
    ];
    let mut mutator = crate::apple::agx::fuzzing::Mutator::new(0x3759);
    for _ in 0..2_000 {
        let mut input = Vec::new();
        while input.len() < 900 {
            let step = mutator.step();
            let command = COMMANDS[step as usize % COMMANDS.len()];
            // The context, and whether a program with no user asks.
            let which = (step >> 8) as u8 & 0x83;
            // A body that begins as one that is good, and a changed byte.
            let mut body = match command {
                CREATE if step >> 40 & 1 == 0 => vec![0xff; 4],
                CREATE => USER.to_le_bytes().to_vec(),
                VERIFY => {
                    question(&[0; HANDLE], &[(super::USER, &USER.to_le_bytes())])[HANDLE..].to_vec()
                }
                SET => [7u32, 42]
                    .iter()
                    .flat_map(|word| word.to_le_bytes())
                    .chain([2; 42])
                    .collect(),
                DATA => match step >> 40 & 3 {
                    0 => [&SEED.to_le_bytes()[..], &[0; 5]].concat(),
                    _ => [&PACKED.to_le_bytes()[..], &[0], &HOW].concat(),
                },
                VARIABLE => ROOM.to_le_bytes().to_vec(),
                0xfd | 0xff => b"a guess".to_vec(),
                _ => vec![0; 4],
            };
            if step >> 16 & 3 == 0 {
                let at = (step >> 20) as usize % body.len();
                body[at] ^= (step >> 32) as u8;
            }
            input.extend([command, which, body.len() as u8]);
            input.extend(body);
        }
        super::super::fuzzing::contexts(&input);
    }
}

/// Made up.
pub const LABEL: &str = "a-label";

/// What a program sets in the context `handle`: `password`, packed with the
/// seed that it asks for.
pub fn packed(all: &mut Credentials, handle: &Handle, password: &[u8]) -> Vec<u8> {
    let seed = data(all, handle, SEED, 0).unwrap();
    let packed = pack(seed.first_chunk().unwrap(), handle, LABEL, password);
    let size = (packed.len() as u32).to_le_bytes();
    // One parameter with one byte ends the request.
    [&handle[..], &PACKED.to_le_bytes(), &size, &packed, &[0; 13]].concat()
}

fn data(all: &mut Credentials, handle: &Handle, kind: u32, size: u8) -> Result<Vec<u8>, Refusal> {
    let body = [&handle[..], &kind.to_le_bytes(), &[size, 0, 0, 0, 0]].concat();
    run(all, DATA, &body)
}

#[test]
fn the_seed_is_of_one_context() {
    let mut all = Credentials::default();
    let (one, other) = (create(&mut all), create(&mut all));
    assert_eq!(data(&mut all, &one, SEED, 1), Ok(vec![32, 0, 0, 0]));
    let seed = data(&mut all, &one, SEED, 0).unwrap();
    assert_eq!(seed.len(), SEED_SIZE);
    assert_ne!(Ok(seed), data(&mut all, &other, SEED, 0));
    assert_eq!(data(&mut all, &one, SEED + 1, 0), Err(Refusal::NotBuilt));
    let none = data(&mut all, &[0; HANDLE], SEED, 0);
    assert_eq!(none, Err(Refusal::NoContext));
}

#[test]
fn a_packed_password_opens_in_its_own_context_alone_and_proves_nothing() {
    let mut all = Credentials::default();
    let (one, other) = (create(&mut all), create(&mut all));
    let body = packed(&mut all, &one, b"made up");
    // The sizes that our 27.3.1 boots have sent, for a password of 9.
    assert_eq!(packed(&mut all, &one, b"nine char").len(), 79);
    // Without the label of the user's file.
    assert_eq!(run(&mut all, SET, &body), Err(Refusal::NoLabel));
    all.set_label(Some("another".into()));
    assert_eq!(run(&mut all, SET, &body), Err(Refusal::Packed));
    all.set_label(Some(LABEL.into()));

    let foreign = [&other[..], &body[HANDLE..]].concat();
    assert_eq!(run(&mut all, SET, &foreign), Err(Refusal::Packed));
    for at in 0..body.len() - 13 {
        let mut bad = body.clone();
        bad[at] ^= 1;
        assert!(run(&mut all, SET, &bad).is_err(), "{at}");
        assert!(run(&mut all, SET, &body[..at]).is_err(), "{at}");
    }
    assert_eq!(all.password(&one), Ok(None));

    assert_eq!(run(&mut all, SET, &body), Ok(vec![]));
    let kept = Zeroizing::new(b"made up".to_vec());
    assert_eq!(all.password(&one), Ok(Some(kept)));
    assert_eq!(all.password(&other), Ok(None));
    assert_eq!(rule(&mut all, &one), Ok((false, OPEN)));

    let longest = packed(&mut all, &one, &[b'x'; MOST_SECRET]);
    assert_eq!(run(&mut all, SET, &longest), Ok(vec![]));
    let long = packed(&mut all, &one, &[b'x'; MOST_SECRET + 1]);
    assert_eq!(run(&mut all, SET, &long), Err(Refusal::Form));
}

/// The question for the password in `handle`, as the guest sends it.
pub fn question_for_the_password(handle: &Handle) -> Vec<u8> {
    let body = [&handle[..], &PACKED.to_le_bytes(), &[0], &HOW].concat();
    // The size that our 27.3.1 boots have sent (`card-3848.md`).
    assert_eq!(HEAD + COMMAND + body.len(), 70);
    body
}

/// Send the question `body` as a program of the user `asker`.
fn read_with(all: &mut Credentials, asker: u32, body: &[u8]) -> Result<Vec<u8>, Refusal> {
    let mut bytes = request(DATA, body);
    bytes[0x0c..0x10].copy_from_slice(&asker.to_le_bytes());
    let answer = all.answer(&bytes).map_err(|(_, refusal)| refusal)?.1;
    Ok(answer[ANSWER_HEAD..].to_vec())
}

/// Read the password in `handle` as a program of the user `asker`.
fn read(all: &mut Credentials, asker: u32, handle: &Handle) -> Result<Vec<u8>, Refusal> {
    let body = question_for_the_password(handle);
    let size = read_with(all, asker, &[&body[..20], &[1], &body[21..]].concat());
    let packed = read_with(all, asker, &body);
    // The question for the size has the same limits.
    let same = packed.as_ref().map(|packed| packed.len() as u32);
    assert_eq!(
        size.map(|size| word(&size, 0).unwrap()),
        same.map_err(|refusal| *refusal)
    );
    open(all, handle, &packed?)
}

/// What a program finds in `packed`, with the seed of the context.
pub fn open(all: &mut Credentials, handle: &Handle, packed: &[u8]) -> Result<Vec<u8>, Refusal> {
    let seed = data(all, handle, SEED, 0).unwrap();
    unpack(seed.first_chunk().unwrap(), handle, LABEL, packed).map(|password| password.to_vec())
}

/// A context for `user` with the password `made up` in it.
pub fn entered(all: &mut Credentials, user: u32) -> Handle {
    all.set_label(Some(LABEL.into()));
    let answer = run(all, CREATE, &user.to_le_bytes()).unwrap();
    let handle = *answer.first_chunk().unwrap();
    let body = packed(all, &handle, b"made up");
    run(all, SET, &body).unwrap();
    handle
}

/// The request with which a program tells a context to forget its password.
pub fn forget(handle: &Handle) -> Vec<u8> {
    let body = [&handle[..], &PACKED.to_le_bytes(), &[0; 17]].concat();
    // The size that our 27.3.1 boots have sent.
    assert_eq!(HEAD + COMMAND + body.len(), 73);
    body
}

#[test]
fn a_password_goes_back_to_the_user_of_its_context_and_proves_nothing() {
    let mut all = Credentials::default();
    let handle = entered(&mut all, USER);
    let body = question_for_the_password(&handle);
    let packed = read_with(&mut all, USER, &body).unwrap();
    assert_eq!(packed.len(), 1 + NONCE + b"made up".len() + TAG);
    assert!(!packed.windows(7).any(|text| text == b"made up"));
    assert_eq!(read(&mut all, USER, &handle), Ok(b"made up".to_vec()));
    // Each answer is packed with a nonce of its own.
    assert_ne!(read_with(&mut all, USER, &body), Ok(packed));
    // No proof comes from it.
    assert_eq!(rule(&mut all, &handle), Ok((false, OPEN)));
    // No other data can be read, nor a property of the password, whose number
    // stands in the upper half of the type.
    for kind in (0..0x40).flat_map(|kind| [0, 1, 2, 0x100].map(|half| half << 16 | kind)) {
        if ![SEED, PACKED].contains(&kind) {
            let mut other = body.clone();
            other[HANDLE..][..4].copy_from_slice(&kind.to_le_bytes());
            let other = read_with(&mut all, USER, &other);
            assert_eq!(other, Err(Refusal::NotBuilt), "{kind:#x}");
        }
    }
    // Without the label of the user's file nothing is packed.
    all.set_label(None);
    assert_eq!(read_with(&mut all, USER, &body), Err(Refusal::NoLabel));
}

#[test]
fn nobody_else_gets_the_password_of_a_context() {
    let mut all = Credentials::default();
    let (own, of_nobody) = (entered(&mut all, USER), entered(&mut all, NO_USER));
    // Before a proof, and with one.
    for _ in 0..2 {
        for (asker, handle) in [
            (USER + 1, &own),
            (0, &own),
            (NO_USER, &own),
            (NO_USER, &of_nobody),
            (USER, &of_nobody),
        ] {
            assert_eq!(
                read(&mut all, asker, handle),
                Err(Refusal::OtherUser),
                "{asker}"
            );
        }
        all.verified(&own, USER).unwrap();
        all.verified(&of_nobody, USER).unwrap();
    }
    // A context without a password, beside one that has it.
    let empty = create(&mut all);
    assert_eq!(read(&mut all, USER, &empty), Err(Refusal::NoPassword));
}

#[test]
fn an_ended_context_a_guess_and_a_restart_give_no_password() {
    let mut all = Credentials::default();
    let (ended, there) = (entered(&mut all, USER), entered(&mut all, USER));
    run(&mut all, DELETE, &ended).unwrap();
    let mut guess = there;
    guess[HANDLE - 1] ^= 1;
    for handle in [&ended, &guess, &[0; HANDLE]] {
        assert_eq!(read(&mut all, USER, handle), Err(Refusal::NoContext));
    }
    all.clear();
    assert_eq!(read(&mut all, USER, &there), Err(Refusal::NoContext));
    assert!(all.contexts.is_empty());
}

#[test]
fn a_context_forgets_its_password_when_it_is_told_to() {
    let mut all = Credentials::default();
    let (one, other) = (entered(&mut all, USER), entered(&mut all, USER));
    // Nothing is unpacked, so it needs no label.
    all.set_label(None);
    assert_eq!(run(&mut all, SET, &forget(&one)), Ok(vec![]));
    all.set_label(Some(LABEL.into()));
    assert_eq!(read(&mut all, USER, &one), Err(Refusal::NoPassword));
    assert_eq!(all.password(&one), Ok(None));
    assert_eq!(read(&mut all, USER, &other), Ok(b"made up".to_vec()));
}

#[test]
fn a_question_for_the_password_that_is_not_known_whole_fails() {
    let mut all = Credentials::default();
    let handle = entered(&mut all, USER);
    let good = question_for_the_password(&handle);
    assert!(read_with(&mut all, USER, &good).is_ok());
    for at in 0..good.len() {
        assert!(read_with(&mut all, USER, &good[..at]).is_err(), "{at}");
    }
    let parameter = Err(Refusal::Parameter);
    for at in HANDLE + 4..good.len() {
        let mut bad = good.clone();
        bad[at] ^= 4;
        assert_eq!(read_with(&mut all, USER, &bad), parameter, "{at}");
    }
    let longer = [&good[..], &[0]].concat();
    assert_eq!(read_with(&mut all, USER, &longer), parameter);
}
