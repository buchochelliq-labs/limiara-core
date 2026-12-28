//! Messages a quick action prepares (ADR 0041 §9): once the action has
//! run, the member's phone opens its own Messages app with a text to the
//! recipient already written. The platform sends
//! nothing and records nothing as sent; the member reads, changes and
//! sends the text themselves.
//!
//! A plugin declares the message on its quick action
//! (`[objects.quick_actions.message]`): the phone fields to send to, the
//! preferred first, and a starting template per language. Each workspace
//! may replace the template with its own text
//! ([`ObjectService::update_action_message`]), which is checked when it is
//! saved: plain text of at most
//! [`MAX_MESSAGE_TEMPLATE_CHARS`](plugin_contract::messages::MAX_MESSAGE_TEMPLATE_CHARS)
//! characters whose merge fields are all ones a template may name.
//!
//! [`ObjectService::prepare_action_message`] is the one place a message is
//! written. It reads the record, and those its references lead to
//! (`crate::record_paths`), *as the member*: a field they cannot read is
//! left empty, a record they cannot read gives nothing, and the number is
//! only ever a phone field they can read. Whoever it greets is the one whose
//! number it goes to, and no one else: a recipient without a number is not
//! greeted at the number of the contact typed on the delivery. The engine
//! has no masked values today; when it gains them, a masked value is left
//! out here as a hidden one is. What comes back is the number, reduced to a
//! leading `+` and digits, and the merged text, with control, format and
//! bidirectional characters removed and cut to [`MAX_MESSAGE_CHARS`](plugin_contract::messages::MAX_MESSAGE_CHARS)
//! characters. The caller builds the link from those two alone.

use crate::address::is_refused_char;
use crate::events::Change;
use crate::record_paths::{find_path, PathField, Readable, Reads};
use crate::service::{MutationContext, ObjectService};
use crate::{
    FieldDefinition, FieldType, ObjectDefinition, ObjectError, ObjectTx, QuickAction,
    QuickActionKind, ValidationIssue,
};
use chrono::Utc;
use plugin_contract::messages::{
    parse_message_template, template_fields, ActionMessageDecl, RecipientNameDecl, TemplatePart,
    MAX_MESSAGE_CHARS, MAX_MESSAGE_LOCALES, MAX_MESSAGE_TO, MESSAGE_FALLBACK_LOCALE,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::Arc;
use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};

/// A template that cannot be read, or holds characters it may not.
pub const MESSAGE_TEMPLATE_INVALID: &str = "quick_actions.message_template_invalid";
/// A merge field a template may not name.
pub const MESSAGE_FIELD_UNKNOWN: &str = "quick_actions.message_field_unknown";
/// A `to` that is not a phone field of the record or of one it points at.
pub const MESSAGE_TO_INVALID: &str = "quick_actions.message_to_invalid";
/// Merge fields offered to whoever writes a template.
pub const MERGE_FIELDS_MAX: usize = 80;
/// Fewest and most digits a number a message is sent to may have: a short
/// national number, and E.164's longest.
const NUMBER_DIGITS: std::ops::RangeInclusive<usize> = 7..=15;
/// How far back from the limit a message is cut to end on a whole word.
const WORD_CUT_REACH: usize = 60;

/// The message a quick action prepares once it has run (ADR 0041 §9).
///
/// Stored rows and the sync wire read it leniently: a field a later
/// version adds is ignored here, so a rollback or an older device still
/// reads the message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionMessage {
    /// Phone fields tried in order: a field of the action's record, or of
    /// a record its references lead to (`crate::record_paths`).
    pub to: Vec<String>,
    /// Whose each number of `to` is, in the same order; empty when the
    /// message does not say, and then every merge field reads as written.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<RecipientNameDecl>,
    /// The plugin's starting text, by language.
    pub defaults: BTreeMap<String, String>,
    /// The workspace's own text; `None` uses the starting text in the
    /// member's language.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
}

impl ActionMessage {
    /// The template used for a member whose language is `locale`: the
    /// workspace's own, else the starting text in their language, their
    /// language without its region, or English.
    pub fn template(&self, locale: Option<&str>) -> Option<&str> {
        if let Some(body) = &self.body {
            return Some(body);
        }
        let language = locale.and_then(|locale| locale.split('-').next());
        locale
            .and_then(|locale| self.defaults.get(locale))
            .or_else(|| {
                // `pt` finds `pt-PT`, and `pt-BR` finds it too, before English.
                language.and_then(|language| {
                    self.defaults.get(language).or_else(|| {
                        self.defaults
                            .iter()
                            .find(|(key, _)| key.split('-').next() == Some(language))
                            .map(|(_, text)| text)
                    })
                })
            })
            .or_else(|| self.defaults.get(MESSAGE_FALLBACK_LOCALE))
            .or_else(|| self.defaults.values().next())
            .map(String::as_str)
    }

