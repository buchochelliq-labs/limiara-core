//! The themes a workspace offers its members (ADR 0047 §8).
//!
//! Unlike apps or guided creates, a theme grants nothing and reads nothing,
//! so it is not resolved for the member: every member of a workspace is
//! offered the built-in Original and each theme its enabled plugins
//! declare. Each is checked again here, as the shell checks it again when
//! it reads the contributions, so a theme that fails is never offered.

use plugin_contract::languages::Language;
use plugin_contract::themes::{validate_theme, BUILT_IN_THEME};
use plugin_contract::Manifest;
use serde_json::{json, Value};

/// The `themes` block of the UI contributions: the workspace's default and
/// the themes it offers, each as `<plugin>:<name>` with its definition.
///
/// `chosen` is the default the workspace's administrators chose, if any.
/// It is the default only while the workspace offers it: one whose plugin
/// was disabled, or that now fails the check, falls back to the built-in
/// theme, and comes back if the theme does (§8).
pub fn theme_contributions(
    plugins: &[&Manifest],
    chosen: Option<&str>,
    language: Option<Language>,
) -> Value {
    let offered: Vec<Value> = plugins
        .iter()
        .flat_map(|manifest| {
            manifest
                .themes
                .iter()
                .filter(|theme| validate_theme(theme).is_ok())
                .filter_map(move |theme| {
                    let mut value = serde_json::to_value(theme).ok()?;
                    let object = value.as_object_mut()?;
                    object.insert(
                        "id".into(),
                        Value::String(format!("{}:{}", manifest.id, theme.name)),
                    );
                    object.insert("plugin".into(), Value::String(manifest.id.clone()));
                    // Its name is the same in every language (ADR 0047 §3).
                    if let Some(Value::String(description)) = object.get_mut("description") {
                        let path = format!("themes.{}.description", theme.name);
                        let own = std::mem::take(description);
                        *description = manifest.translated(language, &path, &own).to_owned();
                    }
                    Some(value)
                })
        })
        .collect();
    let default = chosen
        .filter(|chosen| offered.iter().any(|theme| theme["id"] == *chosen))
        .unwrap_or(BUILT_IN_THEME);
    json!({"default": default, "offered": offered})
}

/// What of a `themes` block goes into a host's contributions revision: the
/// themes offered, not the default. The shell rebuilds its pages when the
/// revision changes, so a new default must not change it, or a member's
/// unsaved form would be lost when an administrator chose one. The shell
/// takes a new default without a new revision (review on #417).
pub fn themes_revision_part(themes: &Value) -> Value {
    themes.get("offered").cloned().unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORIGINAL: &str = include_str!("../../../fixtures/themes/original.json");

    fn plugin(id: &str, themes: &[Value]) -> Manifest {
        let mut manifest: Value = serde_json::json!({
            "manifest_version": 1, "id": id, "name": "Themes", "version": "0.1.0",
            "description": "Themes", "runtime": "native",
            "compatibility": {"platform": ">=0.1.0"},
        });
        manifest["themes"] = Value::Array(themes.to_vec());
        serde_json::from_value(manifest).expect("a manifest")
    }

    fn theme(name: &str) -> Value {
        let mut theme: Value = serde_json::from_str(ORIGINAL).expect("original.json");
        theme["name"] = Value::String(name.into());
        theme
    }

    #[test]
    fn offers_each_enabled_plugins_valid_themes_and_names_the_default() {
        let mut failing = theme("faint");
        failing["light"]["line_strong"] = Value::String("#bac1c7".into());
        let first = plugin("platform.themes", &[theme("tuga"), failing]);
        let second = plugin("example.more", &[theme("avo")]);
        let none = plugin("example.none", &[]);
        let block = theme_contributions(&[&first, &second, &none], None, None);
        assert_eq!(block["default"], "original");
        let offered = block["offered"].as_array().expect("a list");
        let ids: Vec<&str> = offered
            .iter()
            .filter_map(|theme| theme["id"].as_str())
            .collect();
        // The failing theme is left out; the others keep their order.
        assert_eq!(ids, ["platform.themes:tuga", "example.more:avo"]);
        assert_eq!(offered[0]["plugin"], "platform.themes");
        assert_eq!(offered[0]["label"], "Original");
        assert_eq!(offered[0]["dark"]["primary"], "#f8e3b8");
        assert_eq!(
            theme_contributions(&[], None, None)["offered"],
            serde_json::json!([])
        );
    }

    #[test]
    fn a_new_default_leaves_the_revision_part_as_it_was() {
        let plugin = plugin("platform.themes", &[theme("tuga")]);
        let original = theme_contributions(&[&plugin], None, None);
        let tuga = theme_contributions(&[&plugin], Some("platform.themes:tuga"), None);
        assert_ne!(original, tuga);
        assert_eq!(themes_revision_part(&original), themes_revision_part(&tuga));
        // What is offered is part of it.
        assert_ne!(
            themes_revision_part(&original),
            themes_revision_part(&theme_contributions(&[], None, None))
        );
    }

    #[test]
    fn the_default_is_the_workspaces_choice_while_it_is_offered() {
        let mut failing = theme("faint");
        failing["light"]["line_strong"] = Value::String("#bac1c7".into());
        let plugin = plugin("platform.themes", &[theme("tuga"), failing]);
        let default = |plugins: &[&Manifest], chosen| {
            theme_contributions(plugins, chosen, None)["default"].clone()
        };
        assert_eq!(default(&[&plugin], None), "original");
        assert_eq!(
            default(&[&plugin], Some("platform.themes:tuga")),
            "platform.themes:tuga"
        );
        assert_eq!(default(&[&plugin], Some("original")), "original");
        // Its plugin is disabled, it is unknown, or it fails the check.
        assert_eq!(default(&[], Some("platform.themes:tuga")), "original");
        assert_eq!(default(&[&plugin], Some("platform.themes:mae")), "original");
        assert_eq!(
            default(&[&plugin], Some("platform.themes:faint")),
            "original"
        );
    }

    #[test]
    fn the_first_party_themes_plugin_offers_its_six_themes() {
        let manifest = Manifest::parse_toml(include_str!("../../../plugins/themes/plugin.toml"))
            .expect("the themes plugin");
        let block = theme_contributions(&[&manifest], None, None);
        let ids: Vec<&str> = block["offered"]
            .as_array()
            .expect("a list")
            .iter()
            .filter_map(|theme| theme["id"].as_str())
            .collect();
        assert_eq!(
            ids,
            [
                "platform.themes:tuga",
                "platform.themes:mae",
                "platform.themes:avo",
                "platform.themes:hi_vis",
                "platform.themes:azulejo",
                "platform.themes:night_shift"
            ]
        );
        assert_eq!(block["default"], "original");
    }
}
