//! The body of the fuzz target `link`: the frames, the channel state machine
//! and the first bytes. The tests run it over a seeded mutator too.
//!
//! The first byte picks one of three ways:
//!
//! - a server or a client against a **hostile** other side, which sends forged
//!   frames and plain bytes, between steps of the program at this end. The
//!   bounds of [`Mux::check`] hold after each step, and what goes out is always
//!   a stream of correct frames.
//! - a client and a server that are both **correct**, with steps of both
//!   programs and a wire that cuts the bytes anywhere. No side ever finds a
//!   violation, every byte arrives in order, and what was ended is complete.
//! - the **first bytes**: what parses writes out the same again.

use std::collections::BTreeMap;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use tokio::time::Instant;

use super::frame::{Decoder, Frame};
use super::hello::{Answer, GREETING, Hello, Purpose, common_version};
use super::key::PublicKey;
use super::limits;
use super::mux::{ByeCode, End, Kind, Mux, OpenError, RefuseCode, ResetCode, Side};
use super::pairing::{PairingAnswer, PairingMessage};

/// More steps than this say nothing new and cost time.
const STEPS: usize = 4000;

pub fn one(data: &[u8]) {
    let Some((mode, rest)) = data.split_first() else {
        return;
    };
    let script = Script(rest);
    match mode % 4 {
        0 => hostile(Side::Server, script),
        1 => hostile(Side::Client, script),
        2 => correct(script),
        _ => first_bytes(rest),
    }
}

struct Script<'a>(&'a [u8]);

impl<'a> Script<'a> {
    fn byte(&mut self) -> Option<u8> {
        let (byte, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(*byte)
    }

    /// A length: mostly small, at times around the limits.
    fn len(&mut self) -> Option<usize> {
        let byte = usize::from(self.byte()?);
        Some(match byte {
            0..=127 => byte,
            128..=191 => (byte - 128) * 300,
            192..=223 => limits::FRAME_DATA - 16 + (byte - 192),
            224..=239 => limits::BASE_WINDOW as usize - 8 + (byte - 224),
            _ => (byte - 239) * 20_000,
        })
    }

    fn bytes(&mut self, most: usize) -> &'a [u8] {
        let (bytes, rest) = self.0.split_at(self.0.len().min(most));
        self.0 = rest;
        bytes
    }
}

/// Reads what a side sends, which must be correct frames.
#[derive(Default)]
struct Sink {
    waiting: Vec<u8>,
}

impl Sink {
    fn drain(&mut self, mux: &mut Mux, most: usize) {
        for _ in 0..most {
            assert!(self.waiting.is_empty());
            if !mux.next_frame(&mut self.waiting) {
                break;
            }
            let mut decoder = Decoder::new();
            decoder.space()[..self.waiting.len()].copy_from_slice(&self.waiting);
            decoder.filled(self.waiting.len());
            let frame = decoder.next_frame().expect("a correct frame");
            assert!(frame.is_some(), "a whole frame");
            assert!(!decoder.in_frame(), "one frame");
            self.waiting.clear();
        }
    }
}

