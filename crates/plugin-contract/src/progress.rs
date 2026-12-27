//! Activities in progress a plugin declares (ADR 0054 §2).
//!
//! `[[progress_activities]]` in `plugin.toml` says which records a device
//! may show as *in progress* on its lock screen, and under what words:
//!
//! ```toml
//! [[progress_activities]]
//! name = "task_in_progress"
//! object = "task"
//! when = { field = "status", values = ["started"] }
//! since = "started_at"
//!
//! [progress_activities.label]
//! en = "Task in progress"
//! [progress_activities.setting]
//! en = "Show the task in progress on the lock screen"
//! ```
//!
//! A declaration may also name the one state **before** it, which a record
//! is in on its way to being in progress, with its own values, start and
//! words:
//!
//! ```toml
//! [progress_activities.earlier]
//! when = { field = "status", values = ["picked_up"] }
//! since = "picked_up_at"
//! [progress_activities.earlier.label]
//! en = "Task picked up"
//! [progress_activities.earlier.arrival]
//! en = "There about {time}"
//! ```
//!
//! It is the same activity, under the same switch: when the record moves on,
//! what is shown moves on with it. A record in progress is always shown
//! before one in the earlier state.
//!
//! A declaration is inert data. It grants nothing and changes no record:
//! the device reads the records as its member through the object engine,
//! and shows, for the earliest of the member's own records that `when`
//! holds for, the label and the time elapsed since `since`.
//!
//! - `object` is one of the plugin's own objects;
//! - `when` names one of its single-value picklists and 1 to 50 of the
//!   values it offers;
//! - `since` is one of its date-and-time fields;
//! - `label` is what the lock screen shows, and `setting` what the
//!   member's switch on the device says. Both are given by language, `en`
//!   always;
//! - `earlier` is optional. Its `when` names other values of the same
//!   picklist, so a record is in one of the two states at a time, and its
//!   `since` and `label` follow the same rules. It has no `setting`: the
//!   declaration's own says what both show;
//! - the earlier state's `arrival` is optional: the words around about when
//!   the member is there, shown only while the device knows that. It is the
//!   one text with an argument, `{time}`, given once, which the device
//!   writes as its member's clock does.
//!
//! **The texts are a kind of their own** (ADR 0054 §8), apart from the
//! labels a workspace may translate or replace: plain text of at most 120
//! characters that takes no argument but that one, checked whenever the manifest is
//! read, so at install and with each new version. No text has a merge
//! field, so none can name a record; and nothing but the manifest supplies
//! one, so a workspace cannot put its own words on a lock screen.

use crate::arrival::check_texts;
use crate::objects::{valid_object_name, ObjectDecl, ObjectFieldType, OfferedWhenDecl};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Activities in progress per plugin.
pub const MAX_PLUGIN_PROGRESS_ACTIVITIES: usize = 2;
/// Characters in a text a lock screen shows.
pub const MAX_LOCK_SCREEN_TEXT: usize = 120;
/// Values a declaration's `when` names.
pub const MAX_PROGRESS_WHEN_VALUES: usize = 50;

/// An activity in progress a plugin declares.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProgressActivityDecl {
    /// Unique per plugin: `[a-z][a-z0-9_]*`. Never shown.
    pub name: String,
    /// Short name of one of the plugin's own objects.
    pub object: String,
    /// While this picklist holds one of these values, the record is in
    /// progress.
    pub when: OfferedWhenDecl,
    /// Short name of the date-and-time field it has been in progress since.
    pub since: String,
    /// What the lock screen shows, by language. It names no record.
    pub label: BTreeMap<String, String>,
    /// What the member's switch on the device says, by language. It covers
    /// the earlier state too.
    pub setting: BTreeMap<String, String>,
    /// The state a record is in just before it is in progress, shown under
    /// the same switch when none is in progress.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earlier: Option<EarlierStateDecl>,
}

