//! Which area each address is in: its parish, or the old one that is now a
//! part of it.

use crate::facts;
use crate::limits::Parish;
use crate::names::{is_broken, is_in, plain};
use crate::{Report, Row, Texts};
use place_pack::fold;
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub(crate) struct Area {
    /// Its place in the limits.
    pub parish: usize,
    pub name: String,
    pub known_as: Vec<String>,
}

pub(crate) struct Areas {
    /// By parish, and in one by name.
    pub list: Vec<Area>,
    /// The area of each row.
    pub of_row: Vec<usize>,
}

/// The fewest addresses that make a locality more than a slip, and the least
/// share of its parish, one in so many.
const FEWEST: usize = 20;
const ONE_IN: usize = 50;

impl Areas {
    pub(crate) fn of(
        parishes: &[Parish],
        rows: &[Row],
        texts: &Texts,
        report: &mut Report,
    ) -> Self {
        let localities = localities(texts, rows);
        let locality = |row: &Row| localities.get(&row.locality).map_or("", String::as_str);
        // How many addresses of each parish are in each locality.
        let mut counts: BTreeMap<usize, BTreeMap<&str, usize>> = BTreeMap::new();
        for row in rows {
            let own = counts.entry(row.parish as usize).or_default();
            *own.entry(locality(row)).or_default() += 1;
        }
        let words = Words::of(parishes);
        let mut list: Vec<Area> = Vec::new();
        // The area of a locality in a parish; under "", of all others there.
        let mut places: HashMap<(usize, &str), usize> = HashMap::new();
        for (n, own) in &counts {
            let Some(parish) = parishes.get(*n) else {
                continue;
            };
            let all: usize = own.values().sum();
            let name = whole_name(parish);
            let merged = parish.name.starts_with(facts::MERGED);
            let large = |min: usize| own.iter().filter(move |(l, n)| !l.is_empty() && **n >= min);
            let parts: Vec<(&str, usize)> = large(FEWEST.max(all.div_ceil(ONE_IN)))
                .map(|(locality, n)| (*locality, *n))
                .collect();
            let all_words = telling(&parish.short_name);
            let split = merged
                && parts.len() >= 2
                && parts.iter().all(|(locality, _)| {
                    let own = telling(locality);
                    !own.is_empty() && own.is_subset(&all_words)
                });
            let known = |own: &str| -> Vec<String> {
                let municipality = plain(&parish.municipality);
                let mut known: Vec<String> = large(FEWEST)
                    .filter(|(locality, _)| **locality != municipality)
                    .map(|(locality, _)| words.written(locality))
                    .collect();
                if merged && !split {
                    known.extend(old_names(&name));
                }
                known.sort();
                known.dedup();
                known.retain(|name| fold(name) != fold(own) && !fold(name).is_empty());
                known
            };
            if split {
                report.merged_split += 1;
                let largest = parts.iter().max_by_key(|(name, n)| (*n, *name));
                for (locality, _) in &parts {
                    if largest.is_some_and(|(name, _)| name == locality) {
                        places.insert((*n, ""), list.len());
                    }
                    places.insert((*n, locality), list.len());
                    list.push(Area {
                        parish: *n,
                        name: words.written(locality),
                        known_as: Vec::new(),
                    });
                }
            } else {
                report.merged_whole += usize::from(merged);
                places.insert((*n, ""), list.len());
                list.push(Area {
                    parish: *n,
                    known_as: known(&name),
                    name,
                });
            }
        }

        // An address of a split parish that names another locality goes where
        // the most of its postcode are.
        let direct = |row: &Row| places.get(&(row.parish as usize, locality(row))).copied();
        let mut votes: HashMap<(u32, u32), BTreeMap<usize, usize>> = HashMap::new();
        for row in rows {
            if let Some(area) = direct(row) {
                let own = votes.entry((row.parish, row.postcode)).or_default();
                *own.entry(area).or_default() += 1;
            }
        }
        let of_row = rows
            .iter()
            .map(|row| {
                let most = || {
                    let votes = votes.get(&(row.parish, row.postcode))?.iter();
                    let most = votes.max_by_key(|(area, n)| (**n, std::cmp::Reverse(**area)));
                    most.map(|(area, _)| *area)
                };
                direct(row)
                    .or_else(most)
                    .or_else(|| places.get(&(row.parish as usize, "")).copied())
                    .unwrap_or_default()
            })
            .collect();
        Self { list, of_row }
    }
}