    /// Whose the merge field `path` of `object`'s record is, when the number
    /// used is the one at `place`.
    fn whose(&self, object: &ObjectDefinition, place: usize, path: &str) -> Whose {
        let path = short_path(object, path);
        let first = |named: &RecipientNameDecl| Some(short_path(object, named.first.as_ref()?));
        if self
            .names
            .iter()
            .any(|named| first(named).as_ref() == Some(&path))
        {
            return Whose::RecipientCalled;
        }
        let mut names = self.names.iter();
        if names.any(|named| short_path(object, &named.name) == path) {
            return Whose::Recipient;
        }
        // The record a person's first name is on is that person's.
        let person = |named: &RecipientNameDecl| Some(first(named)?.rsplit_once('.')?.0.to_owned());
        let to = self.names.get(place).and_then(person);
        let mut others = self.names.iter().filter_map(person);
        let theirs = |person: String| {
            let rest = path.strip_prefix(&person);
            rest.is_some_and(|rest| rest.starts_with('.')) && to.as_ref() != Some(&person)
        };
        if others.any(theirs) {
            Whose::SomeoneElse
        } else {
            Whose::Record
        }
    }
}

/// Whose a merge field is.
enum Whose {
    /// Names whoever the message is to.
    Recipient,
    /// Says how they are called.
    RecipientCalled,
    /// Of someone the message might have been to, and is not.
    SomeoneElse,
    /// Of the record, or of anything else it points at.
    Record,
}

/// A path with the namespace of `object` left out of its segments, so a
/// field named in full and by its short name compare equal.
fn short_path(object: &ObjectDefinition, path: &str) -> String {
    match object.api_name.split_once(':') {
        Some((namespace, _)) => path.replace(&format!("{namespace}:"), ""),
        None => path.to_owned(),
    }
}

/// Who a message is from: what the host knows of the member running the
/// action and of the workspace. The engine keeps neither.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MessageSender {
    pub member_name: Option<String>,
    pub workspace_name: Option<String>,
}

/// What [`ObjectService::prepare_action_message`] answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreparedMessage {
    /// A text to `to` (a leading `+` and digits) reading `body`.
    Ready { to: String, body: String },
    /// The member can read no phone number to send to: no message.
    NoNumber,
    /// A number would come from a record this store cannot show the
    /// member: one they may not read or, on a device, one it does not
    /// hold. The host says which it can be.
    Unread,
    /// The template cannot be read as one, or leaves nothing to say:
    /// no message, rather than a blank or broken one.
    Unprepared,
}

/// Why an action's message text changed, and what it was and became. The
/// audit entry keeps a digest and length of each, never the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MessageChange<'a> {
    /// `edited`, `reset`, or `upgrade` when a plugin upgrade made the
    /// workspace's own text unusable and it went back to the plugin's.
    pub reason: &'static str,
    pub before: Option<&'a str>,
    pub after: Option<&'a str>,
}

/// A text's SHA-256, in hex, and its length in characters: enough to show
/// that a text changed, and to which, without keeping it.
pub fn text_evidence(text: Option<&str>) -> serde_json::Value {
    match text {
        Some(text) => {
            let digest = Sha256::digest(text.as_bytes());
            let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
            serde_json::json!({"sha256": hex, "length": text.chars().count()})
        }
        None => serde_json::Value::Null,
    }
}

/// A member's name as a message may carry it: `None` for one that is an
/// address, an identifier or no words at all, as the name of someone who
/// never gave one is.
pub fn sender_name(name: Option<&str>) -> Option<String> {
    let name = plain(name?);
    let wordless = !name.chars().any(char::is_alphabetic);
    let identifier = uuid::Uuid::parse_str(&name).is_ok() || name.contains('|');
    (!name.is_empty() && !name.contains('@') && !wordless && !identifier).then_some(name)
}

/// A workspace's change to an action's message.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateActionMessage {
    pub expected_version: i64,
    /// The workspace's own text; `null` goes back to the starting text.
    pub body: Option<String>,
}

/// A merge field whoever writes a template may put in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MergeField {
    /// What to write in the template, braces included.
    pub token: String,
    /// `member_first_name`, `member_name`, `workspace_name` or `field`.
    pub kind: &'static str,
    /// A field's label; `None` for the others, which the reader names.
    pub label: Option<String>,
    /// The label of the reference field the field is reached through.
    pub via: Option<String>,
}

/// An action's message, for whoever may change it.
#[derive(Debug, Clone, PartialEq)]
pub struct ActionMessageTemplate {
    pub action: QuickAction,
    pub merge_fields: Vec<MergeField>,
    /// More merge fields exist than [`MERGE_FIELDS_MAX`] lists.
    pub merge_fields_truncated: bool,
    /// Whether the caller may change the text: only who manages objects.
    pub can_edit: bool,
    /// Merge fields the workspace's own text names that are no longer
    /// there (a deleted field, or one out of service); they read as empty.
    pub stale: Vec<String>,
}

