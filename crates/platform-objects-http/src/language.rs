//! The language of a request and of its answer (ADR 0042 §1, §9).
//!
//! A request asks for labels with `Accept-Language`, as the browser and the
//! shell send it. It is read strictly and within bounds, and only a shipped
//! language is taken: anything else is as if there were none, and labels
//! come in their source language. Whatever is asked, the answer holds the
//! same definitions and records.

use axum::http::header::{ACCEPT_LANGUAGE, CACHE_CONTROL, CONTENT_LANGUAGE, VARY};
use axum::http::{HeaderMap, HeaderValue};
use plugin_contract::languages::Language;

/// The shipped language the request asks for, if any. Of several
/// `Accept-Language` headers only the first is read.
#[must_use]
pub fn request_language(headers: &HeaderMap) -> Option<Language> {
    headers
        .get(ACCEPT_LANGUAGE)
        .and_then(|value| Language::from_accept_language(value.as_bytes()))
}

/// Marks an answer with the language its labels are in, and keeps any cache
/// between from giving it for another: `Vary`, and `private` unless the
/// route already says how it may be kept.
pub fn mark_language(headers: &mut HeaderMap, language: Option<Language>) {
    let language = language.unwrap_or(Language::ENGLISH);
    headers.insert(
        CONTENT_LANGUAGE,
        HeaderValue::from_static(language.as_str()),
    );
    headers.append(VARY, HeaderValue::from_static("accept-language"));
    if !headers.contains_key(CACHE_CONTROL) {
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("private"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(value: &[u8]) -> Option<&'static str> {
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT_LANGUAGE, HeaderValue::from_bytes(value).unwrap());
        request_language(&headers).map(Language::as_str)
    }

    #[test]
    fn only_a_shipped_language_is_taken_and_the_rest_reads_as_none() {
        assert_eq!(asked(b"pt-PT"), Some("pt-PT"));
        assert_eq!(asked(b"pt-BR,en;q=0.5"), Some("pt"));
        assert_eq!(asked(b"fr"), None);
        assert_eq!(asked(b"../../etc"), None);
        assert_eq!(asked(b"pt\xff"), None);
        assert_eq!(asked(&[b'a'; 5000]), None);
        assert_eq!(request_language(&HeaderMap::new()), None);
    }

    #[test]
    fn an_answer_says_its_language_and_keeps_its_own_cache_rule() {
        let mut headers = HeaderMap::new();
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
        headers.insert(VARY, HeaderValue::from_static("origin"));
        mark_language(&mut headers, Language::exact("pt-PT"));
        assert_eq!(headers[CONTENT_LANGUAGE], "pt-PT");
        assert_eq!(headers[CACHE_CONTROL], "no-store");
        let vary: Vec<_> = headers.get_all(VARY).iter().collect();
        assert_eq!(vary, ["origin", "accept-language"]);

        let mut headers = HeaderMap::new();
        mark_language(&mut headers, None);
        assert_eq!(headers[CONTENT_LANGUAGE], "en");
        assert_eq!(headers[CACHE_CONTROL], "private");
    }
}
