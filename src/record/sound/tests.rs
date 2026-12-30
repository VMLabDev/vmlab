//! The sound track against scripted pieces.

use std::time::Duration;

use super::*;

const TONE: f64 = 440.0;

/// A guest that plays a tone.
struct Guest {
    rate: u32,
    stream: u32,
    played: usize,
}

impl Guest {
    fn new(stream: u32, rate: u32) -> Self {
        Self {
            rate,
            stream,
            played: 0,
        }
    }

    /// The next `frames` of the tone, played at `at` seconds.
    fn piece(&mut self, at: f64, frames: usize) -> Piece {
        let tone = (self.played..self.played + frames)
            .map(|i| {
                let t = i as f64 / f64::from(self.rate);
                [(0.5 * (std::f64::consts::TAU * TONE * t).sin()) as f32; 2]
            })
            .collect();
        self.played += frames;
        Piece {
            at: (at * 1e9) as i64,
            stream: self.stream,
            rate: self.rate,
            frames: tone,
        }
    }
}

fn secs(s: f64) -> Duration {
    Duration::from_secs_f64(s)
}

fn left(pcm: &[u8]) -> Vec<f64> {
    pcm.as_chunks::<4>()
        .0
        .iter()
        .map(|f| {
            assert_eq!(f[..2], f[2..]);
            f64::from(i16::from_le_bytes([f[0], f[1]])) / 32768.0
        })
        .collect()
}

/// Play the pieces as a recorder hears them, and take the track of `length`
/// seconds in steps of 20 ms.
fn record(track: &mut SoundTrack, pieces: Vec<Piece>, length: f64) -> Vec<f64> {
    track.start(Duration::ZERO);
    let mut pieces = pieces.into_iter().peekable();
    let mut out = Vec::new();
    for tick in 0..(length / 0.02) as usize {
        let now = tick as f64 * 0.02;
        while let Some(piece) = pieces.next_if(|p| p.at as f64 / 1e9 <= now) {
            track.play(piece);
        }
        out.extend(track.take(secs(now)));
    }
    pieces.for_each(|piece| track.play(piece));
    loop {
        let more = track.finish(Duration::ZERO, secs(length));
        if more.is_empty() {
            break;
        }
        out.extend(more);
    }
    assert_eq!(
        out.len(),
        (length * 48_000.0).round() as usize * FRAME_BYTES
    );
    left(&out)
}

/// The stretches of sound, in seconds. A tone has no 3 ms of silence.
fn sounds(track: &[f64]) -> Vec<(f64, f64)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (i, s) in track.iter().enumerate() {
        if s.abs() < 0.001 {
            continue;
        }
        match out.last_mut() {
            Some((_, end)) if i - *end < 144 => *end = i,
            _ => out.push((i, i)),
        }
    }
    out.into_iter()
        .map(|(a, b)| (a as f64 / 48_000.0, b as f64 / 48_000.0))
        .collect()
}

/// The most that a sample differs from what the two before it say of a tone
/// of `TONE` Hz: every step or gap in it stands out.
fn worst_step(track: &[f64]) -> f64 {
    let k = 2.0 * (std::f64::consts::TAU * TONE / 48_000.0).cos();
    track
        .windows(3)
        .map(|w| (w[2] - (k * w[1] - w[0])).abs())
        .fold(0.0, f64::max)
}

fn near(a: f64, b: f64, by: f64) -> bool {
    (a - b).abs() <= by
}

