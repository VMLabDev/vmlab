//! Tests of [`super::builds`] (G2670, card #3645).

use std::sync::mpsc::channel;

use super::builds::Builds;

const STACK: usize = 1 << 20;

#[test]
fn a_pipeline_is_built_beside_and_taken_once() {
    let mut builds = Builds::<u32, &str>::default();
    let (go, wait) = channel::<()>();
    let built = builds.start(&1, 2, STACK, move || {
        wait.recv().unwrap();
        Ok("made")
    });
    let built = built.expect("room for one");
    assert!(!built.is_over());
    assert_eq!(builds.of(&1), Some(built.clone()));
    assert_eq!(builds.of(&2), None);
    assert!(builds.take(false).is_empty(), "it is not there yet");
    go.send(()).unwrap();
    let took = builds.take(true);
    assert!(built.is_over());
    assert_eq!((took.len(), took[0].0, took[0].1), (1, 1, "made"));
    assert_eq!(builds.of(&1), None);
    assert!(builds.take(true).is_empty());
}

#[test]
fn no_more_threads_run_than_there_is_room_for() {
    let mut builds = Builds::<u32, ()>::default();
    let (go, wait) = channel::<()>();
    let first = builds.start(&1, 1, STACK, move || {
        let _ = wait.recv();
        Ok(())
    });
    assert_eq!(builds.start(&2, 1, STACK, || Ok(())), None);
    assert_eq!(builds.first(), first);
    drop(go);
    assert_eq!(builds.take(true).len(), 1);
    assert!(builds.start(&2, 1, STACK, || Ok(())).is_some());
    assert_eq!(builds.take(true).len(), 1);
}

/// The job looks again after a refusal, and after a panic of the thread, and
/// then builds in place.
#[test]
fn a_refused_pipeline_is_told_once() {
    let mut builds = Builds::<u32, ()>::default();
    let refused = builds.start(&1, 2, STACK, || Err("no".into())).unwrap();
    let ended = builds.start(&2, 2, STACK, || panic!("a test ends the thread"));
    assert!(builds.take(true).is_empty());
    assert!(refused.is_over() && ended.unwrap().is_over());
    for key in [1, 2] {
        assert!(builds.was_refused(&key));
        assert!(!builds.was_refused(&key));
    }
}
