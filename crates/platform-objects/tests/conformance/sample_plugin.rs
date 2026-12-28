//! The plugin the engine's own suites are tried on (`fixtures/plugins/deliveries`):
//! recipients, the deliveries taken to them, their parcels, and follow-ups.
//! It declares what a device does with a member's records, so these suites
//! need neither Sales nor Field Service beside them (ADR 0013 §6).

use super::{body, caller, context, service, ADMIN_PERMISSIONS};
use chrono::{DateTime, Duration, DurationRound, Timelike, Utc};
use platform_objects::*;
use plugin_contract::{Manifest, PermissionDecl};
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

pub const PLUGIN: &str = "example.deliveries";
pub const RECIPIENT: &str = "example.deliveries:recipient";
pub const DELIVERY: &str = "example.deliveries:delivery";
pub const PARCEL: &str = "example.deliveries:parcel";
pub const FOLLOW_UP: &str = "example.deliveries:follow_up";

pub const SOURCE: &str = include_str!("../../../../fixtures/plugins/deliveries/plugin.toml");

/// Reads and writes the records shared with them.
pub const WRITES: AccessFlags = AccessFlags {
    read: true,
    create: true,
    edit: true,
    delete: false,
    view_all: false,
    modify_all: false,
    customise: false,
};
pub const READS: AccessFlags = AccessFlags {
    create: false,
    edit: false,
    ..WRITES
};

/// The sample plugin with its European Portuguese names.
pub fn deliveries() -> Manifest {
    let pt = include_str!("../../../../fixtures/plugins/deliveries/locales/pt.toml");
    Manifest::parse_package(SOURCE, [("pt", pt)]).expect("the sample plugin")
}

/// The sample plugin with `from` in its manifest changed to `to`.
pub fn edited(from: &str, to: &str) -> Manifest {
    let changed = SOURCE.replace(from, to);
    assert_ne!(changed, SOURCE, "the edit applies");
    Manifest::parse_toml(&changed).expect("the edited manifest parses")
}

/// The sample plugin with one field behind a permission nobody has.
pub fn hiding(object: &str, name: &str) -> Manifest {
    let mut manifest = deliveries();
    let permission = "example.deliveries.guarded.read";
    manifest.permissions.push(PermissionDecl {
        id: permission.into(),
        description: "Read a guarded field".into(),
    });
    manifest
        .objects
        .iter_mut()
        .find(|decl| decl.name == object)
        .and_then(|decl| decl.fields.iter_mut().find(|field| field.name == name))
        .expect("the field")
        .read_permission = Some(permission.into());
    manifest
}

pub fn own(name: &str) -> String {
    format!("{PLUGIN}:{name}")
}

pub fn address(line: &str, at: Option<(f64, f64)>) -> Value {
    let mut address = json!({"line1": line, "locality": "Lisboa", "country": "PT"});
    if let Some((latitude, longitude)) = at {
        address["latitude"] = json!(latitude);
        address["longitude"] = json!(longitude);
    }
    address
}

/// The time now in whole seconds, so what is written is what is read back.
pub fn whole_now() -> DateTime<Utc> {
    DateTime::from_timestamp(Utc::now().timestamp(), 0).expect("now")
}

/// The time zone in which the hour that began at `noon` is the one after
/// midday, whatever the machine's own is.
fn zone_at_noon(noon: DateTime<Utc>) -> String {
    // Named the other way about: `Etc/GMT+5` is five hours behind.
    format!("Etc/GMT{:+}", i64::from(noon.hour()) - 12)
}

/// A workspace with the sample plugin in service, and who works there.
pub struct Workspace {
    pub store: Arc<dyn ObjectStore>,
    pub tenant: Uuid,
    /// Today's noon where the workspace is, less than an hour before it was
    /// made: its day, which `TODAY` is, has eleven hours or more to go.
    noon: DateTime<Utc>,
    /// The role of the members who make deliveries.
    pub couriers: Uuid,
    /// An administrator.
    pub office: ObjectService,
    pub ana: ObjectService,
    pub ben: ObjectService,
    /// A member with no role.
    pub nobody: ObjectService,
}

impl Workspace {
    pub async fn new(store: &Arc<dyn ObjectStore>, tenant: Uuid) -> Self {
        let noon = Utc::now().duration_trunc(Duration::hours(1)).expect("hour");
        Self::with(store, tenant, noon, Uuid::now_v7(), Uuid::now_v7()).await
    }

    /// Another workspace, where the same Ana is a courier too: whatever
    /// tells the two apart is the workspace, not the member or the role.
    pub async fn beside(&self, tenant: Uuid) -> Self {
        Self::with(
            &self.store,
            tenant,
            self.noon,
            self.ana.caller().user_id(),
            self.couriers,
        )
        .await
    }

