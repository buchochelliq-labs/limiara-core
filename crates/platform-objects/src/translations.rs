//! Labels in the member's language (ADR 0042 §4).
//!
//! A definition's own label is in its source language. The workspace keeps
//! what a plugin's package gives in other languages in
//! `metadata_translations`, and a transaction opened for a request in one
//! of them ([`ObjectTx::speak`]) returns every definition with its labels
//! already in it: the language's own text, then its parent's, then the
//! source. Resolution happens in the store's transaction, so every surface
//! that shows a label shows the same one, and nothing is kept between
//! requests that could mix two languages.
//!
//! API names never change with the language. A translation is read only for
//! a definition the caller reads, by the same rules as without one, so it
//! can show nothing the source label would not have.
//!
//! What is written is always the source: taking the metadata lock turns a
//! transaction back to it ([`ObjectTx::lock_metadata`]), and the stores
//! refuse to write a definition from a transaction that speaks a language.
//!
//! Translations are written by the plugin installer alone. What a plugin
//! declares outside the engine's own definitions (apps, cards, guided
//! creates) is resolved from its manifest, where its source labels are.

use crate::events::Change;
use crate::service::{MutationContext, ObjectService};
use crate::{
    FieldDefinition, ObjectDefinition, ObjectError, ObjectTx, QuickAction, QuickActionKind,
    RelatedAction, Report, ValidationRule,
};
use plugin_contract::languages::Language;
use plugin_contract::translations::{NameKind, Translations};
use plugin_contract::Manifest;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use uuid::Uuid;

/// One label in one language, as a plugin's package gives it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct MetadataTranslation {
    /// `object`, `field`, `quick_action`, `related_action`,
    /// `validation_rule` or `report`.
    pub kind: String,
    /// The object's or report's API name; for the others, the object's and
    /// theirs with `#` between.
    pub target: String,
    /// `label`, `plural_label`, `name_label`, `description`, `message` or
    /// `option:<value>`.
    pub key: String,
    pub language: String,
    pub plugin_id: String,
    pub plugin_version: String,
    /// The label in the source language the text was made for.
    pub source_text: String,
    pub text: String,
}

fn part(object: &str, item: &str) -> String {
    format!("{object}#{item}")
}

/// A workspace's labels in one language.
#[derive(Debug, Default)]
pub struct LabelBook {
    /// By kind and target, then key: the label it is for, and the text.
    texts: HashMap<(String, String), HashMap<String, (String, String)>>,
    /// The API names of the workspace's objects.
    objects: HashMap<Uuid, String>,
}

impl LabelBook {
    /// The labels of `language` among `rows`: for each, the nearest in the
    /// language's chain.
    pub(crate) fn new(
        language: Language,
        rows: Vec<MetadataTranslation>,
        objects: HashMap<Uuid, String>,
    ) -> Self {
        let chain = language.chain();
        let mut found: Vec<(usize, MetadataTranslation)> = rows
            .into_iter()
            .filter_map(|row| {
                let nearness = chain.iter().position(|tag| *tag == row.language)?;
                Some((nearness, row))
            })
            .collect();
        // The nearest is written last, over the others.
        found.sort_by_key(|(nearness, _)| std::cmp::Reverse(*nearness));
        let mut texts: HashMap<(String, String), HashMap<String, (String, String)>> =
            HashMap::new();
        for (_, row) in found {
            texts
                .entry((row.kind, row.target))
                .or_default()
                .insert(row.key, (row.source_text, row.text));
        }
        Self { texts, objects }
    }

    fn of(&self, kind: &str, target: String) -> Option<&HashMap<String, (String, String)>> {
        self.texts.get(&(kind.to_owned(), target))
    }

    /// The plural label of the object `api_name`, read without the rest of
    /// its definition.
    pub(crate) fn plural(&self, api_name: &str, label: &mut String) {
        if let Some(texts) = self.of("object", api_name.to_owned()) {
            say(texts, "plural_label", label);
        }
    }