/// A phone number as a text is sent to it: a leading `+` and digits, from
/// the number as typed. It is one number: it ends at the first character
/// that is neither a digit nor a separator used within a number (a space,
/// `-`, `.`, `(`, `)`), and at a second `+`. `None` when what is left is
/// too short or too long to be a number.
pub fn dialable(value: &str) -> Option<String> {
    let mut number = String::new();
    for c in value.trim().chars() {
        if c.is_ascii_digit() {
            number.push(c);
        } else if c == '+' && number.is_empty() {
            number.push('+');
        } else if !matches!(c, ' ' | '-' | '.' | '(' | ')') {
            // An extension, another number, or anything else.
            break;
        }
    }
    let digits = number.trim_start_matches('+').len();
    NUMBER_DIGITS.contains(&digits).then_some(number)
}

/// Whether `c` joins what is either side of it: the zero-width joiner of
/// emoji sequences and the non-joiner some scripts need between letters.
fn joiner(c: char) -> bool {
    matches!(c, '\u{200c}' | '\u{200d}')
}

/// Whether a message's text refuses `c`: every control, format (the
/// bidirectional controls and zero-width characters among them),
/// private-use and unassigned character, but for the two joiners, which
/// [`plain`] keeps only between characters.
pub fn message_refused_char(c: char) -> bool {
    is_refused_char(c) && !joiner(c)
}

/// Text as a message carries it: line breaks and tabs become spaces, every
/// refused character is removed, a joiner stays only between two
/// characters it can join, and runs of spaces become one.
pub fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    // A joiner seen after a character, kept if another follows directly.
    let mut held: Option<char> = None;
    for c in text.chars() {
        if c.is_whitespace() {
            space = true;
            held = None;
        } else if joiner(c) {
            if !space && !out.is_empty() && held.is_none() {
                held = Some(c);
            }
        } else if !is_refused_char(c) {
            if space && !out.is_empty() {
                out.push(' ');
            }
            space = false;
            if let Some(joiner) = held.take() {
                out.push(joiner);
            }
            out.push(c);
        } else {
            held = None;
        }
    }
    out
}

/// Whether `c` belongs to the character before it: a combining mark, a
/// variation selector or a joiner.
fn continues(c: char) -> bool {
    joiner(c)
        || matches!(
            c.general_category(),
            GeneralCategory::NonspacingMark
                | GeneralCategory::SpacingMark
                | GeneralCategory::EnclosingMark
        )
}

/// A merged message: plain, and at most [`MAX_MESSAGE_CHARS`] characters.
fn finish(text: &str) -> String {
    shortened(&plain(text), MAX_MESSAGE_CHARS)
}

/// `text` in at most `limit` characters. A longer one is cut at the end of
/// a word when one ends near the limit, and never between a character and
/// the marks or joiner that follow it.
fn shortened(text: &str, limit: usize) -> String {
    let tidy: Vec<char> = text.chars().collect();
    if tidy.len() <= limit {
        return text.to_owned();
    }
    let mut end = limit;
    // Never part a character from what continues it.
    while end > 0 && (continues(tidy[end]) || joiner(tidy[end - 1])) {
        end -= 1;
    }
    // Mid-word: go back to where the word began, if that is near.
    if end > 0 && tidy[end] != ' ' && tidy[end - 1] != ' ' {
        let floor = end.saturating_sub(WORD_CUT_REACH);
        if let Some(space) = (floor..end).rev().find(|index| tidy[*index] == ' ') {
            end = space;
        }
    }
    tidy[..end].iter().collect::<String>().trim_end().to_owned()
}

/// A field's name in a path on `object`: short when it has the object's
/// namespace.
fn path_name(object: &ObjectDefinition, field: &FieldDefinition) -> String {
    let namespace = object
        .api_name
        .split_once(':')
        .map(|(namespace, _)| namespace);
    match field.api_name.split_once(':') {
        Some((found, short)) if Some(found) == namespace => short.to_owned(),
        _ => field.api_name.clone(),
    }
}

/// The message a plugin declares. The workspace's own text, if it has
/// one, is kept across upgrades.
pub(crate) fn declared_message(
    declared: &ActionMessageDecl,
    current: Option<&ActionMessage>,
) -> ActionMessage {
    ActionMessage {
        to: declared.to.clone(),
        names: declared.names.clone(),
        defaults: declared.template.clone(),
        body: current.and_then(|message| message.body.clone()),
    }
}

/// Whether a merge field may show a field of this type: short plain text.
fn merges(field: &FieldDefinition) -> bool {
    matches!(
        field.field_type,
        FieldType::Text | FieldType::Email | FieldType::Phone
    )
}

