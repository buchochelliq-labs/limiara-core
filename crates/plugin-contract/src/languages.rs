//! The languages the platform ships (ADR 0042 §1, §10), and how a request
//! names one.
//!
//! The list is the shell's own (`apps/web/src/locales/catalogues.json`); a
//! test keeps the two in line. `pt` is the complete Portuguese catalogue,
//! written in European Portuguese, and `pt-PT` its regional child.

/// Bytes of an `Accept-Language` header that are read; the rest is ignored.
pub const MAX_ACCEPT_LANGUAGE_BYTES: usize = 256;
/// Entries of an `Accept-Language` header that are read.
pub const MAX_ACCEPT_LANGUAGE_ENTRIES: usize = 10;

/// The shipped tags, each with where it falls back to, nearest first.
const SHIPPED: [(&str, &[&str]); 3] = [
    ("en", &["en"]),
    ("pt", &["pt"]),
    ("pt-PT", &["pt-PT", "pt"]),
];

/// A shipped language. It can only be one of the platform's own tags, so a
/// value a request sent never travels further than [`Language::matching`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Language(&'static str);

impl Language {
    pub const ENGLISH: Self = Self("en");

    /// Every shipped tag.
    pub fn shipped() -> impl Iterator<Item = Self> {
        SHIPPED.iter().map(|(tag, _)| Self(tag))
    }

    /// The shipped language written exactly as `tag`.
    pub fn exact(tag: &str) -> Option<Self> {
        Self::shipped().find(|language| language.0 == tag)
    }

    /// The shipped language that serves `tag` best: itself, or the nearest
    /// of its parents under CLDR's parent locales. Portuguese outside
    /// Brazil descends from `pt-PT`; every English is served by `en`.
    /// `None` for a malformed tag and for a language that is not shipped.
    pub fn matching(tag: &str) -> Option<Self> {
        let mut subtags = tag.split('-');
        let language = subtags.next()?;
        if !(2..=3).contains(&language.len())
            || !language.bytes().all(|byte| byte.is_ascii_alphabetic())
        {
            return None;
        }
        let mut region = None;
        let mut position = 0;
        let mut extended = false;
        for subtag in subtags {
            position += 1;
            if subtag.is_empty()
                || subtag.len() > 8
                || !subtag.bytes().all(|byte| byte.is_ascii_alphanumeric())
            {
                return None;
            }
            // Past a singleton (`-u-`, `-x-`) nothing names the language.
            extended = extended || subtag.len() == 1;
            if extended {
                continue;
            }
            let letters = subtag.bytes().all(|byte| byte.is_ascii_alphabetic());
            if position == 1 && subtag.len() == 4 && letters {
                if !subtag.eq_ignore_ascii_case("latn") {
                    return None;
                }
            } else if region.is_none()
                && (subtag.len() == 2 && letters
                    || subtag.len() == 3 && subtag.bytes().all(|byte| byte.is_ascii_digit()))
            {
                region = Some(subtag);
            }
        }
        if language.eq_ignore_ascii_case("en") {
            Self::exact("en")
        } else if language.eq_ignore_ascii_case("pt") {
            Self::exact(match region {
                None => "pt",
                Some(region) if region.eq_ignore_ascii_case("br") => "pt",
                Some(_) => "pt-PT",
            })
        } else {
            None
        }
    }

    /// The first language of an `Accept-Language` header that is shipped.
    /// Only the first [`MAX_ACCEPT_LANGUAGE_BYTES`] bytes and
    /// [`MAX_ACCEPT_LANGUAGE_ENTRIES`] entries are read; malformed entries
    /// and quality values are ignored.
    pub fn from_accept_language(header: &[u8]) -> Option<Self> {
        let cut = header.len() > MAX_ACCEPT_LANGUAGE_BYTES;
        let read = header.get(..MAX_ACCEPT_LANGUAGE_BYTES).unwrap_or(header);
        // An entry the bound cut in two is not read as a shorter tag.
        let read = match (cut, read.iter().rposition(|byte| *byte == b',')) {
            (true, Some(end)) => read.get(..end).unwrap_or_default(),
            (true, None) => return None,
            (false, _) => read,
        };
        read.split(|byte| *byte == b',')
            .take(MAX_ACCEPT_LANGUAGE_ENTRIES)
            .filter_map(|entry| std::str::from_utf8(entry).ok())
            .filter_map(|entry| Self::matching(entry.split(';').next()?.trim()))
            .next()
    }

