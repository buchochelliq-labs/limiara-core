//! Street names: from the capitals and short forms of the address base to
//! how people read them.
//!
//! A name is never completed. The source leaves out most small words ("R
//! FLORES" for Rua das Flores), and which one is missing cannot be told, so
//! the name stays without. Only a short form with one meaning is written
//! out, and an accent put back only where the source's other records or the
//! official names of places have it.

use crate::facts;
use place_pack::fold;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::LazyLock;

/// Every kind of way and place by its short form, and by its full one
/// without accents.
static KINDS: LazyLock<HashMap<String, &'static str>> = LazyLock::new(|| {
    let full = facts::TYPES.iter().map(|(_, full)| *full);
    let full = full
        .chain(facts::FULL_TYPES)
        .map(|full| (plain(full), full));
    // A short form wins over a full one of the same letters.
    let short = facts::TYPES
        .iter()
        .map(|(short, full)| ((*short).to_owned(), *full));
    full.chain(short).collect()
});

/// The short form of a kind of way, by its full one without accents.
static SHORT_KINDS: LazyLock<HashMap<String, &'static str>> = LazyLock::new(|| {
    let kinds = facts::TYPES.iter();
    kinds.map(|(short, full)| (plain(full), *short)).collect()
});

/// The short form of a word in a name, by its full one without accents.
static SHORT_WORDS: LazyLock<HashMap<String, &'static str>> = LazyLock::new(|| {
    let words = facts::SHORT_WORDS
        .iter()
        .filter(|(short, _)| !short.ends_with('.'));
    let words = words.map(|(short, full)| (plain(full), *short));
    let more = [
        ("SANTO", "S"),
        ("SANTA", "S"),
        ("STO", "S"),
        ("STA", "S"),
        ("SAO", "S"),
        ("DOUTOR", "DR"),
        ("DOUTORA", "DRA"),
        ("ENGENHEIRO", "ENG"),
        ("PROFESSOR", "PROF"),
        ("ARQUITETO", "ARQ"),
        ("ARQUITECTO", "ARQ"),
        ("DOM", "D"),
        ("PADRE", "PE"),
        ("VISCONDE", "VISC"),
        // "1º".
        ("1O", "1"),
    ];
    words
        .chain(more.map(|(full, short)| (full.to_owned(), short)))
        .collect()
});

/// Whether `list`, words with a space between, has `word`.
pub fn is_in(list: &str, word: &str) -> bool {
    list.split(' ').any(|own| own == word)
}

/// `word` without accents, in capitals. Marks other than accents stay.
pub fn plain(word: &str) -> String {
    let mut plain = String::with_capacity(word.len());
    for c in word.chars() {
        match c {
            c if c.is_alphabetic() => plain.push_str(&fold(c.encode_utf8(&mut [0; 4]))),
            c => plain.push(c),
        }
    }
    plain.to_uppercase()
}

/// The kind of way or place that a first word says.
fn kind(word: &str) -> Option<&'static str> {
    let known = KINDS.get(word).or_else(|| KINDS.get(&plain(word)));
    known.copied()
}

/// `name` in capitals, cleaned of marks and of what names a house on the
/// street: "R FLORES VIVENDA SOL" is "R FLORES".
pub fn street_part(name: &str) -> String {
    let name = name.to_uppercase().replace(['"', ',', '~', '`'], " ");
    let mut words: Vec<&str> = name.split_whitespace().collect();
    let house = (2..words.len()).find(|n| {
        is_in(facts::HOUSE_WORDS, &plain(words[*n])) && !is_in(facts::PARTICLES, words[*n - 1])
    });
    words.truncate(house.unwrap_or(words.len()));
    while words.len() > 1 && matches!(words.last(), Some(&("S/N" | "SN" | "N" | "Nº"))) {
        words.pop();
    }
    words.join(" ")
}

/// The same for every way of writing one street: without accents and small
/// words, and with short forms.
pub fn key(name: &str) -> String {
    let name = plain(&name.replace('.', " "));
    let words: Vec<&str> = name.split_whitespace().collect();
    let Some((first, mut rest)) = words.split_first() else {
        return String::new();
    };
    let first = SHORT_KINDS.get(*first).copied().unwrap_or(first);
    // "RAMP RAMPA NOVA" says it twice.
    if let [again, _, ..] = rest {
        if SHORT_KINDS.get(*again) == Some(&first) {
            rest = &rest[1..];
        }
    }
    let mut key = first.to_owned();
    for word in rest.iter().filter(|word| !is_in(facts::PARTICLES, word)) {
        let short = SHORT_WORDS.get(*word).copied().unwrap_or(word);
        key.push(' ');
        key.push_str(short);
    }
    key
}

