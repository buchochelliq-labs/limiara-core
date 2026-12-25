//! Who is calling and what they may do with each object (ADR 0015 section 4).
//!
//! System permissions come from the kernel RBAC; object permissions are rows
//! per role in the engine's own tables, because objects are created at
//! runtime. Record-level sharing narrows reads and writes further (ADR 0016).

use crate::field_security::{FieldAccess, FieldSecurity};
use crate::{
    AccessFlags, FieldDefinition, ObjectError, OBJECTS_MANAGE_PERMISSION,
    RECORDS_MODIFY_ALL_PERMISSION, RECORDS_VIEW_ALL_PERMISSION,
};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

/// The authenticated member and their authority in one workspace. Built by
/// the kernel after membership is verified; never from request input.
#[derive(Debug, Clone)]
pub struct ObjectCaller {
    tenant_id: Uuid,
    user_id: Uuid,
    system_permissions: BTreeSet<String>,
    role_ids: Vec<Uuid>,
    /// Members below the caller in the reporting line (ADR 0016).
    reports: Vec<Uuid>,
    /// The plugin whose installation this caller performs (ADR 0033 §2).
    installer: Option<String>,
    /// The platform itself, acting for no member (the recycle-bin purge).
    system: bool,
    /// The kernel importing records with their identity (ADR 0035 G4).
    migrator: bool,
    /// The plugin whose own routes the member is using, which may keep that
    /// plugin's settings on the fields of objects it declared.
    plugin_routes: Option<String>,
    /// Whether the member is there themselves ([`ObjectCaller::in_person`]).
    in_person: bool,
}

impl ObjectCaller {
    pub fn new(
        tenant_id: Uuid,
        user_id: Uuid,
        system_permissions: BTreeSet<String>,
        role_ids: Vec<Uuid>,
    ) -> Self {
        Self {
            tenant_id,
            user_id,
            system_permissions,
            role_ids,
            reports: Vec::new(),
            installer: None,
            system: false,
            migrator: false,
            plugin_routes: None,
            in_person: false,
        }
    }

    /// The platform itself in one workspace, acting for no member: the
    /// recycle-bin purge (ADR 0035 G2). It holds no permissions and no
    /// roles, so it can read nothing through the member paths; it is used
    /// only by engine jobs that work on the store directly. Its changes name
    /// no actor in history, audit or events. Built by the kernel's jobs,
    /// never from request input.
    pub fn system(tenant_id: Uuid) -> Self {
        Self {
            tenant_id,
            user_id: Uuid::nil(),
            system_permissions: BTreeSet::new(),
            role_ids: Vec::new(),
            reports: Vec::new(),
            installer: None,
            system: true,
            migrator: false,
            plugin_routes: None,
            in_person: false,
        }
    }

    /// Who the evidence of this caller's changes names: the member, or
    /// nobody for the platform itself.
    pub fn actor(&self) -> Option<Uuid> {
        (!self.system).then_some(self.user_id)
    }

    /// The kernel installing, upgrading, suspending or resuming a plugin's
    /// declared objects in one workspace (ADR 0033 §2). It holds no member
    /// permissions: it may change only the definitions `plugin_id` owns,
    /// through the plugin installation entry points of the engine. `actor_id`
    /// is the member who changed the plugin's state, so evidence names who
    /// asked as well as which plugin acted. Built by the kernel after it has
    /// authorised that member's plugin transition; never from request input.
    pub fn plugin_installer(tenant_id: Uuid, actor_id: Uuid, plugin_id: impl Into<String>) -> Self {
        Self {
            tenant_id,
            user_id: actor_id,
            system_permissions: BTreeSet::new(),
            role_ids: Vec::new(),
            reports: Vec::new(),
            installer: Some(plugin_id.into()),
            system: false,
            migrator: false,
            plugin_routes: None,
            in_person: false,
        }
    }

    /// The kernel importing records into one workspace with the identity
    /// they had elsewhere (ADR 0035 G4): ids, stamps, versions, owners and
    /// states no member can set. It holds no member permissions or roles,
    /// so every member path refuses it; only the engine's import entry point
    /// accepts it. `actor_id` is the administrator who started the import,
    /// so evidence names who asked. Built by kernel migration code after it
    /// has authorised that administrator; never from request input, and
    /// never handed to a plugin.
    pub fn migrator(tenant_id: Uuid, actor_id: Uuid) -> Self {
        Self {
            tenant_id,
            user_id: actor_id,
            system_permissions: BTreeSet::new(),
            role_ids: Vec::new(),
            reports: Vec::new(),
            installer: None,
            system: false,
            migrator: true,
            plugin_routes: None,
            in_person: false,
        }
    }

