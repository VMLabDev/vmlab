//! Where the values of a vertex are among the host's locations (G1181, card
//! #3195).
//!
//! The AGX interpolates each word of the UVS its own way: the fragment
//! program's coefficient bindings name a kind for each. The host has one
//! kind for a whole location of four components. By default the word at UVS
//! index `u` is at [`uvs_place`]`(u)`, so two words of one location can be of
//! two kinds, and the host would interpolate them alike. A draw with such a
//! location has [`Places`]: every word that its fragment program binds has a
//! place among words of its own kind, close together, so that no more than
//! two locations are added to what the words need.

use super::frag::{CfBinding, SLOT_POINT_COORD, SLOT_POS, SLOT_PRIMITIVE_ID};
use super::{UVS_LIMIT, uvs_place};

/// The 16-bit varyings of a draw (G464, card #3027). A word of the UVS holds
/// two, the first in its low half. Each kind of interpolation starts on a new
/// word (G1241, card #3207), so an odd count of a kind leaves the high half of
/// its last word empty.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct Halves {
    /// The UVS index of the first word that holds them.
    pub first: u32,
    /// The count of each kind, in the order of the words: smooth, flat and
    /// linear.
    pub counts: [u32; 3],
}

impl Halves {
    /// The count of every kind.
    pub fn count(&self) -> u32 {
        self.counts.iter().sum()
    }

    /// The varyings that the word at UVS index `at` holds: the number of the
    /// first among all, without the empty halves, and how many they are.
    pub fn of_word(&self, at: u32) -> Option<(u32, u32)> {
        let mut word = at.checked_sub(self.first)?;
        let mut before = 0;
        for count in self.counts {
            let words = count.div_ceil(2);
            if word < words {
                return Some((before + 2 * word, (count - 2 * word).min(2)));
            }
            word -= words;
            before += count;
        }
        None
    }
}

/// A place that holds no word.
const NONE: u8 = u8::MAX;

/// The words of a draw whose kinds share a location, at places of their own:
/// element `4 * location + component` is the UVS index of the word there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "Vec<u8>", into = "Vec<u8>")]
pub struct Places([u8; UVS_LIMIT as usize]);

impl From<Places> for Vec<u8> {
    fn from(places: Places) -> Self {
        places.0.to_vec()
    }
}

impl TryFrom<Vec<u8>> for Places {
    type Error = String;

    fn try_from(places: Vec<u8>) -> Result<Self, String> {
        let places = places.try_into();
        places
            .map(Places)
            .map_err(|p: Vec<u8>| format!("{} places of words, not {UVS_LIMIT}", p.len()))
    }
}

impl Places {
    /// The places of a draw whose fragment program has the bindings
    /// `varyings`, by UVS index, and whose vertex program has `words` words
    /// in its UVS, the 16-bit varyings after them included
    /// ([`super::Bindings::uvs_halves`]). `layer` is the index of the layer
    /// and viewport word, which a geometry shader reads as a varying. `None`
    /// where each location is of one kind already. An error where the kinds
    /// apart need more locations than the host has, or where a word is bound
    /// with two kinds.
    pub fn of(
        varyings: &[CfBinding],
        words: u32,
        layer: Option<u32>,
    ) -> Result<Option<Places>, String> {
        // With perspective, without it, and flat.
        let mut kinds: [Vec<u8>; 3] = Default::default();
        let mut kind_at = [None; UVS_LIMIT as usize];
        for b in varyings
            .iter()
            .filter(|b| ![SLOT_POS, SLOT_POINT_COORD, SLOT_PRIMITIVE_ID].contains(&b.slot))
        {
            let kind = match (b.smooth, b.perspective) {
                (true, true) => 0,
                (true, false) => 1,
                (false, _) => 2,
            };
            for i in 0..b.count {
                let index = b.slot.saturating_add(b.offset).saturating_add(i);
                // The vertex program refuses a word past the limit.
                if index >= words.min(UVS_LIMIT) {
                    break;
                }
                let at = &mut kind_at[index as usize];
                match *at {
                    None => {
                        *at = Some(kind);
                        kinds[kind].push(index as u8);
                    }
                    // Both programs have one place for a word, and a place is
                    // of one kind.
                    Some(other) if other != kind => {
                        return Err(format!(
                            "UVS index {index} bound with two kinds of interpolation (G1320)"
                        ));
                    }
                    Some(_) => {}
                }
            }
        }
        let mixed = kind_at.as_chunks::<4>().0.iter().any(|location| {
            let mut of = location.iter().flatten();
            of.next().is_some_and(|first| of.any(|k| k != first))
        });
        if !mixed {
            return Ok(None);
        }
        if let Some(layer) = layer.filter(|l| *l < UVS_LIMIT && kind_at[*l as usize].is_none()) {
            // No fragment program reads it, so it can be beside any kind.
            kinds[2].push(layer as u8);
        }
        let needed: usize = kinds.iter().map(|k| k.len().div_ceil(4)).sum();
        let most = UVS_LIMIT as usize / 4;
        if needed > most {
            return Err(format!(
                "varyings of three kinds of interpolation in {needed} locations, past the {most} of the host (G1240)"
            ));
        }
        let mut places = [NONE; UVS_LIMIT as usize];
        let mut location = 0;
        for kind in &mut kinds {
            kind.sort_unstable();
            places[4 * location..][..kind.len()].copy_from_slice(kind);
            location += kind.len().div_ceil(4);
        }
        Ok(Some(Places(places)))
    }

    /// The location and component of the word at UVS index `index`; `None`
    /// for a word that the fragment program does not bind.
    pub fn place(&self, index: u32) -> Option<(u32, u32)> {
        let at = self
            .0
            .iter()
            .position(|w| *w != NONE && u32::from(*w) == index)?;
        Some(uvs_place(at as u32))
    }

    /// The first location after every word.
    pub fn end(&self) -> u32 {
        let last = self.0.iter().rposition(|w| *w != NONE);
        last.map_or(0, |at| at as u32 / 4 + 1)
    }
}

#[cfg(test)]
#[path = "places_tests.rs"]
mod tests;
