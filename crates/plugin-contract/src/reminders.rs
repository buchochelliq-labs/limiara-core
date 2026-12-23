//! Reminders a plugin declares (ADR 0054 §2).
//!
//! `[[reminders]]` in `plugin.toml` says before which records a device may
//! remind its member, and under what words:
//!
//! ```toml
//! [[reminders]]
//! name = "next_task"
//! object = "task"
//! before = "due_at"
//! when = { field = "status", values = ["open"] }
//!
//! [reminders.text]
//! en = "{minutes, plural, one {Your next task is due in # minute} other {Your next task is due in # minutes}}"
//! [reminders.setting]
//! en = "Remind me before my next task"
//! ```
//!
//! A declaration is inert data. It grants nothing and changes no record:
//! the device reads the records as its member through the object engine,
//! and writes a notice some minutes before the time in `before`, for the
//! member's own records that `when` holds for. How many minutes is the
//! member's choice, one of [`LEAD_MINUTES`].
//!
//! - `object` is one of the plugin's own objects;
//! - `before` is one of its indexed date-and-time fields: the device reads
//!   the records in order of it, soonest first;
//! - `when` names one of its single-value picklists and 1 to 50 of the
//!   values it offers;
//! - `text` is the whole notice, and `setting` what the member's switch on
//!   the device says. Both are given by language, `en` always.
//!
//! **The texts are a kind of their own** (ADR 0054 §8), apart from the
//! labels a workspace may translate or replace. `text` is one plural
//! message over `minutes` and nothing around it, so every form is a whole
//! sentence: each form is at most 120 plain characters and holds `#`, the
//! number, once. There is no other argument and no merge field, so no
//! text can name a record; and nothing but the manifest supplies one, so a
//! workspace cannot put its own words on a lock screen. An apostrophe is
//! itself: nothing is quoted.

use crate::arrival::{check_texts, entry_in};
use crate::objects::{valid_object_name, ObjectDecl, ObjectFieldType, OfferedWhenDecl};
use crate::progress::{check_when, WhenIssue, MAX_LOCK_SCREEN_TEXT};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Reminders per plugin.
pub const MAX_PLUGIN_REMINDERS: usize = 2;
/// How long before a record's time a member may be reminded, in minutes.
pub const LEAD_MINUTES: [u16; 5] = [10, 15, 30, 45, 60];
/// Characters in a text with all its plural forms, as declared.
const MAX_DECLARED_TEXT: usize = 1_000;
/// The plural categories Unicode's CLDR names.
const CATEGORIES: [&str; 6] = ["zero", "one", "two", "few", "many", "other"];

/// A reminder a plugin declares.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReminderDecl {
    /// Unique per plugin: `[a-z][a-z0-9_]*`. Never shown.
    pub name: String,
    /// Short name of one of the plugin's own objects.
    pub object: String,
    /// Short name of the indexed date-and-time field the notice comes
    /// before.
    pub before: String,
    /// While this picklist holds one of these values, the member is
    /// reminded of the record.
    pub when: OfferedWhenDecl,
    /// The whole notice, by language: one plural message over `minutes`.
    /// It names no record.
    pub text: BTreeMap<String, String>,
    /// What the member's switch on the device says, by language.
    pub setting: BTreeMap<String, String>,
}

/// Why a declared reminder is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReminderDeclIssue {
    pub reminder: String,
    pub reason: &'static str,
}

/// The plural forms of `{minutes, plural, <category> {<form>} …}`, in the
/// order written. `None` when `text` is anything else.
fn plural_forms(text: &str) -> Option<Vec<(&str, &str)>> {
    let inside = text.strip_prefix('{')?.strip_suffix('}')?;
    let (argument, inside) = inside.split_once(',')?;
    let (kind, mut rest) = inside.split_once(',')?;
    if argument.trim() != "minutes" || kind.trim() != "plural" {
        return None;
    }
    let mut forms: Vec<(&str, &str)> = Vec::new();
    while !rest.trim().is_empty() {
        let (category, after) = rest.split_once('{')?;
        let (form, after) = after.split_once('}')?;
        let category = category.trim();
        if !CATEGORIES.contains(&category)
            || forms.iter().any(|(known, _)| *known == category)
            || form.contains('{')
        {
            return None;
        }
        forms.push((category, form));
        rest = after;
    }
    forms
        .iter()
        .any(|(category, _)| *category == "other")
        .then_some(forms)
}