/// What is wrong with a template for `object`'s action: its syntax, the
/// characters it holds and the merge fields it names. One that names
/// nothing yet ([`PathField::Pending`]) is accepted when `pending`: a
/// plugin's text may name another's field before that is in service, while
/// a person writing a text is told that it shows nothing.
async fn template_issues(
    tx: &mut dyn ObjectTx,
    object: &ObjectDefinition,
    address: &str,
    text: &str,
    pending: bool,
) -> Result<Vec<ValidationIssue>, ObjectError> {
    let parts = match parse_message_template(text) {
        Ok(parts) => parts,
        Err(problem) => {
            return Ok(vec![ValidationIssue::new(
                address,
                MESSAGE_TEMPLATE_INVALID,
                problem.detail(),
            )])
        }
    };
    if text.chars().any(message_refused_char) {
        return Ok(vec![ValidationIssue::new(
            address,
            MESSAGE_TEMPLATE_INVALID,
            "a message template is plain text, without hidden or formatting characters",
        )]);
    }
    Ok(unknown_fields(tx, object, &parts, pending)
        .await?
        .into_iter()
        .map(|path| {
            ValidationIssue::new(
                address,
                MESSAGE_FIELD_UNKNOWN,
                format!("{{{{{path}}}}} is not a merge field this message can use"),
            )
        })
        .collect())
}

/// The merge fields of a template that `object`'s action cannot use; those
/// that name nothing yet among them unless `pending`.
async fn unknown_fields(
    tx: &mut dyn ObjectTx,
    object: &ObjectDefinition,
    parts: &[TemplatePart],
    pending: bool,
) -> Result<Vec<String>, ObjectError> {
    let mut unknown = Vec::new();
    for path in template_fields(parts) {
        let known = match path {
            "member.name" | "member.first_name" | "workspace.name" => true,
            other => match other.strip_prefix("record.") {
                Some(rest) => match find_path(tx, object, rest, true, merges).await? {
                    PathField::Known(_) => true,
                    PathField::Pending => pending,
                    PathField::Unknown => false,
                },
                None => false,
            },
        };
        if !known {
            unknown.push(path.to_owned());
        }
    }
    Ok(unknown)
}

/// What is wrong with an action's message: an update action's, to phone
/// fields, with templates that name only fields a message may show.
pub(crate) async fn message_issues(
    tx: &mut dyn ObjectTx,
    object: &ObjectDefinition,
    action: &QuickAction,
    message: &ActionMessage,
) -> Result<Vec<ValidationIssue>, ObjectError> {
    let mut issues = Vec::new();
    if action.kind != QuickActionKind::Update {
        issues.push(ValidationIssue::new(
            "message",
            MESSAGE_TO_INVALID,
            "only an update action prepares a message",
        ));
    }
    if message.to.is_empty() || message.to.len() > MAX_MESSAGE_TO {
        issues.push(ValidationIssue::new(
            "message.to",
            MESSAGE_TO_INVALID,
            format!("name 1 to {MAX_MESSAGE_TO} phone fields"),
        ));
    }
    for path in &message.to {
        let phone = |field: &FieldDefinition| field.field_type == FieldType::Phone;
        if find_path(tx, object, path, false, phone).await? == PathField::Unknown {
            issues.push(ValidationIssue::new(
                "message.to",
                MESSAGE_TO_INVALID,
                format!("{path} is not a phone field of the record or of a record it points at"),
            ));
        }
    }
    if !message.names.is_empty() && message.names.len() != message.to.len() {
        issues.push(ValidationIssue::new(
            "message.names",
            MESSAGE_FIELD_UNKNOWN,
            "say whose each number is, in their order",
        ));
    }
    let names: Vec<&String> = message
        .names
        .iter()
        .flat_map(|named| std::iter::once(&named.name).chain(&named.first))
        .collect();
    for path in names {
        if find_path(tx, object, path, true, merges).await? == PathField::Unknown {
            issues.push(ValidationIssue::new(
                "message.names",
                MESSAGE_FIELD_UNKNOWN,
                format!("{path} is not a field this message can use"),
            ));
        }
    }
    if message.defaults.is_empty() || message.defaults.len() > MAX_MESSAGE_LOCALES {
        issues.push(ValidationIssue::new(
            "message.template",
            MESSAGE_TEMPLATE_INVALID,
            "give the template in at least one language",
        ));
    }
    for (locale, text) in &message.defaults {
        issues.extend(
            template_issues(
                tx,
                object,
                &format!("message.template.{locale}"),
                text,
                true,
            )
            .await?,
        );
    }
    if let Some(body) = &message.body {
        issues.extend(template_issues(tx, object, "body", body, true).await?);
    }
    Ok(issues)
}

/// Whoever a message is to.
#[derive(Default)]
struct Recipient {
    /// Their whole name; empty when the member may not read it.
    name: String,
    /// How they are called: a person's first name, or the whole name.
    called: String,
}

/// What a template's merge fields say.
#[derive(Default)]
struct Merge {
    values: BTreeMap<String, String>,
    /// Merge fields that name whoever the message is to, and whether each
    /// says how they are called, not their whole name.
    naming: BTreeMap<String, bool>,
    recipient: Recipient,
}

