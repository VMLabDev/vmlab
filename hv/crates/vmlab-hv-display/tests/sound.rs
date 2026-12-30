//! What the guest plays, on a connection of its own.

mod common;

use common::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::time::Instant;
use vmlab_hv_display::{Capabilities as C, Message, SoundEncoding, SoundSource, SoundTaker};

/// A guest that has played `written` periods. A taker holds the last 100.
#[derive(Default)]
struct Guest {
    written: AtomicU32,
    lost: AtomicUsize,
    takers: AtomicUsize,
}
struct Taker(Arc<Guest>, u32, u64);
impl SoundSource for Guest {
    fn listen(self: Arc<Self>) -> Box<dyn SoundTaker> {
        self.takers.fetch_add(1, Ordering::SeqCst);
        let next = self.written.load(Ordering::SeqCst);
        Box::new(Taker(self, next, 0))
    }
}
impl SoundTaker for Taker {
    fn next(&mut self) -> Option<Message> {
        let written = self.0.written.load(Ordering::SeqCst);
        if self.1 == written {
            return None;
        }
        if written - self.1 > 100 {
            self.2 += u64::from(written - 100 - self.1);
            self.1 = written - 100;
        }
        let mut pcm = vec![0; 1024];
        pcm[..4].copy_from_slice(&self.1.to_le_bytes());
        self.1 += 1;
        Some(Message::Sound {
            time_ns: 0,
            stream: 0,
            rate: 48_000,
            channels: 2,
            encoding: SoundEncoding::S16Le,
            pcm,
        })
    }
    fn lost(&mut self) -> u64 {
        self.0.lost.fetch_add(self.2 as usize, Ordering::SeqCst);
        std::mem::take(&mut self.2)
    }
}
impl Drop for Taker {
    fn drop(&mut self) {
        self.0.takers.fetch_sub(1, Ordering::SeqCst);
    }
}

fn number(message: Message) -> u32 {
    let Message::Sound { pcm, .. } = message else {
        panic!("{message:?}");
    };
    u32::from_le_bytes(pcm[..4].try_into().unwrap())
}

#[test]
fn sound_needs_a_source_and_a_connection_of_its_own() {
    let (server, ..) = server();
    let (silent, worker) = client(&server, C::AUDIO);
    assert_eq!(
        silent.capabilities,
        C(0),
        "a machine without a sound device"
    );
    drop(silent);
    worker.join().unwrap().unwrap();

    let guest = Arc::new(Guest::default());
    server.set_sound(guest.clone());
    let (all, worker) = client(&server, C::ALL.0);
    assert!(!all.capabilities.has(C::AUDIO) && all.capabilities.has(C::FRAMES));
    assert_eq!(guest.takers.load(Ordering::SeqCst), 0);
    drop(all);
    worker.join().unwrap().unwrap();

    let (one, first) = client(&server, C::AUDIO);
    let (two, second) = client(&server, C::AUDIO);
    assert_eq!(one.capabilities, C(C::AUDIO));
    guest.written.store(2, Ordering::SeqCst);
    for client in [&one, &two] {
        assert_eq!(number(client.receive().unwrap().message), 0);
        assert_eq!(number(client.receive().unwrap().message), 1);
    }
    drop((one, two));
    first.join().unwrap().unwrap();
    second.join().unwrap().unwrap();
    assert_eq!(guest.takers.load(Ordering::SeqCst), 0);
}

#[test]
fn a_client_that_does_not_read_loses_sound_and_goes_on() {
    let (server, ..) = server();
    let guest = Arc::new(Guest::default());
    server.set_sound(guest.clone());
    let (client, worker) = client(&server, C::AUDIO);
    // Far more than a socket holds. The guest waits for nobody.
    let start = Instant::now();
    for _ in 0..200 {
        guest.written.fetch_add(100, Ordering::SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(
        start.elapsed().as_secs() < 3,
        "the send timeout of the test"
    );
    let mut last = number(client.receive().unwrap().message);
    while last != 19_999 {
        let next = number(client.receive().unwrap().message);
        assert!(next > last);
        last = next;
    }
    until(|| (guest.lost.load(Ordering::SeqCst) > 0).then_some(()));
    drop(client);
    worker.join().unwrap().unwrap();
}