#[test]
fn a_sound_is_in_its_place_with_silence_around_it() {
    let mut guest = Guest::new(0, 48_000);
    let pieces = (0..100)
        .map(|i| guest.piece(1.0 + f64::from(i) * 0.005, 240))
        .collect();
    let mut track = SoundTrack::default();
    let out = record(&mut track, pieces, 3.0);
    let sounds = sounds(&out);
    assert_eq!(sounds.len(), 1, "{sounds:?}");
    assert!(near(sounds[0].0, 1.0, 0.001) && near(sounds[0].1, 1.5, 0.001));
    // At the rate of the track, and in step, the samples are the guest's.
    let mut guest = Guest::new(0, 48_000);
    let tone = guest.piece(0.0, 24_000).frames;
    for (out, tone) in out[48_000..72_000].iter().zip(&tone) {
        assert!(near(*out, f64::from(tone[0]), 1.0 / 32768.0));
    }
    assert_eq!(track.lost(), 0);
}

#[test]
fn late_times_and_bursts_make_no_break() {
    let mut guest = Guest::new(0, 48_000);
    let pieces = (0..1000)
        .map(|i| {
            let time = f64::from(i) * 0.005;
            // Up to 4 ms late. And a stall of 60 ms, after which the
            // device writes all it owes at once.
            let late = f64::from(i * 7 % 5) * 0.001;
            let at = if (400..412).contains(&i) {
                2.06
            } else {
                time + late
            };
            guest.piece(at, 240)
        })
        .collect();
    let mut track = SoundTrack::default();
    let out = record(&mut track, pieces, 5.0);
    assert_eq!(sounds(&out).len(), 1);
    assert!(
        worst_step(&out[100..239_000]) < 0.001,
        "{}",
        worst_step(&out)
    );
}

#[test]
fn a_break_of_the_stream_is_silence_of_its_length() {
    let mut guest = Guest::new(0, 48_000);
    // The same stream goes on after 40 ms, and after 2 s.
    let pieces = (0..300)
        .map(|i| {
            let breaks = match i {
                0..100 => 0.0,
                100..200 => 0.04,
                _ => 2.04,
            };
            guest.piece(f64::from(i) * 0.005 + breaks, 240)
        })
        .collect();
    let out = record(&mut SoundTrack::default(), pieces, 4.0);
    let sounds = sounds(&out);
    assert_eq!(sounds.len(), 3, "{sounds:?}");
    for (sound, at) in sounds.iter().zip([0.0, 0.54, 3.04]) {
        assert!(
            near(sound.0, at, 0.002) && near(sound.1, at + 0.5, 0.002),
            "{sound:?}"
        );
    }
}

/// After 1 s the times are 60 ms earlier than the sound before them: the
/// queue of the sound card got shorter. The track leaves 60 ms out, once, and
/// the stream is in step again.
#[test]
fn a_stream_that_is_early_leaves_sound_out_and_is_in_step() {
    let mut guest = Guest::new(0, 48_000);
    let pieces = (0..400)
        .map(|i| {
            let early = if i < 200 { 0.0 } else { 0.06 };
            guest.piece(f64::from(i) * 0.005 - early, 240)
        })
        .collect();
    let mut track = SoundTrack::default();
    let out = record(&mut track, pieces, 3.0);
    let sounds = sounds(&out);
    assert_eq!(sounds.len(), 1, "{sounds:?}");
    assert!(
        near(sounds[0].0, 0.0, 0.001) && near(sounds[0].1, 1.94, 0.002),
        "{sounds:?}"
    );
    // Whole but for the one place.
    assert!(worst_step(&out[100..42_000]) < 0.001);
    assert!(worst_step(&out[49_000..93_000]) < 0.001);
    // 30 ms are too few for that: the stream stays whole.
    let mut guest = Guest::new(0, 48_000);
    let pieces = (0..400)
        .map(|i| {
            let early = if i < 200 { 0.0 } else { 0.03 };
            guest.piece(f64::from(i) * 0.005 - early, 240)
        })
        .collect();
    let out = record(&mut SoundTrack::default(), pieces, 3.0);
    assert!(worst_step(&out[100..90_000]) < 0.001);
}