/// Whether the source has lost a letter of `name`: a few of its records
/// have a byte of another alphabet in them. Which it was is not guessed.
pub fn is_broken(name: &str) -> bool {
    name.contains(|c: char| c.is_control() || c == char::REPLACEMENT_CHARACTER)
}

/// Whether a name says whose home it is, or that there is no name. Such a
/// record is an address without a street.
pub fn is_hidden(name: &str) -> bool {
    let name = plain(name);
    let words: Vec<&str> = name.split_whitespace().collect();
    let family = words
        .windows(2)
        .any(|pair| pair[0] == "FAMILIA" && !matches!(pair[1], "SAGRADA" | "REAL"));
    let ends = |end: &[&str]| words.ends_with(end);
    family
        || words.iter().any(|word| {
            word.contains("HERDEIRO") || word.contains("DESIGNAC") || word.contains("DESCONHECID")
        })
        || words
            .windows(2)
            .any(|pair| matches!(pair[0], "SEM" | "SEN") && pair[1] == "NOME")
        || ends(&["S/N"])
        || ends(&["SN"])
        || ends(&["S", "N"])
        || ends(&["S", "NOME"])
}

/// Whether a farm of hardly an address has a person's name: somebody's home.
/// A title or a first name anywhere in it says so, but not a saint's. When
/// it is not sure, it is taken for one.
pub fn is_a_home(name: &str, first_names: &BTreeSet<String>) -> bool {
    let name = plain(&name.replace('.', " "));
    let mut words = name
        .split_whitespace()
        .map(|word| SHORT_WORDS.get(word).copied().unwrap_or(word));
    let farm = words
        .next()
        .and_then(kind)
        .is_some_and(|kind| facts::FARMS.contains(&kind));
    let words: Vec<&str> = words
        .filter(|word| !is_in(facts::PARTICLES, word))
        .collect();
    farm && words.iter().enumerate().any(|(n, word)| {
        let before = n.checked_sub(1).and_then(|n| words.get(n));
        let holy = before.is_some_and(|word| is_in(facts::HOLY, word));
        let next = words.get(n + 1).copied().unwrap_or_default();
        let person = match *word {
            // "Vale d'Água".
            "D" => !is_in(facts::ELIDED, next),
            word => is_in(facts::PEOPLE, word) || first_names.contains(word),
        };
        person && !holy
    })
}

/// Whether a floor or a unit is one in the usual short forms: "3", "2º ESQ",
/// "R/C", "LOJA A".
pub fn is_a_part(text: &str) -> bool {
    let text = plain(text).replace("R/C", "RC").replace("C/V", "CV");
    let words = text.split(|c: char| !c.is_alphanumeric());
    let mut letters = 0;
    words.filter(|word| !word.is_empty()).all(|word| {
        let digits = word.trim_start_matches(|c: char| c.is_ascii_digit());
        let rest = digits.trim_matches(['º', 'ª']);
        letters += usize::from(rest.len() == 1);
        rest.is_empty() || rest.len() == 1 && letters <= 1 || is_in(facts::DOORS, rest)
    })
}

/// Whether a source's street field is surely a way with nobody's home in it:
/// not a farm, and with no house's name after it.
pub fn is_way(name: &str) -> bool {
    let kind = name.split_whitespace().next().and_then(kind);
    kind.is_some_and(|kind| !facts::FARMS.contains(&kind))
        && !is_hidden(name)
        && street_part(name) == name
}

/// The first names that `names`, one for each street, put after a title
/// more often than after a small word, as only a place's is.
pub fn first_names<'a>(names: impl Iterator<Item = &'a str>) -> BTreeSet<String> {
    let mut seen: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for name in names {
        let words: Vec<&str> = name.split(' ').collect();
        let [_, before, word, ..] = words[..] else {
            continue;
        };
        if words.len() > 3 && is_in(facts::BEFORE_NAMES, before) && !is_in(facts::PARTICLES, word) {
            seen.entry(plain(word)).or_default().0 += 1;
        } else if matches!(before, "DA" | "DO" | "DAS" | "DOS") {
            seen.entry(plain(word)).or_default().1 += 1;
        }
    }
    let known = facts::FIRST_NAMES.split(' ').map(str::to_owned);
    seen.into_iter()
        .filter(|(name, (person, place))| name.len() > 2 && *person >= 3 && person * 2 > *place)
        .map(|(name, _)| name)
        .chain(known)
        .collect()
}

/// Which words have an accent, by their letters without.
pub struct Accents(BTreeMap<String, String>);