fn hostile(side: Side, mut script: Script<'_>) {
    let cx = &mut Context::from_waker(Waker::noop());
    let mut now = Instant::now();
    let mut mux = Mux::new(side, now);
    let mut decoder = Decoder::new();
    let mut sink = Sink::default();
    // Every channel that the program here holds, and if it is open.
    let mut held: Vec<(u32, bool)> = Vec::new();
    let mut opens = 0;
    let filler = [0x5a; limits::FRAME_DATA + 1];
    for _ in 0..STEPS {
        let Some(step) = script.byte() else { break };
        let mut wire = Vec::new();
        match step % 16 {
            // Forged frames. The channels are few, so that they meet.
            0..=6 => {
                let Some(channel) = script.byte() else { break };
                // Now and then the next number, else a channel can never open.
                let channel = match channel {
                    0..=199 => u32::from(channel % 12),
                    200..=250 => opens + 1,
                    _ => u32::MAX - u32::from(channel),
                };
                let Some(len) = script.len() else { break };
                let data = &filler[..len.min(limits::FRAME_DATA)];
                let text = "\x1b".repeat(len % limits::REFUSE_TEXT);
                match step % 16 {
                    0 => {
                        opens = opens.max(channel);
                        Frame::Open {
                            channel,
                            kind: (len % 8) as u16,
                            window: (len as u32) << 8,
                            data: &filler[..len % (limits::OPEN_DATA + 1)],
                        }
                    }
                    1 => Frame::Accept {
                        channel,
                        window: len as u32,
                    },
                    2 => Frame::Refuse {
                        channel,
                        code: len as u16,
                        text: &text,
                    },
                    3 => Frame::Data { channel, data },
                    4 => Frame::Window {
                        channel,
                        bytes: (len as u32) << 4,
                    },
                    5 => Frame::End { channel },
                    _ => Frame::Reset {
                        channel,
                        code: len as u16,
                    },
                }
                .encode(&mut wire);
            }
            7 => Frame::Ping([step; 8]).encode(&mut wire),
            8 => {
                let len = usize::from(script.byte().unwrap_or(0));
                wire.extend_from_slice(script.bytes(len));
            }
            // The program at this end.
            9 => {
                if side == Side::Client {
                    let kind = Kind::ALL[usize::from(step / 16) % Kind::ALL.len()];
                    match mux.open(kind, b"data", now) {
                        Ok(channel) => held.push((channel, false)),
                        Err(OpenError::TooMany) => assert!(held.len() >= limits::CHANNELS),
                        Err(error) => panic!("{error}"),
                    }
                } else if let Some(offer) = mux.next_offer() {
                    if step & 0x80 == 0 {
                        mux.accept(offer.channel, now);
                        held.push((offer.channel, true));
                    } else {
                        mux.refuse(offer.channel, RefuseCode::NotAllowed, "\u{fc}no");
                    }
                }
            }
            10 | 11 => {
                let Some(at) = script.byte() else { break };
                let Some(len) = script.len() else { break };
                if !held.is_empty() {
                    let at = usize::from(at) % held.len();
                    let (channel, open) = &mut held[at];
                    if !*open {
                        *open = matches!(mux.poll_opened(*channel, cx), Poll::Ready(Ok(())));
                    } else if step % 16 == 10 {
                        let _ = mux.poll_read(*channel, cx, &mut vec![0; len], now);
                    } else {
                        let _ = mux.poll_write(*channel, cx, &vec![1; len]);
                    }
                }
            }
            12 => {
                let Some(at) = script.byte() else { break };
                if !held.is_empty() {
                    let at = usize::from(at) % held.len();
                    let (channel, open) = held[at];
                    match step / 16 % 3 {
                        0 if open => drop(mux.finish(channel)),
                        1 if open => mux.reset(channel, ResetCode::BadMessage),
                        _ => {
                            mux.release(channel, now);
                            held.swap_remove(at);
                        }
                    }
                }
            }
            13 => sink.drain(&mut mux, usize::from(step / 16) * 8),
            14 => {
                now += Duration::from_millis(u64::from(step / 16) * 150);
                if let Err(end) = mux.tick(now) {
                    return after_the_end(mux, end, &held, now);
                }
            }
            _ => mux.heard(now),
        }
        let mut wire = &wire[..];
        while !wire.is_empty() {
            let space = decoder.space();
            let count = wire.len().min(space.len());
            space[..count].copy_from_slice(&wire[..count]);
            decoder.filled(count);
            wire = &wire[count..];
            loop {
                match decoder.next_frame() {
                    Ok(None) => break,
                    Ok(Some(frame)) => {
                        if let Err(end) = mux.handle(frame, now) {
                            return after_the_end(mux, end, &held, now);
                        }
                    }
                    Err(violation) => {
                        return after_the_end(mux, violation.into(), &held, now);
                    }
                }
            }
        }
        mux.check();
    }
    mux.say_bye(ByeCode::Ended);
    mux.check();
    sink.drain(&mut mux, 2);
    assert!(!mux.has_output(), "nothing comes after the end");
    after_the_end(mux, End::Here, &held, now);
}

