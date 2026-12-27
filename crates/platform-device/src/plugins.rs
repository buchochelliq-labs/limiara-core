//! The first-party plugins a local workspace can enable (ADR 0024,
//! "Standalone workspaces", later slice 1).
//!
//! A local workspace has no plugin registry: the app carries these
//! manifests, and a plugin is enabled when its objects are in service in
//! the workspace's file. Only manifest-declared engine objects come to the
//! device; a plugin's own routes, worker and migrations do not, and the
//! bridge's allow-list is unchanged, so a plugin's records go through the
//! same engine routes, checks and evidence as the workspace's own objects.

use platform_objects::{MutationContext, ObjectCaller, ObjectError, ObjectService, ObjectStore};
use plugin_contract::Manifest;
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};
use uuid::Uuid;

/// The package in `plugins/<directory>`, with its Portuguese.
macro_rules! carried_package {
    ($directory:literal) => {
        Package {
            manifest: include_str!(concat!("../../../plugins/", $directory, "/plugin.toml")),
            locales: &[(
                "pt",
                include_str!(concat!("../../../plugins/", $directory, "/locales/pt.toml")),
            )],
        }
    };
}

/// The plugins a local workspace can enable, in the order they are
/// installed: those another plugin optionally uses come first, so its
/// fields allow their objects as soon as both are in service.
const BUNDLED: [Package; 5] = [
    carried_package!("sales"),
    carried_package!("contacts"),
    carried_package!("field-service"),
    carried_package!("activities"),
    // Themes only (ADR 0047 §10): no objects, so enabled from the
    // workspace's own list rather than by objects in service.
    carried_package!("themes"),
];

/// A carried package: its `plugin.toml`, and its locale files by language.
struct Package {
    manifest: &'static str,
    locales: &'static [(&'static str, &'static str)],
}

/// A plugin the app carries, and whether the open workspace has it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LocalPlugin {
    pub id: String,
    pub name: String,
    pub description: String,
    /// The description in each other language the plugin gives it in.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub descriptions: BTreeMap<String, String>,
    pub enabled: bool,
}

impl LocalPlugin {
    fn of(manifest: Manifest, enabled: bool) -> Self {
        Self {
            descriptions: manifest
                .translations
                .languages()
                .filter_map(|(language, texts)| {
                    Some((language.to_owned(), texts.get("description")?.clone()))
                })
                .collect(),
            id: manifest.id,
            name: manifest.name,
            description: manifest.description,
            enabled,
        }
    }
}

/// The carried manifests, in installation order. They are part of the app,
/// so one that does not parse is a build mistake, which a test catches.
fn manifests() -> Vec<Manifest> {
    static MANIFESTS: OnceLock<Vec<Manifest>> = OnceLock::new();
    MANIFESTS
        .get_or_init(|| {
            BUNDLED
                .iter()
                .filter_map(|package| {
                    Manifest::parse_package(package.manifest, package.locales.iter().copied()).ok()
                })
                .collect()
        })
        .clone()
}

/// The carried manifests, for the apps they declare (ADR 0041 §6). The
/// engine offers a plugin's apps only while its objects are in service,
/// so a plugin the workspace has not enabled contributes none. A plugin
/// with no objects can never be enabled on the device, so it is left out:
/// the engine would otherwise treat it as always serving.
pub(crate) fn bundled_manifests() -> Vec<Manifest> {
    with_objects(manifests())
}

fn with_objects(manifests: Vec<Manifest>) -> Vec<Manifest> {
    manifests
        .into_iter()
        .filter(|manifest| !manifest.objects.is_empty())
        .collect()
}

/// The plugins the app carries, as a new workspace would start: none
/// enabled.
pub fn carried() -> Vec<LocalPlugin> {
    manifests()
        .into_iter()
        .map(|manifest| LocalPlugin::of(manifest, false))
        .collect()
}

/// The ids of the plugins a local workspace can enable.
pub fn bundled_ids() -> Vec<String> {
    manifests()
        .into_iter()
        .map(|manifest| manifest.id)
        .collect()
}