impl Accents {
    /// From the words of the source's street names, each with the number of
    /// streets that have it, and those of official names, all in capitals.
    pub fn of(words: &BTreeMap<String, usize>, official: &BTreeSet<String>) -> Self {
        let mut written: BTreeMap<String, Vec<(usize, &str)>> = BTreeMap::new();
        for (word, times) in words {
            written.entry(plain(word)).or_default().push((*times, word));
        }
        let mut places: BTreeMap<String, Vec<&str>> = BTreeMap::new();
        for word in official {
            places.entry(plain(word)).or_default().push(word);
        }
        let mut accents = BTreeMap::new();
        for (letters, written) in written {
            if letters.chars().count() < 2 || is_in(facts::EITHER, &letters) {
                continue;
            }
            if let Some([word]) = places.get(&letters).map(Vec::as_slice) {
                if **word != letters {
                    accents.insert(letters, (*word).to_owned());
                }
                continue;
            }
            let all: usize = written.iter().map(|(times, _)| times).sum();
            let accented = || written.iter().filter(|(_, word)| *word != letters);
            let with: usize = accented().map(|(times, _)| times).sum();
            let Some((times, word)) = accented().max() else {
                continue;
            };
            // Enough of the records have one, and nearly all of those the
            // same one, more than once.
            if with * 100 >= all * 8 && times * 100 >= with * 85 && *times > 1 {
                accents.insert(letters, (*word).to_owned());
            }
        }
        Self(accents)
    }

    fn restored<'a>(&'a self, word: &'a str) -> &'a str {
        self.0.get(&plain(word)).map_or(word, String::as_str)
    }
}

fn capital(word: &str) -> String {
    let mut chars = word.chars();
    let first = chars.next().map(|c| c.to_uppercase().to_string());
    first.unwrap_or_default() + &chars.as_str().to_lowercase()
}

/// "TRAS-OS-MONTES" as "Tras-Os-Montes", "D'AGUA" as "d'Agua".
fn cased(word: &str) -> String {
    match word.split_once('\'') {
        Some(("D", rest)) => format!("d'{}", capital(rest)),
        Some(_) => capital(word),
        None => word.split('-').map(capital).collect::<Vec<_>>().join("-"),
    }
}

/// I to XXXIX.
fn is_roman(word: &str) -> bool {
    let rest = word.trim_start_matches('X');
    let tens = word.len() - rest.len();
    let ones = ["", "I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX"];
    !word.is_empty() && tens <= 3 && ones.contains(&rest)
}

/// How people read `name`, which is one of [`street_part`]; `None` when it
/// does not start with a kind of way or place, as a house's name does not.
pub fn shown(name: &str, accents: &Accents) -> Option<String> {
    let words: Vec<&str> = name.split_whitespace().collect();
    let (first, mut rest) = words.split_first()?;
    let kind = kind(first)?;
    if let [again, _, ..] = rest {
        if plain(kind) == plain(again) {
            rest = &rest[1..];
        }
    }
    let mut shown = vec![kind.to_owned()];
    let mut at = 0;
    while let Some(word) = rest.get(at) {
        let next = rest.get(at + 1).copied().unwrap_or_default();
        let after = plain(next);
        at += 1;
        shown.push(match *word {
            "D" if next.is_empty() => "D".into(),
            "D" if is_in(facts::ELIDED, &after) => {
                at += 1;
                format!("d'{}", cased(accents.restored(next)))
            }
            "D" | "D." if !is_in(facts::PARTICLES, next) => "D.".into(),
            // Somebody's middle letter, unless it joins two words.
            "A" | "O" if at > 1 => {
                let joins = matches!(
                    rest.get(at - 2),
                    Some(&("JUNTO" | "ATE" | "ATÉ" | "E" | "DE"))
                );
                match joins && !next.is_empty() {
                    true => word.to_lowercase(),
                    false => (*word).to_owned(),
                }
            }
            word if is_in(facts::SMALL, word) => word.to_lowercase(),
            "S" | "S." if is_in(facts::SAO, &after) => "São".into(),
            "S" | "S." if is_in(facts::SANTA, &after) => "Santa".into(),
            "S" | "S." if is_in(facts::SANTO, &after) => "Santo".into(),
            "S" | "S." => "S.".into(),
            word => other_word(word, next, accents),
        });
    }
    Some(shown.join(" "))
}

fn other_word(word: &str, next: &str, accents: &Accents) -> String {
    if let Some((_, full)) = facts::SHORT_WORDS.iter().find(|(short, _)| *short == word) {
        return (*full).to_owned();
    }
    if facts::TITLES.contains(&word) && !next.is_empty() {
        return format!("{}.", capital(word));
    }
    let one = word.chars().count() == 1;
    let number = word.starts_with(|c: char| c.is_ascii_digit()) || is_roman(word);
    let vowels = plain(word).contains(['A', 'E', 'I', 'O', 'U', 'Y']);
    if one || number || !vowels || facts::UNCLEAR.contains(&word) {
        return word.to_owned();
    }
    cased(accents.restored(word))
}
