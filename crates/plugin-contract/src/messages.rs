//! Message templates (ADR 0041 §9): the plain text a quick action prepares
//! for the member to send themselves, from their own phone, once the action
//! has run. The platform sends nothing.
//!
//! A template is text with *merge fields* in double braces:
//!
//! - `{{member.name}}` and `{{member.first_name}}`: who runs the action;
//! - `{{workspace.name}}`;
//! - `{{record.<field>}}`: a field of the action's record, and
//!   `{{record.<reference>.<field>}}`: a field of the record one of its
//!   references leads to, through at most two of them. A reference is a
//!   lookup, or a related-to field, followed to the objects its allowlist
//!   names. `name` is the record name.
//!
//! A field is named by its API name, or by its short name when it has the
//! namespace of the object it is on, as a plugin's own fields do.
//!
//! A merge field may end in `|first_word`, which keeps the value's first
//! word: `{{record.job.client_name|first_word}}`. Of whoever the message is
//! to, it says how they are called ([`RecipientNameDecl`]).
//!
//! A part in double square brackets is *optional*: it is left out when a
//! merge field in it has nothing to show, so a text reads well without it:
//! `Hi[[ {{record.job.client_name|first_word}}]].` gives `Hi Maria.` or
//! `Hi.`. An optional part holds at least one merge field and no other
//! optional part.
//!
//! This module reads the syntax only. Which fields a template may name is
//! the engine's to check against the installed objects, and what a merge
//! field shows is always read as the member who runs the action.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The longest template, in characters, before merging.
pub const MAX_MESSAGE_TEMPLATE_CHARS: usize = 500;
/// The longest message, in characters, after merging.
pub const MAX_MESSAGE_CHARS: usize = 300;
/// Merge fields one template may hold.
pub const MAX_MESSAGE_MERGE_FIELDS: usize = 12;
/// Phone fields a message may try, in order.
pub const MAX_MESSAGE_TO: usize = 4;
/// Languages a plugin may give a template's starting text in.
pub const MAX_MESSAGE_LOCALES: usize = 20;
/// The language every declared template has, used when the member's is
/// not among them.
pub const MESSAGE_FALLBACK_LOCALE: &str = "en";

/// The message a quick action prepares once it has run (`[objects.
/// quick_actions.message]`): who it is to, and its starting text.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ActionMessageDecl {
    /// Phone fields tried in order, the preferred first (a mobile before a
    /// landline): `<field>` on the action's record, or a path through at
    /// most two references, as merge fields have.
    pub to: Vec<String>,
    /// Whose each number of `to` is, in the same order, or none at all. A
    /// merge field of the record that names any of these names says the one
    /// that goes with the number the message is sent to, whatever it asks
    /// for: a message never greets one person at another's number.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<RecipientNameDecl>,
    /// The starting text by language (`en`, `pt-PT`), which each workspace
    /// may replace with its own. `en` is always given.
    pub template: BTreeMap<String, String>,
}

/// Who has one of a message's numbers, as paths from the action's record.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RecipientNameDecl {
    /// Their whole name: a merge field's path after `record.`.
    pub name: String,
    /// The field that holds a person's first name, which `|first_word`
    /// shows. A record of an object without that field is not a person's,
    /// an organisation's for example, and is called by its whole name.
    /// Without `first`, or when it is empty or hidden, the platform cannot
    /// tell how they are called: an optional part that asks for the first
    /// word is left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first: Option<String>,
}

/// One piece of a template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplatePart {
    Text(String),
    /// A merge field: its dotted path and whether only the first word of
    /// its value is kept.
    Field {
        path: String,
        first_word: bool,
    },
    /// An optional part (`[[ … ]]`): text and merge fields left out
    /// together when one of the merge fields has nothing to show.
    Optional(Vec<TemplatePart>),
}

/// Why a template cannot be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemplateSyntax {
    /// Empty, or longer than [`MAX_MESSAGE_TEMPLATE_CHARS`].
    Length,
    /// A control character: a template is one paragraph of plain text.
    Control,
    /// `{{` without `}}`, or `}}` without `{{`.
    Unbalanced,
    /// A merge field that is not a dotted path, with at most `|first_word`
    /// after it.
    Field,
    /// More than [`MAX_MESSAGE_MERGE_FIELDS`] merge fields.
    TooManyFields,
    /// `[[` without `]]`, one inside another, or one with no merge field.
    Optional,
}