fn installer(
    store: &Arc<dyn ObjectStore>,
    workspace: Uuid,
    owner: Uuid,
    plugin: &str,
) -> ObjectService {
    ObjectService::new(
        store.clone(),
        ObjectCaller::plugin_installer(workspace, owner, plugin),
    )
    .with_client_ids()
}

/// The carried plugins without objects that `enabled` names, for the themes
/// they declare (ADR 0047 §8). A plugin with objects is enabled when they
/// are in service; one without has nothing to put in service, so the
/// workspace keeps a list of those it enabled.
pub fn enabled_objectless(enabled: &[String]) -> Vec<Manifest> {
    manifests()
        .into_iter()
        .filter(|manifest| manifest.objects.is_empty() && enabled.contains(&manifest.id))
        .collect()
}

/// The names of the carried plugins without objects that `enabled` leaves
/// out. No backup holds that list, so they are off after a restore; one
/// with objects comes back as it was, with them.
pub fn objectless_off(enabled: &[String]) -> Vec<String> {
    manifests()
        .into_iter()
        .filter(|manifest| manifest.objects.is_empty() && !enabled.contains(&manifest.id))
        .map(|manifest| manifest.name)
        .collect()
}

/// Every carried plugin, with whether it is enabled in the workspace;
/// `objectless` lists the plugins without objects the workspace enabled.
pub async fn list(
    store: &Arc<dyn ObjectStore>,
    workspace: Uuid,
    owner: Uuid,
    objectless: &[String],
) -> Result<Vec<LocalPlugin>, ObjectError> {
    let mut plugins = Vec::new();
    for manifest in manifests() {
        let enabled = if manifest.objects.is_empty() {
            objectless.contains(&manifest.id)
        } else {
            installer(store, workspace, owner, &manifest.id)
                .plugin_objects_in_service(&manifest.id)
                .await?
        };
        plugins.push(LocalPlugin::of(manifest, enabled));
    }
    Ok(plugins)
}

/// Enables or disables carried plugins in the workspace, in installation
/// order whatever order `changes` names them in. Enabling installs or
/// upgrades the plugin's objects, wakes those its manifest marks dormant
/// (a local workspace has no earlier data for them to wait for) and brings
/// them into service; disabling takes them out of service, keeping their
/// records. Both are idempotent. A plugin without objects is enabled or
/// disabled in `objectless`, the workspace's list, which the caller keeps.
/// `None` for a plugin the app does not carry.
pub async fn set(
    store: &Arc<dyn ObjectStore>,
    workspace: Uuid,
    owner: Uuid,
    changes: &[(String, bool)],
    objectless: &mut Vec<String>,
) -> Result<Option<()>, ObjectError> {
    let manifests = manifests();
    if changes
        .iter()
        .any(|(id, _)| !manifests.iter().any(|manifest| &manifest.id == id))
    {
        return Ok(None);
    }
    for manifest in &manifests {
        let Some((_, enabled)) = changes.iter().find(|(id, _)| *id == manifest.id) else {
            continue;
        };
        if manifest.objects.is_empty() {
            objectless.retain(|id| id != &manifest.id);
            if *enabled {
                objectless.push(manifest.id.clone());
            }
            continue;
        }
        let engine = installer(store, workspace, owner, &manifest.id);
        let context = MutationContext::new(Uuid::now_v7());
        if *enabled {
            enable(&engine, manifest, context).await?;
        } else {
            engine.suspend_plugin_objects(&manifest.id, context).await?;
        }
    }
    Ok(Some(()))
}

/// Brings the open workspace's enabled carried plugins up to the manifests
/// this app carries, as enabling them again would: a newer app's fields,
/// options and objects are installed, and nothing the workspace changed
/// is undone. Plugins it has not enabled are left alone. Idempotent, so it
/// runs each time a local workspace is opened.
pub async fn upgrade(
    store: &Arc<dyn ObjectStore>,
    workspace: Uuid,
    owner: Uuid,
) -> Result<(), ObjectError> {
    upgrade_with(&manifests(), store, workspace, owner).await
}

