//! Names a plugin gives in other languages (ADR 0042 §4).
//!
//! A manifest's own labels are in its `source_language`. Beside
//! `plugin.toml`, `locales/<language>.toml` gives the same labels in
//! another shipped language, keyed by the names the manifest declares:
//!
//! ```toml
//! # locales/pt.toml
//! [objects.task]
//! label = "Tarefa"
//! plural_label = "Tarefas"
//!
//! [objects.task.fields.status]
//! label = "Estado"
//! options = { open = "Por fazer", done = "Feita" }
//! ```
//!
//! A translation is untrusted, inert text: braces and angle brackets are
//! kept as they are and nothing interprets them. It may be missing, and the
//! label then falls back to the language's parent and to the source. It can
//! only name what the same manifest declares, never a plugin's own name.

use crate::{languages::Language, objects, Manifest};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use unicode_normalization::UnicodeNormalization;
use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};

/// Bytes of all of a package's locale files together.
pub const MAX_TRANSLATIONS_BYTES: usize = 128 * 1024;

pub const LANGUAGE_NOT_ALLOWED: &str = "plugin.translation_language_not_allowed";
pub const UNKNOWN_KEY: &str = "plugin.translation_unknown_key";
pub const TOO_LARGE: &str = "plugin.translation_too_large";
pub const INVALID_TEXT: &str = "plugin.translation_invalid_text";
pub const LABEL_CONFLICT: &str = "plugin.translation_label_conflict";
/// The file is not TOML.
pub const INVALID_FILE: &str = "plugin.translation_invalid_file";

/// The label of an object's name field when its manifest gives none.
pub const DEFAULT_NAME_LABEL: &str = "Name";

const LABEL: usize = 80;
const DESCRIPTION: usize = 1000;
const PLUGIN_DESCRIPTION: usize = 300;

/// Why a package's translations were refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslationIssue {
    /// One of this module's `plugin.translation_*` codes.
    pub code: &'static str,
    /// The language of the file, as named; bounded for messages.
    pub language: String,
    /// The key it is about, or empty for the whole file.
    pub key: String,
    pub reason: &'static str,
}

impl TranslationIssue {
    fn new(code: &'static str, language: &str, key: &str, reason: &'static str) -> Self {
        // What a refusal quotes is the package's own text: bounded, and
        // without the characters a log line or a screen would act on.
        let quoted = |text: &str| {
            text.chars()
                .filter(|c| text_char(*c))
                .take(120)
                .collect::<String>()
        };
        Self {
            code,
            language: quoted(language),
            key: quoted(key),
            reason,
        }
    }
}

impl std::fmt::Display for TranslationIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} in {}", self.code, self.language)?;
        if !self.key.is_empty() {
            write!(f, " at {}", self.key)?;
        }
        write!(f, ": {}", self.reason)
    }
}

/// A package's translations: by language, then by key path
/// (`objects.task.fields.status.options.open`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Translations(BTreeMap<String, BTreeMap<String, String>>);

impl Translations {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Each language with its texts by key path.
    pub fn languages(&self) -> impl Iterator<Item = (&str, &BTreeMap<String, String>)> {
        self.0.iter().map(|(tag, texts)| (tag.as_str(), texts))
    }

    /// The text at `path` for `language`, from the language or its nearest
    /// parent that has one.
    pub fn text(&self, language: Option<Language>, path: &str) -> Option<&str> {
        language?
            .chain()
            .iter()
            .find_map(|tag| self.0.get(*tag)?.get(path))
            .map(String::as_str)
    }
}

/// What a translated text belongs to. Those the object engine stores have a
/// kind of their own there; the rest stay in the manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum NameKind {
    Object,
    Field,
    QuickAction,
    RelatedAction,
    ValidationRule,
    Report,
    Manifest,
}