    /// The member, through the routes `plugin_id` serves in the kernel's
    /// own process: everything stays the member's (permissions, sharing,
    /// evidence), and the changes may also keep the plugin's settings on
    /// the fields of objects it declared ("Plugin settings" in
    /// docs/api/objects.md). Built by the kernel code that serves those
    /// routes; never from request input, and never by the engine's own
    /// routes.
    pub fn through_plugin(mut self, plugin_id: impl Into<String>) -> Self {
        self.plugin_routes = Some(plugin_id.into());
        self
    }

    /// This caller, with the member there themselves: signed in at the web
    /// app, or using the phone that alone keeps the workspace. It grants no
    /// permission; it is asked for besides one by what no token, assistant
    /// or job may do for a member, such as deleting for good (ADR 0056 §5).
    /// Set by the host that verified it, never from request input.
    pub fn in_person(mut self) -> Self {
        self.in_person = true;
        self
    }

    pub fn is_in_person(&self) -> bool {
        self.in_person
    }

    /// The plugin whose routes this caller is using, if any.
    pub fn plugin_routes(&self) -> Option<&str> {
        self.plugin_routes.as_deref()
    }

    /// Whether this caller is the kernel's record importer (ADR 0035 G4).
    pub fn is_migrator(&self) -> bool {
        self.migrator
    }

    /// The plugin this caller installs, if it is a plugin installer.
    pub fn installer(&self) -> Option<&str> {
        self.installer.as_deref()
    }

    /// The members below the caller in the reporting line, resolved by the
    /// kernel from verified membership data.
    pub fn with_reports(mut self, mut reports: Vec<Uuid>) -> Self {
        reports.retain(|report| *report != self.user_id);
        reports.sort_unstable();
        reports.dedup();
        self.reports = reports;
        self
    }

    pub fn reports(&self) -> &[Uuid] {
        &self.reports
    }

    /// A version of what decides which objects and fields this member is
    /// described (ADR 0024, "Access that changes without a definition"):
    /// a digest of the workspace, the member, their system permissions and
    /// their role ids, each in a canonical order. With the workspace
    /// metadata version, which moves with every object permission and
    /// field setting, it covers everything a description depends on, so a
    /// synced device takes definitions again when either differs.
    ///
    /// It is made of nothing but what the member's own profile already
    /// tells them, and of no other member's data, so it can be sent to
    /// them. It holds no counter, so it says nothing of changes made to
    /// roles the member does not hold. The reporting line is left out: it
    /// decides which records are read, never which definitions.
    pub fn access_version(&self) -> String {
        use sha2::{Digest, Sha256};
        use std::fmt::Write as _;
        fn length(digest: &mut Sha256, length: usize) {
            // A `usize` always fits in 64 bits on the targets the engine
            // builds for, and a saturated length only makes the digest of
            // an impossible input differ.
            digest.update(u64::try_from(length).unwrap_or(u64::MAX).to_be_bytes());
        }
        let mut digest = Sha256::new();
        digest.update(b"objects.access_version.v1\0");
        digest.update(self.tenant_id.as_bytes());
        digest.update(self.user_id.as_bytes());
        length(&mut digest, self.system_permissions.len());
        for permission in &self.system_permissions {
            length(&mut digest, permission.len());
            digest.update(permission.as_bytes());
        }
        let roles: BTreeSet<Uuid> = self.role_ids.iter().copied().collect();
        length(&mut digest, roles.len());
        for role in roles {
            digest.update(role.as_bytes());
        }
        // 128 bits name a state well enough; nothing is secret in it.
        digest.finalize()[..16]
            .iter()
            .fold(String::with_capacity(32), |mut text, byte| {
                let _ = write!(text, "{byte:02x}");
                text
            })
    }

    pub fn tenant_id(&self) -> Uuid {
        self.tenant_id
    }

    pub fn user_id(&self) -> Uuid {
        self.user_id
    }

    pub fn role_ids(&self) -> &[Uuid] {
        &self.role_ids
    }

    pub fn has(&self, permission: &str) -> bool {
        self.system_permissions.contains(permission)
    }

    /// The caller's system permissions in the workspace.
    pub fn permissions(&self) -> &BTreeSet<String> {
        &self.system_permissions
    }

