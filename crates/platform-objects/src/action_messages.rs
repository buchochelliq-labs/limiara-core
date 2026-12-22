//! Messages a quick action prepares (ADR 0041 §9): once an action such as
//! a visit's On my way has run, the member's phone opens its own Messages
//! app with a text to the client already written. The platform sends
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
//! written. It reads the record, and the record a lookup points at, *as
//! the member*: a field they cannot read is left empty, a record they
//! cannot read gives nothing, and the number is only ever a phone field
//! they can read. The engine has no masked values today; when it gains
//! them, a masked value is left out here as a hidden one is. What comes
//! back is the number, reduced to a leading `+` and digits, and the merged
//! text, with control, format and bidirectional characters removed and cut
//! to [`MAX_MESSAGE_CHARS`](plugin_contract::messages::MAX_MESSAGE_CHARS)
//! characters. The caller builds the link from those two alone.

use crate::address::is_refused_char;
use crate::events::Change;
use crate::service::{MutationContext, ObjectService};
use crate::{
    FieldAccess, FieldDefinition, FieldType, ObjectDefinition, ObjectError, ObjectTx, QuickAction,
    QuickActionKind, Record, ValidationIssue,
};
use chrono::Utc;
use plugin_contract::messages::{
    parse_message_template, ActionMessageDecl, TemplatePart, MAX_MESSAGE_CHARS,
    MAX_MESSAGE_LOCALES, MAX_MESSAGE_TO, MESSAGE_FALLBACK_LOCALE,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A template that cannot be read, or holds characters it may not.
pub const MESSAGE_TEMPLATE_INVALID: &str = "quick_actions.message_template_invalid";
/// A merge field a template may not name.
pub const MESSAGE_FIELD_UNKNOWN: &str = "quick_actions.message_field_unknown";
/// A `to` that is not a phone field of the record or of one it points at.
pub const MESSAGE_TO_INVALID: &str = "quick_actions.message_to_invalid";
/// Merge fields offered to whoever writes a template.
pub const MERGE_FIELDS_MAX: usize = 80;
/// Fewest and most digits a number a message is sent to may have.
const NUMBER_DIGITS: std::ops::RangeInclusive<usize> = 3..=20;

/// The message a quick action prepares once it has run (ADR 0041 §9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionMessage {
    /// Phone fields tried in order: a field of the action's record, or
    /// `<reference field>.<field>` of the record it points at.
    pub to: Vec<String>,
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
}

/// A phone number as a text is sent to it: a leading `+` and digits, from
/// the number as typed, stopping at an extension. `None` when what is left
/// is no number.
pub fn dialable(value: &str) -> Option<String> {
    let mut number = String::new();
    for c in value.chars() {
        if c == '+' && number.is_empty() {
            number.push('+');
        } else if c.is_ascii_digit() {
            number.push(c);
        } else if c.is_alphabetic() || matches!(c, ';' | ',' | '#' | '*') {
            // An extension or a pause: what follows is not the number.
            break;
        }
    }
    let digits = number.trim_start_matches('+').len();
    NUMBER_DIGITS.contains(&digits).then_some(number)
}

/// Text as a message carries it: line breaks and tabs become spaces, every
/// other control, format (the bidirectional controls and zero-width
/// characters among them), private-use and unassigned character is
/// removed, and runs of spaces become one.
pub fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        if c.is_whitespace() {
            space = true;
        } else if !is_refused_char(c) {
            if space && !out.is_empty() {
                out.push(' ');
            }
            space = false;
            out.push(c);
        }
    }
    out
}

/// A merged message: plain, with no space left before the punctuation an
/// empty merge field stood next to, and at most [`MAX_MESSAGE_CHARS`]
/// characters.
fn finish(text: &str) -> String {
    let mut tidy = plain(text);
    for mark in [",", ".", "!", "?", ";", ":"] {
        tidy = tidy.replace(&format!(" {mark}"), mark);
    }
    tidy.chars()
        .take(MAX_MESSAGE_CHARS)
        .collect::<String>()
        .trim_end()
        .to_owned()
}