/// The state before a declared activity's own.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct EarlierStateDecl {
    /// While the declaration's picklist holds one of these other values,
    /// the record is in this state.
    pub when: OfferedWhenDecl,
    /// Short name of the date-and-time field it has been in it since.
    pub since: String,
    /// What the lock screen shows, by language. It names no record.
    pub label: BTreeMap<String, String>,
    /// The words around `{time}`, about when the member arrives, by language:
    /// shown beside the label while the device knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arrival: Option<BTreeMap<String, String>>,
}

/// What stands for the time in an arrival text.
pub const ARRIVAL_TIME: &str = "{time}";

/// Why a declared activity in progress is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgressDeclIssue {
    pub activity: String,
    pub reason: &'static str,
}

/// Checks texts a lock screen shows: given in `en`, plain, at most 120
/// characters, and with no argument, so a brace is refused outright.
fn check_lock_screen_texts(texts: &BTreeMap<String, String>) -> Result<(), &'static str> {
    check_plain_texts(texts)?;
    if texts.values().any(|text| text.contains(['{', '}'])) {
        return Err("an activity in progress's text takes no argument: it holds no brace");
    }
    Ok(())
}

fn check_plain_texts(texts: &BTreeMap<String, String>) -> Result<(), &'static str> {
    check_texts(
        texts,
        MAX_LOCK_SCREEN_TEXT,
        (
            "an activity in progress's texts are given in en, and in at most 20 languages",
            "an activity in progress's language is a tag such as en or pt-PT",
            "an activity in progress's text is 1 to 120 plain characters",
        ),
    )
}

/// Checks the words around about when the member arrives: as the others, with
/// the time in them once and no other argument.
fn check_arrival_texts(texts: &BTreeMap<String, String>) -> Result<(), &'static str> {
    check_plain_texts(texts)?;
    let sound = |text: &String| {
        text.matches(ARRIVAL_TIME).count() == 1
            && !text.replacen(ARRIVAL_TIME, "", 1).contains(['{', '}'])
    };
    if !texts.values().all(sound) {
        return Err("an activity in progress's arrival holds {time} once, and no other brace");
    }
    Ok(())
}

/// What is wrong with a declaration's `when`.
pub(crate) enum WhenIssue {
    /// It names no single-value picklist of the object.
    Field,
    /// Its values are not 1 to 50 of those the picklist offers, each once.
    Values,
}

/// Checks a `when` that says which records of `on` a declaration is about.
pub(crate) fn check_when(on: &ObjectDecl, when: &OfferedWhenDecl) -> Result<(), WhenIssue> {
    let picklist = on
        .fields
        .iter()
        .find(|field| field.name == when.field && field.field_type == ObjectFieldType::Picklist)
        .ok_or(WhenIssue::Field)?;
    let mut seen = std::collections::BTreeSet::new();
    let offered = !when.values.is_empty()
        && when.values.len() <= MAX_PROGRESS_WHEN_VALUES
        && when.values.iter().all(|value| {
            seen.insert(value.as_str())
                && picklist.options.iter().any(|option| &option.value == value)
        });
    offered.then_some(()).ok_or(WhenIssue::Values)
}

