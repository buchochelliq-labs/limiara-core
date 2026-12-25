//! Arrival prompts a plugin declares (ADR 0041 §13).
//!
//! `[[arrival_prompts]]` in `plugin.toml` says which records a device may
//! ask about when its member arrives at their address, and what it asks:
//!
//! ```toml
//! [[arrival_prompts]]
//! name = "start_work"
//! object = "task"
//! action = "start"
//! starts = "scheduled_start"
//! ends = "scheduled_end"
//! address = ["address", "site.address"]
//!
//! [arrival_prompts.question]
//! en = "Are you starting your next task?"
//! [arrival_prompts.question_here]
//! en = "Are you starting a task here?"
//! [arrival_prompts.accept]
//! en = "Start task"
//! [arrival_prompts.decline]
//! en = "Not now"
//! ```
//!
//! A prompt is inert data. It grants nothing and runs nothing: the device
//! reads the records as its member through the object engine, and accepting
//! runs `action`, one of the object's own update quick actions, through the
//! ordinary quick-action route, with its permissions, validation and audit.
//! Arriving alone changes no record.
//!
//! - `object` is one of the plugin's own objects, `action` one of its quick
//!   actions that sets values only: it asks for no field, no second press
//!   and prepares no message, because the prompt is the only question.
//! - `starts` is one of the object's date-and-time fields, and `ends`
//!   another, optional: a record is asked about from an hour before
//!   `starts` until `ends`.
//! - `address` lists up to three address fields, tried in order: one of
//!   the object's own (`address`), or one of the record a lookup of the
//!   object points at (`site.address`), where that record is one of the
//!   plugin's own objects. The first that is not empty is where the
//!   device asks, as it is the address a card or a map shows. When it has no
//!   coordinates, or the member may not read it, nothing is asked: the next
//!   one may be another place.
//! - The four texts are given by language, `en` always. `question` is what
//!   a locked phone shows, so it names no record; `question_here` is asked
//!   when several records are due at one place.
//!
//! The contract checks what the manifest alone can say. Whether the member
//! may read the records and run the action is the engine's to decide, for
//! each member, every time the device asks.

use crate::messages::{valid_message_locale, MAX_MESSAGE_LOCALES, MESSAGE_FALLBACK_LOCALE};
use crate::objects::{valid_object_name, ObjectDecl, ObjectFieldType};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Arrival prompts per plugin.
pub const MAX_PLUGIN_ARRIVAL_PROMPTS: usize = 4;
/// Address fields one prompt tries.
pub const MAX_ARRIVAL_ADDRESSES: usize = 3;
/// Characters in a prompt's question.
pub const MAX_ARRIVAL_QUESTION: usize = 120;
/// Characters in the label of a prompt's answer.
pub const MAX_ARRIVAL_ANSWER: usize = 40;

/// An arrival prompt a plugin declares.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ArrivalPromptDecl {
    /// Unique per plugin: `[a-z][a-z0-9_]*`. Never shown.
    pub name: String,
    /// Short name of one of the plugin's own objects.
    pub object: String,
    /// One of that object's update quick actions, by name.
    pub action: String,
    /// Short name of the date-and-time field a record starts at.
    pub starts: String,
    /// Short name of the date-and-time field it ends at, if it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends: Option<String>,
    /// Address fields tried in order: `<field>` or `<lookup>.<field>`.
    pub address: Vec<String>,
    /// What a locked phone asks, by language. It names no record.
    pub question: BTreeMap<String, String>,
    /// What is asked when several records are due at one place.
    pub question_here: BTreeMap<String, String>,
    /// The label of the answer that runs `action`.
    pub accept: BTreeMap<String, String>,
    /// The label of the answer that changes nothing.
    pub decline: BTreeMap<String, String>,
}

/// One of a declaration's texts in `language`, or in its base language,
/// or in English: `pt-PT`, then `pt`, then `en`. Shared by every
/// declaration whose texts are written per language in the manifest.
pub fn text_in<'a>(texts: &'a BTreeMap<String, String>, language: &str) -> &'a str {
    entry_in(texts, language)
        .map(|(_, text)| text)
        .unwrap_or_default()
}