impl Merge {
    /// What a merge field shows. The first word of whoever the message is
    /// to is how they are called.
    fn shown(&self, path: &str, first_word: bool) -> &str {
        if let Some(called) = self.naming.get(path) {
            return if first_word || *called {
                &self.recipient.called
            } else {
                &self.recipient.name
            };
        }
        let value = self.values.get(path).map(String::as_str);
        let value = value.unwrap_or_default();
        if first_word {
            value.split(' ').next().unwrap_or_default()
        } else {
            value
        }
    }

    /// A template's parts with each merge field's value in place, and
    /// whether every merge field had one. An optional part is left out when
    /// one of its merge fields has none.
    fn merged(&self, parts: &[TemplatePart]) -> (String, bool) {
        let mut text = String::new();
        let mut complete = true;
        for part in parts {
            match part {
                TemplatePart::Text(literal) => text.push_str(literal),
                TemplatePart::Field { path, first_word } => {
                    let value = self.shown(path, *first_word);
                    complete &= !value.is_empty();
                    text.push_str(value);
                }
                TemplatePart::Optional(held) => {
                    let (held, whole) = self.merged(held);
                    if whole {
                        text.push_str(&held);
                    }
                }
            }
        }
        (text, complete)
    }

    /// The message: plain, and within the limit. A long name gives way
    /// before what the message says.
    fn written(mut self, parts: &[TemplatePart]) -> String {
        let text = plain(&self.merged(parts).0);
        let over = text.chars().count().saturating_sub(MAX_MESSAGE_CHARS);
        if over > 0 {
            let recipient = &mut self.recipient;
            for name in [&mut recipient.name, &mut recipient.called] {
                let length = name.chars().count();
                if length > over {
                    *name = shortened(name, length - over);
                }
            }
            return finish(&self.merged(parts).0);
        }
        text
    }
}

impl ObjectService {
    /// The message the update action `action_name` prepares for the record,
    /// written as the member (ADR 0041 §9): the number of the first phone
    /// field they can read that holds one, and the template merged with
    /// only what they can read. Nothing is saved and nothing is sent.
    /// `NotFound` when they cannot read the record or are not offered the
    /// action, or it prepares no message.
    pub async fn prepare_action_message(
        &self,
        api_name: &str,
        public_id: &str,
        action_name: &str,
        locale: Option<&str>,
        sender: &MessageSender,
    ) -> Result<PreparedMessage, ObjectError> {
        let action = self
            .quick_actions(api_name)
            .await?
            .into_iter()
            .find(|action| action.name == action_name && action.kind == QuickActionKind::Update)
            .ok_or(ObjectError::NotFound)?;
        let message = action.message.as_ref().ok_or(ObjectError::NotFound)?;
        // Each record a path leads to, read once, as the member.
        let mut reads = Reads::default();
        let record = self
            .readable(&mut reads, api_name, public_id)
            .await?
            .ok_or(ObjectError::NotFound)?;
        let Some((place, to)) = self.first_number(&mut reads, &record, &message.to).await? else {
            return Ok(if reads.unread() {
                PreparedMessage::Unread
            } else {
                PreparedMessage::NoNumber
            });
        };
        // A template that can no longer be read as one prepares nothing,
        // rather than a blank text or its raw braces.
        let Some(parts) = message
            .template(locale)
            .and_then(|template| parse_message_template(template).ok())
        else {
            return Ok(PreparedMessage::Unprepared);
        };
        let member = sender_name(sender.member_name.as_deref());
        let workspace = sender
            .workspace_name
            .as_deref()
            .map(plain)
            .filter(|name| !name.is_empty());
        // Every merge field's value, read once, as plain text: a value is
        // text, never template, so braces in it are not read again.
        let mut merge = Merge::default();
        if let Some(named) = message.names.get(place) {
            merge.recipient = self.recipient(&mut reads, &record, named).await?;
        }
        for path in template_fields(&parts) {
            if merge.values.contains_key(path) || merge.naming.contains_key(path) {
                continue;
            }
            let value = match path {
                "member.name" => member.clone(),
                "member.first_name" => member
                    .as_deref()
                    .and_then(|name| name.split(' ').next())
                    .map(str::to_owned),
                "workspace.name" => workspace.clone(),
                other => match other.strip_prefix("record.") {
                    Some(rest) => match message.whose(record.object(), place, rest) {
                        Whose::Recipient => {
                            merge.naming.insert(path.to_owned(), false);
                            continue;
                        }
                        Whose::RecipientCalled => {
                            merge.naming.insert(path.to_owned(), true);
                            continue;
                        }
                        Whose::SomeoneElse => None,
                        Whose::Record => {
                            self.path_text(&mut reads, &record, rest, true, merges)
                                .await?
                        }
                    },
                    None => None,
                },
            };
            merge
                .values
                .insert(path.to_owned(), plain(value.as_deref().unwrap_or_default()));
        }
        let body = merge.written(&parts);
        if body.is_empty() {
            return Ok(PreparedMessage::Unprepared);
        }
        Ok(PreparedMessage::Ready { to, body })
    }