/// Every call still has an answer, and letting go of all leaves nothing.
fn after_the_end(mut mux: Mux, end: End, held: &[(u32, bool)], now: Instant) {
    let cx = &mut Context::from_waker(Waker::noop());
    mux.finish_all(end);
    mux.check();
    assert_eq!(mux.next_offer(), None);
    for (channel, open) in held {
        if *open {
            assert!(mux.poll_write(*channel, cx, b"x").is_ready());
            let mut out = [0; 4096];
            while let Poll::Ready(Ok(1..)) = mux.poll_read(*channel, cx, &mut out, now) {}
            assert!(mux.poll_read(*channel, cx, &mut out, now).is_ready());
        }
        mux.release(*channel, now);
        mux.check();
    }
    assert_eq!(mux.channels(), 0, "a channel was left over");
}

/// One end of a pair that is correct.
struct Program {
    mux: Mux,
    channels: BTreeMap<u32, Held>,
    decoder: Decoder,
    /// Bytes on the way to the other one.
    wire: Vec<u8>,
}

#[derive(Default)]
struct Held {
    open: bool,
    written: usize,
    read: usize,
    finished: bool,
    at_end: bool,
    /// Ended at once by one of the two.
    broken: bool,
}

/// The byte at a place of a stream, so that a lost, doubled or mixed up one is
/// seen.
fn pattern(side: Side, channel: u32, at: usize) -> u8 {
    let start = channel.wrapping_mul(17) as usize + side as usize * 101;
    (start + at + at / 251) as u8
}

impl Program {
    fn new(side: Side, now: Instant) -> Self {
        Self {
            mux: Mux::new(side, now),
            channels: BTreeMap::new(),
            decoder: Decoder::new(),
            wire: Vec::new(),
        }
    }

    fn nth(&self, at: u8) -> Option<u32> {
        let count = self.channels.len();
        (count > 0).then(|| *self.channels.keys().nth(usize::from(at) % count).unwrap())
    }

    fn write(&mut self, side: Side, channel: u32, len: usize) {
        let cx = &mut Context::from_waker(Waker::noop());
        let held = self.channels.get_mut(&channel).unwrap();
        if !held.open || held.finished {
            return;
        }
        let data: Vec<u8> = (0..len)
            .map(|n| pattern(side, channel, held.written + n))
            .collect();
        match self.mux.poll_write(channel, cx, &data) {
            Poll::Ready(Ok(count)) => held.written += count,
            Poll::Ready(Err(_)) => held.broken = true,
            Poll::Pending => {}
        }
    }

    /// `true` when something came.
    fn read(&mut self, side: Side, channel: u32, len: usize, now: Instant) -> bool {
        let cx = &mut Context::from_waker(Waker::noop());
        let held = self.channels.get_mut(&channel).unwrap();
        if !held.open {
            match self.mux.poll_opened(channel, cx) {
                Poll::Ready(Ok(())) => held.open = true,
                Poll::Ready(Err(OpenError::Refused { .. } | OpenError::Channel(_))) => {
                    held.broken = true;
                }
                Poll::Ready(Err(error)) => panic!("{error}"),
                Poll::Pending => {}
            }
            return held.open;
        }
        let mut out = vec![0; len.max(1)];
        match self.mux.poll_read(channel, cx, &mut out, now) {
            Poll::Ready(Ok(0)) => held.at_end = true,
            Poll::Ready(Ok(count)) => {
                for (n, byte) in out[..count].iter().enumerate() {
                    assert_eq!(*byte, pattern(side, channel, held.read + n), "wrong data");
                }
                held.read += count;
                return true;
            }
            Poll::Ready(Err(_)) => held.broken = true,
            Poll::Pending => {}
        }
        false
    }

