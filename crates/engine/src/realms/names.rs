//! Names for cities, provinces, and realms: one plain style that is easy to say.
//!
//! A name follows from the seed, the kind of thing, and the place, so the same map always gets the
//! same names. No two things on a map share one, and names that the user chose come first.

use std::collections::HashSet;

use crate::noise::{SplitMix64, splitmix64};

/// Sounds that start a name. Common ones appear more than once.
const STARTS: [&str; 34] = [
    "", "", "b", "b", "br", "c", "c", "d", "d", "dr", "f", "g", "gr", "h", "h", "k", "k", "l", "l",
    "m", "m", "n", "p", "pr", "r", "r", "s", "s", "st", "t", "th", "tr", "v", "w",
];
const VOWELS: [&str; 9] = ["a", "a", "a", "e", "e", "i", "o", "o", "u"];
/// Sounds between two vowels.
const MIDDLES: [&str; 32] = [
    "b", "d", "g", "k", "l", "l", "l", "ld", "ll", "lm", "lv", "m", "n", "n", "nd", "nn", "nt",
    "r", "r", "r", "rd", "rn", "rr", "rv", "s", "sk", "st", "t", "th", "v", "v", "z",
];
const CITY_ENDINGS: [&str; 20] = [
    "a", "an", "ar", "ath", "ay", "e", "el", "en", "eth", "im", "in", "ir", "is", "o", "ock", "on",
    "or", "os", "um", "und",
];
const TOWN_ENDINGS: [&str; 16] = [
    "by", "en", "er", "ford", "ham", "holm", "ing", "ley", "mere", "port", "stead", "ton", "vale",
    "wick", "worth", "wood",
];
const VILLAGE_ENDINGS: [&str; 14] = [
    "brook", "cote", "croft", "dale", "dell", "fen", "field", "glen", "heath", "hill", "hurst",
    "moor", "shaw", "well",
];
const PROVINCE_ENDINGS: [&str; 12] = [
    "aine", "ane", "ara", "avel", "eland", "enna", "esk", "essa", "ory", "ova", "ulla", "una",
];
const REALM_ENDINGS: [&str; 10] = [
    "adia", "aland", "antia", "avia", "enia", "eria", "ia", "onia", "oria", "ovia",
];
/// Parts of rude words, which no name may contain.
const UNWANTED: [&str; 20] = [
    "anus", "arse", "coc", "cum", "cun", "dic", "dik", "fag", "fuk", "gook", "homo", "kik", "kum",
    "nazi", "nig", "pis", "rap", "slut", "tit", "turd",
];
/// Share of names with one more syllable.
const LONG_NAMES: f64 = 0.25;
/// Tries before names get longer, which leaves room for any number of them.
const TRIES_PER_SYLLABLE: u64 = 40;

/// What a name is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Named {
    City,
    Town,
    Village,
    Province,
    Realm,
}

impl Named {
    const fn salt(self) -> u64 {
        match self {
            Self::City => 0x6369_7479,
            Self::Town => 0x746f_776e,
            Self::Village => 0x7669_6c6c,
            Self::Province => 0x7072_6f76,
            Self::Realm => 0x7265_616c,
        }
    }

    const fn endings(self) -> &'static [&'static str] {
        match self {
            Self::City => &CITY_ENDINGS,
            Self::Town => &TOWN_ENDINGS,
            Self::Village => &VILLAGE_ENDINGS,
            Self::Province => &PROVINCE_ENDINGS,
            Self::Realm => &REALM_ENDINGS,
        }
    }
}

/// Gives out names, each of them once.
pub(super) struct Namer {
    seed: u64,
    /// Names in use, in lower case.
    taken: HashSet<String>,
}

impl Namer {
    /// `chosen` are the names of the user, which nothing else may get.
    pub(super) fn new<'a>(seed: u64, chosen: impl Iterator<Item = &'a str>) -> Self {
        Self {
            seed,
            taken: chosen.map(str::to_lowercase).collect(),
        }
    }

    /// A new name for something at a place (`deg`).
    pub(super) fn name(&mut self, kind: Named, (lat_deg, lon_deg): (f64, f64)) -> String {
        let place = splitmix64(lat_deg.to_bits()) ^ lon_deg.to_bits();
        let mut rng = SplitMix64::new(splitmix64(self.seed ^ kind.salt()) ^ splitmix64(place));
        let mut tries = 0;
        loop {
            let name = compose(&mut rng, kind, tries / TRIES_PER_SYLLABLE);
            tries += 1;
            if UNWANTED.iter().all(|part| !name.contains(part)) && self.taken.insert(name.clone()) {
                return capitalize(&name);
            }
        }
    }
}

fn compose(rng: &mut SplitMix64, kind: Named, more_syllables: u64) -> String {
    let mut name = String::from(pick(rng, &STARTS));
    let long = u64::from(kind == Named::City && rng.next_f64() < LONG_NAMES);
    let mut last = "";
    for _ in 0..=long + more_syllables {
        name.push_str(pick(rng, &VOWELS));
        let mut middle = pick(rng, &MIDDLES);
        while middle == last {
            middle = pick(rng, &MIDDLES);
        }
        name.push_str(middle);
        last = middle;
    }
    name.push_str(pick(rng, kind.endings()));
    name
}

const fn pick(rng: &mut SplitMix64, from: &[&'static str]) -> &'static str {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the remainder is below the length of a short list"
    )]
    let index = (rng.next_u64() % from.len() as u64) as usize;
    from[index]
}

fn capitalize(name: &str) -> String {
    let mut letters = name.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(seed: u64, count: u32) -> Vec<String> {
        let mut namer = Namer::new(seed, ["Alder"].into_iter());
        (0..count)
            .map(|i| {
                let kind = [Named::City, Named::Province, Named::Realm][i as usize % 3];
                namer.name(
                    kind,
                    (f64::from(i % 170) - 85.0, f64::from(i % 359) - 179.0),
                )
            })
            .collect()
    }

    #[test]
    fn names_are_unique_and_repeatable() {
        let first = names(7, 6_000);
        let unique: HashSet<String> = first.iter().map(|n| n.to_lowercase()).collect();
        assert_eq!(unique.len(), first.len());
        assert_eq!(first, names(7, 6_000));
        assert_ne!(first, names(8, 6_000));
    }

    #[test]
    fn names_are_short_words_of_letters() {
        for name in names(3, 3_000) {
            assert!((3..=16).contains(&name.len()), "{name}");
            assert!(name.starts_with(|c: char| c.is_ascii_uppercase()), "{name}");
            assert!(name.chars().skip(1).all(|c| c.is_ascii_lowercase()));
        }
    }

    #[test]
    fn a_chosen_name_is_not_given_again() {
        let place = (12.0, 34.0);
        let free = Namer::new(1, std::iter::empty()).name(Named::City, place);
        let shouted = free.to_uppercase();
        let mut namer = Namer::new(1, [shouted.as_str()].into_iter());
        assert_ne!(namer.name(Named::City, place), free);
    }
}
