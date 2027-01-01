//! The body of the fuzz target `remote_console` (T42).
//!
//! The first byte picks one of three ways: what a server sends to a client as
//! pictures, what each side sends in the other messages, or two correct ends with
//! pictures made from the input. After the first way each picture has the size that
//! was announced, and after the last one both sides have the same picture.

use std::cell::RefCell;

use vmlab_hv_display::{FrameFlags, Rect};

use super::message::{
    Clip, FromClient, FromServer, SoundPacker, decode_input, decode_sound, decode_state,
    encode_display,
};
use super::picture::{BLOCK, Marks, Receiver, Sender, Size};

/// A picture of the fuzzer has this many pixels at most, so that a run stays fast.
const PIXELS: usize = 1 << 20;

pub fn one(data: &[u8]) {
    let Some((way, rest)) = data.split_first() else {
        return;
    };
    match way % 3 {
        0 => pictures(rest),
        1 => messages(rest),
        _ => both_ends(rest),
    }
}

/// Each message has its length before it, as `u16`.
fn pictures(mut data: &[u8]) {
    let mut receiver = Receiver::new().unwrap();
    let mut announced = None;
    while let Some((len, rest)) = data.split_first_chunk() {
        let len = usize::from(u16::from_le_bytes(*len)).min(rest.len());
        let (message, rest) = rest.split_at(len);
        data = rest;
        if let Ok(FromServer::Size(size)) = FromServer::decode(message) {
            if size.bytes() > PIXELS * 4 {
                return;
            }
            announced = Some(size);
        }
        // A real client ends the connection at the first error.
        let Ok(picture) = receiver.take(message) else {
            return;
        };
        if let Some(picture) = picture {
            let size = announced.expect("no picture without a size");
            assert_eq!(picture.changed.size(), size);
            assert_eq!(picture.pixels().len(), size.bytes());
            for area in picture.changed.areas() {
                assert!(area.x + area.width <= size.width());
                assert!(area.y + area.height <= size.height());
            }
        }
    }
}

fn messages(data: &[u8]) {
    if let Ok(message) = FromClient::decode(data) {
        assert_eq!(message.encode(), data);
    }
    if let Ok(message) = FromServer::decode(data) {
        assert_eq!(message.encode(), data);
    }
    if let Ok(message) = Clip::decode(data) {
        assert_eq!(message.encode(), data);
    }
    if let Ok(message) = decode_input(data) {
        assert_eq!(
            decode_input(&encode_display(&message).unwrap()).unwrap(),
            message
        );
    }
    if let Ok(message) = decode_sound(data) {
        let bytes = SoundPacker::new().unwrap().encode(&message).unwrap();
        // Two numbers that are no number are not equal, so this compares the bytes.
        assert_eq!(
            decode_sound(&bytes).unwrap().encode().unwrap(),
            message.encode().unwrap()
        );
    }
    if let Ok(message) = decode_state(data) {
        assert_eq!(
            decode_state(&encode_display(&message).unwrap()).unwrap(),
            message
        );
    }
}

