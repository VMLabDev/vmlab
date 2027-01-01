//! The menu that sends keys to the guest which the host's desktop keeps for itself.
//!
//! In WSL Windows takes Alt+Tab and the Windows key before the viewer sees them, and
//! no grab changes that. The release chord with a right click opens the menu. It is
//! drawn by the viewer, because the window has no toolkit.

use vmlab_hv_display::{Message, font};

/// What the menu offers, and the keys of it in the order in which they go down.
pub const ENTRIES: [(&str, &[&str]); 5] = [
    ("Ctrl+Alt+Delete", &["ctrl", "alt", "delete"]),
    ("Alt+Tab", &["alt", "tab"]),
    ("Alt+F4", &["alt", "f4"]),
    ("Windows key", &["meta_l"]),
    ("Windows+Tab", &["meta_l", "tab"]),
];

/// What a click on an entry asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Keys(&'static [&'static str]),
    /// The microphone of this computer shall be on or off for the guest.
    Microphone(bool),
}

const GLYPH: (u32, u32) = (8, 16);
/// Around the text of an entry.
const PAD: (u32, u32) = (10, 5);
const ROW: u32 = GLYPH.1 + 2 * PAD.1;

/// B G R A.
const GROUND: [u8; 4] = [0x30, 0x30, 0x30, 0xff];
const CHOSEN: [u8; 4] = [0xa0, 0x60, 0x20, 0xff];
const TEXT: [u8; 4] = [0xf0, 0xf0, 0xf0, 0xff];

/// All keys go down, and then up in the other order.
pub fn strokes(keys: &[&str]) -> Vec<Message> {
    let key = |down| {
        move |name: &&str| Message::Key {
            qcode: (*name).to_owned(),
            down,
        }
    };
    let up = keys.iter().rev().map(key(false));
    keys.iter().map(key(true)).chain(up).collect()
}

/// Pixels for a place in the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// An open menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Menu {
    x: u32,
    y: u32,
    /// Pixels of the window for one of the font.
    scale: u32,
    /// The entry under the pointer.
    chosen: Option<usize>,
    /// Whether the microphone is on. `None`: the guest has none to turn on.
    microphone: Option<bool>,
}

impl Menu {
    /// Opens at the pointer, and is moved to the left and up to fit into the window.
    pub fn open(
        pointer: (f64, f64),
        window: (u32, u32),
        scale: f64,
        microphone: Option<bool>,
    ) -> Self {
        let mut menu = Self {
            x: 0,
            y: 0,
            scale: (scale.round() as u32).clamp(1, 8),
            chosen: None,
            microphone,
        };
        let (width, height) = menu.size();
        menu.x = (pointer.0 as u32).min(window.0.saturating_sub(width));
        menu.y = (pointer.1 as u32).min(window.1.saturating_sub(height));
        menu.moved(pointer);
        menu
    }

    /// The text of each entry, and what it does.
    fn entries(&self) -> Vec<(&'static str, Choice)> {
        let keys = ENTRIES.map(|(name, keys)| (name, Choice::Keys(keys)));
        let microphone = self.microphone.map(|is_on| match is_on {
            true => ("Microphone off", Choice::Microphone(false)),
            false => ("Microphone on", Choice::Microphone(true)),
        });
        keys.into_iter().chain(microphone).collect()
    }

    fn size(&self) -> (u32, u32) {
        let entries = self.entries();
        let longest = entries.iter().map(|(name, _)| name.len()).max();
        let width = longest.unwrap_or(0) as u32 * GLYPH.0 + 2 * PAD.0;
        (width * self.scale, entries.len() as u32 * ROW * self.scale)
    }

    /// Whether the picture is another one now.
    pub fn moved(&mut self, pointer: (f64, f64)) -> bool {
        let (width, height) = self.size();
        let (x, y) = (pointer.0 - f64::from(self.x), pointer.1 - f64::from(self.y));
        let is_inside =
            (0. ..f64::from(width)).contains(&x) && (0. ..f64::from(height)).contains(&y);
        let chosen = is_inside.then(|| y as usize / (ROW * self.scale) as usize);
        std::mem::replace(&mut self.chosen, chosen) != chosen
    }

    /// What the entry under the pointer does.
    pub fn choice(&self) -> Option<Choice> {
        self.chosen.map(|entry| self.entries()[entry].1)
    }

