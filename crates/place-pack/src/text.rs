//! Comparing names as people type them.

use std::borrow::Cow;
use std::collections::HashMap;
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

/// The words of a pack's names that are read as another, or as none.
#[derive(Debug, Default)]
pub struct Words(pub HashMap<String, String>);

impl Words {
    /// `text`, which is folded, with each word as it is read. The last one is
    /// never passed over: "rua e" may be a street called E, or go on.
    pub fn read<'a>(&self, text: &'a str) -> Cow<'a, str> {
        if self.0.is_empty() || !text.split(' ').any(|word| self.0.contains_key(word)) {
            return text.into();
        }
        let mut read = String::with_capacity(text.len());
        let mut words = text.split(' ').peekable();
        while let Some(word) = words.next() {
            let word = match self.0.get(word).map(String::as_str) {
                Some("") if words.peek().is_some() => continue,
                Some("") | None => word,
                Some(other) => other,
            };
            if !read.is_empty() {
                read.push(' ');
            }
            read.push_str(word);
        }
        read.into()
    }
}

/// What was typed, folded once for many names.
pub struct Wanted<'w> {
    words: &'w Words,
    text: String,
    /// The text with its words as they are read, when that is another.
    read: String,
}

impl<'w> Wanted<'w> {
    pub fn new(text: &str, words: &'w Words) -> Self {
        let text = fold(text);
        let read = words.read(&text).into_owned();
        Self { words, text, read }
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// How `name`, which is folded, fits, as it is written or as its words
    /// are read; `None` when it does not.
    pub fn fit(&self, name: &str) -> Option<Fit> {
        let written = fit(&self.text, name);
        if self.words.0.is_empty() || written == Some(Fit::Starts) {
            return written;
        }
        let read = fit(&self.read, &self.words.read(name));
        written.into_iter().chain(read).min()
    }

    /// Whether `name`, which is folded, has every word, whole.
    pub fn words(&self, name: &str) -> bool {
        words(&self.text, name)
            || !self.words.0.is_empty() && words(&self.read, &self.words.read(name))
    }
}

fn fit(text: &str, name: &str) -> Option<Fit> {
    if let Some(rest) = name.strip_prefix(text) {
        return Some(if rest.is_empty() || rest.starts_with(' ') {
            Fit::Starts
        } else {
            Fit::Begins
        });
    }
    if words(text, name) {
        return Some(Fit::Words);
    }
    text.split(' ')
        .all(|word| name.split(' ').any(|own| own.starts_with(word)))
        .then_some(Fit::Parts)
}

fn words(text: &str, name: &str) -> bool {
    text.split(' ')
        .all(|word| name.split(' ').any(|own| own == word))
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
        let words = Words::default();
        let fit = |text: &str, name: &str| Wanted::new(text, &words).fit(&fold(name));
        assert_eq!(fit("stoke", "Stoke-on-Trent"), Some(Fit::Starts));
        assert_eq!(fit("hull", "Kingston upon Hull"), Some(Fit::Words));
        assert_eq!(fit("ash", "Ashford"), Some(Fit::Begins));
        assert_eq!(fit("moor heat", "Heaton Moor Road"), Some(Fit::Parts));
        assert_eq!(fit("eaton", "Heaton Moor Road"), None);
    }

    #[test]
    fn words_may_be_read_as_another_or_passed_over() {
        let read = [("de", ""), ("e", ""), ("dr", "doutor"), ("1o", "1")];
        let words = Words(read.map(|(a, b)| (a.to_owned(), b.to_owned())).into());
        let fit = |text: &str, name: &str| Wanted::new(text, &words).fit(&fold(name));
        assert_eq!(fit("rua dr elm", "Rua de Doutor Elm"), Some(Fit::Starts));
        assert_eq!(fit("rua de dout", "Rua Dr. Elm"), Some(Fit::Begins));
        assert_eq!(fit("1 de maio", "Rua 1º de Maio"), Some(Fit::Words));
        assert_eq!(fit("rua de elm", "Rua Elm"), Some(Fit::Starts));
        // The last word may only have begun, and may be a name.
        assert_eq!(fit("rua de", "Rua Dembos"), Some(Fit::Begins));
        assert_eq!(fit("rua e", "Rua E"), Some(Fit::Starts));
        assert_eq!(fit("rua e", "Rua Olmo"), None);
        assert_eq!(fit("de", "Rua Olmo"), None);
    }
}