/// Each locality without accents, in capitals, and without the short form of
/// its municipality ("ARCOZELO VNG"), which is one only if several have it.
fn localities(texts: &Texts, rows: &[Row]) -> HashMap<u32, String> {
    let numbers: BTreeSet<u32> = rows.iter().map(|row| row.locality).collect();
    let names: Vec<(u32, String)> = numbers
        .into_iter()
        .map(|n| {
            let name = Some(texts.text(n)).filter(|name| !is_broken(name));
            let words = name.unwrap_or_default();
            let words: Vec<String> = words.split_whitespace().map(plain).collect();
            (n, words.join(" "))
        })
        .collect();
    fn split(name: &str) -> Option<(&str, &str)> {
        let (name, code) = name.rsplit_once(' ')?;
        let letters = code.len() == 3 && code.bytes().all(|b| b.is_ascii_uppercase());
        (letters && !is_in(facts::NOT_CODES, code)).then_some((name, code))
    }
    let mut codes: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (name, code) in names.iter().filter_map(|(_, name)| split(name)) {
        codes.entry(code).or_default().insert(name);
    }
    names
        .iter()
        .map(|(n, name)| {
            let without = split(name)
                .filter(|(_, code)| codes.get(code).is_some_and(|names| names.len() >= 3));
            (
                *n,
                without.map_or(name.as_str(), |(name, _)| name).to_owned(),
            )
        })
        .collect()
}

/// The words of a name that tell it from another.
fn telling(name: &str) -> BTreeSet<String> {
    let small = |word: &&str| {
        !matches!(
            *word,
            "de" | "da" | "do" | "dos" | "das" | "e" | "sao" | "santa" | "santo"
        )
    };
    fold(name)
        .split_whitespace()
        .filter(small)
        .map(str::to_owned)
        .collect()
}

/// A parish's name as people say it: the official names of some put their
/// municipality before it, "Lagos (Santa Maria)".
fn whole_name(parish: &Parish) -> String {
    parish
        .short_name
        .split_once(" (")
        .filter(|(before, _)| *before == parish.municipality)
        .and_then(|(_, own)| own.strip_suffix(')'))
        .unwrap_or(&parish.short_name)
        .to_owned()
}

/// The old parishes in the name of a merged one: "Alva, Olmo e Pinho".
fn old_names(name: &str) -> Vec<String> {
    let mut names = Vec::new();
    let (mut depth, mut from) = (0usize, 0);
    for (at, c) in name.char_indices() {
        let end = match c {
            '(' => {
                depth += 1;
                None
            }
            ')' => {
                depth = depth.saturating_sub(1);
                None
            }
            ',' if depth == 0 => Some(1),
            ' ' if depth == 0 && name[at..].starts_with(" e ") => Some(3),
            _ => None,
        };
        if let Some(wide) = end {
            names.push(&name[from..at]);
            from = at + wide;
        }
    }
    if names.is_empty() {
        return Vec::new();
    }
    names.push(&name[from..]);
    names
        .into_iter()
        .map(|name| name.trim().to_owned())
        .collect()
}

/// How the official names write each word.
struct Words(BTreeMap<String, String>);

impl Words {
    fn of(parishes: &[Parish]) -> Self {
        let mut words = BTreeMap::new();
        for name in parishes.iter().flat_map(|p| [&p.name, &p.municipality]) {
            for word in name.split(|c: char| c.is_whitespace() || "(),".contains(c)) {
                words.entry(plain(word)).or_insert_with(|| word.to_owned());
            }
        }
        Self(words)
    }

    /// A locality, which is in capitals, as an official name would have it.
    fn written(&self, locality: &str) -> String {
        let mut written = Vec::new();
        for word in locality.split_whitespace() {
            written.push(if !written.is_empty() && is_in(facts::SMALL, word) {
                word.to_lowercase()
            } else if let Some(word) = self.0.get(word) {
                word.clone()
            } else {
                let mut letters = word.chars();
                let first: String = letters.next().into_iter().collect();
                first + &letters.as_str().to_lowercase()
            });
        }
        written.join(" ")
    }
}