    /// Whoever has the number a message goes to, as the member reads them.
    async fn recipient(
        &self,
        reads: &mut Reads,
        record: &Arc<Readable>,
        named: &RecipientNameDecl,
    ) -> Result<Recipient, ObjectError> {
        let name = self
            .path_text(reads, record, &named.name, true, merges)
            .await?;
        let name = plain(name.as_deref().unwrap_or_default());
        // Of an organisation, of a name typed by itself and of a person saved
        // without a first name, the whole name is right.
        let first = match &named.first {
            Some(first) => self.path_text(reads, record, first, false, merges).await?,
            None => None,
        };
        let called = first
            .map(|first| plain(&first))
            .filter(|first| !first.is_empty())
            .unwrap_or_else(|| name.clone());
        Ok(Recipient { name, called })
    }

    /// The messages an object's actions prepare, each with the merge
    /// fields its template may use, for whoever may customise the object.
    pub async fn action_message_templates(
        &self,
        api_name: &str,
    ) -> Result<Vec<ActionMessageTemplate>, ObjectError> {
        let mut tx = self.begin().await?;
        let object = self.customisable_object(tx.as_mut(), api_name).await?;
        let actions: Vec<QuickAction> = tx
            .quick_actions(object.id)
            .await?
            .into_iter()
            .filter(|action| action.message.is_some())
            .collect();
        if actions.is_empty() {
            tx.commit().await?;
            return Ok(Vec::new());
        }
        let mut merge_fields: Vec<MergeField> = [
            ("member.first_name", "member_first_name"),
            ("member.name", "member_name"),
            ("workspace.name", "workspace_name"),
        ]
        .into_iter()
        .map(|(path, kind)| MergeField {
            token: format!("{{{{{path}}}}}"),
            kind,
            label: None,
            via: None,
        })
        .collect();
        let own = |object: &ObjectDefinition, prefix: &str, via: Option<&str>| {
            let name = MergeField {
                token: format!("{{{{record.{prefix}name}}}}"),
                kind: "field",
                label: Some(object.name_label.clone()),
                via: via.map(str::to_owned),
            };
            let fields = object
                .fields
                .iter()
                .filter(|field| field.is_active() && merges(field))
                .map(|field| MergeField {
                    token: format!("{{{{record.{prefix}{}}}}}", path_name(object, field)),
                    kind: "field",
                    label: Some(field.label.clone()),
                    via: via.map(str::to_owned),
                })
                .collect::<Vec<_>>();
            std::iter::once(name).chain(fields).collect::<Vec<_>>()
        };
        merge_fields.extend(own(&object, "", None));
        for reference in object
            .fields
            .iter()
            .filter(|field| field.is_active() && field.reference_object_id.is_some())
        {
            let Some(target) = reference.reference_object_id else {
                continue;
            };
            let Some(target) = tx
                .object_by_id(target)
                .await?
                .filter(ObjectDefinition::is_active)
            else {
                continue;
            };
            merge_fields.extend(own(
                &target,
                &format!("{}.", path_name(&object, reference)),
                Some(&reference.label),
            ));
        }
        let merge_fields_truncated = merge_fields.len() > MERGE_FIELDS_MAX;
        merge_fields.truncate(MERGE_FIELDS_MAX);
        let mut templates = Vec::with_capacity(actions.len());
        for action in actions {
            let body = action
                .message
                .as_ref()
                .and_then(|message| message.body.as_deref());
            let stale = match body.map(parse_message_template) {
                Some(Ok(parts)) => unknown_fields(tx.as_mut(), &object, &parts, false).await?,
                _ => Vec::new(),
            };
            templates.push(ActionMessageTemplate {
                action,
                merge_fields: merge_fields.clone(),
                merge_fields_truncated,
                can_edit: self.caller().can_manage(),
                stale: stale
                    .into_iter()
                    .map(|path| format!("{{{{{path}}}}}"))
                    .collect(),
            });
        }
        tx.commit().await?;
        Ok(templates)
    }

    /// One action's message, as [`Self::action_message_templates`] lists
    /// it; `NotFound` when the action prepares none.
    pub async fn action_message_template(
        &self,
        api_name: &str,
        action_name: &str,
    ) -> Result<ActionMessageTemplate, ObjectError> {
        self.action_message_templates(api_name)
            .await?
            .into_iter()
            .find(|template| template.action.name == action_name)
            .ok_or(ObjectError::NotFound)
    }