    pub(crate) fn object(&self, object: &mut ObjectDefinition) {
        if let Some(texts) = self.of("object", object.api_name.clone()) {
            say(texts, "label", &mut object.label);
            say(texts, "plural_label", &mut object.plural_label);
            say(texts, "name_label", &mut object.name_label);
            say_some(texts, "description", &mut object.description);
        }
        let api_name = object.api_name.clone();
        for field in &mut object.fields {
            self.field_of(&api_name, field);
        }
    }

    pub(crate) fn field(&self, field: &mut FieldDefinition) {
        if let Some(object) = self.objects.get(&field.object_id) {
            self.field_of(object, field);
        }
    }

    fn field_of(&self, object: &str, field: &mut FieldDefinition) {
        let Some(texts) = self.of("field", part(object, &field.api_name)) else {
            return;
        };
        say(texts, "label", &mut field.label);
        say_some(texts, "description", &mut field.description);
        for option in &mut field.options {
            say(
                texts,
                &format!("option:{}", option.value),
                &mut option.label,
            );
        }
    }

    pub(crate) fn rule(&self, rule: &mut ValidationRule) {
        let texts = rule
            .owner_plugin
            .as_ref()
            .and_then(|_| self.objects.get(&rule.object_id))
            .and_then(|object| self.of("validation_rule", part(object, &rule.name)));
        if let Some(texts) = texts {
            say(texts, "message", &mut rule.message);
            say_some(texts, "description", &mut rule.description);
        }
    }

    pub(crate) fn quick_action(&self, action: &mut QuickAction) {
        // A plugin's own action, or the copy of an action it offers to the
        // objects its records may be about, which is the workspace's.
        let texts = if action.owner_plugin.is_some() {
            self.objects
                .get(&action.object_id)
                .and_then(|object| self.of("quick_action", part(object, &action.name)))
        } else if action.kind == QuickActionKind::Create {
            action
                .target_object_id
                .and_then(|target| self.objects.get(&target))
                .and_then(|object| self.of("related_action", part(object, &action.name)))
        } else {
            None
        };
        if let Some(texts) = texts {
            say(texts, "label", &mut action.label);
        }
    }

    pub(crate) fn related_action(&self, action: &mut RelatedAction) {
        let texts = self
            .objects
            .get(&action.object_id)
            .and_then(|object| self.of("related_action", part(object, &action.name)));
        if let Some(texts) = texts {
            say(texts, "label", &mut action.label);
        }
    }

    pub(crate) fn report(&self, report: &mut Report) {
        let texts = report
            .owner_plugin
            .as_ref()
            .zip(report.plugin_report.as_ref())
            .and_then(|(plugin, name)| self.of("report", format!("{plugin}:{name}")));
        if let Some(texts) = texts {
            say(texts, "label", &mut report.name);
            say_some(texts, "description", &mut report.description);
        }
    }
}

/// Puts the text for `key` in place of the label it was made for.
fn say(texts: &HashMap<String, (String, String)>, key: &str, label: &mut String) {
    if let Some((source, text)) = texts.get(key) {
        if source == label {
            label.clone_from(text);
        }
    }
}

fn say_some(texts: &HashMap<String, (String, String)>, key: &str, label: &mut Option<String>) {
    if let Some(label) = label {
        say(texts, key, label);
    }
}

/// A label a form sent back: the definition's own when it is the one the
/// form was shown for it, so saving a form in another language never
/// writes a translation over the source.
pub(crate) fn unspoken(sent: &mut String, shown: &str, own: &str) {
    if sent.trim() == shown.trim() {
        own.clone_into(sent);
    }
}

pub(crate) fn unspoken_some(
    sent: &mut Option<String>,
    shown: Option<&String>,
    own: Option<&String>,
) {
    if let (Some(sent), Some(shown), Some(own)) = (sent, shown, own) {
        unspoken(sent, shown, own);
    }
}

/// The language a store's transaction gives labels in.
#[derive(Debug, Clone, Default)]
pub(crate) enum Spoken {
    /// The definitions' own, as they are stored.
    #[default]
    Source,
    /// Not read yet.
    Language(Language),
    Read(Arc<LabelBook>),
}

