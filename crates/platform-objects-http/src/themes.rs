//! The themes a workspace offers its members (ADR 0047 §8).
//!
//! Unlike apps or guided creates, a theme grants nothing and reads nothing,
//! so it is not resolved for the member: every member of a workspace is
//! offered the built-in Original and each theme its enabled plugins
//! declare. Each is checked again here, as the shell checks it again when
//! it reads the contributions, so a theme that fails is never offered.

use plugin_contract::themes::{validate_theme, BUILT_IN_THEME};
use plugin_contract::Manifest;
use serde_json::{json, Value};

/// The `themes` block of the UI contributions: the workspace's default and
/// the themes it offers, each as `<plugin>:<name>` with its definition.
pub fn theme_contributions(plugins: &[&Manifest]) -> Value {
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
                    Some(value)
                })
        })
        .collect();
    // Administrators choose the workspace's default in a later slice (ADR
    // 0047 §8, slice 7); until then it is the built-in theme.
    json!({"default": BUILT_IN_THEME, "offered": offered})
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
        let block = theme_contributions(&[&first, &second, &none]);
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
        assert_eq!(theme_contributions(&[])["offered"], serde_json::json!([]));
    }

    #[test]
    fn the_first_party_themes_plugin_offers_tuga_mae_and_avo() {
        let manifest = Manifest::parse_toml(include_str!("../../../plugins/themes/plugin.toml"))
            .expect("the themes plugin");
        let block = theme_contributions(&[&manifest]);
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
                "platform.themes:avo"
            ]
        );
        assert_eq!(block["default"], "original");
    }
}