/// [`text_in`], with the language the text found is in.
pub(crate) fn entry_in<'a>(
    texts: &'a BTreeMap<String, String>,
    language: &str,
) -> Option<(&'a str, &'a str)> {
    let base = language.split('-').next().unwrap_or(language);
    texts
        .get_key_value(language)
        .or_else(|| texts.get_key_value(base))
        .or_else(|| {
            // A regional text serves its base language (`pt` reads
            // `pt-PT`) before English does.
            texts
                .iter()
                .find(|(tag, _)| tag.split('-').next() == Some(base))
        })
        .or_else(|| texts.get_key_value(MESSAGE_FALLBACK_LOCALE))
        .map(|(tag, text)| (tag.as_str(), text.as_str()))
}

impl ArrivalPromptDecl {
    /// `text` in `language`: see [`text_in`].
    pub fn text<'a>(texts: &'a BTreeMap<String, String>, language: &str) -> &'a str {
        text_in(texts, language)
    }
}

/// Why a declared arrival prompt is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArrivalDeclIssue {
    pub prompt: String,
    pub reason: &'static str,
}

/// Whether `c` may appear in a prompt's text: nothing a lock screen would
/// draw as anything but the character itself.
pub(crate) fn plain_char(c: char) -> bool {
    !(c.is_control()
        || matches!(
            c,
            '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{2069}'
                | '\u{FEFF}'
                | '\u{E000}'..='\u{F8FF}'
        ))
}

pub(crate) fn check_texts(
    texts: &BTreeMap<String, String>,
    longest: usize,
    reasons: (&'static str, &'static str, &'static str),
) -> Result<(), &'static str> {
    let (languages, tag, text_reason) = reasons;
    if texts.len() > MAX_MESSAGE_LOCALES || !texts.contains_key(MESSAGE_FALLBACK_LOCALE) {
        return Err(languages);
    }
    for (locale, text) in texts {
        if !valid_message_locale(locale) {
            return Err(tag);
        }
        let trimmed = text.trim();
        if trimmed.is_empty()
            || trimmed.len() != text.len()
            || text.chars().count() > longest
            || !text.chars().all(plain_char)
        {
            return Err(text_reason);
        }
    }
    Ok(())
}

/// The object `short` names among `objects`.
fn object<'a>(objects: &'a [ObjectDecl], short: &str) -> Option<&'a ObjectDecl> {
    objects.iter().find(|object| object.name == short)
}

fn field_type(object: &ObjectDecl, short: &str) -> Option<ObjectFieldType> {
    object
        .fields
        .iter()
        .find(|field| field.name == short)
        .map(|field| field.field_type)
}

/// Whether `path` names an address field of `on`, or of the plugin's own
/// object one of its lookups points at.
fn address_path(plugin_id: &str, objects: &[ObjectDecl], on: &ObjectDecl, path: &str) -> bool {
    match path.split_once('.') {
        None => field_type(on, path) == Some(ObjectFieldType::Address),
        Some((lookup, field)) => {
            let Some(target) = on
                .fields
                .iter()
                .find(|declared| {
                    declared.name == lookup && declared.field_type == ObjectFieldType::Lookup
                })
                .and_then(|declared| declared.reference_object.as_deref())
                .and_then(|reference| reference.strip_prefix(plugin_id))
                .and_then(|rest| rest.strip_prefix(':'))
                .and_then(|short| object(objects, short))
            else {
                return false;
            };
            field_type(target, field) == Some(ObjectFieldType::Address)
        }
    }
}