    pub fn as_str(self) -> &'static str {
        self.0
    }

    /// The languages whose texts serve this one, nearest first, itself
    /// included. After them comes a label's own source language.
    pub fn chain(self) -> &'static [&'static str] {
        SHIPPED
            .iter()
            .find(|(tag, _)| *tag == self.0)
            .map_or(&[], |(_, chain)| chain)
    }
}

impl std::fmt::Display for Language {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shipped_languages_are_the_shells() {
        let shell: serde_json::Value = serde_json::from_str(include_str!(
            "../../../apps/web/src/locales/catalogues.json"
        ))
        .expect("the shell's list");
        let catalogues = shell["catalogues"].as_object().expect("catalogues");
        assert_eq!(
            Language::shipped()
                .map(Language::as_str)
                .collect::<Vec<_>>(),
            catalogues.keys().map(String::as_str).collect::<Vec<_>>()
        );
        for language in Language::shipped() {
            // The shell's chain, without the source language at its end.
            let mut chain = vec![language.as_str()];
            while let Some(parent) = catalogues[chain[chain.len() - 1]]["parent"]
                .as_str()
                .filter(|parent| Some(*parent) != shell["source"].as_str())
            {
                chain.push(parent);
            }
            assert_eq!(language.chain(), chain);
        }
    }

    #[test]
    fn a_tag_is_served_by_its_nearest_shipped_parent() {
        for (tag, expected) in [
            ("pt-PT", Some("pt-PT")),
            ("PT-pt", Some("pt-PT")),
            ("pt-Latn-PT", Some("pt-PT")),
            ("pt-PT-u-nu-latn", Some("pt-PT")),
            ("pt-AO", Some("pt-PT")),
            ("pt-MZ", Some("pt-PT")),
            ("pt", Some("pt")),
            ("pt-BR", Some("pt")),
            ("pt-x-pt", Some("pt")),
            ("en-GB", Some("en")),
            ("en-001", Some("en")),
            ("fr", None),
            ("ptx", None),
            ("pt-Cyrl", None),
            ("pt_PT", None),
            ("pt-", None),
            ("", None),
            ("*", None),
            ("pt-<script>", None),
        ] {
            assert_eq!(
                Language::matching(tag).map(Language::as_str),
                expected,
                "{tag}"
            );
        }
    }

    #[test]
    fn the_header_is_read_in_order_and_within_bounds() {
        let read = |header: &str| Language::from_accept_language(header.as_bytes());
        assert_eq!(read("fr, pt-BR;q=0.1, en"), Language::exact("pt"));
        assert_eq!(read("en;q=0.1,pt;q=0.9"), Language::exact("en"));
        assert_eq!(read(" ;;, pt PT , pt-PT"), Language::exact("pt-PT"));
        assert_eq!(read(""), None);
        assert_eq!(
            Language::from_accept_language(b"\xff\xfe,pt"),
            Language::exact("pt")
        );
        // The eleventh entry is not read.
        assert_eq!(
            read(&format!("{}pt", "fr,".repeat(9))),
            Language::exact("pt")
        );
        assert_eq!(read(&format!("{}pt", "fr,".repeat(10))), None);
        // Nor anything after 256 bytes, nor half an entry.
        assert_eq!(read(&format!("{},pt", "f".repeat(256))), None);
        assert_eq!(read(&format!("{},pt-PT", "f".repeat(253))), None);
        assert_eq!(read(&"a".repeat(100_000)), None);
    }
}