    async fn with(
        store: &Arc<dyn ObjectStore>,
        tenant: Uuid,
        noon: DateTime<Utc>,
        ana: Uuid,
        couriers: Uuid,
    ) -> Self {
        let member = |user, roles: &[Uuid]| service(store, caller(tenant, user, &[], roles));
        let workspace = Self {
            store: store.clone(),
            tenant,
            noon,
            couriers,
            office: service(
                store,
                caller(tenant, Uuid::now_v7(), &ADMIN_PERMISSIONS, &[]),
            ),
            ana: member(ana, &[couriers]),
            ben: member(Uuid::now_v7(), &[couriers]),
            nobody: member(Uuid::now_v7(), &[]),
        };
        workspace.settle().await;
        workspace.install(&deliveries()).await;
        workspace
            .installer()
            .resume_plugin_objects(PLUGIN, context())
            .await
            .expect("resume");
        for (object, access) in [(RECIPIENT, READS), (DELIVERY, WRITES), (PARCEL, WRITES)] {
            workspace.allow(object, couriers, access).await;
        }
        workspace
    }

    /// Sets the workspace's time zone, or `TODAY` is the machine's.
    async fn settle(&self) {
        let settings = self.office.workspace_settings().await.expect("settings");
        let change = UpdateWorkspaceSettings {
            time_zone: Some(Some(zone_at_noon(self.noon))),
            expected_version: settings.version,
            ..UpdateWorkspaceSettings::default()
        };
        self.office
            .update_workspace_settings(change, context())
            .await
            .expect("time zone");
    }

    /// Noon where the workspace is, `days` from its today.
    pub fn noon(&self, days: i64) -> DateTime<Utc> {
        self.noon + Duration::days(days)
    }

    /// A time of the workspace's today, `minute` after it began.
    pub fn today(&self, minute: i64) -> DateTime<Utc> {
        self.noon - Duration::hours(12) + Duration::minutes(minute)
    }

    pub fn installer(&self) -> ObjectService {
        let office = self.office.caller().user_id();
        service(
            &self.store,
            ObjectCaller::plugin_installer(self.tenant, office, PLUGIN),
        )
    }

    pub async fn install(&self, manifest: &Manifest) {
        self.installer()
            .install_plugin_objects(manifest, context())
            .await
            .expect("install");
    }

    pub async fn suspend(&self) {
        self.installer()
            .suspend_plugin_objects(PLUGIN, context())
            .await
            .expect("suspend");
    }

    pub async fn allow(&self, object: &str, role: Uuid, access: AccessFlags) {
        self.office
            .set_object_permission(object, role, access, context())
            .await
            .expect("access");
    }

    /// A member whose one role has the access given, and nothing else.
    pub async fn member_with(&self, access: &[(&str, AccessFlags)]) -> ObjectService {
        let role = Uuid::now_v7();
        for (object, access) in access {
            self.allow(object, role, *access).await;
        }
        let member = caller(self.tenant, Uuid::now_v7(), &[], &[role]);
        service(&self.store, member)
    }

    /// Recipients seen only by their owner, the office, from now on.
    pub async fn make_recipients_private(&self) {
        let version = self
            .office
            .describe(RECIPIENT)
            .await
            .expect("recipients")
            .0
            .version;
        let change = json!({"expected_version": version, "sharing_model": "private"});
        self.office
            .update_object(
                RECIPIENT,
                serde_json::from_value(change).expect("a change"),
                context(),
            )
            .await
            .expect("private recipients");
    }

    pub async fn recipient(&self, values: Value) -> Record {
        create(&self.office, RECIPIENT, values).await
    }

    /// Gives a delivery to another member, as the office does.
    pub async fn hand_to(&self, member: &ObjectService, delivery: &Record) -> Record {
        self.office
            .change_owner(
                DELIVERY,
                &delivery.public_id,
                member.caller().user_id(),
                delivery.version,
                context(),
            )
            .await
            .expect("handed over")
    }

    pub async fn change(&self, object: &str, record: &Record, values: Value) -> Record {
        self.office
            .update_record(
                object,
                &record.public_id,
                record.version,
                &body(values),
                context(),
            )
            .await
            .expect("changed")
    }

    pub async fn delete(&self, object: &str, record: &Record) {
        self.office
            .delete_record(object, &record.public_id, record.version, context())
            .await
            .expect("deleted");
    }
}

pub async fn create(member: &ObjectService, object: &str, values: Value) -> Record {
    member
        .create_record(object, &body(values), context())
        .await
        .expect("a record")
}