/// Checks a plugin's activities in progress against its own objects.
pub fn validate_progress_activities(
    activities: &[ProgressActivityDecl],
    objects: &[ObjectDecl],
) -> Result<(), ProgressDeclIssue> {
    if activities.len() > MAX_PLUGIN_PROGRESS_ACTIVITIES {
        return Err(ProgressDeclIssue {
            activity: String::new(),
            reason: "a plugin may declare at most 2 activities in progress",
        });
    }
    let mut names = std::collections::BTreeSet::new();
    for activity in activities {
        let issue = |reason| ProgressDeclIssue {
            activity: activity.name.clone(),
            reason,
        };
        if !valid_object_name(&activity.name) {
            return Err(issue(
                "an activity in progress's name must be a lowercase letter followed by lowercase letters, digits or single underscores, up to 63",
            ));
        }
        if !names.insert(activity.name.as_str()) {
            return Err(issue("duplicate activity in progress name"));
        }
        let Some(on) = objects.iter().find(|object| object.name == activity.object) else {
            return Err(issue(
                "an activity in progress names one of the plugin's own objects",
            ));
        };
        let state = |when: &OfferedWhenDecl, since: &str, label| {
            check_when(on, when).map_err(|why| match why {
                WhenIssue::Field => {
                    "an activity in progress's when names one of its object's single-value picklists"
                }
                WhenIssue::Values => {
                    "an activity in progress's when names 1 to 50 of the picklist's values, each once"
                }
            })?;
            let since = on.fields.iter().find(|field| field.name == since);
            if since.map(|field| field.field_type) != Some(ObjectFieldType::DateTime) {
                return Err(
                    "an activity in progress is since one of its object's date-and-time fields",
                );
            }
            check_lock_screen_texts(label)
        };
        state(&activity.when, &activity.since, &activity.label).map_err(issue)?;
        check_lock_screen_texts(&activity.setting).map_err(issue)?;
        if let Some(earlier) = &activity.earlier {
            if earlier.when.field != activity.when.field {
                return Err(issue(
                    "an activity in progress's earlier state is of the same picklist",
                ));
            }
            state(&earlier.when, &earlier.since, &earlier.label).map_err(issue)?;
            if let Some(arrival) = &earlier.arrival {
                check_arrival_texts(arrival).map_err(issue)?;
            }
            // The last record to enter it is asked for first.
            if !on
                .fields
                .iter()
                .any(|field| field.name == earlier.since && field.indexed)
            {
                return Err(issue(
                    "an activity in progress's earlier state is since an indexed field",
                ));
            }
            if earlier
                .when
                .values
                .iter()
                .any(|value| activity.when.values.contains(value))
            {
                return Err(issue(
                    "a record is in one state of an activity in progress: its earlier state names other values",
                ));
            }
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
    fn a_lock_screen_text_is_plain_short_and_takes_no_argument() {
        assert_eq!(
            check_lock_screen_texts(&texts(&[
                ("en", "Task in progress"),
                ("pt-PT", "Tarefa em curso")
            ])),
            Ok(())
        );
        assert_eq!(
            check_lock_screen_texts(&texts(&[("en", &"x".repeat(120))])),
            Ok(())
        );
        for (bad, why) in [
            (texts(&[("pt-PT", "Tarefa em curso")]), "given in en"),
            (texts(&[("en", &"x".repeat(121))]), "120 plain"),
            (texts(&[("en", "Task\nin progress")]), "120 plain"),
            (texts(&[("en", "Task for {name}")]), "no argument"),
            (texts(&[("en", "Task for {{record.name}}")]), "no argument"),
            (
                texts(&[("en", "Task"), ("pt-PT", "Tarefa de {nome}")]),
                "no argument",
            ),
            (texts(&[("en", "Task }")]), "no argument"),
        ] {
            let reason = check_lock_screen_texts(&bad).expect_err("refused");
            assert!(reason.contains(why), "{bad:?}: {reason}");
        }
    }

    #[test]
    fn an_arrival_text_holds_the_time_once_and_nothing_else() {
        assert_eq!(
            check_arrival_texts(&texts(&[
                ("en", "There about {time}"),
                ("pt-PT", "{time}, mais ou menos")
            ])),
            Ok(())
        );
        for bad in [
            texts(&[("en", "There soon")]),
            texts(&[("en", "{time} or {time}")]),
            texts(&[("en", "There at {time} for {name}")]),
            texts(&[("en", "There about {time}}")]),
            texts(&[("en", "There about {time}"), ("pt-PT", "Em breve")]),
            texts(&[("pt-PT", "Cerca das {time}")]),
            texts(&[("en", &format!("{{time}}{}", "x".repeat(120)))]),
        ] {
            check_arrival_texts(&bad).expect_err("refused");
        }
    }
}