    /// Moves up to `most` bytes to the other one.
    fn send(&mut self, to: &mut Program, most: usize, now: Instant) -> bool {
        while self.wire.len() < most && self.mux.next_frame(&mut self.wire) {}
        let space = to.decoder.space();
        let count = most.min(self.wire.len()).min(space.len());
        space[..count].copy_from_slice(&self.wire[..count]);
        to.decoder.filled(count);
        self.wire.drain(..count);
        if count > 0 {
            to.mux.heard(now);
        }
        while let Some(frame) = to
            .decoder
            .next_frame()
            .expect("a correct side sends correct frames")
        {
            to.mux
                .handle(frame, now)
                .expect("a correct side breaks no rule");
        }
        count > 0
    }

    fn take_offer(&mut self, yes: bool, now: Instant) -> bool {
        let Some(offer) = self.mux.next_offer() else {
            return false;
        };
        if yes {
            self.mux.accept(offer.channel, now);
            let held = Held {
                open: true,
                ..Held::default()
            };
            self.channels.insert(offer.channel, held);
        } else {
            self.mux.refuse(offer.channel, RefuseCode::NotAllowed, "");
        }
        true
    }
}

fn correct(mut script: Script<'_>) {
    let mut now = Instant::now();
    let mut client = Program::new(Side::Client, now);
    let mut server = Program::new(Side::Server, now);
    for _ in 0..STEPS {
        let Some(step) = script.byte() else { break };
        let (own, other, side, far) = if step & 0x80 == 0 {
            (&mut client, &mut server, Side::Client, Side::Server)
        } else {
            (&mut server, &mut client, Side::Server, Side::Client)
        };
        let Some(at) = script.byte() else { break };
        match step % 16 {
            0 => {
                if side == Side::Client {
                    let kind = Kind::ALL[usize::from(at) % Kind::ALL.len()];
                    if let Ok(channel) = own.mux.open(kind, &[at; 3], now) {
                        own.channels.insert(channel, Held::default());
                    }
                } else {
                    own.take_offer(at < 224, now);
                }
            }
            1..=4 => {
                let Some(len) = script.len() else { break };
                if let Some(channel) = own.nth(at) {
                    own.write(side, channel, len);
                }
            }
            5..=8 => {
                let Some(len) = script.len() else { break };
                if let Some(channel) = own.nth(at) {
                    own.read(far, channel, len, now);
                }
            }
            9 => {
                if let Some(channel) = own.nth(at) {
                    let held = own.channels.get_mut(&channel).unwrap();
                    if held.open && own.mux.finish(channel).is_ok() {
                        held.finished = true;
                    }
                }
            }
            10 if at % 4 == 0 => {
                if let Some(channel) = own.nth(at / 4)
                    && own.channels[&channel].open
                {
                    own.mux.reset(channel, ResetCode::Cancelled);
                    own.channels.get_mut(&channel).unwrap().broken = true;
                }
            }
            11 if at % 4 == 0 => {
                if let Some(channel) = own.nth(at / 4) {
                    own.mux.release(channel, now);
                    own.channels.remove(&channel);
                    // What the other one reads and writes after this is only
                    // checked for its order.
                    if let Some(held) = other.channels.get_mut(&channel) {
                        held.broken = true;
                    }
                }
            }
            12 => {
                now += Duration::from_millis(u64::from(at));
                if own.mux.tick(now).is_err() {
                    return;
                }
            }
            _ => {
                own.send(other, usize::from(at) * usize::from(at), now);
            }
        }
        client.mux.check();
        server.mux.check();
    }

    // Both programs go on until nothing moves. No side may wait for the other.
    loop {
        let mut moved = client.send(&mut server, usize::MAX, now);
        moved |= server.send(&mut client, usize::MAX, now);
        while server.take_offer(true, now) {
            moved = true;
        }
        for (program, far) in [(&mut client, Side::Server), (&mut server, Side::Client)] {
            for channel in program.channels.keys().copied().collect::<Vec<_>>() {
                while program.read(far, channel, 100_000, now) {
                    moved = true;
                }
            }
            program.mux.check();
        }
        if !moved {
            break;
        }
    }
    for (from, to) in [(&client, &server), (&server, &client)] {
        for (channel, sent) in &from.channels {
            let Some(got) = to.channels.get(channel) else {
                continue;
            };
            if !sent.broken && !got.broken {
                assert_eq!(
                    sent.written, got.read,
                    "data of channel {channel} is missing"
                );
                assert_eq!(sent.finished, got.at_end, "the end of channel {channel}");
            }
        }
    }
    for program in [&mut client, &mut server] {
        for channel in std::mem::take(&mut program.channels).into_keys() {
            program.mux.release(channel, now);
        }
    }
    while client.send(&mut server, usize::MAX, now) | server.send(&mut client, usize::MAX, now) {}
    // An offer that nobody took keeps no channel, because the client let go.
    assert_eq!(client.mux.channels(), 0, "the client kept a channel");
    assert_eq!(server.mux.channels(), 0, "the server kept a channel");
}

