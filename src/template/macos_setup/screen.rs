//! What the build reads off the screen of a macOS template (TU4, card
//! #3172): the pages that the setup of 27.3.1 shows after the first login,
//! and the tiles of the Dock that have no picture.
//!
//! All places are of the 1920x1080 screen that the boot framebuffer of the
//! machine has. `hv/scripts/macos-m1-base.py` has the same pages.

use image::RgbImage;

use crate::template::macos::Version;

/// A page of the setup, known by a text on it.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Page {
    pub name: &'static str,
    pub text: &'static str,
    /// The boxes and choices at `(x, y)`, and whether each must be on.
    pub choices: &'static [(u32, u32, bool)],
    /// The button that goes on.
    pub button: (u32, u32),
}

/// The pages of 27.3.1, each with the answer that needs no network and no
/// account and sends nothing. The first whose text is there counts: the
/// question of FileVault lies over its page.
const PAGES_27_3_1: [Page; 7] = [
    Page {
        name: "no internet",
        text: "Try Again",
        choices: &[],
        button: (1005, 612),
    },
    Page {
        name: "network",
        text: "does not connect to the internet",
        choices: &[(744, 473, true)],
        button: (1276, 797),
    },
    Page {
        name: "analytics",
        text: "Analytics",
        choices: &[(744, 524, false), (744, 608, false)],
        button: (1276, 797),
    },
    Page {
        name: "FileVault, sure",
        text: "FileVault?",
        choices: &[],
        button: (1018, 603),
    },
    Page {
        name: "FileVault",
        text: "FileVault",
        choices: &[],
        button: (1136, 797),
    },
    // This answer leaves the download on. `updates-off.sh` turns it off.
    Page {
        name: "updates",
        text: "Only Download Automatically",
        choices: &[],
        button: (682, 803),
    },
    Page {
        name: "look of the windows",
        text: "Liquid Glass",
        choices: &[],
        button: (1276, 797),
    },
];

/// The pages that `release` shows between the first login and the desktop.
pub(super) fn pages(release: Version) -> &'static [Page] {
    match release {
        Version::V27_3_1 => &PAGES_27_3_1,
        Version::V13_5 | Version::V13_7_8 => &[],
    }
}