impl TemplateSyntax {
    /// What a person reads.
    pub fn detail(self) -> &'static str {
        match self {
            Self::Length => "a message template has 1 to 500 characters",
            Self::Control => "a message template is one paragraph of plain text",
            Self::Unbalanced => "every {{ in a message template is closed by }}",
            Self::Field => {
                "a merge field is a dotted path such as {{member.first_name}}, optionally ending in |first_word"
            }
            Self::TooManyFields => "a message template has at most 12 merge fields",
            Self::Optional => {
                "an optional part is [[ ]] around text with at least one merge field, and holds no other [[ ]]"
            }
        }
    }
}

fn path_char(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '.' | ':')
}

/// Reads a template into its text, merge fields and optional parts.
pub fn parse_message_template(text: &str) -> Result<Vec<TemplatePart>, TemplateSyntax> {
    if text.trim().is_empty() || text.chars().count() > MAX_MESSAGE_TEMPLATE_CHARS {
        return Err(TemplateSyntax::Length);
    }
    if text.chars().any(char::is_control) {
        return Err(TemplateSyntax::Control);
    }
    let mut parts = Vec::new();
    let mut fields = 0;
    let mut rest = text;
    while let Some(open) = rest.find("[[") {
        let before = &rest[..open];
        if before.contains("]]") {
            return Err(TemplateSyntax::Optional);
        }
        parts.extend(run(before, &mut fields)?);
        let inside = &rest[open + 2..];
        let close = inside.find("]]").ok_or(TemplateSyntax::Optional)?;
        let part = &inside[..close];
        if part.contains("[[") {
            return Err(TemplateSyntax::Optional);
        }
        let held = run(part, &mut fields)?;
        if !held
            .iter()
            .any(|part| matches!(part, TemplatePart::Field { .. }))
        {
            return Err(TemplateSyntax::Optional);
        }
        parts.push(TemplatePart::Optional(held));
        rest = &inside[close + 2..];
    }
    if rest.contains("]]") {
        return Err(TemplateSyntax::Optional);
    }
    parts.extend(run(rest, &mut fields)?);
    Ok(parts)
}

/// Text and merge fields, outside or inside an optional part.
fn run(text: &str, fields: &mut usize) -> Result<Vec<TemplatePart>, TemplateSyntax> {
    let mut parts = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find("{{") {
        let before = &rest[..open];
        if before.contains("}}") {
            return Err(TemplateSyntax::Unbalanced);
        }
        if !before.is_empty() {
            parts.push(TemplatePart::Text(before.to_owned()));
        }
        let inside = &rest[open + 2..];
        let close = inside.find("}}").ok_or(TemplateSyntax::Unbalanced)?;
        let field = &inside[..close];
        if field.contains("{{") {
            return Err(TemplateSyntax::Unbalanced);
        }
        let (path, filter) = match field.split_once('|') {
            Some((path, filter)) => (path.trim(), Some(filter.trim())),
            None => (field.trim(), None),
        };
        let well_formed = !path.is_empty()
            && path.len() <= 400
            && path.chars().all(path_char)
            && path.split('.').all(|segment| !segment.is_empty())
            && matches!(filter, None | Some("first_word"));
        if !well_formed {
            return Err(TemplateSyntax::Field);
        }
        *fields += 1;
        if *fields > MAX_MESSAGE_MERGE_FIELDS {
            return Err(TemplateSyntax::TooManyFields);
        }
        parts.push(TemplatePart::Field {
            path: path.to_owned(),
            first_word: filter.is_some(),
        });
        rest = &inside[close + 2..];
    }
    if rest.contains("}}") {
        return Err(TemplateSyntax::Unbalanced);
    }
    if !rest.is_empty() {
        parts.push(TemplatePart::Text(rest.to_owned()));
    }
    Ok(parts)
}

/// Every merge field of a template, inside optional parts too.
pub fn template_fields(parts: &[TemplatePart]) -> Vec<&str> {
    let mut found = Vec::new();
    for part in parts {
        match part {
            TemplatePart::Text(_) => {}
            TemplatePart::Field { path, .. } => found.push(path.as_str()),
            TemplatePart::Optional(held) => found.extend(template_fields(held)),
        }
    }
    found
}