/// One text of a manifest that may be translated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslatableText<'a> {
    /// Its key in a locale file, with dots between the tables.
    pub path: String,
    pub kind: NameKind,
    /// The object's or the report's short name; empty for the manifest's.
    pub owner: &'a str,
    /// The field, action or rule of the object.
    pub item: Option<&'a str>,
    /// `label`, `plural_label`, `name_label`, `description`, `message`, or
    /// `option:<value>`.
    pub key: String,
    /// The manifest's own text, in the source language.
    pub text: &'a str,
    /// Characters a translation may have.
    pub max: usize,
    /// The set it must be told apart in: labels a member picks between.
    choice: Option<String>,
}

/// Characters that are drawn as nothing: Unicode's
/// `Default_Ignorable_Code_Point`, and the blank Braille pattern. Two
/// labels apart only by one of them are one label to a member.
fn unseen(character: char) -> bool {
    matches!(character,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}'..='\u{1160}'
        | '\u{17b4}'..='\u{17b5}' | '\u{180b}'..='\u{180f}'
        | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}'
        | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}'
        | '\u{fff0}'..='\u{fff8}' | '\u{1bca0}'..='\u{1bca3}'
        | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
}

/// Whether more than two combining marks follow each other, which draws
/// over the text around them.
fn stacks_marks(text: &str) -> bool {
    let mut run = 0_usize;
    text.chars().any(|character| {
        run = match character.general_category() {
            GeneralCategory::NonspacingMark
            | GeneralCategory::SpacingMark
            | GeneralCategory::EnclosingMark => run + 1,
            _ => 0,
        };
        run > 2
    })
}

/// Whether `character` may be part of a translation: none that is unseen,
/// and no control, format, private-use, unassigned or separator character
/// other than a space.
fn text_char(character: char) -> bool {
    !unseen(character)
        && !matches!(
            character.general_category(),
            GeneralCategory::Control
                | GeneralCategory::Format
                | GeneralCategory::PrivateUse
                | GeneralCategory::Unassigned
                | GeneralCategory::Surrogate
                | GeneralCategory::LineSeparator
                | GeneralCategory::ParagraphSeparator
        )
}

/// Every shipped language is written in Latin letters, so a letter of
/// another script in a translation is there to be mistaken for one.
fn foreign_letter(character: char) -> bool {
    character.is_alphabetic()
        && !matches!(character,
            'a'..='z' | 'A'..='Z' | '\u{aa}' | '\u{ba}'
            | '\u{c0}'..='\u{24f}' | '\u{1e00}'..='\u{1eff}')
}

/// The text as stored, normalised to NFC, or why it is refused.
fn checked_text(text: &str, max: usize) -> Result<String, (&'static str, &'static str)> {
    // Bounded before anything walks it, whatever normalising then does.
    if text.chars().nth(max.saturating_mul(4)).is_some() {
        return Err((TOO_LARGE, "the text is longer than its label may be"));
    }
    let text: String = text.nfc().collect();
    if text.is_empty() {
        return Err((INVALID_TEXT, "the text is empty"));
    }
    if text.trim() != text {
        return Err((INVALID_TEXT, "the text starts or ends with a space"));
    }
    if !text.chars().all(text_char) {
        return Err((
            INVALID_TEXT,
            "the text has a control, invisible, private or unassigned character",
        ));
    }
    if stacks_marks(&text) {
        return Err((
            INVALID_TEXT,
            "the text has more than two combining marks in a row",
        ));
    }
    if text.chars().any(foreign_letter) {
        return Err((
            INVALID_TEXT,
            "the text has a letter the language is not written in",
        ));
    }
    if text.chars().count() > max {
        return Err((TOO_LARGE, "the text is longer than its label may be"));
    }
    Ok(text)
}

/// What two labels share when a member could take one for the other: the
/// text in one case, and its shape, with the Latin look-alikes of UTS #39
/// made one. Accents stay: `avó` and `avô` are two words.
fn looks(label: &str) -> [String; 2] {
    let compatible: String = label.nfkd().collect();
    let shape: String = compatible
        .chars()
        .map(|c| match c {
            'I' | '1' | '|' | '\u{131}' => 'l',
            '0' => 'o',
            other => other,
        })
        .flat_map(char::to_lowercase)
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .replace("rn", "m")
        .replace("vv", "w");
    [compatible.to_lowercase(), shape]
}