/// A path's reference field, if it has one, and its field. A segment is a
/// field's API name, or its short name when it has the namespace of the
/// object it is on, so `job.client_name` and
/// `example.tracker:job.example.tracker:client_name` are one path.
fn split_path(path: &str) -> (&str, Option<&str>) {
    let Some(colon) = path.find(':') else {
        return match path.split_once('.') {
            Some((first, second)) => (first, Some(second)),
            None => (path, None),
        };
    };
    // `job.custom:floor`: a short reference, then a workspace's own field.
    // `custom` ends no plugin namespace, as in the query language.
    if let Some(first) = path[..colon].strip_suffix(".custom") {
        return (first, Some(&path[first.len() + 1..]));
    }
    match path[colon + 1..].find('.') {
        Some(dot) => {
            let end = colon + 1 + dot;
            (&path[..end], Some(&path[end + 1..]))
        }
        None => (path, None),
    }
}

/// A path segment as a field's API name on `object`: itself when it is
/// one, or the record name; else the short name in the object's namespace.
fn api_name(object: &ObjectDefinition, segment: &str) -> String {
    if segment == "name" || segment.contains(':') {
        return segment.to_owned();
    }
    match object.api_name.split_once(':') {
        Some((namespace, _)) => format!("{namespace}:{segment}"),
        None => segment.to_owned(),
    }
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

/// Whether a reference field points at the records of one object.
fn follows(field: &FieldDefinition) -> bool {
    matches!(
        field.field_type,
        FieldType::Lookup | FieldType::MasterDetail
    ) && field.reference_object_id.is_some()
}

/// Whether `path` names a field of `object`, or of the object one of its
/// lookups points at, that `allowed` accepts. The record name is `name`.
async fn path_known(
    tx: &mut dyn ObjectTx,
    object: &ObjectDefinition,
    path: &str,
    name_allowed: bool,
    allowed: fn(&FieldDefinition) -> bool,
) -> Result<bool, ObjectError> {
    let known = |object: &ObjectDefinition, field: &str| {
        (name_allowed && field == "name")
            || object.field(&api_name(object, field)).is_some_and(allowed)
    };
    let (first, second) = split_path(path);
    let Some(second) = second else {
        return Ok(known(object, first));
    };
    let Some(target) = object
        .field(&api_name(object, first))
        .filter(|field| follows(field))
        .and_then(|field| field.reference_object_id)
    else {
        return Ok(false);
    };
    Ok(tx
        .object_by_id(target)
        .await?
        .is_some_and(|target| known(&target, second)))
}

/// What is wrong with a template for `object`'s action: its syntax, the
/// characters it holds and the merge fields it names.
async fn template_issues(
    tx: &mut dyn ObjectTx,
    object: &ObjectDefinition,
    address: &str,
    text: &str,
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
    if text.chars().any(is_refused_char) {
        return Ok(vec![ValidationIssue::new(
            address,
            MESSAGE_TEMPLATE_INVALID,
            "a message template is plain text, without hidden or formatting characters",
        )]);
    }
    let mut issues = Vec::new();
    for part in &parts {
        let TemplatePart::Field { path, .. } = part else {
            continue;
        };
        let known = match path.as_str() {
            "member.name" | "member.first_name" | "workspace.name" => true,
            other => match other.strip_prefix("record.") {
                Some(rest) => path_known(tx, object, rest, true, merges).await?,
                None => false,
            },
        };
        if !known {
            issues.push(ValidationIssue::new(
                address,
                MESSAGE_FIELD_UNKNOWN,
                format!("{{{{{path}}}}} is not a merge field this message can use"),
            ));
        }
    }
    Ok(issues)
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
        if !path_known(tx, object, path, false, phone).await? {
            issues.push(ValidationIssue::new(
                "message.to",
                MESSAGE_TO_INVALID,
                format!("{path} is not a phone field of the record or of a record it points at"),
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
            template_issues(tx, object, &format!("message.template.{locale}"), text).await?,
        );
    }
    if let Some(body) = &message.body {
        issues.extend(template_issues(tx, object, "body", body).await?);
    }
    Ok(issues)
}

/// A record as the member reads it, with what they may do with each field.
struct Readable {
    record: Record,
    access: BTreeMap<String, FieldAccess>,
    object: ObjectDefinition,
}

impl Readable {
    /// A field's text, when the member reads the field and it holds some.
    fn text(&self, field: &str) -> Option<&str> {
        let text = if field == "name" {
            Some(self.record.name.as_str())
        } else {
            self.field(field)
                .and_then(|found| self.record.values.get(&found.api_name))
                .and_then(serde_json::Value::as_str)
        };
        text.filter(|text| !text.trim().is_empty())
    }

    /// A field the member reads, by its name in a path.
    fn field(&self, field: &str) -> Option<&FieldDefinition> {
        self.object
            .field(&api_name(&self.object, field))
            .filter(|found| {
                self.access
                    .get(&found.api_name)
                    .is_some_and(|access| access.read)
            })
    }
}

impl ObjectService {
    /// A record with its object, both as the caller reads them; `None`
    /// when the caller reads neither.
    async fn readable(
        &self,
        api_name: &str,
        public_id: &str,
    ) -> Result<Option<Readable>, ObjectError> {
        let (object, _, access) = match self.describe_with_field_access(api_name).await {
            Ok(described) => described,
            Err(ObjectError::NotFound | ObjectError::PermissionDenied) => return Ok(None),
            Err(error) => return Err(error),
        };
        match self.get_record(api_name, public_id, false).await {
            Ok(record) => Ok(Some(Readable {
                record,
                access,
                object,
            })),
            Err(ObjectError::NotFound | ObjectError::PermissionDenied) => Ok(None),
            Err(error) => Err(error),
        }
    }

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
        let record = self
            .readable(api_name, public_id)
            .await?
            .ok_or(ObjectError::NotFound)?;
        // Each record a path points at, read once, as the member.
        let mut related: BTreeMap<String, Option<Readable>> = BTreeMap::new();
        let mut number = None;
        for path in &message.to {
            let found = self
                .path_text(&record, &mut related, path, false, |field| {
                    field.field_type == FieldType::Phone
                })
                .await?;
            if let Some(dialled) = found.as_deref().and_then(dialable) {
                number = Some(dialled);
                break;
            }
        }
        let Some(to) = number else {
            return Ok(PreparedMessage::NoNumber);
        };
        let template = message.template(locale).unwrap_or_default();
        // A template the workspace can no longer read as one gives an
        // empty text rather than its raw braces.
        let parts = parse_message_template(template).unwrap_or_default();
        let mut body = String::new();
        for part in &parts {
            match part {
                TemplatePart::Text(text) => body.push_str(text),
                TemplatePart::Field { path, first_word } => {
                    let value = match path.as_str() {
                        "member.name" | "member.first_name" => sender.member_name.clone(),
                        "workspace.name" => sender.workspace_name.clone(),
                        other => match other.strip_prefix("record.") {
                            Some(rest) => {
                                self.path_text(&record, &mut related, rest, true, merges)
                                    .await?
                            }
                            None => None,
                        },
                    };
                    // A value is text, never template: braces in it are
                    // not read again.
                    let value = plain(value.as_deref().unwrap_or_default());
                    if *first_word || path == "member.first_name" {
                        body.push_str(value.split(' ').next().unwrap_or_default());
                    } else {
                        body.push_str(&value);
                    }
                }
            }
        }
        Ok(PreparedMessage::Ready {
            to,
            body: finish(&body),
        })
    }

    /// The text `path` reaches from `record`, when the member reads every
    /// step of it: the field, or the reference, the record it points at
    /// and that record's field.
    async fn path_text(
        &self,
        record: &Readable,
        related: &mut BTreeMap<String, Option<Readable>>,
        path: &str,
        name_allowed: bool,
        allowed: fn(&FieldDefinition) -> bool,
    ) -> Result<Option<String>, ObjectError> {
        let text = |readable: &Readable, field: &str| {
            let known =
                (name_allowed && field == "name") || readable.field(field).is_some_and(allowed);
            known
                .then(|| readable.text(field).map(str::to_owned))
                .flatten()
        };
        let (first, second) = split_path(path);
        let Some(second) = second else {
            return Ok(text(record, first));
        };
        if !related.contains_key(first) {
            let target = record
                .field(first)
                .filter(|field| follows(field))
                .and_then(|field| field.reference_object.clone())
                .zip(record.text(first).map(str::to_owned));
            let found = match target {
                Some((object, id)) => self.readable(&object, &id).await?,
                None => None,
            };
            related.insert(first.to_owned(), found);
        }
        Ok(related
            .get(first)
            .and_then(Option::as_ref)
            .and_then(|target| text(target, second)))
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
            .filter(|field| field.is_active() && follows(field))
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
        merge_fields.truncate(MERGE_FIELDS_MAX);
        tx.commit().await?;
        Ok(actions
            .into_iter()
            .map(|action| ActionMessageTemplate {
                action,
                merge_fields: merge_fields.clone(),
            })
            .collect())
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

    /// Replaces an action's message template with the workspace's own
    /// text, or goes back to the plugin's. Whoever may customise the object
    /// may; the text is checked as [`message_issues`] checks it, and the
    /// change is audited without the text.
    pub async fn update_action_message(
        &self,
        api_name: &str,
        action_name: &str,
        input: UpdateActionMessage,
        context: MutationContext,
    ) -> Result<QuickAction, ObjectError> {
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
        if action.version != input.expected_version {
            return Err(ObjectError::VersionConflict);
        }
        message.body = match input.body {
            Some(body) => {
                let body = body.trim().to_owned();
                let issues = template_issues(tx.as_mut(), &object, "body", &body).await?;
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
        self.record_change(
            tx.as_mut(),
            context,
            Change::QuickActionMessageChanged(&object, &action),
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
            ("+1 (415) 555-0100 ext. 22", Some("+14155550100")),
            ("+351 912 345 678;ext=9", Some("+351912345678")),
            ("912+345+678", Some("912345678")),
            ("++351912345678", Some("+351912345678")),
            // Nothing that could end the number and start something else.
            ("+351912345678?body=x&to=1", Some("+351912345678")),
            ("+351912345678\u{202e}999", Some("+351912345678999")),
            ("call me", None),
            ("", None),
            ("+", None),
            ("12", None),
            ("123456789012345678901", None),
        ] {
            assert_eq!(dialable(typed).as_deref(), dialled, "{typed:?}");
        }
        let dialled = dialable("+351 (91) 234-56.78 / 9").expect("a number");
        assert!(dialled
            .chars()
            .enumerate()
            .all(|(index, c)| c.is_ascii_digit() || (index == 0 && c == '+')));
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
        assert_eq!(
            finish("Hi , Ana  is on the way ."),
            "Hi, Ana is on the way."
        );
    }

    #[test]
    fn a_message_is_cut_to_its_longest() {
        let long = "é".repeat(MAX_MESSAGE_CHARS + 50);
        assert_eq!(finish(&long).chars().count(), MAX_MESSAGE_CHARS);
        let words = "word ".repeat(100);
        let cut = finish(&words);
        assert!(cut.chars().count() <= MAX_MESSAGE_CHARS);
        assert!(!cut.ends_with(' '));
    }

    #[test]
    fn a_path_is_a_field_or_a_reference_and_its_field() {
        assert_eq!(split_path("name"), ("name", None));
        assert_eq!(split_path("custom:phone"), ("custom:phone", None));
        assert_eq!(
            split_path("example.tracker:phone"),
            ("example.tracker:phone", None)
        );
        assert_eq!(
            split_path("example.tracker:job.name"),
            ("example.tracker:job", Some("name"))
        );
        assert_eq!(
            split_path("example.tracker:job.example.tracker:client_phone"),
            ("example.tracker:job", Some("example.tracker:client_phone"))
        );
        // Short names, in the namespace of the object they are on.
        assert_eq!(split_path("client_phone"), ("client_phone", None));
        assert_eq!(
            split_path("job.client_phone"),
            ("job", Some("client_phone"))
        );
        assert_eq!(split_path("job.name"), ("job", Some("name")));
        assert_eq!(
            split_path("job.custom:floor"),
            ("job", Some("custom:floor"))
        );
        assert_eq!(
            split_path("custom:job.custom:floor"),
            ("custom:job", Some("custom:floor"))
        );
    }

    #[test]
    fn a_template_follows_the_members_language() {
        let mut message = ActionMessage {
            to: vec!["custom:phone".into()],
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