    pub fn can_manage(&self) -> bool {
        self.has(OBJECTS_MANAGE_PERMISSION)
    }

    pub fn require_manage(&self) -> Result<(), ObjectError> {
        if self.can_manage() {
            Ok(())
        } else {
            Err(ObjectError::PermissionDenied)
        }
    }

    /// Access from system permissions alone.
    fn system_access(&self) -> AccessFlags {
        if self.has(RECORDS_MODIFY_ALL_PERMISSION) {
            AccessFlags::FULL
        } else if self.has(RECORDS_VIEW_ALL_PERMISSION) {
            AccessFlags {
                read: true,
                view_all: true,
                ..AccessFlags::default()
            }
        } else {
            AccessFlags::default()
        }
    }
}

/// The caller's effective access to every object, combining role grants with
/// system permissions.
#[derive(Debug, Clone, Default)]
pub struct ObjectAccess {
    system: AccessFlags,
    by_object: BTreeMap<Uuid, AccessFlags>,
    /// Each detail object's masters (ADR 0025).
    masters: BTreeMap<Uuid, Vec<Uuid>>,
    /// What the caller may do with each field (G5).
    fields: FieldSecurity,
}

impl ObjectAccess {
    pub fn resolve(caller: &ObjectCaller, grants: BTreeMap<Uuid, AccessFlags>) -> Self {
        Self {
            system: caller.system_access(),
            by_object: grants
                .into_iter()
                .map(|(object, flags)| (object, flags.normalised()))
                .collect(),
            masters: BTreeMap::new(),
            fields: FieldSecurity::for_caller(caller),
        }
    }

    /// Field-level security as this access applies it.
    pub fn fields(&self) -> &FieldSecurity {
        &self.fields
    }

    /// What the caller may do with one field (G5).
    pub fn field(&self, field: &FieldDefinition) -> FieldAccess {
        self.fields.field(field)
    }

    /// The same object access with every field readable and writable, for
    /// conditions an administrator defined that the engine evaluates for the
    /// caller, such as lookup filters: like validation rules, they read
    /// every field, and only their outcome reaches the caller.
    pub(crate) fn with_system_fields(&self) -> Self {
        Self {
            fields: FieldSecurity::system(),
            ..self.clone()
        }
    }

    /// Read access to every object and field, for the engine checking a
    /// query a plugin declares (ADR 0037 §5) against the workspace's
    /// definitions. Only the query's columns reach the caller, never rows.
    pub(crate) fn reading_everything() -> Self {
        Self {
            system: AccessFlags {
                read: true,
                view_all: true,
                ..AccessFlags::default()
            },
            fields: FieldSecurity::system(),
            ..Self::default()
        }
    }

    /// Detail objects are only accessible with read access to every one of
    /// their masters (ADR 0025). `links` are `(detail, master)` pairs.
    pub fn with_masters(mut self, links: impl IntoIterator<Item = (Uuid, Uuid)>) -> Self {
        for (detail, master) in links {
            self.masters.entry(detail).or_default().push(master);
        }
        self
    }

    fn own(&self, object_id: Uuid) -> AccessFlags {
        self.by_object
            .get(&object_id)
            .copied()
            .unwrap_or_default()
            .union(self.system)
    }

    /// Whether the object is a detail of another (ADR 0025).
    pub(crate) fn is_detail(&self, object_id: Uuid) -> bool {
        self.masters.contains_key(&object_id)
    }

    pub fn for_object(&self, object_id: Uuid) -> AccessFlags {
        let flags = self.own(object_id);
        // Masters are never details themselves, so one level is enough.
        match self.masters.get(&object_id) {
            Some(masters) if masters.iter().any(|master| !self.own(*master).read) => {
                AccessFlags::default()
            }
            _ => flags,
        }
    }

    /// Whether a role grants the caller customising any object (G10).
    pub fn customises_any(&self) -> bool {
        self.by_object.values().any(|flags| flags.customise)
    }

    /// Whether a role grants the caller customising this object (G10).
    /// An administrative grant, so it does not depend on reading a detail
    /// object's masters, which governs records only.
    pub fn customises(&self, object_id: Uuid) -> bool {
        self.by_object
            .get(&object_id)
            .is_some_and(|flags| flags.customise)
    }