fn flatten<'a>(table: &'a toml::Table, prefix: &str, texts: &mut Vec<(String, Option<&'a str>)>) {
    for (key, value) in table {
        let path = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        match value {
            toml::Value::Table(table) => flatten(table, &path, texts),
            toml::Value::String(text) => texts.push((path, Some(text))),
            _ => texts.push((path, None)),
        }
    }
}

impl Manifest {
    /// Every text of the manifest a locale file may translate. The plugin's
    /// name and publisher are not among them (ADR 0042 §9).
    pub fn translatable_texts(&self) -> Vec<TranslatableText<'_>> {
        let mut texts = Texts::default();
        for object in &self.objects {
            let at = format!("objects.{}", object.name);
            let of = Owner(NameKind::Object, &object.name, None);
            texts.add(&at, of, "label", &object.label, LABEL);
            texts.add(&at, of, "plural_label", &object.plural_label, LABEL);
            let name_label = object.name_label.as_deref().unwrap_or(DEFAULT_NAME_LABEL);
            texts.add(&at, of, "name_label", name_label, LABEL);
            texts.maybe(&at, of, object.description.as_deref(), DESCRIPTION);
            for field in &object.fields {
                let at = format!("{at}.fields.{}", field.name);
                let of = Owner(NameKind::Field, &object.name, Some(&field.name));
                texts.choice(&at, of, &field.label, &format!("{}.fields", object.name));
                texts.maybe(&at, of, field.description.as_deref(), DESCRIPTION);
                for option in &field.options {
                    texts.list.push(TranslatableText {
                        path: format!("{at}.options.{}", option.value),
                        kind: of.0,
                        owner: of.1,
                        item: of.2,
                        key: format!("option:{}", option.value),
                        text: &option.label,
                        max: LABEL,
                        choice: Some(at.clone()),
                    });
                }
            }
            for action in &object.quick_actions {
                let at = format!("{at}.quick_actions.{}", action.name);
                let of = Owner(NameKind::QuickAction, &object.name, Some(&action.name));
                texts.choice(&at, of, &action.label, &format!("{}.actions", object.name));
            }
            for action in &object.related_actions {
                let at = format!("{at}.related_actions.{}", action.name);
                let of = Owner(NameKind::RelatedAction, &object.name, Some(&action.name));
                texts.choice(&at, of, &action.label, &format!("{}.related", object.name));
            }
            for rule in &object.validation_rules {
                let at = format!("{at}.validation_rules.{}", rule.name);
                let of = Owner(NameKind::ValidationRule, &object.name, Some(&rule.name));
                let max = objects::MAX_PLUGIN_RULE_MESSAGE;
                texts.add(&at, of, "message", &rule.message, max);
                texts.maybe(&at, of, rule.description.as_deref(), DESCRIPTION);
            }
        }
        for report in &self.reports {
            let at = format!("reports.{}", report.name);
            let of = Owner(NameKind::Report, &report.name, None);
            texts.add(
                &at,
                of,
                "label",
                &report.label,
                crate::reports::MAX_REPORT_LABEL,
            );
            let max = crate::reports::MAX_REPORT_DESCRIPTION;
            texts.maybe(&at, of, report.description.as_deref(), max);
        }
        let of = Owner(NameKind::Manifest, "", None);
        // What a member reads where they turn the plugin on.
        texts.list.push(TranslatableText {
            path: "description".to_owned(),
            kind: of.0,
            owner: of.1,
            item: of.2,
            key: "description".to_owned(),
            text: &self.description,
            max: PLUGIN_DESCRIPTION,
            choice: None,
        });
        for card in &self.dashboard_cards {
            let at = format!("dashboard_cards.{}", card.name);
            texts.add(&at, of, "label", &card.label, crate::cards::MAX_CARD_LABEL);
            let max = crate::cards::MAX_CARD_DESCRIPTION;
            texts.maybe(&at, of, card.description.as_deref(), max);
            if let Some(compare) = &card.compare {
                let at = format!("{at}.compare");
                let max = crate::cards::MAX_COMPARE_LABEL;
                texts.add(&at, of, "label", &compare.label, max);
            }
        }
        for app in &self.apps {
            let at = format!("apps.{}", app.name);
            texts.add(&at, of, "label", &app.label, crate::apps::MAX_APP_LABEL);
            let max = crate::apps::MAX_APP_DESCRIPTION;
            texts.maybe(&at, of, app.description.as_deref(), max);
        }
        for guided in &self.guided_creates {
            let at = format!("guided_creates.{}", guided.name);
            let max = crate::guided::MAX_GUIDED_LABEL;
            texts.add(&at, of, "label", &guided.label, max);
            for step in &guided.steps {
                texts.add(
                    &format!("{at}.steps.{}", step.name),
                    of,
                    "title",
                    &step.title,
                    max,
                );
            }
            for option in &guided.create_options {
                let within = format!("{at}.create_options");
                texts.choice(
                    &format!("{within}.{}", option.name),
                    of,
                    &option.label,
                    &within,
                );
            }
        }
        for theme in &self.themes {
            let max = crate::themes::MAX_THEME_DESCRIPTION;
            let at = format!("themes.{}", theme.name);
            texts.maybe(&at, of, theme.description.as_deref(), max);
        }
        for item in &self.ui.navigation {
            let at = format!("ui.navigation.{}", item.id);
            texts.add(&at, of, "label", &item.label, LABEL);
        }
        for zone in &self.ui.field_zones {
            let at = format!("ui.field_zones.{}.{}", zone.resource, zone.id);
            texts.add(&at, of, "label", &zone.label, LABEL);
        }
        texts.list
    }

    /// The manifest's own `text` at `path` in `language`, or as it is when
    /// the package has no translation of it.
    pub fn translated<'a>(
        &'a self,
        language: Option<Language>,
        path: &str,
        text: &'a str,
    ) -> &'a str {
        self.translations.text(language, path).unwrap_or(text)
    }

    /// Reads a package: `plugin.toml` and its locale files, each with the
    /// language its name gives.
    pub fn parse_package<'f>(
        manifest: &str,
        locales: impl IntoIterator<Item = (&'f str, &'f str)>,
    ) -> Result<Self, crate::ManifestError> {
        let mut manifest = Self::parse_toml(manifest)?;
        let mut translations = BTreeMap::new();
        let mut size = 0_usize;
        for (language, contents) in locales {
            manifest.check_translation_language(language)?;
            size = size.saturating_add(contents.len());
            if size > MAX_TRANSLATIONS_BYTES {
                return Err(TranslationIssue::new(
                    TOO_LARGE,
                    language,
                    "",
                    "the package's translations are over 128 KiB together",
                )
                .into());
            }
            let table: toml::Table = toml::from_str(contents).map_err(|_| {
                TranslationIssue::new(INVALID_FILE, language, "", "the file is not valid TOML")
            })?;
            let mut found = Vec::new();
            flatten(&table, "", &mut found);
            let mut texts = BTreeMap::new();
            for (path, text) in found {
                let twice = || {
                    TranslationIssue::new(UNKNOWN_KEY, language, &path, "the key is given twice")
                };
                let text = text.ok_or_else(|| {
                    TranslationIssue::new(UNKNOWN_KEY, language, &path, "the value is not a text")
                })?;
                if texts.contains_key(&path) {
                    return Err(twice().into());
                }
                texts.insert(path, text.to_owned());
            }
            translations.insert(language.to_owned(), texts);
        }
        manifest.translations = Translations(translations);
        manifest.translations = manifest.checked_translations()?;
        Ok(manifest)
    }

    fn check_translation_language(&self, language: &str) -> Result<(), TranslationIssue> {
        let refused = |reason| TranslationIssue::new(LANGUAGE_NOT_ALLOWED, language, "", reason);
        if language == self.source_language {
            return Err(refused("the manifest itself is in this language"));
        }
        if Language::exact(language).is_none() {
            return Err(refused("the platform does not ship this language"));
        }
        Ok(())
    }

    /// The manifest's source language, checked: one the platform ships, or
    /// its parent.
    pub(crate) fn check_source_language(&self) -> Result<(), TranslationIssue> {
        if Language::exact(&self.source_language).is_some() {
            return Ok(());
        }
        Err(TranslationIssue::new(
            LANGUAGE_NOT_ALLOWED,
            &self.source_language,
            "source_language",
            "the platform does not ship this language",
        ))
    }

    /// The package's translations, each checked against the manifest and
    /// normalised. The installer runs it again on what it is given, since
    /// that may have come from a store rather than from the package.
    pub fn checked_translations(&self) -> Result<Translations, TranslationIssue> {
        if self.translations.is_empty() {
            return Ok(Translations::default());
        }
        let declared = self.translatable_texts();
        let by_path: BTreeMap<&str, &TranslatableText<'_>> = declared
            .iter()
            .map(|text| (text.path.as_str(), text))
            .collect();
        let mut size = 0_usize;
        let mut checked = BTreeMap::new();
        for (language, texts) in &self.translations.0 {
            self.check_translation_language(language)?;
            let mut kept = BTreeMap::new();
            for (path, text) in texts {
                size = size.saturating_add(path.len() + text.len());
                if size > MAX_TRANSLATIONS_BYTES {
                    return Err(TranslationIssue::new(
                        TOO_LARGE,
                        language,
                        "",
                        "the package's translations are over 128 KiB together",
                    ));
                }
                let Some(declared) = by_path.get(path.as_str()) else {
                    return Err(TranslationIssue::new(
                        UNKNOWN_KEY,
                        language,
                        path,
                        "the manifest declares nothing by this key",
                    ));
                };
                let text = checked_text(text, declared.max).map_err(|(code, reason)| {
                    TranslationIssue::new(code, language, path, reason)
                })?;
                kept.insert(path.clone(), text);
            }
            checked.insert(language.clone(), kept);
        }
        let checked = Translations(checked);
        checked.check_told_apart(&declared)?;
        Ok(checked)
    }
}

