//! Tests of [`super::build_line`] (stop G3120, card #3942).

use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::build_line::{BuildLine, Place};

const STACK: usize = 1 << 20;

/// Longer than any build of these tests.
const LONG: Duration = Duration::from_secs(20);

/// Wait until `line` has `count` that are done, and take them.
fn take(line: &BuildLine<u32, u32>, count: usize) -> Vec<(u32, Result<u32, String>)> {
    let mut took = Vec::new();
    while took.len() < count {
        line.wait(LONG);
        let done = line.take();
        assert!(!done.is_empty(), "nothing is done in {LONG:?}");
        took.extend(done.into_iter().map(|d| (*d.key, d.made)));
    }
    took
}

type Build = Box<dyn Fn(&u32) -> Result<u32, String> + Send>;

/// A build that waits for a word for each pipeline.
fn held(go: Receiver<()>) -> impl Fn() -> Build {
    let go = Arc::new(Mutex::new(go));
    move || {
        let go = go.clone();
        Box::new(move |k| {
            let _ = go.lock().unwrap().recv();
            Ok(k * 10)
        })
    }
}

/// The first is there while the others are not: a launch waits for its own
/// kernel, not for all of the job.
#[test]
fn one_is_taken_while_the_next_ones_wait() {
    let mut line = BuildLine::default();
    let (go, wait) = channel();
    line.put(vec![1, 2, 3], 1, STACK, held(wait));
    assert_eq!(line.len(), 3);
    go.send(()).unwrap();
    assert_eq!(take(&line, 1), [(1, Ok(10))]);
    assert_eq!(line.place(|k| *k == 1), Place::Nowhere);
    assert_eq!(line.place(|k| *k == 3), Place::Waits);
    assert_eq!(line.len(), 2);
    drop(go);
    assert_eq!(take(&line, 2), [(2, Ok(20)), (3, Ok(30))]);
    assert_eq!(line.len(), 0);
}

#[test]
fn what_comes_later_is_built_too() {
    let mut line = BuildLine::default();
    for k in 0..50 {
        line.put(vec![k], 2, STACK, || |k: &u32| Ok(*k));
        assert_eq!(take(&line, 1), [(k, Ok(k))]);
    }
}

/// The launch builds the kernel itself then, and gives the refusal.
#[test]
fn a_refusal_and_a_panic_leave_it_nowhere() {
    let mut line = BuildLine::default();
    line.put(vec![1], 1, STACK, || |_: &u32| Err("no".to_string()));
    assert_eq!(take(&line, 1), [(1, Err("no".to_string()))]);
    let panics = || |_: &u32| -> Result<u32, String> { panic!("a test ends the thread") };
    line.put(vec![2], 1, STACK, panics);
    while line.works() {
        line.wait(Duration::from_millis(1));
    }
    assert_eq!(line.place(|k| *k == 2), Place::Nowhere);
    assert_eq!(line.len(), 0);
}

#[test]
fn the_end_gives_up_what_waits_and_gives_what_runs() {
    let mut line = BuildLine::default();
    let (go, wait) = channel();
    line.put(vec![1, 2, 3], 1, STACK, held(wait));
    while line.place(|k| *k == 1) != Place::Runs {
        std::thread::yield_now();
    }
    line.withdraw(|k| *k == 1 || *k == 2);
    assert_eq!(line.len(), 2, "the one that runs stays");
    let ender = std::thread::spawn(move || {
        let done = line.end();
        done.into_iter().map(|d| *d.key).collect::<Vec<_>>()
    });
    std::thread::sleep(Duration::from_millis(50));
    drop(go);
    assert_eq!(ender.join().unwrap(), [1]);
}