    /// What `text` would write as `api_name`'s action's message, for the
    /// editor's preview: checked as a save checks it, merged and cut as a
    /// message is, with the sender's own name and workspace and, for each
    /// detail of a record, its label between ‹ ›. `None` when the text
    /// comes out empty, where preparing a message answers that there is
    /// none. Only who manages objects may, as only they change the text.
    /// Nothing is saved.
    pub async fn preview_action_message(
        &self,
        api_name: &str,
        action_name: &str,
        text: &str,
        sender: &MessageSender,
    ) -> Result<Option<String>, ObjectError> {
        self.caller().require_manage()?;
        let mut tx = self.begin().await?;
        let object = self.customisable_object(tx.as_mut(), api_name).await?;
        let prepares = tx
            .quick_actions(object.id)
            .await?
            .into_iter()
            .any(|action| action.name == action_name && action.message.is_some());
        if !prepares {
            return Err(ObjectError::NotFound);
        }
        let text = text.trim();
        let issues = template_issues(tx.as_mut(), &object, "body", text, false).await?;
        if !issues.is_empty() {
            return Err(ObjectError::Validation(issues));
        }
        let parts = parse_message_template(text).map_err(|problem| {
            ObjectError::Validation(vec![ValidationIssue::new(
                "body",
                MESSAGE_TEMPLATE_INVALID,
                problem.detail(),
            )])
        })?;
        let member = sender_name(sender.member_name.as_deref());
        let mut values: BTreeMap<String, String> = BTreeMap::new();
        for path in template_fields(&parts) {
            if values.contains_key(path) {
                continue;
            }
            let value = match path {
                "member.name" => member.clone(),
                "member.first_name" => member
                    .as_deref()
                    .and_then(|name| name.split(' ').next())
                    .map(str::to_owned),
                "workspace.name" => sender.workspace_name.as_deref().map(plain),
                other => match other.strip_prefix("record.") {
                    // One word, so `first_word` keeps the whole sample.
                    Some(rest) => {
                        match find_path(tx.as_mut(), &object, rest, true, merges).await? {
                            PathField::Known(label) => {
                                Some(format!("‹{}›", plain(&label).replace(' ', "\u{a0}")))
                            }
                            PathField::Pending | PathField::Unknown => None,
                        }
                    }
                    None => None,
                },
            };
            values.insert(path.to_owned(), value.unwrap_or_default());
        }
        tx.commit().await?;
        let merge = Merge {
            values,
            ..Merge::default()
        };
        let written = merge.written(&parts);
        Ok((!written.is_empty()).then_some(written))
    }

