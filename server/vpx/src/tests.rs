use super::*;

/// Soft areas that move, as `B G R x`.
fn picture(width: usize, height: usize, step: usize) -> Vec<u8> {
    let pixels = (0..width * height).flat_map(|n| {
        let (x, y) = (n % width, n / width);
        let soft = |speed: usize| ((x + step * speed + y * 2) / 5 % 220) as u8;
        [soft(3), soft(1), soft(2), 0]
    });
    pixels.collect()
}

fn encode(encoder: &mut Encoder, width: usize, pixels: &[u8]) -> Vec<u8> {
    for (piece, pixels) in encoder.pieces(1).zip(pixels.chunks(width * 4)) {
        to_planes(pixels, piece);
    }
    encoder.encode().unwrap().to_vec()
}

/// The mean error of a colour.
fn error(width: usize, planes: Planes<'_>, pixels: &[u8]) -> f64 {
    let mut row = vec![0; width * 4];
    let mut sum = 0;
    for (y, wanted) in pixels.chunks(width * 4).enumerate() {
        to_pixels(planes.row(y), &mut row);
        let errors = row.iter().zip(wanted).map(|(a, b)| a.abs_diff(*b));
        sum += errors.map(u64::from).sum::<u64>();
    }
    sum as f64 / (pixels.len() / 4 * 3) as f64
}

#[test]
fn each_color_comes_back_with_an_error_of_one_at_most() {
    let steps = || (0..=255u8).step_by(5).chain([1, 2, 127, 128, 254]);
    for b in steps() {
        for g in steps() {
            let row: Vec<u8> = steps().flat_map(|r| [b, g, r, 9]).collect();
            let mut planes = [vec![0; 57], vec![0; 57], vec![0; 57]];
            to_planes(&row, planes.each_mut().map(|plane| &mut plane[..]));
            let mut back = vec![7; row.len()];
            to_pixels(planes.each_ref().map(|plane| &plane[..]), &mut back);
            for (back, pixel) in back.as_chunks::<4>().0.iter().zip(row.as_chunks::<4>().0) {
                let near = (0..3).all(|n| back[n].abs_diff(pixel[n]) <= 1);
                assert!(near && back[3] == 0, "{pixel:?}: {back:?}");
            }
        }
    }
}

#[test]
fn pictures_of_any_size_come_back_nearly_the_same() {
    for (width, height) in [(640, 360), (129, 131), (1001, 67), (64, 64), (1, 1)] {
        let mut encoder = Encoder::new(width, height, 4, 8000).unwrap();
        let mut decoder = Decoder::new(width, height, 4).unwrap();
        let (width, height) = (width as usize, height as usize);
        for step in 0..8 {
            let pixels = picture(width, height, step);
            let data = encode(&mut encoder, width, &pixels);
            let error = error(width, decoder.decode(&data).unwrap(), &pixels);
            assert!(error < 4.0, "{width}x{height}, picture {step}: {error}");
        }
    }
}

#[test]
fn v12_only_the_agreed_size_is_unpacked() {
    for (width, height) in [(0, 1), (1, 0), (4097, 1), (1, 4097), (4096, 2305)] {
        assert!(!is_possible(width, height));
        assert!(Encoder::new(width, height, 1, 1000).is_err());
        assert!(Decoder::new(width, height, 1).is_err());
    }
    assert!(is_possible(4096, 2304) && is_possible(2304, 4096));
    let pixels = picture(320, 200, 1);
    let first = encode(&mut Encoder::new(320, 200, 1, 4000).unwrap(), 320, &pixels);
    for (width, height) in [(320, 199), (319, 200), (200, 320), (64, 64), (4096, 2304)] {
        let mut decoder = Decoder::new(width, height, 1).unwrap();
        assert!(decoder.decode(&first).is_err(), "{width}x{height}");
        assert!(decoder.decode(&first).is_err(), "it has ended");
    }
    assert!(Decoder::new(320, 200, 1).unwrap().decode(&first).is_ok());
}

/// A second picture behind the first one is unpacked in the same call, and there the size
/// is not looked at before. Then the memory for it is refused.
#[test]
fn v12_a_larger_picture_behind_the_first_one_gets_no_memory() {
    let small = encode(
        &mut Encoder::new(64, 64, 1, 4000).unwrap(),
        64,
        &picture(64, 64, 1),
    );
    let large = encode(
        &mut Encoder::new(2048, 2048, 1, 90_000).unwrap(),
        2048,
        &picture(2048, 2048, 1),
    );
    let both = [small.clone(), large].concat();
    assert!(Decoder::new(64, 64, 1).unwrap().decode(&both).is_err());
    assert!(Decoder::new(64, 64, 1).unwrap().decode(&small).is_ok());
}

#[test]
fn damaged_data_is_an_error_or_a_picture() {
    let mut encoder = Encoder::new(320, 200, 2, 4000).unwrap();
    let pictures: Vec<_> = (0..3)
        .map(|step| encode(&mut encoder, 320, &picture(320, 200, step)))
        .collect();
    assert!(Decoder::new(320, 200, 2).unwrap().decode(&[]).is_err());
    let second = Decoder::new(320, 200, 2).unwrap().decode(&pictures[1]).is_err();
    assert!(second, "it needs the first one");
    let mut state = 1u32;
    let mut random = |below: usize| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 8) as usize % below
    };
    for _ in 0..300 {
        let mut decoder = Decoder::new(320, 200, 2).unwrap();
        for data in &pictures {
            let mut data = data.clone();
            let at = random(data.len());
            match random(4) {
                0 => data.truncate(at),
                1 => data[at] ^= 1 << random(8),
                _ => {}
            }
            if let Ok(planes) = decoder.decode(&data) {
                assert_eq!(planes.row(199).map(<[u8]>::len), [320; 3]);
            }
        }
    }
}