#[test]
fn a_change_of_the_rate_goes_on_in_place() {
    let mut guests = [Guest::new(0, 44_100), Guest::new(1, 96_000)];
    let mut pieces = Vec::new();
    for i in 0..100 {
        pieces.push(guests[0].piece(f64::from(i) * 0.01, 441));
    }
    for i in 100..200 {
        pieces.push(guests[1].piece(f64::from(i) * 0.01, 960));
    }
    let out = record(&mut SoundTrack::default(), pieces, 2.0);
    let sounds = sounds(&out);
    assert!(near(sounds[0].0, 0.0, 0.001), "{sounds:?}");
    assert!(near(sounds.last().unwrap().1, 2.0, 0.001), "{sounds:?}");
    for (from, to) in [(200, 47_800), (48_200, 95_800)] {
        assert!(worst_step(&out[from..to]) < 0.001);
        // The pitch: 440 periods in each second.
        let part = &out[from..to];
        let ups = part
            .windows(2)
            .filter(|w| w[0] < 0.0 && w[1] >= 0.0)
            .count();
        let pitch = ups as f64 * 48_000.0 / part.len() as f64;
        assert!(near(pitch, TONE, 2.0), "{pitch}");
    }
}

#[test]
fn a_sound_card_with_another_clock_stays_in_step() {
    // The card plays 500 millionths slower than the clock of the video, and
    // then as much faster: 60 ms in two minutes.
    for clock in [1.0005, 0.9995] {
        let mut track = SoundTrack::default();
        track.start(Duration::ZERO);
        let mut last = Vec::new();
        for i in 0..6_000 {
            let at = f64::from(i) * 0.02;
            // Silence but for a click each 5 s, so that the test is quick
            // to check.
            let mut frames = vec![[0.0; 2]; 960];
            if i % 250 == 0 {
                frames[0] = [0.9; 2];
            }
            track.play(Piece {
                at: ((1.0 + at * clock) * 1e9) as i64,
                stream: 0,
                rate: 48_000,
                frames,
            });
            let from = track.taken;
            let pcm = track.take(secs(1.0 + at));
            if let Some(i) = left(&pcm).iter().position(|s| *s > 0.4) {
                last.push((from + i as i64) as f64 / 48_000.0);
            }
        }
        assert!(last.len() >= 23, "{}", last.len());
        for (i, at) in last.iter().enumerate() {
            let expected = 1.0 + i as f64 * 5.0 * clock;
            assert!(near(*at, expected, 0.008), "{at} for {expected}");
        }
        assert_eq!(track.lost(), 0);
    }
}

#[test]
fn a_slow_ffmpeg_costs_sound_and_no_memory() {
    let mut track = SoundTrack::default();
    track.start(Duration::ZERO);
    let mut guest = Guest::new(0, 48_000);
    for i in 0..200 {
        track.play(guest.piece(f64::from(i), 48_000));
        assert!(track.held <= MOST_WAITING);
    }
    assert_eq!(track.lost(), 80 * 48_000);
    // What it held is in its place, and the rest is silence.
    let mut out = Vec::new();
    loop {
        let more = track.take(secs(200.0));
        if more.is_empty() {
            break;
        }
        out.extend(more);
    }
    let sounds = sounds(&left(&out));
    assert_eq!(sounds.len(), 1);
    assert!(near(sounds[0].1, 120.0, 0.001), "{sounds:?}");
    assert_eq!(track.held, 0);
}

#[test]
fn the_track_starts_with_the_video() {
    let mut track = SoundTrack::default();
    let mut guest = Guest::new(0, 48_000);
    for i in 0..500 {
        track.play(guest.piece(f64::from(i) * 0.01, 480));
        track.forget(secs(f64::from(i) * 0.01));
    }
    assert!(track.held <= 101 * 480);
    track.start(secs(4.5));
    let mut out = track.take(secs(5.0));
    out.extend(track.finish(secs(4.5), secs(1.0)));
    assert_eq!(out.len(), 48_000 * FRAME_BYTES);
    let sounds = sounds(&left(&out));
    assert!(
        near(sounds[0].0, 0.0, 0.001) && near(sounds[0].1, 0.5, 0.001),
        "{sounds:?}"
    );
    assert_eq!(track.lost(), 0, "what came before the video is not lost");
}

