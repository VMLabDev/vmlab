//! Between the pixels of a screen and the three planes of the codec: one for the light
//! and two for the colour (YCoCg), each with all pixels. It needs no multiplication, and
//! each colour comes back with an error of one at most.

/// One row of `B G R x` to one row of each plane.
pub fn to_planes(pixels: &[u8], [y, orange, green]: [&mut [u8]; 3]) {
    let planes = y.iter_mut().zip(orange).zip(green);
    for (pixel, ((y, orange), green)) in pixels.as_chunks::<4>().0.iter().zip(planes) {
        let [b, g, r, _] = pixel.map(i16::from);
        *y = ((r + 2 * g + b + 2) >> 2) as u8;
        *orange = (((r - b + 1) >> 1) + 127) as u8;
        *green = (((2 * g - r - b + 2) >> 2) + 127) as u8;
    }
}

/// The way back. The last byte of each pixel has no meaning and is 0.
pub fn to_pixels([y, orange, green]: [&[u8]; 3], pixels: &mut [u8]) {
    let planes = y.iter().zip(orange).zip(green);
    for (pixel, ((y, orange), green)) in pixels.as_chunks_mut::<4>().0.iter_mut().zip(planes) {
        let (y, green) = (i16::from(*y), i16::from(*green) - 127);
        let orange = i16::from(*orange) - 127;
        let rest = y - green;
        let color = |value: i16| value.clamp(0, 255) as u8;
        *pixel = [
            color(rest - orange),
            color(y + green),
            color(rest + orange),
            0,
        ];
    }
}