/// Checks the texts a notice shows.
fn check_reminder_texts(texts: &BTreeMap<String, String>) -> Result<(), &'static str> {
    check_texts(
        texts,
        MAX_DECLARED_TEXT,
        (
            "a reminder's texts are given in en, and in at most 20 languages",
            "a reminder's language is a tag such as en or pt-PT",
            "a reminder's text is plain characters",
        ),
    )?;
    for text in texts.values() {
        let Some(forms) = plural_forms(text) else {
            return Err(
                "a reminder's text is one message, {minutes, plural, one {…} other {…}}, with no other argument",
            );
        };
        for (_, form) in forms {
            if form.matches('#').count() != 1 {
                return Err("each form of a reminder's text holds #, the number of minutes, once");
            }
            // As shown: the number takes two digits where `#` took one.
            if form.trim() != form || form.chars().count() >= MAX_LOCK_SCREEN_TEXT {
                return Err("each form of a reminder's text is 1 to 120 plain characters");
            }
        }
    }
    Ok(())
}

/// Checks what the member's switch says: plain, short, no argument.
fn check_reminder_settings(texts: &BTreeMap<String, String>) -> Result<(), &'static str> {
    check_texts(
        texts,
        MAX_LOCK_SCREEN_TEXT,
        (
            "a reminder's texts are given in en, and in at most 20 languages",
            "a reminder's language is a tag such as en or pt-PT",
            "a reminder's setting is 1 to 120 plain characters",
        ),
    )?;
    if texts.values().any(|text| text.contains(['{', '}'])) {
        return Err("a reminder's setting takes no argument: it holds no brace");
    }
    Ok(())
}

/// The CLDR plural category of the whole number `n` in `language`, for the
/// languages whose rule is not "one for 1, other for the rest". A text
/// without the form named falls back to `other`, as every language has it.
fn plural_category(language: &str, n: u16) -> &'static str {
    let base = language.split('-').next().unwrap_or(language);
    let (tens, hundreds) = (n % 10, n % 100);
    let teen = (11..=19).contains(&hundreds);
    match base {
        "ja" | "ko" | "zh" | "th" | "vi" | "id" | "ms" | "lo" | "my" => "other",
        "ru" | "uk" | "be" => match tens {
            1 if hundreds != 11 => "one",
            2..=4 if !(12..=14).contains(&hundreds) => "few",
            _ => "many",
        },
        "pl" => match tens {
            _ if n == 1 => "one",
            2..=4 if !(12..=14).contains(&hundreds) => "few",
            _ => "many",
        },
        "hr" | "sr" | "bs" => match tens {
            1 if hundreds != 11 => "one",
            2..=4 if !(12..=14).contains(&hundreds) => "few",
            _ => "other",
        },
        "cs" | "sk" => match n {
            1 => "one",
            2..=4 => "few",
            _ => "other",
        },
        "sl" => match hundreds {
            1 => "one",
            2 => "two",
            3 | 4 => "few",
            _ => "other",
        },
        "lt" => match tens {
            1 if !teen => "one",
            2..=9 if !teen => "few",
            _ => "other",
        },
        "lv" => match tens {
            _ if tens == 0 || teen => "zero",
            1 => "one",
            _ => "other",
        },
        "ro" => match hundreds {
            _ if n == 1 => "one",
            _ if n == 0 => "few",
            1..=19 => "few",
            _ => "other",
        },
        "ar" => match hundreds {
            _ if n == 0 => "zero",
            _ if n == 1 => "one",
            _ if n == 2 => "two",
            3..=10 => "few",
            11..=99 => "many",
            _ => "other",
        },
        "ga" => match n {
            1 => "one",
            2 => "two",
            3..=6 => "few",
            7..=10 => "many",
            _ => "other",
        },
        "gd" => match n {
            1 | 11 => "one",
            2 | 12 => "two",
            3..=10 | 13..=19 => "few",
            _ => "other",
        },
        "mt" => match hundreds {
            _ if n == 1 => "one",
            _ if n == 2 => "two",
            _ if n == 0 => "few",
            3..=10 => "few",
            11..=19 => "many",
            _ => "other",
        },
        "cy" => match n {
            0 => "zero",
            1 => "one",
            2 => "two",
            3 => "few",
            6 => "many",
            _ => "other",
        },
        "he" => match n {
            1 => "one",
            2 => "two",
            _ => "other",
        },
        "fil" | "tl" | "ceb" => match tens {
            _ if (1..=3).contains(&n) => "one",
            4 | 6 | 9 => "other",
            _ => "one",
        },
        "is" | "mk" => match tens {
            1 if hundreds != 11 => "one",
            _ => "other",
        },
        _ if n == 1 => "one",
        _ => "other",
    }
}