    pub fn picture(&self) -> Picture {
        let (width, height) = self.size();
        let entries = self.entries();
        let mut pixels = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height / self.scale {
            let entry = (y / ROW) as usize;
            let name = entries[entry].0.as_bytes();
            let ground = match self.chosen == Some(entry) {
                true => CHOSEN,
                false => GROUND,
            };
            let row: Vec<u8> = (0..width / self.scale)
                .flat_map(|x| {
                    let colour = match is_text(name, x, y % ROW) {
                        true => TEXT,
                        false => ground,
                    };
                    colour.repeat(self.scale as usize)
                })
                .collect();
            for _ in 0..self.scale {
                pixels.extend_from_slice(&row);
            }
        }
        Picture {
            x: self.x,
            y: self.y,
            width,
            height,
            pixels,
        }
    }
}

/// Whether the text of an entry covers this pixel of it.
fn is_text(name: &[u8], x: u32, y: u32) -> bool {
    let (Some(x), Some(y)) = (x.checked_sub(PAD.0), y.checked_sub(PAD.1)) else {
        return false;
    };
    let Some(ch) = name.get((x / GLYPH.0) as usize) else {
        return false;
    };
    y < GLYPH.1 && font::row(*ch, y as usize) & (0x80 >> (x % GLYPH.0)) != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_entry_presses_keys_that_exist_and_lets_go_of_all() {
        for (name, keys) in ENTRIES {
            let messages = strokes(keys);
            let mut down = Vec::new();
            for message in &messages {
                let Message::Key {
                    qcode,
                    down: is_down,
                } = message
                else {
                    panic!("{message:?}");
                };
                assert!(crate::input::KEYS.iter().any(|(_, key)| key == qcode));
                match is_down {
                    true => down.push(qcode),
                    false => assert_eq!(down.pop(), Some(qcode), "{name}"),
                }
            }
            assert!(down.is_empty(), "{name}");
            assert_eq!(messages.len(), 2 * keys.len());
        }
    }

    #[test]
    fn the_menu_stays_in_the_window_and_follows_the_pointer() {
        for (scale, factor) in [(1., 1), (1.4, 1), (2., 2), (0., 1)] {
            let mut menu = Menu::open((790., 595.), (800, 600), scale, None);
            let (width, height) = menu.size();
            assert_eq!(menu.scale, factor);
            assert_eq!((menu.x, menu.y), (800 - width, 600 - height));
            let last = ENTRIES.len() - 1;
            assert_eq!(menu.choice(), Some(Choice::Keys(ENTRIES[last].1)));
            assert!(!menu.moved((791., 594.)), "the same entry");
            assert!(menu.moved((790., f64::from(600 - height))));
            assert_eq!(menu.choice(), Some(Choice::Keys(ENTRIES[0].1)));
            assert!(menu.moved((10., 10.)));
            assert_eq!(menu.choice(), None);
        }
        // A window that is smaller than the menu.
        let menu = Menu::open((5., 5.), (20, 20), 1., None);
        assert_eq!((menu.x, menu.y), (0, 0));
    }

    #[test]
    fn the_microphone_is_the_last_entry_where_the_guest_has_one() {
        let window = (800, 600);
        let without = Menu::open((0., 0.), window, 1., None).size().1;
        for is_on in [false, true] {
            let mut menu = Menu::open((0., 0.), window, 1., Some(is_on));
            assert_eq!(menu.size().1, without + ROW);
            menu.moved((1., f64::from(without + 1)));
            assert_eq!(menu.choice(), Some(Choice::Microphone(!is_on)));
            assert_eq!(menu.picture().height, without + ROW);
        }
    }

    #[test]
    fn the_picture_shows_the_text_and_the_entry_under_the_pointer() {
        let mut menu = Menu::open((0., 0.), (800, 600), 2., None);
        let picture = menu.picture();
        let len = (picture.width * picture.height * 4) as usize;
        assert_eq!(picture.pixels.len(), len);
        let colours = |picture: &Picture, entry: u32| {
            let row = (picture.width * ROW * 2 * 4) as usize;
            let part = &picture.pixels[entry as usize * row..][..row];
            let count = |colour: [u8; 4]| part.chunks(4).filter(|pixel| *pixel == colour).count();
            (count(GROUND), count(CHOSEN), count(TEXT))
        };
        let (ground, chosen, text) = colours(&picture, 0);
        assert!(ground == 0 && chosen > text && text > 100);
        assert_eq!(colours(&picture, 1).1, 0);
        menu.moved((0., f64::from(ROW * 2)));
        let picture = menu.picture();
        assert_eq!(colours(&picture, 0), (chosen, 0, text));
        assert!(colours(&picture, 1).1 > 0);
    }
}