impl Translations {
    /// Labels a member picks between must not look alike in any language
    /// the package has a file for, with what falls back counted in.
    fn check_told_apart(&self, declared: &[TranslatableText<'_>]) -> Result<(), TranslationIssue> {
        for tag in self.0.keys() {
            let Some(language) = Language::exact(tag) else {
                continue;
            };
            let mut seen: BTreeMap<(&str, usize, String), bool> = BTreeMap::new();
            for text in declared {
                let Some(choice) = text.choice.as_deref() else {
                    continue;
                };
                let translated = self.text(Some(language), &text.path);
                for (way, look) in looks(translated.unwrap_or(text.text))
                    .into_iter()
                    .enumerate()
                {
                    let earlier = seen.insert((choice, way, look), translated.is_some());
                    // Two source labels alike are the manifest's own matter.
                    if earlier.is_some_and(|earlier| earlier || translated.is_some()) {
                        return Err(TranslationIssue::new(
                            LABEL_CONFLICT,
                            tag,
                            &text.path,
                            "the label looks like another one a member picks between",
                        ));
                    }
                }
            }
        }
        Ok(())
    }
}

/// The kind, owner and item of the texts being listed.
#[derive(Clone, Copy)]
struct Owner<'a>(NameKind, &'a str, Option<&'a str>);

#[derive(Default)]
struct Texts<'a> {
    list: Vec<TranslatableText<'a>>,
}

