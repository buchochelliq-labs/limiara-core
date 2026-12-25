//! Who a record's Call button dials (ADR 0041 §8).
//!
//! `[[record_calls]]` in `plugin.toml` says, for one of the plugin's own
//! objects, which numbers are tried, in order, and whose each is:
//!
//! ```toml
//! [[record_calls]]
//! object = "visit"
//! numbers = [
//!   { phone = "job.customer.telephone", name = "job.customer.name" },
//!   { phone = "job.client_phone", name = "job.client_name" },
//! ]
//! ```
//!
//! The first number the member can read is the one dialled, on the record's
//! page and on a `next` card that shows the record: one declaration, so the
//! two never call different people. `name` leads to the name of whoever has
//! that number, so the button never says one person and dials another.
//!
//! A declaration is inert data and grants nothing. Paths are those of a
//! card (`crate::cards`): a field, or one through at most two references,
//! all read by the engine as the member.

use crate::apps::AppScope;
use crate::cards::{path_leads, plain_text, MAX_CARD_PATHS};
use crate::objects::ObjectFieldType;
use serde::{Deserialize, Serialize};

/// The numbers a record of `object` is called at.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RecordCallDecl {
    /// Short name of one of the plugin's own objects, declared once.
    pub object: String,
    /// One to four, the preferred first.
    pub numbers: Vec<CallNumberDecl>,
}

/// One number, and whose it is.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CallNumberDecl {
    /// A path to a phone field.
    pub phone: String,
    /// A path to the text that names who has the number, usually `name` or
    /// a field of the record `phone` is on. Without one, or with an empty
    /// one, the button shows the number itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// Why a declaration was refused, naming its object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordCallIssue {
    pub object: String,
    pub reason: &'static str,
}

/// Checks a plugin's declarations against its own objects.
pub fn validate_record_calls(
    calls: &[RecordCallDecl],
    scope: &AppScope<'_>,
) -> Result<(), RecordCallIssue> {
    let mut seen = std::collections::BTreeSet::new();
    for call in calls {
        let issue = |reason| RecordCallIssue {
            object: call.object.clone(),
            reason,
        };
        let Some(object) = scope
            .objects
            .iter()
            .find(|object| object.name == call.object)
        else {
            return Err(issue("record calls name one of the plugin's own objects"));
        };
        if !seen.insert(call.object.as_str()) {
            return Err(issue("an object's record calls are declared once"));
        }
        if call.numbers.is_empty() || call.numbers.len() > MAX_CARD_PATHS {
            return Err(issue("record calls name 1 to 4 numbers"));
        }
        for number in &call.numbers {
            let phone = |field_type| field_type == ObjectFieldType::Phone;
            if !path_leads(object, &number.phone, scope, false, phone) {
                return Err(issue(
                    "a call's phone is a phone field: <field> or a path through at most two references",
                ));
            }
            if number
                .name
                .as_deref()
                .is_some_and(|name| !path_leads(object, name, scope, true, plain_text))
            {
                return Err(issue(
                    "a call's name is a text field: <field> or a path through at most two references",
                ));
            }
        }
    }
    Ok(())
}