    /// Replaces an action's message template with the workspace's own
    /// text, or goes back to the plugin's. Only who manages objects may;
    /// the text is checked as [`message_issues`] checks it, and the change
    /// is audited with a digest of the text, never the text.
    pub async fn update_action_message(
        &self,
        api_name: &str,
        action_name: &str,
        input: UpdateActionMessage,
        context: MutationContext,
    ) -> Result<QuickAction, ObjectError> {
        // The text goes to people outside the workspace: only who manages
        // objects changes it, not whoever may customise this one object.
        self.caller().require_manage()?;
        let mut tx = self.begin().await?;
        tx.lock_metadata().await?;
        let object = self.customisable_object(tx.as_mut(), api_name).await?;
        let mut action = tx
            .quick_actions(object.id)
            .await?
            .into_iter()
            .find(|action| action.name == action_name)
            .ok_or(ObjectError::NotFound)?;
        let Some(mut message) = action.message.clone() else {
            return Err(ObjectError::NotFound);
        };
        let before = message.body.clone();
        if action.version != input.expected_version {
            return Err(ObjectError::VersionConflict);
        }
        message.body = match input.body {
            Some(body) => {
                let body = body.trim().to_owned();
                let issues = template_issues(tx.as_mut(), &object, "body", &body, false).await?;
                if !issues.is_empty() {
                    return Err(ObjectError::Validation(issues));
                }
                Some(body)
            }
            None => None,
        };
        let expected = action.version;
        action.message = Some(message);
        action.version = expected + 1;
        action.updated_at = Utc::now();
        action.updated_by = Some(self.caller().user_id());
        if !tx.update_quick_action(&action, expected).await? {
            return Err(ObjectError::VersionConflict);
        }
        let after = action
            .message
            .as_ref()
            .and_then(|message| message.body.as_deref());
        self.record_change(
            tx.as_mut(),
            context,
            Change::QuickActionMessageChanged(
                &object,
                &action,
                MessageChange {
                    reason: if after.is_some() { "edited" } else { "reset" },
                    before: before.as_deref(),
                    after,
                },
            ),
        )
        .await?;
        tx.commit().await?;
        Ok(action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_is_a_leading_plus_and_digits() {
        for (typed, dialled) in [
            ("+351 912 345 678", Some("+351912345678")),
            ("(+351) 912-345-678", Some("+351912345678")),
            ("912 345 678", Some("912345678")),
            ("+351 (91) 234-56.78", Some("+351912345678")),
            ("+1 (415) 555-0100 ext. 22", Some("+14155550100")),
            ("+351 912 345 678;ext=9", Some("+351912345678")),
            // One number, never two joined: it ends at the first thing
            // that is not a digit or a separator within a number.
            ("912 345 678 / 213 456 789", Some("912345678")),
            ("912 345 678, 213 456 789", Some("912345678")),
            ("912 345 678 ou 213 456 789", Some("912345678")),
            ("+351 912 345 678 +351 213 456 789", Some("+351912345678")),
            ("912+345+678", None),
            ("+351912345678?body=x&to=1", Some("+351912345678")),
            ("+351912345678\u{202e}999", Some("+351912345678")),
            ("call me", None),
            ("Tel 912 345 678", None),
            ("", None),
            ("+", None),
            ("12", None),
            ("123456", None),
            ("1234567", Some("1234567")),
            ("123456789012345", Some("123456789012345")),
            // More digits than a number has (E.164: 15) is no number.
            ("1234567890123456", None),
            ("912 345 678 213 456 789", None),
        ] {
            assert_eq!(dialable(typed).as_deref(), dialled, "{typed:?}");
        }
    }

    #[test]
    fn a_message_is_plain_text() {
        // Controls, bidirectional controls, zero-width characters and
        // private-use characters go; line breaks become spaces.
        assert_eq!(
            plain("Ana\u{202e}\u{200b} Silva\r\n\tLda\u{0}\u{e000}\u{feff}"),
            "Ana Silva Lda"
        );
        assert_eq!(plain("  a   b  "), "a b");
        assert_eq!(plain("\u{2066}a\u{2069}\u{061c}"), "a");
        // Letters of every script and emoji stay.
        assert_eq!(plain("Olá, João 👋 مرحبا"), "Olá, João 👋 مرحبا");
        // A joiner inside an emoji sequence or a word stays; one with
        // nothing to join goes.
        assert_eq!(
            plain("👩\u{200d}🔧 می\u{200c}خواهم"),
            "👩\u{200d}🔧 می\u{200c}خواهم"
        );
        assert_eq!(plain("\u{200d}a \u{200d} b\u{200c}"), "a b");
        // Spacing before punctuation is the writer's: French keeps its own.
        assert_eq!(finish("Ça va ? Oui : bien !"), "Ça va ? Oui : bien !");
    }

    #[test]
    fn a_message_is_cut_at_a_word_and_never_inside_a_character() {
        let long = "é".repeat(MAX_MESSAGE_CHARS + 50);
        assert_eq!(finish(&long).chars().count(), MAX_MESSAGE_CHARS);
        let words = "word ".repeat(100);
        let cut = finish(&words);
        assert!(cut.chars().count() <= MAX_MESSAGE_CHARS);
        assert!(cut.ends_with("word"), "{cut}");
        // The cut falls between words, not inside one.
        let text = format!("{} tail-of-a-word", "a".repeat(MAX_MESSAGE_CHARS - 6));
        assert_eq!(finish(&text), "a".repeat(MAX_MESSAGE_CHARS - 6));
        // A base letter is never parted from its combining marks.
        let marked = format!("{}e\u{301}\u{323}", "a".repeat(MAX_MESSAGE_CHARS - 2));
        assert_eq!(finish(&marked), "a".repeat(MAX_MESSAGE_CHARS - 2));
    }

    #[test]
    fn a_long_name_gives_way_before_the_message() {
        let parts = parse_message_template("Hi[[ {{record.client|first_word}}]]. I am on my way.")
            .expect("a template");
        let naming = |name: &str| Merge {
            naming: [("record.client".to_owned(), false)].into(),
            recipient: Recipient {
                name: name.to_owned(),
                called: name.to_owned(),
            },
            ..Merge::default()
        };
        let long = "Hotel ".repeat(60);
        let text = naming(&long).written(&parts);
        assert!(text.chars().count() <= MAX_MESSAGE_CHARS, "{text}");
        assert!(text.ends_with("Hotel. I am on my way."), "{text}");
        let whole = naming("The Grand Hotel").written(&parts);
        assert_eq!(whole, "Hi The Grand Hotel. I am on my way.");
        // No name: the greeting goes without one.
        assert_eq!(naming("").written(&parts), "Hi. I am on my way.");
    }

    #[test]
    fn a_stored_message_tolerates_fields_it_does_not_know() {
        let message: ActionMessage = serde_json::from_str(
            r#"{"to": ["custom:phone"], "defaults": {"en": "Hi"}, "body": null, "later": {"x": 1}}"#,
        )
        .expect("a later version's message still reads");
        assert_eq!(message.to, ["custom:phone"]);
        assert_eq!(message.defaults["en"], "Hi");
    }

    #[test]
    fn a_template_follows_the_members_language() {
        let mut message = ActionMessage {
            to: vec!["custom:phone".into()],
            names: Vec::new(),
            defaults: BTreeMap::from([
                ("en".to_owned(), "On my way".to_owned()),
                ("pt-PT".to_owned(), "A caminho".to_owned()),
            ]),
            body: None,
        };
        assert_eq!(message.template(Some("pt-PT")), Some("A caminho"));
        assert_eq!(message.template(Some("pt")), Some("A caminho"));
        assert_eq!(message.template(Some("pt-BR")), Some("A caminho"));
        assert_eq!(message.template(Some("fr")), Some("On my way"));
        assert_eq!(message.template(None), Some("On my way"));
        message.body = Some("Ours".into());
        assert_eq!(message.template(Some("pt-PT")), Some("Ours"));
    }
}