    pub fn require(
        &self,
        object_id: Uuid,
        check: impl Fn(AccessFlags) -> bool,
    ) -> Result<AccessFlags, ObjectError> {
        let flags = self.for_object(object_id);
        if check(flags) {
            Ok(flags)
        } else {
            Err(ObjectError::PermissionDenied)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(tenant: u128, user: u128, permissions: &[&str], roles: &[u128]) -> ObjectCaller {
        ObjectCaller::new(
            Uuid::from_u128(tenant),
            Uuid::from_u128(user),
            permissions
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
            roles.iter().copied().map(Uuid::from_u128).collect(),
        )
    }

    /// The access version follows the member's own permissions and roles,
    /// whatever order or repetition the roles come in, and nothing else.
    #[test]
    fn an_access_version_names_one_members_permissions_and_roles() {
        let version = member(1, 2, &["a.read", "b.write"], &[7, 9]).access_version();
        assert_eq!(version.len(), 32);
        assert!(version.bytes().all(|byte| byte.is_ascii_hexdigit()));
        // The same member, however their roles are listed.
        for roles in [&[9, 7][..], &[7, 9, 7], &[9, 9, 7, 7]] {
            assert_eq!(
                member(1, 2, &["b.write", "a.read"], roles).access_version(),
                version
            );
        }
        // The reporting line reads records, not definitions.
        assert_eq!(
            member(1, 2, &["a.read", "b.write"], &[7, 9])
                .with_reports(vec![Uuid::from_u128(5)])
                .access_version(),
            version
        );
        // Anything of theirs that differs gives another.
        let others = [
            member(1, 2, &["a.read"], &[7, 9]),
            member(1, 2, &["a.read", "b.write", "c.read"], &[7, 9]),
            member(1, 2, &["a.read", "b.write"], &[7]),
            member(1, 2, &["a.read", "b.write"], &[7, 9, 11]),
            member(1, 2, &["a.read", "b.write"], &[]),
            member(1, 2, &[], &[7, 9]),
            // Another member with the same roles, and the same member in
            // another workspace.
            member(1, 3, &["a.read", "b.write"], &[7, 9]),
            member(4, 2, &["a.read", "b.write"], &[7, 9]),
            // Permissions that only join up to the same text.
            member(1, 2, &["a.readb", ".write"], &[7, 9]),
            member(1, 2, &["a.readb.write"], &[7, 9]),
        ];
        let mut seen = BTreeSet::from([version]);
        for other in others {
            assert!(seen.insert(other.access_version()), "{other:?}");
        }
    }

    fn caller(permissions: &[&str]) -> ObjectCaller {
        ObjectCaller::new(
            Uuid::nil(),
            Uuid::nil(),
            permissions
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
            Vec::new(),
        )
    }

    #[test]
    fn grants_imply_weaker_access_and_system_permissions_widen_it() {
        let object = Uuid::from_u128(1);
        let other = Uuid::from_u128(2);
        let grants = BTreeMap::from([(
            object,
            AccessFlags {
                delete: true,
                ..AccessFlags::default()
            },
        )]);
        let access = ObjectAccess::resolve(&caller(&[]), grants.clone());
        let flags = access.for_object(object);
        assert!(flags.read && flags.edit && flags.delete && !flags.create);
        assert_eq!(access.for_object(other), AccessFlags::default());

        let viewer = ObjectAccess::resolve(&caller(&[RECORDS_VIEW_ALL_PERMISSION]), grants.clone());
        assert!(viewer.for_object(other).read && !viewer.for_object(other).edit);
        let admin = ObjectAccess::resolve(&caller(&[RECORDS_MODIFY_ALL_PERMISSION]), grants);
        assert_eq!(admin.for_object(other), AccessFlags::FULL);
    }

    #[test]
    fn details_need_read_access_to_every_master() {
        let detail = Uuid::from_u128(1);
        let master = Uuid::from_u128(2);
        let other_master = Uuid::from_u128(3);
        let grants = BTreeMap::from([
            (detail, AccessFlags::FULL),
            (
                master,
                AccessFlags {
                    read: true,
                    ..AccessFlags::default()
                },
            ),
        ]);
        let access =
            ObjectAccess::resolve(&caller(&[]), grants.clone()).with_masters([(detail, master)]);
        assert_eq!(access.for_object(detail), AccessFlags::FULL);
        let junction = ObjectAccess::resolve(&caller(&[]), grants)
            .with_masters([(detail, master), (detail, other_master)]);
        assert_eq!(junction.for_object(detail), AccessFlags::default());
    }
}