/// Writes parts back as a template, as [`parse_message_template`] reads it.
pub fn write_message_template(parts: &[TemplatePart]) -> String {
    let mut text = String::new();
    for part in parts {
        match part {
            TemplatePart::Text(literal) => text.push_str(literal),
            TemplatePart::Field { path, first_word } => {
                text.push_str("{{");
                text.push_str(path);
                if *first_word {
                    text.push_str("|first_word");
                }
                text.push_str("}}");
            }
            TemplatePart::Optional(held) => {
                text.push_str("[[");
                text.push_str(&write_message_template(held));
                text.push_str("]]");
            }
        }
    }
    text
}

/// Whether `locale` is a language tag a template may be given in: a
/// language, optionally with a region (`en`, `pt-PT`).
pub fn valid_message_locale(locale: &str) -> bool {
    let (language, region) = match locale.split_once('-') {
        Some((language, region)) => (language, Some(region)),
        None => (locale, None),
    };
    (2..=3).contains(&language.len())
        && language.bytes().all(|byte| byte.is_ascii_lowercase())
        && region.is_none_or(|region| {
            region.len() == 2 && region.bytes().all(|byte| byte.is_ascii_uppercase())
        })
}

/// Whether `path` is dotted segments, each a short field name or an API
/// name: a field of the record, or of one its references lead to.
pub fn valid_message_field_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 400
        && path.chars().all(path_char)
        && path.split('.').all(|segment| !segment.is_empty())
}