#[test]
fn a_piece_that_comes_too_late_is_lost_and_moves_nothing() {
    let mut track = SoundTrack::default();
    track.start(Duration::ZERO);
    assert_eq!(track.take(secs(1.0)).len(), 33_600 * FRAME_BYTES);
    let mut guest = Guest::new(0, 48_000);
    track.play(guest.piece(0.5, 24_000));
    let out = left(&track.take(secs(1.5)));
    assert!(near(track.lost() as f64, 9_600.0, 2.0), "{}", track.lost());
    let sounds = sounds(&out);
    assert!(near(sounds[0].1 + 0.7, 1.0, 0.001), "{sounds:?}");
}

/// A track whose left samples count up from its start.
fn counted(from: u64, frames: u64) -> Vec<u8> {
    (from..from + frames)
        .flat_map(|n| [(n % 30_000) as i16; 2])
        .flat_map(i16::to_le_bytes)
        .collect()
}

#[test]
fn a_splice_takes_the_spans_out_of_the_track() {
    let span = |from, to| Span { from, to };
    // 10 intervals are a second. The track comes in pieces of 700 frames,
    // and the spans before and after their sound.
    let mut splice = Splice::new(10, 0);
    let mut out = Vec::new();
    for n in 0..70 {
        let spans = match n {
            0 => vec![span(0, 2)],
            10 => vec![span(2, 3), span(7, 8)],
            30 => vec![span(8, 9)],
            _ => vec![],
        };
        splice.push(&counted(n * 700, 700), spans);
        out.extend(splice.take());
    }
    let mut expected = counted(0, 14_400);
    expected.extend(counted(33_600, 9_600));
    assert_eq!(out, expected);
    // The video goes on after the end of the track.
    splice.push(&[], vec![span(9, 11)]);
    out.extend(splice.finish());
    assert_eq!(out.len(), 7 * 4_800 * FRAME_BYTES);
}

#[test]
fn many_cuts_add_up_no_rounding() {
    // An interval is 6857.14 frames.
    let mut splice = Splice::new(7, 0);
    let mut out = 0;
    for n in 0..200 {
        let spans = vec![Span {
            from: n * 7 + 3,
            to: n * 7 + 5,
        }];
        splice.push(&counted(0, 48_000), spans);
        out += splice.take().len() / FRAME_BYTES;
    }
    assert_eq!(out as u64, at_interval(400, 7));
}

#[test]
fn a_long_idle_stretch_costs_no_memory() {
    let mut splice = Splice::new(10, 0);
    for n in 0..100 {
        splice.push(&counted(n * 48_000, 48_000), vec![]);
        assert!(splice.take().is_empty());
        assert!(splice.pcm.len() <= MOST_UNDECIDED);
    }
    // It ends without a cut: what it held is in its place after silence.
    splice.push(&[], vec![Span { from: 0, to: 1_000 }]);
    let out = splice.take();
    let silence = 40 * 48_000 * FRAME_BYTES;
    assert!(out[..silence].iter().all(|b| *b == 0));
    assert_eq!(out[silence..], counted(40 * 48_000, 60 * 48_000));
}

#[test]
fn dither_is_no_sound_and_a_quiet_tone_is() {
    let piece = |peak: f32| Piece {
        at: 2_000_000_000,
        stream: 0,
        rate: 48_000,
        frames: vec![[0.0, 0.0], [0.0, peak], [-peak / 2.0, 0.0]],
    };
    assert_eq!(piece(0.0).loud(), None);
    assert_eq!(piece(3.0 / 32768.0).loud(), None);
    // -60 dB of full scale.
    let (from, to) = piece(0.001).loud().unwrap();
    assert_eq!(from, secs(2.0));
    assert_eq!(to - from, Duration::from_nanos(62_500));
}