/// Checks a plugin's arrival prompts against its own objects.
pub fn validate_arrival_prompts(
    prompts: &[ArrivalPromptDecl],
    plugin_id: &str,
    objects: &[ObjectDecl],
) -> Result<(), ArrivalDeclIssue> {
    if prompts.len() > MAX_PLUGIN_ARRIVAL_PROMPTS {
        return Err(ArrivalDeclIssue {
            prompt: String::new(),
            reason: "a plugin may declare at most 4 arrival prompts",
        });
    }
    let mut names = std::collections::BTreeSet::new();
    for prompt in prompts {
        let issue = |reason| ArrivalDeclIssue {
            prompt: prompt.name.clone(),
            reason,
        };
        if !valid_object_name(&prompt.name) {
            return Err(issue(
                "an arrival prompt's name must be a lowercase letter followed by lowercase letters, digits or single underscores, up to 63",
            ));
        }
        if !names.insert(prompt.name.as_str()) {
            return Err(issue("duplicate arrival prompt name"));
        }
        let Some(on) = object(objects, &prompt.object) else {
            return Err(issue(
                "an arrival prompt names one of the plugin's own objects",
            ));
        };
        let Some(action) = on
            .quick_actions
            .iter()
            .find(|action| action.name == prompt.action)
        else {
            return Err(issue(
                "an arrival prompt's action is one of its object's quick actions",
            ));
        };
        if !action.fields.is_empty() || action.confirm || action.message.is_some() {
            return Err(issue(
                "an arrival prompt's action sets values only: it asks for no field, no second press and prepares no message",
            ));
        }
        if field_type(on, &prompt.starts) != Some(ObjectFieldType::DateTime) {
            return Err(issue(
                "an arrival prompt starts at one of its object's date-and-time fields",
            ));
        }
        if let Some(ends) = &prompt.ends {
            if ends == &prompt.starts || field_type(on, ends) != Some(ObjectFieldType::DateTime) {
                return Err(issue(
                    "an arrival prompt ends at another of its object's date-and-time fields",
                ));
            }
        }
        if prompt.address.is_empty() || prompt.address.len() > MAX_ARRIVAL_ADDRESSES {
            return Err(issue("an arrival prompt names 1 to 3 address fields"));
        }
        let mut paths = std::collections::BTreeSet::new();
        for path in &prompt.address {
            if !paths.insert(path.as_str()) || !address_path(plugin_id, objects, on, path) {
                return Err(issue(
                    "an arrival prompt's address is an address field of its object, or <lookup>.<field> on one of the plugin's own objects, each once",
                ));
            }
        }
        for (texts, longest, text_reason) in [
            (
                &prompt.question,
                MAX_ARRIVAL_QUESTION,
                "an arrival prompt's question is 1 to 120 plain characters",
            ),
            (
                &prompt.question_here,
                MAX_ARRIVAL_QUESTION,
                "an arrival prompt's question is 1 to 120 plain characters",
            ),
            (
                &prompt.accept,
                MAX_ARRIVAL_ANSWER,
                "an arrival prompt's answer is 1 to 40 plain characters",
            ),
            (
                &prompt.decline,
                MAX_ARRIVAL_ANSWER,
                "an arrival prompt's answer is 1 to 40 plain characters",
            ),
        ] {
            check_texts(
                texts,
                longest,
                (
                    "an arrival prompt's texts are given in en, and in at most 20 languages",
                    "an arrival prompt's language is a tag such as en or pt-PT",
                    text_reason,
                ),
            )
            .map_err(issue)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(tag, text)| ((*tag).to_owned(), (*text).to_owned()))
            .collect()
    }

    #[test]
    fn a_text_falls_back_from_the_region_to_the_language_to_english() {
        let both = texts(&[("en", "Start"), ("pt-PT", "Começar")]);
        assert_eq!(ArrivalPromptDecl::text(&both, "pt-PT"), "Começar");
        // The web's Portuguese catalogue is `pt`; the plugin's is `pt-PT`.
        assert_eq!(ArrivalPromptDecl::text(&both, "pt"), "Começar");
        assert_eq!(ArrivalPromptDecl::text(&both, "pt-BR"), "Começar");
        assert_eq!(ArrivalPromptDecl::text(&both, "de"), "Start");
        assert_eq!(ArrivalPromptDecl::text(&both, ""), "Start");
        let base = texts(&[("en", "Start"), ("pt", "Iniciar"), ("pt-PT", "Começar")]);
        assert_eq!(ArrivalPromptDecl::text(&base, "pt-BR"), "Iniciar");
    }

    #[test]
    fn a_text_is_plain_and_short() {
        let reasons = ("languages", "tag", "text");
        assert!(check_texts(&texts(&[("en", "Start job")]), 40, reasons).is_ok());
        for (bad, why) in [
            (texts(&[("pt-PT", "Começar")]), "languages"),
            (texts(&[("en", "Start"), ("PT", "x")]), "tag"),
            (texts(&[("en", "")]), "text"),
            (texts(&[("en", " Start")]), "text"),
            (texts(&[("en", "Start\njob")]), "text"),
            (texts(&[("en", "Start\u{202E}boj")]), "text"),
            (texts(&[("en", "Start\u{200B}")]), "text"),
            (texts(&[("en", &"x".repeat(41))]), "text"),
        ] {
            assert_eq!(check_texts(&bad, 40, reasons), Err(why), "{bad:?}");
        }
    }
}