fn first_bytes(data: &[u8]) {
    if let Some(greeting) = data.first_chunk::<GREETING>()
        && let Some(purpose) = Purpose::from_greeting(greeting)
    {
        assert_eq!(&purpose.greeting(), greeting);
    }
    if let Some(byte) = data.first() {
        assert_eq!(Answer::from_byte(*byte).byte(), *byte);
    }
    if let Some(key) = PublicKey::from_der(data) {
        assert_eq!(key.to_der(), data);
    }
    if let Some(message) = PairingMessage::parse(data) {
        let again = message.encode();
        assert_eq!(&again[2..], data);
        assert!(again.len() <= limits::PAIRING_MESSAGE);
    }
    if let Some(answer) = PairingAnswer::parse(data) {
        assert!(!answer.account.contains(char::is_control));
        assert!(!answer.server.contains(char::is_control));
        let again = answer.encode();
        assert!(again.len() <= limits::PAIRING_ANSWER);
        assert!(PairingAnswer::parse(&again[2..]).is_some());
    }
    let own = Hello::new("own", None);
    for from in [Side::Client, Side::Server] {
        if let Some(hello) = Hello::parse(data, from) {
            assert!(!hello.build.contains(char::is_control));
            let again = hello.encode();
            assert!(again.len() - 2 <= limits::HELLO);
            // The replacement for a control character is longer than it, so a
            // text at its limit can lose its end.
            if hello.build.len() <= usize::from(u8::MAX) {
                assert_eq!(Hello::parse(&again[2..], from).as_ref(), Some(&hello));
            }
            let ours = common_version(&hello, &own);
            let theirs = common_version(&own, &hello);
            assert_eq!(ours.is_ok(), theirs.is_ok());
            if let (Err(ours), Err(theirs)) = (ours, theirs) {
                assert_ne!(ours.update, theirs.update, "one side is the old one");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small generator with a fixed start, so that a failure repeats.
    struct Random(u64);

    impl Random {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    #[test]
    fn what_the_fuzz_target_found_stays_repaired() {
        // Several channels are opened, and the first is given up before
        // anything goes out.
        one(b"\x06\x31\x2e\x7b\x31\x2e\x00\x00\x30\x00\x29\x02\x03\x01\x00\x01\x32\x02\x05\x09\x0a\x0b\x0c\x0d\x0e\x00\x01");
        // The connection ends while a channel that the program let go of still
        // had data to send.
        one(b"\x01\x29\x1d\x01\x01\x1b\x1b\x1b\xff\x0a\x00\xff\xfc\xfe\x9b\xf5\xff\xcd\x5c\xaa\xaa\x29\xaa\x01\x09\x0c\x00");
    }

    #[test]
    fn the_fuzz_body_holds_over_a_seeded_mutator() {
        let mut random = Random(0x9e37_79b9_7f4a_7c15);
        for round in 0..3000u32 {
            let len = random.next() as usize % 900;
            let mut data: Vec<u8> = (0..len).map(|_| random.next() as u8).collect();
            if let Some(mode) = data.first_mut() {
                *mode = (round % 3) as u8;
            }
            one(&data);
        }
        let session = Some([3; 16]);
        let seed = Hello::new("0.61.0", session).encode();
        for _ in 0..3000 {
            let mut data = vec![3];
            data.extend_from_slice(&seed[2..]);
            let at = 1 + random.next() as usize % (data.len() - 1);
            data[at] = random.next() as u8;
            one(&data);
        }
    }
}
