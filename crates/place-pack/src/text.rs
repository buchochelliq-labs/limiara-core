//! Comparing names as people type them.

use std::borrow::Cow;
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

/// `text` as it is compared: lower case, without accents or apostrophes, and
/// with one space for everything else that is no letter or digit. "King's
/// Cross" and "kings cross" are the same.
pub fn fold(text: &str) -> String {
    let plain: Cow<str> = if text.is_ascii() {
        text.into()
    } else {
        text.nfkd().filter(|c| !is_combining_mark(*c)).collect()
    };
    let mut folded = String::with_capacity(plain.len());
    let mut gap = false;
    for c in plain.chars() {
        if matches!(c, '\'' | '\u{2019}' | '\u{2018}' | '\u{2bc}' | '`') {
            continue;
        }
        if !c.is_alphanumeric() {
            gap = true;
            continue;
        }
        if gap && !folded.is_empty() {
            folded.push(' ');
        }
        gap = false;
        folded.extend(c.to_lowercase());
    }
    folded
}

/// Whether a name may hold `c`: no control characters, and none that are
/// invisible or turn the direction of the text around them.
pub fn is_shown(c: char) -> bool {
    !c.is_control()
        && !matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{180e}' | '\u{115f}' | '\u{1160}'
            | '\u{3164}' | '\u{ffa0}' | '\u{e0000}'..='\u{e007f}')
}

/// How well a folded name fits what was typed; the smallest is the best.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fit {
    /// It is the text, or starts with it as whole words.
    Starts,
    /// It has every word of the text, as whole words.
    Words,
    /// It starts with the text, in the middle of a word.
    Begins,
    /// Every word of the text begins one of its words.
    Parts,
}

/// What was typed, folded once for many names.
pub struct Wanted {
    text: String,
}

impl Wanted {
    pub fn new(text: &str) -> Self {
        Self { text: fold(text) }
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// How `name`, which is folded, fits; `None` when it does not.
    pub fn fit(&self, name: &str) -> Option<Fit> {
        if let Some(rest) = name.strip_prefix(self.text.as_str()) {
            return Some(if rest.is_empty() || rest.starts_with(' ') {
                Fit::Starts
            } else {
                Fit::Begins
            });
        }
        if self.words(name) {
            return Some(Fit::Words);
        }
        self.text
            .split(' ')
            .all(|word| name.split(' ').any(|own| own.starts_with(word)))
            .then_some(Fit::Parts)
    }

    /// Whether `name`, which is folded, has every word, whole.
    pub fn words(&self, name: &str) -> bool {
        self.text
            .split(' ')
            .all(|word| name.split(' ').any(|own| own == word))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_compared_without_accents_case_or_marks() {
        for (text, folded) in [
            ("King's Cross", "kings cross"),
            ("King\u{2019}s  Cross ", "kings cross"),
            ("St. Helens", "st helens"),
            ("Top-o-th' Hill", "top o th hill"),
            ("Àird Asaig", "aird asaig"),
            ("Praça da Figueira", "praca da figueira"),
            ("--", ""),
            ("", ""),
        ] {
            assert_eq!(fold(text), folded);
        }
    }

    #[test]
    fn a_name_fits_by_its_words() {
        let fit = |text: &str, name: &str| Wanted::new(text).fit(&fold(name));
        assert_eq!(fit("stoke", "Stoke-on-Trent"), Some(Fit::Starts));
        assert_eq!(fit("hull", "Kingston upon Hull"), Some(Fit::Words));
        assert_eq!(fit("ash", "Ashford"), Some(Fit::Begins));
        assert_eq!(fit("moor heat", "Heaton Moor Road"), Some(Fit::Parts));
        assert_eq!(fit("eaton", "Heaton Moor Road"), None);
    }
}
