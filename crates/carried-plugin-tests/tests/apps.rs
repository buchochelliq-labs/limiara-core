//! What the engine and the apps must agree on, read from the apps' own files.
//! They need no store.

use plugin_contract::languages::Language;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[test]
fn the_shipped_languages_are_the_shells() {
    let shell: serde_json::Value = serde_json::from_str(include_str!(
        "../../../apps/web/src/locales/catalogues.json"
    ))
    .expect("the shell's list");
    let catalogues = shell["catalogues"].as_object().expect("catalogues");
    assert_eq!(
        Language::shipped()
            .map(Language::as_str)
            .collect::<Vec<_>>(),
        catalogues.keys().map(String::as_str).collect::<Vec<_>>()
    );
    for language in Language::shipped() {
        // The shell's chain, without the source language at its end.
        let mut chain = vec![language.as_str()];
        while let Some(parent) = catalogues[chain[chain.len() - 1]]["parent"]
            .as_str()
            .filter(|parent| Some(*parent) != shell["source"].as_str())
        {
            chain.push(parent);
        }
        assert_eq!(language.chain(), chain);
    }
}

#[test]
fn the_web_host_defines_the_shared_components() {
    let shared: serde_json::Value =
        serde_json::from_str(include_str!("../../../fixtures/ui/host-components.json"))
            .expect("the shared list");
    let shared: BTreeSet<&str> = shared["components"]
        .as_array()
        .expect("components")
        .iter()
        .filter_map(serde_json::Value::as_str)
        .collect();
    let registry = include_str!("../../../apps/web/src/plugin-ui/renderer/hostComponents.tsx");
    let web: BTreeSet<&str> = registry
        .split("define({id: '")
        .skip(1)
        .filter_map(|rest| rest.split('\'').next())
        .collect();
    assert_eq!(
        shared, web,
        "update host-components.json and HOST_COMPONENTS"
    );
}

/// The feature that lets an engine create such a field is for tests, and for
/// development builds of the app shell, which name it one by one: it is in no
/// default, no dependency turns it on, and a release build with it does not
/// compile.
#[test]
fn no_app_turns_file_fields_on() {
    fn manifests(directory: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(directory).expect("directory") {
            let path = entry.expect("entry").path();
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if path.is_dir() && !matches!(&*name, "target" | "node_modules" | "gen") {
                manifests(&path, found);
            } else if name == "Cargo.toml" {
                found.push(path);
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut found = vec![root.join("Cargo.toml")];
    for directory in ["crates", "plugins", "apps"] {
        manifests(&root.join(directory), &mut found);
    }
    assert!(found.len() > 20, "the manifests are where they were");
    let mut named = 0;
    for path in found {
        let mut section = String::new();
        for line in std::fs::read_to_string(&path).expect("manifest").lines() {
            let line = line.split('#').next().unwrap_or_default().trim();
            if line.starts_with('[') {
                section = line.to_owned();
            } else if line.contains("file-fields") {
                named += 1;
                let feature = [
                    ("platform-objects", "file-fields = []"),
                    (
                        "platform-device",
                        "file-fields = [\"platform-objects/file-fields\"]",
                    ),
                    (
                        "src-tauri",
                        "development-file-fields = [\"platform-device/file-fields\"]",
                    ),
                ];
                let of = path.parent().and_then(Path::file_name);
                assert!(
                    section == "[dev-dependencies]"
                        || (section == "[features]"
                            && feature.iter().any(|(owner, declared)| {
                                of == Some(owner.as_ref()) && line == *declared
                            })),
                    "{}: {section} {line}",
                    path.display()
                );
            }
        }
    }
    assert!(named >= 2, "the feature is still called that");
    let device = std::fs::read_to_string(root.join("crates/platform-device/src/lib.rs"))
        .expect("the device crate");
    assert!(
        device.contains(
            "#[cfg(all(feature = \"file-fields\", not(debug_assertions)))]\ncompile_error!("
        ),
        "a release build with the feature does not compile"
    );
    let release = std::fs::read_to_string(root.join(".github/workflows/testflight.yml"))
        .expect("the release workflow");
    for word in ["file-fields", "--features", "--mode", "build:development"] {
        assert!(!release.contains(word), "a release names no such build");
    }
}