impl Spoken {
    pub(crate) fn new(language: Option<Language>) -> Self {
        language.map_or(Self::Source, Self::Language)
    }

    /// Refuses to write a definition whose labels may be translations.
    pub(crate) fn check_writes_source(&self) -> Result<(), ObjectError> {
        match self {
            Self::Source => Ok(()),
            _ => Err(ObjectError::Invariant),
        }
    }
}

/// Every text of `translations`, checked against `manifest`, that the
/// store keeps.
pub(crate) fn declared_translations(
    manifest: &Manifest,
    translations: &Translations,
) -> Vec<MetadataTranslation> {
    let texts = manifest.translatable_texts();
    let mut rows = Vec::new();
    for (language, translated) in translations.languages() {
        for text in &texts {
            let kind = match text.kind {
                NameKind::Object => "object",
                NameKind::Field => "field",
                NameKind::QuickAction => "quick_action",
                NameKind::RelatedAction => "related_action",
                NameKind::ValidationRule => "validation_rule",
                NameKind::Report => "report",
                NameKind::Manifest => continue,
            };
            let Some(translation) = translated.get(&text.path) else {
                continue;
            };
            let owner = format!("{}:{}", manifest.id, text.owner);
            let target = match (text.kind, text.item) {
                (NameKind::Field, Some(item)) => part(&owner, &format!("{}:{item}", manifest.id)),
                (_, Some(item)) => part(&owner, item),
                (_, None) => owner,
            };
            rows.push(MetadataTranslation {
                kind: kind.to_owned(),
                target,
                key: text.key.clone(),
                language: language.to_owned(),
                plugin_id: manifest.id.clone(),
                plugin_version: manifest.version.to_string(),
                // As the engine stores the label.
                source_text: text.text.trim().to_owned(),
                text: translation.clone(),
            });
        }
    }
    rows.sort();
    rows
}

impl ObjectService {
    /// A text only the plugin's manifest holds, at the key `path` of its
    /// locale files, in the language this engine speaks.
    pub(crate) fn manifest_text(&self, manifest: &Manifest, path: &str, text: &str) -> String {
        manifest
            .translated(self.language(), path, text)
            .trim()
            .to_owned()
    }

    /// `definition` with its labels in the language this engine speaks: a
    /// change to a definition returns it as it is stored.
    async fn in_language<T: Send>(
        &self,
        mut definition: T,
        say: fn(&LabelBook, &mut T),
    ) -> Result<T, ObjectError> {
        if self.language().is_some() {
            let mut tx = self.begin_read().await?;
            if let Some(book) = tx.label_book().await? {
                say(&book, &mut definition);
            }
            tx.commit().await?;
        }
        Ok(definition)
    }

    /// An object this engine changed, in the language it speaks.
    pub async fn spoken_object(
        &self,
        object: ObjectDefinition,
    ) -> Result<ObjectDefinition, ObjectError> {
        self.in_language(object, LabelBook::object).await
    }

    /// A field this engine changed, in the language it speaks.
    pub async fn spoken_field(
        &self,
        field: FieldDefinition,
    ) -> Result<FieldDefinition, ObjectError> {
        self.in_language(field, LabelBook::field).await
    }

    /// A validation rule this engine changed, in the language it speaks.
    pub async fn spoken_rule(&self, rule: ValidationRule) -> Result<ValidationRule, ObjectError> {
        self.in_language(rule, LabelBook::rule).await
    }

    /// A quick action this engine changed, in the language it speaks.
    pub async fn spoken_quick_action(
        &self,
        action: QuickAction,
    ) -> Result<QuickAction, ObjectError> {
        self.in_language(action, LabelBook::quick_action).await
    }

    /// A report this engine changed, in the language it speaks.
    pub async fn spoken_report(&self, report: Report) -> Result<Report, ObjectError> {
        self.in_language(report, LabelBook::report).await
    }