/// The page of `pages` whose text is in `words`, which tesseract read.
pub(super) fn page(pages: &'static [Page], words: &str) -> Option<&'static Page> {
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    pages.iter().find(|page| words.contains(page.text))
}

/// Whether the box or choice at `(x, y)` is on: macOS fills it with blue.
pub(super) fn is_on(image: &RgbImage, (x, y): (u32, u32)) -> bool {
    let around = |at: u32, half: u32| at.saturating_sub(half)..at + half;
    let seen: Vec<_> = around(y, 6)
        .flat_map(|y| around(x, 7).map(move |x| (x, y)))
        .filter_map(|(x, y)| image.get_pixel_checked(x, y))
        .collect();
    let blue = seen.iter().filter(|p| p[2] > p[0].saturating_add(40));
    2 * blue.count() > seen.len()
}

/// The Dock of a new user of 27.3.1: the middle of its first tile, the way
/// to the next one, and the tiles of programs, which a line follows.
const DOCK: (u32, u32) = (265, 1032);
const TILE: u32 = 68;
pub(super) const PROGRAMS: u32 = 19;
/// How far the Dock begins to the left with 0 to 3 programs used last, which
/// have tiles behind that line. The first login shows one of them.
const LEFT: [u32; 4] = [0, 51, 85, 119];
/// Half the side of the square in the middle of a tile that is looked at.
const HALF: u32 = 18;
/// The part of that square that has one colour. In 69 starts of the cards
/// #3645 to #3755 a tile without a picture had 0.94, and one with its picture
/// at most 0.76.
const PLAIN: f64 = 0.9;
/// The most that the picture changes from pixel to pixel in the gaps between
/// the tiles. It was 8 in the Docks of those starts, and 18 or more in the
/// places of the gaps of another layout.
const GAP: f64 = 12.0;

/// The places, from 1, of the programs in the Dock that have no picture.
/// `None` when the screen shows no Dock.
pub(super) fn blank_tiles(image: &RgbImage) -> Option<Vec<u32>> {
    if image.dimensions() != (1920, 1080) {
        return None;
    }
    let first = DOCK.0 - layout(image)?;
    let blank =
        (0..PROGRAMS).filter(|tile| plain(image, first + TILE * tile, DOCK.1, HALF) > PLAIN);
    Some(blank.map(|tile| tile + 1).collect())
}

/// Which value of [`LEFT`] the Dock on the screen has, found by the gaps
/// between its tiles and by the wide gap with the line. On a screen without
/// a Dock the places of all layouts look the same.
fn layout(image: &RgbImage) -> Option<u32> {
    let busy: Vec<_> = (0..image.width() - 1).map(|x| busy(image, x)).collect();
    let part = |from: u32, to: u32| &busy[from as usize..to as usize];
    let mean = |part: &[f64]| part.iter().sum::<f64>() / part.len() as f64;
    let median = |mut values: Vec<f64>| {
        values.sort_by(f64::total_cmp);
        values[values.len() / 2]
    };
    let seen = LEFT.map(|left| {
        let middle = |tile: u32| DOCK.0 - left + TILE * tile;
        let gap = |tile| mean(part(middle(tile) + 32, middle(tile) + 37));
        let tile = |tile| mean(part(middle(tile) - 16, middle(tile) + 16));
        let gaps = median((0..PROGRAMS - 1).map(gap).collect());
        let tiles = mean(&(0..PROGRAMS).map(tile).collect::<Vec<_>>());
        let last = middle(PROGRAMS - 1);
        (
            left,
            gaps,
            tiles,
            median(part(last + 32, last + 62).to_vec()),
        )
    });
    let most = seen.iter().map(|(_, gaps, ..)| *gaps).fold(0.0, f64::max);
    let dock = seen.iter().filter(|(_, gaps, tiles, line)| {
        *gaps < GAP && *line < GAP && *tiles > 1.5 * gaps + 4.0 && *gaps < 0.6 * most
    });
    dock.min_by(|a, b| a.3.total_cmp(&b.3)).map(|seen| seen.0)
}

/// How much the picture changes from pixel to pixel around the column `x` in
/// the height of the Dock.
fn busy(image: &RgbImage, x: u32) -> f64 {
    let step = |a: (u32, u32), b: (u32, u32)| {
        let (a, b) = (image.get_pixel(a.0, a.1), image.get_pixel(b.0, b.1));
        let parts = a.0.iter().zip(b.0);
        parts.map(|(a, b)| f64::from(a.abs_diff(b))).sum::<f64>()
    };
    let rows = DOCK.1 - 24..DOCK.1 + 24;
    let steps = rows
        .clone()
        .map(|y| step((x, y), (x, y + 1)) + step((x, y), (x + 1, y)));
    steps.sum::<f64>() / rows.len() as f64
}

/// How many of the icons at `places` have no picture, by the measure of the
/// tiles of the Dock. In kept frames of card #3755 a drawn icon of Finder and
/// of the side bar of System Settings had at most 0.77 of one colour, and one
/// without its picture at least 0.94. A place outside of the screen has none.
pub(super) fn blank_icons(image: &RgbImage, places: &[(u32, u32)], half: u32) -> usize {
    let inside = |at: u32, end: u32| at >= half && at + half <= end;
    let drawn = places.iter().filter(|(x, y)| {
        inside(*x, image.width())
            && inside(*y, image.height())
            && plain(image, *x, *y, half) <= PLAIN
    });
    places.len() - drawn.count()
}

/// The pixels under the menu bar that differ between two pictures: its clock
/// moves always.
pub(super) fn changed(one: &RgbImage, other: &RgbImage) -> usize {
    if one.dimensions() != other.dimensions() {
        return usize::MAX;
    }
    let below = one.width() as usize * 30;
    let pairs = one.pixels().zip(other.pixels()).skip(below);
    let differ = |a: &[u8; 3], b: &[u8; 3]| a.iter().zip(b).any(|(a, b)| a.abs_diff(*b) > 16);
    pairs.filter(|(a, b)| differ(&a.0, &b.0)).count()
}

/// How much of the square around `(x, y)` has the colour of its middle
/// value, give or take 10. `half` is half the side of the square.
fn plain(image: &RgbImage, x: u32, y: u32, half: u32) -> f64 {
    let pixels: Vec<_> = (y - half..y + half)
        .flat_map(|y| (x - half..x + half).map(move |x| image.get_pixel(x, y).0))
        .collect();
    let middle = [0, 1, 2].map(|part| {
        let mut values: Vec<_> = pixels.iter().map(|p| p[part]).collect();
        values.sort_unstable();
        values[values.len() / 2]
    });
    let near = |p: &&[u8; 3]| p.iter().zip(middle).all(|(a, b)| a.abs_diff(b) <= 10);
    pixels.iter().filter(near).count() as f64 / pixels.len() as f64
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use image::Rgb;

    /// A screen with a Dock whose tiles at `blank` have one colour, and all
    /// others a picture of made-up stripes. `used` programs were used last.
    pub(in crate::template::macos_setup) fn dock(blank: &[u32], used: usize) -> RgbImage {
        let mut image = RgbImage::from_pixel(1920, 1080, Rgb([90, 90, 90]));
        let first = DOCK.0 - LEFT[used];
        let programs = (1..=PROGRAMS).map(|place| (place, first + TILE * (place - 1)));
        // Behind the wide gap: the programs used last, one more wide gap, and
        // the last two tiles.
        let used = used as u32;
        let after = (0..used).map(|tile| first + TILE * (PROGRAMS + tile) + 34);
        let wide = if used == 0 { 34 } else { 68 };
        let last = (used..used + 2).map(|tile| first + TILE * (PROGRAMS + tile) + wide);
        for (place, x) in programs.chain(after.chain(last).map(|x| (0, x))) {
            for (x, y) in
                (DOCK.1 - 26..DOCK.1 + 26).flat_map(|y| (x - 26..x + 26).map(move |x| (x, y)))
            {
                let shade = match blank.contains(&place) {
                    true => 220,
                    false => (x * 23 % 256) as u8,
                };
                image.put_pixel(x, y, Rgb([shade; 3]));
            }
        }
        image
    }

    #[test]
    fn a_tile_of_one_colour_is_blank_and_a_screen_without_a_dock_says_nothing() {
        // The programs used last move the whole Dock.
        for used in 0..LEFT.len() {
            let seen = |blank: &[u32]| blank_tiles(&dock(blank, used));
            assert_eq!(seen(&[]), Some(vec![]), "{used}");
            assert_eq!(seen(&[1, 10, 19]), Some(vec![1, 10, 19]), "{used}");
        }
        // A wallpaper of one colour, one with a picture everywhere, and a
        // screen of another size.
        let plain = RgbImage::from_pixel(1920, 1080, Rgb([30, 60, 90]));
        assert_eq!(blank_tiles(&plain), None);
        let picture = RgbImage::from_fn(1920, 1080, |x, y| Rgb([(x * 7 + y * 3) as u8; 3]));
        assert_eq!(blank_tiles(&picture), None);
        assert_eq!(blank_tiles(&RgbImage::new(4, 3)), None);
    }

    #[test]
    fn a_choice_is_on_when_it_is_blue() {
        let mut image = RgbImage::from_pixel(60, 60, Rgb([200, 200, 200]));
        assert!(!is_on(&image, (30, 30)));
        for (x, y) in (20..40).flat_map(|y| (20..40).map(move |x| (x, y))) {
            image.put_pixel(x, y, Rgb([10, 120, 250]));
        }
        assert!(is_on(&image, (30, 30)));
        assert!(!is_on(&image, (2, 2)));
    }

    #[test]
    fn the_question_over_a_page_comes_first_and_13_5_has_no_page() {
        let of = |words| page(pages(Version::V27_3_1), words).map(|p| p.name);
        assert_eq!(of("turn on\nFileVault? FileVault"), Some("FileVault, sure"));
        assert_eq!(of("a FileVault page"), Some("FileVault"));
        assert_eq!(of("Only Download\n\nAutomatically"), Some("updates"));
        assert_eq!(of("the desktop"), None);
        assert!(pages(Version::V13_5).is_empty());
    }
}