async fn upgrade_with(
    manifests: &[Manifest],
    store: &Arc<dyn ObjectStore>,
    workspace: Uuid,
    owner: Uuid,
) -> Result<(), ObjectError> {
    for manifest in manifests
        .iter()
        .filter(|manifest| !manifest.objects.is_empty())
    {
        let engine = installer(store, workspace, owner, &manifest.id);
        if engine.plugin_objects_in_service(&manifest.id).await? {
            enable(&engine, manifest, MutationContext::new(Uuid::now_v7())).await?;
        }
    }
    Ok(())
}

/// Installs or upgrades a plugin's objects, wakes those its manifest marks
/// dormant (a local workspace has no earlier data for them to wait for) and
/// brings them into service.
async fn enable(
    engine: &ObjectService,
    manifest: &Manifest,
    context: MutationContext,
) -> Result<(), ObjectError> {
    engine.install_plugin_objects(manifest, context).await?;
    engine.resume_plugin_objects(&manifest.id, context).await?;
    // App items naming a dependency's object or report the workspace
    // lacks are never shown (ADR 0041 §6); say which.
    for issue in engine.check_plugin_apps(manifest).await? {
        tracing::warn!(plugin_id = %manifest.id, app = %issue.app, item = %issue.item, code = issue.code, "plugin app item unresolved");
    }
    // So are what its guided creates name of a dependency (ADR 0046 §8).
    for issue in engine.check_plugin_guided_creates(manifest).await? {
        tracing::warn!(plugin_id = %manifest.id, guided_create = %issue.guided_create, item = %issue.item, code = issue.code, "plugin guided create item unresolved");
    }
    let dormant: Vec<String> = manifest
        .objects
        .iter()
        .filter(|object| object.dormant)
        .map(|object| format!("{}:{}", manifest.id, object.name))
        .collect();
    if !dormant.is_empty() {
        let names: Vec<&str> = dormant.iter().map(String::as_str).collect();
        engine
            .wake_plugin_objects(&manifest.id, &names, context)
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plugin_without_objects_contributes_no_apps() {
        let mut manifests = manifests();
        // The themes plugin is carried without objects, so it is left out.
        let carried = manifests
            .iter()
            .filter(|manifest| !manifest.objects.is_empty())
            .count();
        assert_eq!(carried, manifests.len() - 1);
        let mut objectless = manifests[0].clone();
        objectless.id = "platform.objectless".into();
        objectless.objects.clear();
        manifests.push(objectless);
        let kept = with_objects(manifests);
        assert_eq!(kept.len(), carried);
        assert!(kept
            .iter()
            .all(|manifest| manifest.id != "platform.objectless"));
    }

    #[test]
    fn every_carried_manifest_parses_and_declares_objects_or_themes() {
        assert_eq!(manifests().len(), BUNDLED.len());
        for manifest in manifests() {
            assert!(
                !manifest.objects.is_empty() || !manifest.themes.is_empty(),
                "{} declares neither objects nor themes",
                manifest.id
            );
        }
    }

    /// No name of a first-party plugin is left in English for a Portuguese
    /// member (ADR 0042 §4). A new label fails here until
    /// `plugins/<plugin>/locales/pt.toml` has it.
    #[test]
    fn every_name_of_the_carried_plugins_is_given_in_portuguese() {
        // Words Portuguese shares with English.
        const SAME: [&str; 2] = ["Normal", "Web"];
        for (package, manifest) in BUNDLED.iter().zip(manifests()) {
            let read = Manifest::parse_package(package.manifest, package.locales.iter().copied());
            assert!(read.is_ok(), "{}", read.expect_err("refused"));
            let missing: Vec<String> = manifest
                .translatable_texts()
                .iter()
                .filter(|text| {
                    match manifest.translations.text(
                        plugin_contract::languages::Language::exact("pt"),
                        &text.path,
                    ) {
                        Some(portuguese) => portuguese == text.text && !SAME.contains(&portuguese),
                        None => true,
                    }
                })
                .map(|text| text.path.clone())
                .collect();
            assert_eq!(missing, Vec::<String>::new(), "{}", manifest.id);
            // A member reads these: they name no design document.
            for text in manifest.translatable_texts() {
                assert!(!text.text.contains("ADR "), "{}", text.text);
            }
        }
    }

    /// The request's fields, as the workspace has them.
    async fn request_fields(
        store: &Arc<dyn ObjectStore>,
        workspace: Uuid,
        owner: Uuid,
    ) -> Vec<String> {
        let admin = ObjectCaller::new(
            workspace,
            owner,
            [platform_objects::OBJECTS_MANAGE_PERMISSION.to_owned()].into(),
            Vec::new(),
        );
        let (request, _) = ObjectService::new(store.clone(), admin)
            .describe("platform.fieldservice:request")
            .await
            .expect("the request object");
        request
            .fields
            .into_iter()
            .map(|field| field.api_name)
            .collect()
    }

    #[tokio::test]
    async fn opening_brings_enabled_plugins_up_to_the_carried_manifests() {
        let directory = tempfile::tempdir().expect("directory");
        let files = Arc::new(platform_storage::sqlite::SqliteTenantDatabases::new(
            directory.path(),
            platform_objects::store::sqlite::SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(
            platform_objects::store::sqlite::SqliteObjectStore::new(files.clone()),
        );
        let (workspace, owner) = (Uuid::now_v7(), Uuid::now_v7());
        // A workspace made by an older app, whose Field Service had no
        // preferred time and no customer on requests.
        let carried = manifests();
        let mut older = carried.clone();
        for manifest in &mut older {
            // Nor were its names in any other language.
            manifest.translations = Default::default();
            for object in &mut manifest.objects {
                if object.name == "request" {
                    object.fields.retain(|field| {
                        !["preferred_time", "customer"].contains(&field.name.as_str())
                    });
                }
                // Nor was a visit's scheduled end indexed.
                for field in &mut object.fields {
                    if field.name == "scheduled_end" {
                        field.indexed = false;
                    }
                }
            }
            for guided in &mut manifest.guided_creates {
                guided.create_options.clear();
                for step in &mut guided.steps {
                    step.create_options.clear();
                    step.sets.clear();
                }
            }
        }
        for manifest in older.iter().filter(|manifest| {
            manifest.id == "platform.contacts" || manifest.id == "platform.fieldservice"
        }) {
            let engine = installer(&store, workspace, owner, &manifest.id);
            enable(&engine, manifest, MutationContext::new(Uuid::now_v7()))
                .await
                .expect("enabled");
        }
        let time = "platform.fieldservice:preferred_time".to_owned();
        let customer = "platform.fieldservice:customer".to_owned();
        let before = request_fields(&store, workspace, owner).await;
        assert!(!before.contains(&time) && !before.contains(&customer));

        upgrade_with(&carried, &store, workspace, owner)
            .await
            .expect("upgraded");
        let after = request_fields(&store, workspace, owner).await;
        assert!(after.contains(&time) && after.contains(&customer));
        // The calendar filters on a visit's end, so the upgrade indexes it.
        let (visit, _) = ObjectService::new(
            store.clone(),
            ObjectCaller::new(
                workspace,
                owner,
                [platform_objects::OBJECTS_MANAGE_PERMISSION.to_owned()].into(),
                Vec::new(),
            ),
        )
        .describe("platform.fieldservice:visit")
        .await
        .expect("the visit object");
        assert!(visit
            .field("platform.fieldservice:scheduled_end")
            .is_some_and(|field| field.indexed));
        // A local workspace's people and organisations are awake, so New
        // request's customer step searches them.
        let admin = ObjectCaller::new(
            workspace,
            owner,
            [
                platform_objects::OBJECTS_MANAGE_PERMISSION.to_owned(),
                platform_objects::RECORDS_MODIFY_ALL_PERMISSION.to_owned(),
            ]
            .into(),
            Vec::new(),
        );
        let field_service: Vec<&Manifest> = carried
            .iter()
            .filter(|manifest| manifest.id == "platform.fieldservice")
            .collect();
        let guided = ObjectService::new(store.clone(), admin)
            .resolve_guided_creates(&field_service)
            .await
            .expect("guided creates");
        let step = &guided[0].steps[0];
        assert_eq!(
            (step.name.as_str(), step.kind),
            ("customer", "pick_or_create")
        );
        assert_eq!(
            step.objects,
            ["platform.contacts:person", "platform.contacts:organisation"]
        );
        // A plugin the workspace never enabled stays out.
        let sales = installer(&store, workspace, owner, "platform.sales");
        assert!(!sales
            .plugin_objects_in_service("platform.sales")
            .await
            .expect("checked"));
        // Opening again changes nothing.
        upgrade_with(&carried, &store, workspace, owner)
            .await
            .expect("upgraded again");
        files.close_all().await;
    }

    #[tokio::test]
    async fn an_upgrade_keeps_a_workspace_action_of_a_name_the_plugin_takes() {
        let directory = tempfile::tempdir().expect("directory");
        let files = Arc::new(platform_storage::sqlite::SqliteTenantDatabases::new(
            directory.path(),
            platform_objects::store::sqlite::SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(
            platform_objects::store::sqlite::SqliteObjectStore::new(files.clone()),
        );
        let (workspace, owner) = (Uuid::now_v7(), Uuid::now_v7());
        // A workspace made by an app whose Field Service had no Done.
        let carried = manifests();
        let mut older = carried.clone();
        for manifest in &mut older {
            // Nor were its names in any other language.
            manifest.translations = Default::default();
            for object in &mut manifest.objects {
                object.quick_actions.retain(|action| action.name != "done");
            }
        }
        for manifest in older.iter().filter(|manifest| {
            manifest.id == "platform.contacts" || manifest.id == "platform.fieldservice"
        }) {
            let engine = installer(&store, workspace, owner, &manifest.id);
            enable(&engine, manifest, MutationContext::new(Uuid::now_v7()))
                .await
                .expect("enabled");
        }
        let admin = || {
            ObjectService::new(
                store.clone(),
                ObjectCaller::new(
                    workspace,
                    owner,
                    [platform_objects::OBJECTS_MANAGE_PERMISSION.to_owned()].into(),
                    Vec::new(),
                ),
            )
        };
        // The owner made their own Done meanwhile.
        admin()
            .create_quick_action(
                "platform.fieldservice:visit",
                serde_json::from_value(serde_json::json!({
                    "name": "done", "label": "Finish", "kind": "update",
                    "fields": ["platform.fieldservice:completion_notes"],
                }))
                .expect("input"),
                MutationContext::new(Uuid::now_v7()),
            )
            .await
            .expect("the workspace's own done");

        upgrade_with(&carried, &store, workspace, owner)
            .await
            .expect("upgraded");
        let actions = admin()
            .quick_actions("platform.fieldservice:visit")
            .await
            .expect("actions");
        let done = actions
            .iter()
            .find(|action| action.name == "done")
            .expect("the plugin's done");
        assert_eq!(
            (
                done.owner_plugin.as_deref(),
                done.label.as_str(),
                done.confirm
            ),
            (Some("platform.fieldservice"), "Done", true)
        );
        let kept = actions
            .iter()
            .find(|action| action.name == "done_2")
            .expect("the owner's, kept");
        assert_eq!(
            (kept.owner_plugin.as_deref(), kept.label.as_str()),
            (None, "Finish")
        );
        // Audited in the phone's own workspace file.
        let pool = files.pool(workspace).await.expect("pool");
        let renamed: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM audit_log WHERE action = 'objects.quick_action.renamed' \
             AND json_extract(metadata, '$.renamed_to') = 'done_2'",
        )
        .fetch_one(&pool)
        .await
        .expect("audit");
        assert_eq!(renamed, 1);
        // Opening again changes nothing.
        upgrade_with(&carried, &store, workspace, owner)
            .await
            .expect("upgraded again");
        let again = admin()
            .quick_actions("platform.fieldservice:visit")
            .await
            .expect("actions");
        assert_eq!(again.len(), actions.len());
        files.close_all().await;
    }

    #[test]
    fn plugins_another_uses_are_installed_first() {
        let ids = bundled_ids();
        let position = |id: &str| ids.iter().position(|known| known == id);
        for manifest in manifests() {
            for dependency in manifest.optional_dependencies.keys() {
                if let (Some(used), Some(user)) = (position(dependency), position(&manifest.id)) {
                    assert!(used < user, "{dependency} must come before {}", manifest.id);
                }
            }
        }
    }
}