/// Paints areas, each one with the bytes of the input that follow it.
fn both_ends(mut data: &[u8]) {
    let mut take = || {
        let (first, rest) = data.split_first_chunk::<8>()?;
        data = rest;
        Some(first.map(u32::from))
    };
    let (mut sender, receiver) = (Sender::new(), RefCell::new(Receiver::new().unwrap()));
    let receiver = std::sync::Mutex::new(receiver);
    let Some([a, b, gap, ..]) = take() else {
        return;
    };
    let size = Size::new(1 + a * 3, 1 + b * 2).unwrap();
    // The memory of a machine can have more bytes in a row than the picture.
    let stride = size.stride() + gap as usize;
    let mut pixels = vec![0; stride * size.height() as usize];
    for _ in 0..16 {
        let Some([x, y, width, height, color, step, flags, _]) = take() else {
            return;
        };
        let area = Rect {
            x: x * 3,
            y: y * 2,
            width: width * 3,
            height: height * 2,
        };
        for y in area.y..(area.y + area.height).min(size.height()) {
            for x in area.x..(area.x + area.width).min(size.width()) {
                let at = y as usize * stride + x as usize * 4;
                let color = (color + (x ^ y) * step) as u8;
                pixels[at..at + 4].copy_from_slice(&[color, x as u8, y as u8, 0]);
            }
        }
        let mut marks = Marks::new(size, false);
        marks.add(area);
        let flags = FrameFlags((flags % 2) as u16);
        let ended = std::sync::atomic::AtomicBool::new(false);
        let send = |message: Vec<u8>| {
            assert!(message.len() <= vmlab_link::limits::MESSAGE);
            let receiver = receiver.lock().unwrap();
            let mut receiver = receiver.borrow_mut();
            let Some(picture) = receiver.take(&message).unwrap() else {
                return Ok(());
            };
            assert_eq!(picture.flags, flags);
            let rows = pixels.chunks(stride).map(|row| &row[..size.stride()]);
            assert!(rows.flatten().eq(picture.pixels()), "the pictures differ");
            ended.store(true, std::sync::atomic::Ordering::Relaxed);
            Ok(())
        };
        let sent = sender
            .send(&marks, &pixels[..], stride, flags, send)
            .unwrap();
        assert_eq!(sent, ended.into_inner());
    }
    assert!(size.columns() * BLOCK >= size.width());
}

#[cfg(test)]
#[test]
fn the_fuzz_body_holds_over_a_seeded_mutator() {
    use super::message::Packer;

    let mut seeds: Vec<Vec<u8>> = Vec::new();
    let mut packer = Packer::new().unwrap();
    for (column, row) in [(0, 0), (1, 0), (1, 1)] {
        let sides = [(64, 64), (36, 64), (36, 6)][seeds.len().min(2)];
        assert_eq!(
            packer
                .add(column, row, &vec![7; sides.0 * sides.1 * 4])
                .unwrap(),
            None
        );
        seeds.push(Vec::new());
    }
    let size = Size::new(100, 70).unwrap();
    let mut script = vec![0];
    for message in [
        FromServer::Size(size).encode(),
        packer.finish().unwrap(),
        FromServer::End {
            flags: FrameFlags(1),
        }
        .encode(),
    ] {
        script.extend((message.len() as u16).to_le_bytes());
        script.extend(message);
    }
    seeds.clear();
    seeds.push(script);
    seeds.push([&[1][..], &FromClient::Shown(7).encode()].concat());
    let key = vmlab_hv_display::Message::Key {
        qcode: "ret".into(),
        down: true,
    };
    let cursor = vmlab_hv_display::Message::CursorShape {
        width: 64,
        height: 64,
        hot_x: 1,
        hot_y: 2,
        argb: vec![9; 64 * 64 * 4],
    };
    let sound = vmlab_hv_display::Message::Sound {
        time_ns: 1,
        stream: 2,
        rate: 48_000,
        channels: 2,
        encoding: vmlab_hv_display::SoundEncoding::S16Le,
        pcm: vec![0; 512],
    };
    let packed = SoundPacker::new().unwrap().encode(&sound).unwrap();
    seeds.push([&[1][..], &packed].concat());
    for message in [key, cursor, sound] {
        seeds.push([&[1][..], &encode_display(&message).unwrap()].concat());
    }
    seeds.push((0..137).map(|n| (n * 37 + 2) as u8).collect());
    // A small generator, so that each run is the same.
    let mut state = 0x9e37_79b9_u64;
    let mut random = |below: usize| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) as usize % below
    };
    for seed in &seeds {
        one(seed);
        for _ in 0..400 {
            let mut bytes = seed.clone();
            for _ in 0..1 + random(4) {
                let at = 1 + random(bytes.len() - 1);
                match random(4) {
                    0 => bytes.truncate(at.max(2)),
                    1 => bytes.insert(at, random(256) as u8),
                    _ => bytes[at] = random(256) as u8,
                }
            }
            one(&bytes);
        }
    }
}
