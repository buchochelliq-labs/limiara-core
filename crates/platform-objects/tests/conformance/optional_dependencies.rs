//! Optional dependencies on every backend (ADR 0035 G18): what a plugin's
//! related-to field names of a plugin it can do without waits until that
//! plugin's objects are in service in the workspace, joins the allowlist
//! once with the related actions, and is never added back after an
//! administrator removes it. Either install order ends the same way.

use super::sample_plugin::{create, deliveries, FOLLOW_UP, PLUGIN};
use super::{body, caller, codes, context, object, service, ADMIN_PERMISSIONS};
use platform_objects::*;
use plugin_contract::Manifest;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

const TRACKER: &str = "example.tracker";
const TICKET: &str = "example.tracker:ticket";
const MILESTONE: &str = "example.tracker:milestone";
const ABOUT: &str = "example.deliveries:about";

fn manifest(plugin: &str) -> Manifest {
    if plugin == PLUGIN {
        return deliveries();
    }
    let tracker = include_str!("../../../../fixtures/plugins/tracker/plugin.toml");
    Manifest::parse_toml(tracker).expect("the tracker")
}

struct Workspace {
    store: Arc<dyn ObjectStore>,
    tenant: Uuid,
    admin: ObjectService,
}

impl Workspace {
    fn new(store: &Arc<dyn ObjectStore>, tenant: Uuid) -> Self {
        let admin = caller(tenant, Uuid::now_v7(), &ADMIN_PERMISSIONS, &[]);
        Self {
            store: store.clone(),
            tenant,
            admin: service(store, admin),
        }
    }

    fn installer(&self, plugin: &str) -> ObjectService {
        let admin = self.admin.caller().user_id();
        service(
            &self.store,
            ObjectCaller::plugin_installer(self.tenant, admin, plugin),
        )
    }

    async fn install(&self, plugin: &str) {
        self.installer(plugin)
            .install_plugin_objects(&manifest(plugin), context())
            .await
            .expect("install");
    }

    async fn resume(&self, plugin: &str) {
        self.installer(plugin)
            .resume_plugin_objects(plugin, context())
            .await
            .expect("resume");
    }

    async fn suspend(&self, plugin: &str) {
        self.installer(plugin)
            .suspend_plugin_objects(plugin, context())
            .await
            .expect("suspend");
    }

    async fn about(&self) -> FieldDefinition {
        let (follow_up, _) = self.admin.describe(FOLLOW_UP).await.expect("follow-up");
        follow_up.field(ABOUT).expect("about").clone()
    }

    /// What a follow-up may be about, in order of name.
    async fn allowed(&self) -> Vec<String> {
        let mut allowed = self.about().await.reference_objects;
        allowed.sort();
        allowed
    }

    /// Sets what a follow-up may be about, and answers what it then is.
    async fn allow(&self, objects: &[String]) -> Vec<String> {
        let version = self.about().await.version;
        let change = json!({"expected_version": version, "reference_objects": objects});
        let change = serde_json::from_value(change).expect("a change");
        self.admin
            .update_field(FOLLOW_UP, ABOUT, change, context())
            .await
            .expect("an administrator's to set")
            .reference_objects
    }

    async fn actions(&self, object: &str) -> Vec<String> {
        let actions = self.admin.quick_actions(object).await.expect("actions");
        actions.into_iter().map(|action| action.name).collect()
    }
}

pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid, other: Uuid) {
    let here = Workspace::new(&store, tenant);
    let there = Workspace::new(&store, other);

    // --- Without the tracker, both wait ---------------------------------------
    here.install(PLUGIN).await;
    here.resume(PLUGIN).await;
    assert!(here.allowed().await.is_empty());
    // Another workspace's tracker is not this one's.
    there.install(TRACKER).await;
    there.resume(TRACKER).await;
    here.install(PLUGIN).await;
    here.resume(PLUGIN).await;
    assert!(here.allowed().await.is_empty());

    // --- Room for one: it joins, and the other waits its turn -----------------
    let mut nine = Vec::new();
    for n in 0..9 {
        let thing = object(&format!("thing{n}"), &format!("Thing {n}"));
        let thing = here.admin.create_object(thing, context()).await;
        nine.push(thing.expect("an object").api_name);
    }
    here.allow(&nine).await;
    // Installed is not enough: its objects are not in service.
    here.install(TRACKER).await;
    assert_eq!(here.allowed().await, nine);
    here.resume(TRACKER).await;
    let full = here.allowed().await;
    assert_eq!(full.len(), 10, "{full:?}");
    let joined = full.iter().filter(|name| name.starts_with(TRACKER)).count();
    assert_eq!(joined, 1, "{full:?}");
    // Room made: the change answers with the one that joined.
    let first: Vec<_> = full
        .into_iter()
        .filter(|name| name.starts_with(TRACKER))
        .collect();
    let mut both = here.allow(&first).await;
    both.sort();
    assert_eq!(both, [MILESTONE, TICKET]);
    for target in [MILESTONE, TICKET] {
        assert_eq!(here.actions(target).await, ["follow_up"], "{target}");
    }
    let ticket = create(&here.admin, TICKET, json!({"name": "Lost parcel"})).await;
    let about = json!({"name": "Ask", ABOUT: ticket.public_id});
    create(&here.admin, FOLLOW_UP, about.clone()).await;

    // --- Out of service, a follow-up is about none of it; back, it is ---------
    here.suspend(TRACKER).await;
    let refused = here
        .admin
        .create_record(FOLLOW_UP, &body(about.clone()), context())
        .await
        .expect_err("the tracker is out of service");
    assert_eq!(codes(&refused), ["records.reference_not_found"]);
    here.resume(TRACKER).await;
    create(&here.admin, FOLLOW_UP, about).await;
    assert_eq!(here.allowed().await, [MILESTONE, TICKET]);

    // --- An administrator's removal sticks ------------------------------------
    let member = service(&store, caller(tenant, Uuid::now_v7(), &[], &[]));
    let version = here.about().await.version;
    let change = json!({"expected_version": version, "reference_objects": []});
    let change = serde_json::from_value(change).expect("a change");
    assert!(matches!(
        member
            .update_field(FOLLOW_UP, ABOUT, change, context())
            .await,
        Err(ObjectError::PermissionDenied)
    ));
    assert_eq!(here.allow(&[MILESTONE.to_owned()]).await, [MILESTONE]);
    for plugin in [TRACKER, PLUGIN] {
        here.suspend(plugin).await;
        here.install(plugin).await;
        here.resume(plugin).await;
        assert_eq!(here.allowed().await, [MILESTONE], "{plugin}");
    }
    assert!(here.allow(&[]).await.is_empty());
    here.install(PLUGIN).await;
    here.resume(PLUGIN).await;
    assert!(here.allowed().await.is_empty());

    // --- The tracker first, then the plugin that names it ---------------------
    there.install(PLUGIN).await;
    there.resume(PLUGIN).await;
    assert_eq!(there.allowed().await, [MILESTONE, TICKET]);
    for target in [MILESTONE, TICKET] {
        assert_eq!(there.actions(target).await, ["follow_up"], "{target}");
    }
}