impl<'a> Texts<'a> {
    fn add(&mut self, at: &str, of: Owner<'a>, key: &str, text: &'a str, max: usize) {
        self.list.push(TranslatableText {
            path: format!("{at}.{key}"),
            kind: of.0,
            owner: of.1,
            item: of.2,
            key: key.to_owned(),
            text,
            max,
            choice: None,
        });
    }

    /// A description, when the manifest has one.
    fn maybe(&mut self, at: &str, of: Owner<'a>, text: Option<&'a str>, max: usize) {
        if let Some(text) = text {
            self.add(at, of, "description", text, max);
        }
    }

    /// A label told apart from the others of `choice`.
    fn choice(&mut self, at: &str, of: Owner<'a>, text: &'a str, choice: &str) {
        self.add(at, of, "label", text, LABEL);
        if let Some(added) = self.list.last_mut() {
            added.choice = Some(choice.to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ManifestError;

    const PLUGIN: &str = r#"
manifest_version = 1
id = "acme.work"
name = "Work"
version = "1.0.0"
description = "Work"
runtime = "native"
source_language = "en"
[compatibility]
platform = ">=0.1.0,<0.2.0"

[[objects]]
name = "task"
label = "Task"
plural_label = "Tasks"
key_prefix = "tsk"
[[objects.fields]]
name = "status"
label = "Status"
field_type = "picklist"
options = [{ value = "open", label = "Open" }, { value = "done", label = "Done" }]
[[objects.fields]]
name = "place"
label = "Place"
description = "Where it is"
field_type = "text"
max_length = 80
[[objects.quick_actions]]
name = "finish"
label = "Finish"
[objects.quick_actions.presets]
status = "done"
"#;

    fn read(language: &str, locale: &str) -> Result<Manifest, TranslationIssue> {
        Manifest::parse_package(PLUGIN, [(language, locale)]).map_err(|error| match error {
            ManifestError::Translation(issue) => issue,
            other => panic!("{other}"),
        })
    }

    fn refused(language: &str, locale: &str) -> &'static str {
        read(language, locale).expect_err("refused").code
    }

    #[test]
    fn a_locale_file_gives_the_manifests_labels_in_its_language() {
        let manifest = read(
            "pt",
            r#"
[objects.task]
label = "Tarefa"
name_label = "Nome"
[objects.task.fields.status]
label = "Estado"
options = { open = "Por fazer {x} <b>" }
"#,
        )
        .expect("reads");
        let text = |tag: &str, path: &str| {
            manifest
                .translations
                .text(Language::exact(tag), path)
                .map(str::to_owned)
        };
        assert_eq!(text("pt", "objects.task.label").as_deref(), Some("Tarefa"));
        // pt-PT is served by its parent.
        assert_eq!(
            text("pt-PT", "objects.task.label").as_deref(),
            Some("Tarefa")
        );
        assert_eq!(text("en", "objects.task.label"), None);
        // Braces and angle brackets are text.
        assert_eq!(
            text("pt", "objects.task.fields.status.options.open").as_deref(),
            Some("Por fazer {x} <b>")
        );
        // What is missing falls back.
        assert_eq!(
            manifest.translated(Language::exact("pt"), "objects.task.plural_label", "Tasks"),
            "Tasks"
        );
        // They travel with the manifest through a store.
        let stored = serde_json::to_value(&manifest).expect("writes");
        let again: Manifest = serde_json::from_value(stored).expect("reads");
        assert_eq!(again.translations, manifest.translations);
        assert_eq!(
            again.checked_translations().expect("valid"),
            manifest.translations
        );
    }

    #[test]
    fn only_a_shipped_language_other_than_the_source_is_read() {
        for language in [
            "fr",
            "PT",
            "pt_PT",
            "pt-pt",
            "pt-BR",
            "pt-x-a",
            "pt-u-nu-latn",
            "../pt",
            "en",
        ] {
            assert_eq!(refused(language, ""), LANGUAGE_NOT_ALLOWED, "{language}");
        }
        for source in ["en-x-a", "fr", "de-CH", "xx", "EN"] {
            let odd = PLUGIN.replace(
                "source_language = \"en\"",
                &format!("source_language = \"{source}\""),
            );
            assert!(
                matches!(
                    Manifest::parse_toml(&odd),
                    Err(ManifestError::Translation(issue)) if issue.code == LANGUAGE_NOT_ALLOWED
                ),
                "{source}"
            );
        }
        // Without one, the manifest is in English.
        let unsaid = PLUGIN.replace("source_language = \"en\"", "");
        assert_eq!(
            Manifest::parse_toml(&unsaid)
                .expect("reads")
                .source_language,
            "en"
        );
    }

    #[test]
    fn only_what_the_manifest_declares_can_be_translated() {
        for locale in [
            "name = \"Trabalho\"",
            "[objects.job]\nlabel = \"Trabalho\"",
            "[objects.task.fields.price]\nlabel = \"Valor\"",
            "[objects.task.fields.status.options]\nlost = \"Perdido\"",
            // A field with no help text has none to translate.
            "[objects.task.fields.status]\ndescription = \"Ajuda\"",
            "[objects.task]\nlabel = 3",
            "[objects.task]\nlabel = [\"Tarefa\"]",
        ] {
            assert_eq!(refused("pt", locale), UNKNOWN_KEY, "{locale}");
        }
        assert_eq!(refused("pt", "[objects.task"), INVALID_FILE);
        assert!(matches!(
            Manifest::parse_toml(&format!(
                "{}\n[translations.pt]\n\"objects.task.label\" = \"Tarefa\"\n",
                PLUGIN
            )),
            Err(ManifestError::Translation(issue)) if issue.code == INVALID_FILE
        ));
    }

    #[test]
    fn a_text_is_bounded_and_has_no_hidden_characters() {
        let label = |text: &str| format!("[objects.task]\nlabel = {}", toml::Value::from(text));
        assert!(read("pt", &label(&"á".repeat(80))).is_ok());
        assert_eq!(refused("pt", &label(&"á".repeat(81))), TOO_LARGE);
        assert_eq!(refused("pt", &label(&"a".repeat(90_000))), TOO_LARGE);
        assert_eq!(
            refused("pt", &format!("# {}", "a".repeat(MAX_TRANSLATIONS_BYTES))),
            TOO_LARGE
        );
        for text in [
            "",
            " Tarefa",
            "Tarefa ",
            "Tare\nfa",
            "Tare\u{0}fa",
            "\u{202e}Tarefa",
            "Tare\u{2066}fa",
            "Tare\u{200b}fa",
            "Tare\u{feff}fa",
            "Tare\u{e000}fa",
            "Tare\u{378}fa",
            "Tare\u{2028}fa",
            "T\u{430}refa",
            // Default-ignorable marks, and a blank Braille pattern.
            "Tarefa\u{34f}",
            "Tarefa\u{17b4}",
            "Tarefa\u{180b}",
            "Tarefa\u{180f}",
            "Tarefa\u{fe00}",
            "Tarefa\u{fe0f}",
            "Tarefa\u{e0100}",
            "Tarefa\u{e01ef}",
            "Tarefa\u{2800}",
            "Tarefa\u{115f}",
            "Tarefa\u{3164}",
            "Tarefa\u{ffa0}",
            // Marks stacked over the text around it.
            "Tarefx\u{301}\u{302}\u{303}",
        ] {
            assert_eq!(refused("pt", &label(text)), INVALID_TEXT, "{text:?}");
        }
        assert!(read("pt", &label("Tarefx\u{301}\u{302}")).is_ok());
        // Kept in NFC.
        let manifest = read("pt", &label("Ta\u{301}refa n.º 1 (€)")).expect("reads");
        assert_eq!(
            manifest
                .translations
                .text(Language::exact("pt"), "objects.task.label"),
            Some("Tárefa n.º 1 (€)")
        );
    }

    #[test]
    fn labels_a_member_picks_between_are_told_apart() {
        for locale in [
            // Two values of one picklist.
            "[objects.task.fields.status.options]\nopen = \"Feito\"\ndone = \"feito\"",
            "[objects.task.fields.status.options]\nopen = \"Ida\"\ndone = \"lda\"",
            // With one that falls back to the source.
            "[objects.task.fields.status.options]\nopen = \"DONE\"",
            // Two fields.
            "[objects.task.fields]\nstatus = { label = \"Local\" }\nplace = { label = \"local\" }",
        ] {
            assert_eq!(refused("pt", locale), LABEL_CONFLICT, "{locale}");
        }
        // An accent tells two words apart, and a field may share an
        // action's label.
        assert!(read(
            "pt",
            "[objects.task.fields.status]\nlabel = \"Finish\"\noptions = { open = \"Avó\", done = \"Avô\" }"
        )
        .is_ok());
    }
}