    /// Replaces the translations the workspace has of the plugin's labels
    /// with those its package gives (ADR 0042 §4), when they differ. The
    /// caller holds the metadata lock and has checked the manifest's.
    pub(crate) async fn put_plugin_translations(
        &self,
        tx: &mut dyn ObjectTx,
        plugin_id: &str,
        rows: &[MetadataTranslation],
        context: MutationContext,
    ) -> Result<(), ObjectError> {
        let mut held = tx.plugin_translations(Some(plugin_id)).await?;
        held.sort();
        if held == rows {
            return Ok(());
        }
        tx.replace_plugin_translations(Some(plugin_id), rows)
            .await?;
        let mut languages: BTreeMap<&str, usize> = BTreeMap::new();
        for row in rows {
            *languages.entry(&row.language).or_default() += 1;
        }
        self.record_change(
            tx,
            context,
            Change::TranslationsReplaced(plugin_id, &languages),
        )
        .await
    }

    /// Removes the translations of an uninstalled plugin's labels. Its
    /// definitions and records stay, out of service, and installing it
    /// again brings the translations of that version. Idempotent.
    pub async fn remove_plugin_translations(
        &self,
        plugin_id: &str,
        context: MutationContext,
    ) -> Result<(), ObjectError> {
        self.require_installer(plugin_id)?;
        let mut tx = self.begin().await?;
        tx.lock_metadata().await?;
        self.put_plugin_translations(tx.as_mut(), plugin_id, &[], context)
            .await?;
        tx.commit().await
    }

    /// Gives a synced device the labels its app carries for the plugins of
    /// `manifests`, so that it shows them in the member's language offline.
    /// The definitions themselves are the server's: a label the server has
    /// since changed is shown as the server gives it, and an object the
    /// member may not read is not made readable by its name.
    pub async fn put_carried_translations(
        &self,
        manifests: &[Manifest],
    ) -> Result<(), ObjectError> {
        if !self.is_replica() {
            return Err(ObjectError::PermissionDenied);
        }
        let mut rows = Vec::new();
        for manifest in manifests {
            let checked = manifest
                .checked_translations()
                .map_err(|issue| ObjectError::invalid(issue.key, issue.code, issue.reason))?;
            rows.extend(declared_translations(manifest, &checked));
        }
        rows.sort();
        let mut tx = self.begin_source().await?;
        let mut held = tx.plugin_translations(None).await?;
        held.sort();
        if held != rows {
            tx.replace_plugin_translations(None, &rows).await?;
        }
        tx.commit().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(kind: &str, target: &str, key: &str, language: &str, text: &str) -> MetadataTranslation {
        MetadataTranslation {
            kind: kind.into(),
            target: target.into(),
            key: key.into(),
            language: language.into(),
            plugin_id: "example.deliveries".into(),
            plugin_version: "0.1.0".into(),
            source_text: "Leads".into(),
            text: text.into(),
        }
    }

    #[test]
    fn the_nearest_language_wins_whatever_order_the_rows_come_in() {
        let near = row("object", "a:b", "plural_label", "pt-PT", "near");
        let far = row("object", "a:b", "plural_label", "pt", "far");
        for rows in [[near.clone(), far.clone()], [far, near]] {
            for (language, expected) in [("pt-PT", "near"), ("pt", "far"), ("en", "Leads")] {
                let language = Language::exact(language).expect("shipped");
                let book = LabelBook::new(language, rows.to_vec(), HashMap::new());
                let mut label = "Leads".to_owned();
                book.plural("a:b", &mut label);
                assert_eq!(label, expected);
            }
        }
    }

    #[test]
    fn a_label_changed_since_keeps_its_own_words() {
        let rows = vec![row("object", "a:b", "plural_label", "pt", "far")];
        let book = LabelBook::new(
            Language::exact("pt").expect("shipped"),
            rows,
            HashMap::new(),
        );
        let mut label = "Prospects".to_owned();
        book.plural("a:b", &mut label);
        assert_eq!(label, "Prospects");
    }
}