/// Checks a declared message's shape: its phone fields, its languages and
/// each template's syntax. The engine checks the fields they name.
pub fn validate_action_message(message: &ActionMessageDecl) -> Result<(), &'static str> {
    if message.to.is_empty() || message.to.len() > MAX_MESSAGE_TO {
        return Err("a message names 1 to 4 phone fields to send to");
    }
    if !message.to.iter().all(|path| valid_message_field_path(path)) {
        return Err("a message is sent to a phone field: <field> or <reference>.<field>");
    }
    if !message.names.is_empty() && message.names.len() != message.to.len() {
        return Err("a message names whose each of its numbers is, in their order, or none");
    }
    if !message
        .names
        .iter()
        .flat_map(|named| std::iter::once(&named.name).chain(&named.first))
        .all(|path| valid_message_field_path(path))
    {
        return Err("a recipient's name is a text field: <field> or <reference>.<field>");
    }
    if message.template.len() > MAX_MESSAGE_LOCALES
        || !message.template.contains_key(MESSAGE_FALLBACK_LOCALE)
    {
        return Err("a message template is given in en, and in at most 20 languages");
    }
    for (locale, text) in &message.template {
        if !valid_message_locale(locale) {
            return Err("a message template's language is a tag such as en or pt-PT");
        }
        parse_message_template(text).map_err(TemplateSyntax::detail)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(path: &str, first_word: bool) -> TemplatePart {
        TemplatePart::Field {
            path: path.to_owned(),
            first_word,
        }
    }

    #[test]
    fn a_template_is_text_and_merge_fields() {
        let parts = parse_message_template(
            "Hi {{ record.job.client_name | first_word }}, {{member.first_name}} is on the way.",
        )
        .expect("parses");
        assert_eq!(
            parts,
            [
                TemplatePart::Text("Hi ".into()),
                field("record.job.client_name", true),
                TemplatePart::Text(", ".into()),
                field("member.first_name", false),
                TemplatePart::Text(" is on the way.".into()),
            ]
        );
        assert_eq!(
            write_message_template(&parts),
            "Hi {{record.job.client_name|first_word}}, {{member.first_name}} is on the way."
        );
        // Single braces are text.
        assert_eq!(
            parse_message_template("{a} {").expect("text"),
            [TemplatePart::Text("{a} {".into())]
        );
    }

    #[test]
    fn a_malformed_template_is_refused() {
        for (text, problem) in [
            ("", TemplateSyntax::Length),
            ("   ", TemplateSyntax::Length),
            ("a\nb", TemplateSyntax::Control),
            ("Hi {{member.name", TemplateSyntax::Unbalanced),
            ("Hi member.name}}", TemplateSyntax::Unbalanced),
            ("{{ {{member.name}} }}", TemplateSyntax::Unbalanced),
            ("{{}}", TemplateSyntax::Field),
            ("{{member..name}}", TemplateSyntax::Field),
            ("{{Member.Name}}", TemplateSyntax::Field),
            ("{{member.name|upper}}", TemplateSyntax::Field),
            (
                "{{member.name|first_word|first_word}}",
                TemplateSyntax::Field,
            ),
            ("{{<script>}}", TemplateSyntax::Field),
        ] {
            assert_eq!(parse_message_template(text), Err(problem), "{text:?}");
        }
        assert_eq!(
            parse_message_template(&"x".repeat(MAX_MESSAGE_TEMPLATE_CHARS + 1)),
            Err(TemplateSyntax::Length)
        );
        assert!(parse_message_template(&"é".repeat(MAX_MESSAGE_TEMPLATE_CHARS)).is_ok());
        assert_eq!(
            parse_message_template(&"{{member.name}}".repeat(MAX_MESSAGE_MERGE_FIELDS + 1)),
            Err(TemplateSyntax::TooManyFields)
        );
    }

    #[test]
    fn a_declared_message_is_checked() {
        let message = |to: &[&str], templates: &[(&str, &str)]| ActionMessageDecl {
            to: to.iter().map(|path| (*path).to_owned()).collect(),
            names: Vec::new(),
            template: templates
                .iter()
                .map(|(locale, text)| ((*locale).to_owned(), (*text).to_owned()))
                .collect(),
        };
        assert!(validate_action_message(&message(
            &["job.client_mobile", "job.client_phone"],
            &[("en", "On my way"), ("pt-PT", "A caminho")]
        ))
        .is_ok());
        assert!(validate_action_message(&message(&[], &[("en", "x")])).is_err());
        assert!(validate_action_message(&message(&["a b"], &[("en", "x")])).is_err());
        assert!(validate_action_message(&message(&["phone"], &[("pt-PT", "x")])).is_err());
        assert!(
            validate_action_message(&message(&["phone"], &[("en", "x"), ("PT", "x")])).is_err()
        );
        assert!(validate_action_message(&message(&["phone"], &[("en", "{{x")])).is_err());
        let named = |names: &[(&str, Option<&str>)]| {
            validate_action_message(&ActionMessageDecl {
                names: names
                    .iter()
                    .map(|(name, first)| RecipientNameDecl {
                        name: (*name).to_owned(),
                        first: first.map(str::to_owned),
                    })
                    .collect(),
                ..message(&["job.customer.phone", "job.phone"], &[("en", "x")])
            })
            .is_ok()
        };
        let customer = ("job.customer.name", Some("job.customer.first_name"));
        assert!(named(&[customer, ("job.client", None)]));
        // One for each number, and each a path.
        assert!(!named(&[customer]));
        assert!(!named(&[customer, customer, customer]));
        assert!(!named(&[customer, ("Job", None)]));
        assert!(!named(&[customer, ("job.client", Some("a b"))]));
    }

    #[test]
    fn an_optional_part_holds_a_merge_field_and_no_other_optional_part() {
        let parts = parse_message_template(
            "Hi[[ {{record.name|first_word}}]][[, from {{workspace.name}}]].",
        )
        .expect("parses");
        assert_eq!(
            parts,
            [
                TemplatePart::Text("Hi".into()),
                TemplatePart::Optional(vec![
                    TemplatePart::Text(" ".into()),
                    field("record.name", true)
                ]),
                TemplatePart::Optional(vec![
                    TemplatePart::Text(", from ".into()),
                    field("workspace.name", false)
                ]),
                TemplatePart::Text(".".into()),
            ]
        );
        assert_eq!(template_fields(&parts), ["record.name", "workspace.name"]);
        assert_eq!(
            write_message_template(&parts),
            "Hi[[ {{record.name|first_word}}]][[, from {{workspace.name}}]]."
        );
        for broken in [
            "Hi [[there]]",
            "Hi [[ {{member.name}}",
            "Hi ]] {{member.name}}",
            "Hi [[ [[{{member.name}}]] ]]",
            "Hi [[{{member.name}} ]] ]]",
        ] {
            assert_eq!(
                parse_message_template(broken),
                Err(TemplateSyntax::Optional),
                "{broken}"
            );
        }
        // The merge field limit counts those inside optional parts.
        let many = "[[{{member.name}}]]".repeat(MAX_MESSAGE_MERGE_FIELDS + 1);
        assert_eq!(
            parse_message_template(&many),
            Err(TemplateSyntax::TooManyFields)
        );
    }
}