impl ReminderDecl {
    /// The notice in `language`, saying `minutes`: in its base language or
    /// English when the plugin has no text for it, with the plural form of
    /// the language the text is in. `None` for a text that was never
    /// checked.
    pub fn notice(&self, language: &str, minutes: u16) -> Option<String> {
        let (locale, text) = entry_in(&self.text, language)?;
        let forms = plural_forms(text)?;
        let form = |category: &str| {
            forms
                .iter()
                .find(|(known, _)| *known == category)
                .map(|(_, form)| *form)
        };
        form(plural_category(locale, minutes))
            .or_else(|| form("other"))
            .map(|form| form.replace('#', &minutes.to_string()))
    }
}

/// Checks a plugin's reminders against its own objects.
pub fn validate_reminders(
    reminders: &[ReminderDecl],
    objects: &[ObjectDecl],
) -> Result<(), ReminderDeclIssue> {
    if reminders.len() > MAX_PLUGIN_REMINDERS {
        return Err(ReminderDeclIssue {
            reminder: String::new(),
            reason: "a plugin may declare at most 2 reminders",
        });
    }
    let mut names = std::collections::BTreeSet::new();
    for reminder in reminders {
        let issue = |reason| ReminderDeclIssue {
            reminder: reminder.name.clone(),
            reason,
        };
        if !valid_object_name(&reminder.name) {
            return Err(issue(
                "a reminder's name must be a lowercase letter followed by lowercase letters, digits or single underscores, up to 63",
            ));
        }
        if !names.insert(reminder.name.as_str()) {
            return Err(issue("duplicate reminder name"));
        }
        let Some(on) = objects.iter().find(|object| object.name == reminder.object) else {
            return Err(issue("a reminder names one of the plugin's own objects"));
        };
        check_when(on, &reminder.when).map_err(|why| {
            issue(match why {
                WhenIssue::Field => {
                    "a reminder's when names one of its object's single-value picklists"
                }
                WhenIssue::Values => {
                    "a reminder's when names 1 to 50 of the picklist's values, each once"
                }
            })
        })?;
        if !on.fields.iter().any(|field| {
            field.name == reminder.before
                && field.field_type == ObjectFieldType::DateTime
                && field.indexed
        }) {
            return Err(issue(
                "a reminder comes before one of its object's indexed date-and-time fields",
            ));
        }
        check_reminder_texts(&reminder.text).map_err(issue)?;
        check_reminder_settings(&reminder.setting).map_err(issue)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENGLISH: &str = "{minutes, plural, one {Your next task is due in # minute} other {Your next task is due in # minutes}}";

    fn texts(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(tag, text)| ((*tag).to_owned(), (*text).to_owned()))
            .collect()
    }

    fn declared(text: BTreeMap<String, String>) -> ReminderDecl {
        ReminderDecl {
            name: "next_task".into(),
            object: "task".into(),
            before: "due_at".into(),
            when: OfferedWhenDecl {
                field: "status".into(),
                values: vec!["open".into()],
            },
            text,
            setting: texts(&[("en", "Remind me")]),
        }
    }

    #[test]
    fn a_reminders_text_is_one_plural_message_over_the_minutes() {
        assert_eq!(check_reminder_texts(&texts(&[("en", ENGLISH)])), Ok(()));
        // An apostrophe is itself, and one form is enough.
        assert_eq!(
            check_reminder_texts(&texts(&[
                ("en", "{minutes, plural, other {It's due in # minutes}}"),
                (
                    "fr",
                    "{minutes,plural,one{Dans # minute}other{Dans # minutes}}"
                ),
            ])),
            Ok(())
        );
        let form = |form: &str| format!("{{minutes, plural, other {{{form}}}}}");
        assert_eq!(
            check_reminder_texts(&texts(&[("en", &form(&format!("#{}", "x".repeat(118))))])),
            Ok(())
        );
        for (bad, why) in [
            (texts(&[("pt-PT", ENGLISH)]), "given in en"),
            (texts(&[("en", "Your next task is soon")]), "one message"),
            (texts(&[("en", "In {minutes} minutes")]), "one message"),
            // Whole sentences only: nothing around the plural forms.
            (
                texts(&[(
                    "en",
                    "Soon: {minutes, plural, one {# minute} other {# minutes}}",
                )]),
                "one message",
            ),
            // No other argument, and no merge field inside a form.
            (
                texts(&[("en", "{client, plural, other {# minutes}}")]),
                "one message",
            ),
            (
                texts(&[("en", &form("{client} in # minutes"))]),
                "one message",
            ),
            (
                texts(&[("en", &form("{{record.name}} in # minutes"))]),
                "one message",
            ),
            (
                texts(&[("en", "{minutes, plural, one {# minute}}")]),
                "one message",
            ),
            (
                texts(&[("en", "{minutes, plural, other {# a} other {# b}}")]),
                "one message",
            ),
            (
                texts(&[("en", "{minutes, plural, =1 {# a} other {# b}}")]),
                "one message",
            ),
            (texts(&[("en", &form("Soon"))]), "once"),
            (texts(&[("en", &form("# of #"))]), "once"),
            (
                texts(&[("en", &form(&format!("#{}", "x".repeat(119))))]),
                "120 plain",
            ),
            (texts(&[("en", &form(" in # minutes"))]), "120 plain"),
            (texts(&[("en", &form("in\n# minutes"))]), "plain characters"),
            (texts(&[("en", ENGLISH), ("pt", "{x}")]), "one message"),
        ] {
            let reason = check_reminder_texts(&bad).expect_err("refused");
            assert!(reason.contains(why), "{bad:?}: {reason}");
        }
    }

    #[test]
    fn a_notice_says_the_minutes_in_the_plural_form_of_its_language() {
        let reminder = declared(texts(&[
            ("en", ENGLISH),
            (
                "pt-PT",
                "{minutes, plural, one {Daqui a # minuto} other {Daqui a # minutos}}",
            ),
            (
                "ar",
                "{minutes, plural, few {few #} many {many #} other {other #}}",
            ),
            ("pl", "{minutes, plural, many {many #} other {other #}}"),
        ]));
        let notice = |language: &str, minutes| reminder.notice(language, minutes);
        assert_eq!(
            notice("en", 30).as_deref(),
            Some("Your next task is due in 30 minutes")
        );
        assert_eq!(
            notice("en", 1).as_deref(),
            Some("Your next task is due in 1 minute")
        );
        // The web's Portuguese catalogue is `pt`; the plugin's is `pt-PT`.
        assert_eq!(notice("pt", 45).as_deref(), Some("Daqui a 45 minutos"));
        assert_eq!(notice("ar", 10).as_deref(), Some("few 10"));
        assert_eq!(notice("ar", 15).as_deref(), Some("many 15"));
        assert_eq!(notice("pl", 30).as_deref(), Some("many 30"));
        // A language the plugin has no text for reads the English, with
        // the English form.
        assert_eq!(
            notice("ru", 1).as_deref(),
            Some("Your next task is due in 1 minute")
        );
    }

    /// Every lead a member may pick, in the languages whose forms differ
    /// for them (CLDR's cardinal rules).
    #[test]
    fn the_leads_take_the_forms_cldr_gives_them() {
        for (language, forms) in [
            ("en", ["other"; 5]),
            ("pt-PT", ["other"; 5]),
            ("ja", ["other"; 5]),
            ("ru", ["many"; 5]),
            ("pl", ["many"; 5]),
            ("cs", ["other"; 5]),
            ("sr", ["other"; 5]),
            ("sl", ["other"; 5]),
            ("lt", ["other", "other", "other", "few", "other"]),
            ("lv", ["zero", "zero", "zero", "other", "zero"]),
            ("ro", ["few", "few", "other", "other", "other"]),
            ("ar", ["few", "many", "many", "many", "many"]),
            ("ga", ["many", "other", "other", "other", "other"]),
            ("gd", ["few", "few", "other", "other", "other"]),
            ("mt", ["few", "many", "other", "other", "other"]),
            ("fil", ["one"; 5]),
            ("he", ["other"; 5]),
        ] {
            assert_eq!(
                LEAD_MINUTES.map(|minutes| plural_category(language, minutes)),
                forms,
                "{language}"
            );
        }
    }
}
