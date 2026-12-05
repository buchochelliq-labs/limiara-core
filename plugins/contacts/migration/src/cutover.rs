//! Cutting a workspace over to the engine (ADR 0035 §2, step 4).
//!
//! A copied workspace is frozen first, in a commit of its own, so Contacts
//! writes pause (`503 contacts.migrating`) and writes already admitted
//! finish. On PostgreSQL the cutover then waits for the activity timeline
//! to project the changes made before the freeze, since the copy carries
//! the timeline as history. A final catch-up runs until a pass changes
//! nothing, and the verification runs. If any of that fails, the workspace
//! goes back to `copied`, writes resume, and the cutover can run again.
//!
//! Once verified, the workspace stays frozen until the cutover completes:
//! each role is given the object permissions its Contacts permissions map
//! to (§4), the objects come into service (G11), and the phase becomes
//! `engine` with a 30-day rollback window. Each of these steps can be
//! repeated, so a cutover stopped part way is finished by running it again.

use crate::catch_up::{CatchUpReport, Verification};
use crate::{Checkpoint, Migration, MigrationError, ORGANISATION, PERSON};
use chrono::{DateTime, Duration as Days, Utc};
use contacts_plugin::store::Actor;
use contacts_plugin::{
    EngineMigration, EngineMigrationPhase, ORGANISATIONS_READ_PERMISSION,
    ORGANISATIONS_WRITE_PERMISSION, PEOPLE_READ_PERMISSION, PEOPLE_WRITE_PERMISSION,
    SETTINGS_MANAGE_PERMISSION,
};
use platform_objects::{
    AccessFlags, AllowlistJoined, MutationContext, ObjectCaller, ObjectService,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

/// How long a cutover waits for the activity timeline to project the
/// changes made before the freeze.
pub const ACTIVITY_WAIT_SECONDS: u64 = 30;
/// How far back the wait looks for changes not yet projected. An older one
/// is not on its way: its delivery failed, and waiting would not bring it.
pub const ACTIVITY_LOOKBACK_HOURS: i64 = 24;
/// How long after cutover an administrator may roll back (ADR 0012's
/// retention window).
pub const ROLLBACK_WINDOW_DAYS: i64 = 30;

/// How often the wait looks again.
const ACTIVITY_POLL: std::time::Duration = std::time::Duration::from_millis(200);

/// The plugin whose objects the cutover brings into service.
pub(crate) const CONTACTS_PLUGIN: &str = "platform.contacts";

/// One role's access to one object, as the cutover granted it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Grant {
    pub role_id: Uuid,
    pub object: &'static str,
    /// The role's access to the object after the grant: what it held,
    /// with what its Contacts permissions map to added.
    pub access: AccessFlags,
}

/// What a cutover did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CutoverReport {
    /// The final pass under the freeze; `None` when a resumed cutover had
    /// already passed it.
    pub final_pass: Option<CatchUpReport>,
    /// The verification under the freeze; `None` likewise.
    pub verification: Option<Verification>,
    pub grants: Vec<Grant>,
    /// The objects brought into service; empty when a resumed cutover had
    /// already woken them.
    pub woken: Vec<String>,
    /// Allowlist entries that joined related-to fields as the objects came
    /// into service (ADR 0035 §7): those other plugins named for Person and
    /// Organisation, such as Activities' Who and Related to, and any other
    /// waiting entry that now fits. Each joins once; one an administrator
    /// removed stays removed.
    pub joined: Vec<AllowlistJoined>,
    pub cutover_at: DateTime<Utc>,
    pub rollback_deadline: DateTime<Utc>,
}

/// The access a role's permissions map to on Person and Organisation, by
/// ADR 0035 §4: read for read; read, create, edit, delete, view all and
/// modify all for write; `customise` with read for settings. A role with
/// none of them maps to nothing.
pub fn object_access(permissions: &BTreeSet<String>) -> [(&'static str, AccessFlags); 2] {
    let holds = |permission: &str| permissions.contains(permission);
    let full = AccessFlags::FULL;
    let read = AccessFlags {
        read: true,
        ..AccessFlags::default()
    };
    // The v1 definition routes need read access to the object's records
    // too (ADR 0039 §11).
    let customise = AccessFlags {
        read: true,
        customise: true,
        ..AccessFlags::default()
    };
    let access = |read_permission: &str, write_permission: &str| {
        let mut access = AccessFlags::default();
        if holds(read_permission) {
            access = access.union(read);
        }
        if holds(write_permission) {
            access = access.union(full);
        }
        if holds(SETTINGS_MANAGE_PERMISSION) {
            access = access.union(customise);
        }
        access.normalised()
    };
    [
        (
            PERSON,
            access(PEOPLE_READ_PERMISSION, PEOPLE_WRITE_PERMISSION),
        ),
        (
            ORGANISATION,
            access(
                ORGANISATIONS_READ_PERMISSION,
                ORGANISATIONS_WRITE_PERMISSION,
            ),
        ),
    ]
}

impl Migration {
    /// Cuts the workspace over to the engine. `roles` are the workspace's
    /// roles with the permissions each holds; those holding Contacts
    /// permissions are given the matching object permissions. Only a
    /// copied workspace, or one a stopped cutover left frozen, cuts over.
    pub async fn cutover(
        &self,
        roles: &BTreeMap<Uuid, BTreeSet<String>>,
    ) -> Result<CutoverReport, MigrationError> {
        let state = match self.state().await? {
            Some(state) if state.phase == EngineMigrationPhase::Copied => {
                // The freeze commits on its own, before the old store is
                // read again: no write holding record locks waits on it.
                self.with_phase(&state, EngineMigrationPhase::Frozen, |_| {})
                    .await?
            }
            Some(state) if state.phase == EngineMigrationPhase::Frozen => {
                let checkpoint = checkpoint_of(&state)?;
                if checkpoint.rollback_writing {
                    // The Contacts store is part written back: only the
                    // rollback finishes it.
                    return Err(MigrationError::Phase(state.phase));
                }
                if checkpoint.rolling_back {
                    // A rollback that stopped before writing anything:
                    // the cutover hands the workspace back to the engine.
                    self.with_phase(&state, EngineMigrationPhase::Frozen, |checkpoint| {
                        checkpoint.rolling_back = false;
                    })
                    .await?
                } else {
                    state
                }
            }
            Some(state) => return Err(MigrationError::Phase(state.phase)),
            None => return Err(MigrationError::Phase(EngineMigrationPhase::Legacy)),
        };
        let checkpoint = checkpoint_of(&state)?;
        let (state, final_pass, verification) = if checkpoint.cutover_verified {
            (state, None, None)
        } else {
            match self.final_pass(state).await {
                Ok((state, report, verification)) => (state, Some(report), Some(verification)),
                Err(error) => {
                    // Nothing has changed for the workspace's members yet:
                    // writes resume. Should that fail too, its error is the
                    // answer (the error above would say writes resumed): the
                    // workspace stays frozen until a cutover or an abandon.
                    self.unfreeze().await?;
                    return Err(error);
                }
            }
        };
        // The cutover time is kept before the objects wake: from it on, the
        // engine's changes are the ones announced as Contacts events, so
        // none made between the wake and the engine phase goes unannounced.
        // A resumed cutover keeps the time it saved.
        let state = match state.cutover_at {
            Some(_) => state,
            None => {
                let next = EngineMigration {
                    cutover_at: Some(Utc::now()),
                    ..state.clone()
                };
                let mut tx = self.contacts.begin(self.tenant, Actor::System).await?;
                let saved = tx
                    .save_engine_migration(self.tenant, &next, Some(state.version))
                    .await?;
                tx.commit().await?;
                saved
            }
        };
        let correlation = MutationContext::new(Uuid::now_v7());
        let mut grants = Vec::new();
        for (role_id, permissions) in roles {
            for (object, access) in object_access(permissions) {
                if access == AccessFlags::default() {
                    continue;
                }
                let granted = self
                    .engine
                    .grant_imported_object_permission(object, *role_id, access, correlation)
                    .await?;
                grants.push(Grant {
                    role_id: *role_id,
                    object,
                    access: granted.access,
                });
            }
        }
        let installer = ObjectService::new(
            self.objects.clone(),
            ObjectCaller::plugin_installer(self.tenant, self.actor, CONTACTS_PLUGIN),
        );
        let woken = installer
            .wake_plugin_objects(CONTACTS_PLUGIN, &[ORGANISATION, PERSON], correlation)
            .await?;
        let cutover_at = state.cutover_at.unwrap_or_else(Utc::now);
        let rollback_deadline = cutover_at + Days::days(ROLLBACK_WINDOW_DAYS);
        let next = EngineMigration {
            phase: EngineMigrationPhase::Engine,
            cutover_at: Some(cutover_at),
            rollback_deadline: Some(rollback_deadline),
            ..state.clone()
        };
        let mut tx = self.contacts.begin(self.tenant, Actor::System).await?;
        tx.save_engine_migration(self.tenant, &next, Some(state.version))
            .await?;
        tx.commit().await?;
        Ok(CutoverReport {
            final_pass,
            verification,
            grants,
            woken: woken.objects,
            joined: woken.joined,
            cutover_at,
            rollback_deadline,
        })
    }

    /// Under the freeze: waits for the activity timeline, catches up until
    /// a pass changes nothing, and verifies, keeping the result in the
    /// state row.
    async fn final_pass(
        &self,
        state: EngineMigration,
    ) -> Result<(EngineMigration, CatchUpReport, Verification), MigrationError> {
        self.wait_for_activity().await?;
        let (state, report) = self
            .catch_up_from(state, EngineMigrationPhase::Frozen, 1)
            .await?;
        if !report.settled {
            return Err(MigrationError::Unsettled(Box::new(report)));
        }
        let (state, verification) = self
            .verify_from(state, EngineMigrationPhase::Frozen)
            .await?;
        if !verification.passed {
            return Err(MigrationError::VerificationFailed(Box::new(verification)));
        }
        let state = self
            .with_phase(&state, EngineMigrationPhase::Frozen, |checkpoint| {
                checkpoint.cutover_verified = true;
            })
            .await?;
        Ok((state, report, verification))
    }

    /// Waits until the activity timeline has projected every recent change,
    /// or answers how many were left when the wait ran out.
    async fn wait_for_activity(&self) -> Result<(), MigrationError> {
        let since = Utc::now() - Days::hours(ACTIVITY_LOOKBACK_HOURS);
        let deadline = tokio::time::Instant::now() + self.activity_wait;
        loop {
            let pending = {
                let mut tx = self.contacts.begin(self.tenant, Actor::System).await?;
                let pending = tx.unprojected_activity(self.tenant, since).await?;
                tx.commit().await?;
                pending
            };
            if pending == 0 {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(MigrationError::ActivityBehind(pending));
            }
            tokio::time::sleep(ACTIVITY_POLL).await;
        }
    }

    /// Lets writes resume after a cutover that stopped before its
    /// verification passed: a frozen workspace goes back to `copied`.
    async fn unfreeze(&self) -> Result<(), MigrationError> {
        if let Some(state) = self.state().await? {
            if state.phase == EngineMigrationPhase::Frozen
                && !checkpoint_of(&state)?.cutover_verified
            {
                self.with_phase(&state, EngineMigrationPhase::Copied, |checkpoint| {
                    checkpoint.verified = false;
                })
                .await?;
            }
        }
        Ok(())
    }

    /// Saves `state` in `phase`, with its checkpoint changed by `change`.
    pub(crate) async fn with_phase(
        &self,
        state: &EngineMigration,
        phase: EngineMigrationPhase,
        change: impl FnOnce(&mut Checkpoint),
    ) -> Result<EngineMigration, MigrationError> {
        let mut checkpoint = checkpoint_of(state)?;
        change(&mut checkpoint);
        self.save(state, phase, &checkpoint).await
    }
}

pub(crate) fn checkpoint_of(state: &EngineMigration) -> Result<Checkpoint, MigrationError> {
    serde_json::from_value(state.checkpoint.clone()).map_err(|_| MigrationError::State)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn holding(permissions: &[&str]) -> BTreeSet<String> {
        permissions.iter().map(|&p| p.to_owned()).collect()
    }

    fn of(access: [(&'static str, AccessFlags); 2], object: &str) -> AccessFlags {
        access
            .into_iter()
            .find(|(name, _)| *name == object)
            .map(|(_, access)| access)
            .expect("both objects")
    }

    #[test]
    fn contacts_permissions_map_to_object_permissions_by_the_adr() {
        let none = object_access(&holding(&[
            "records.read",
            "contacts.people.custom-fields.read",
        ]));
        assert_eq!(of(none, PERSON), AccessFlags::default());
        assert_eq!(of(none, ORGANISATION), AccessFlags::default());

        let readers = object_access(&holding(&[PEOPLE_READ_PERMISSION]));
        assert_eq!(
            of(readers, PERSON),
            AccessFlags {
                read: true,
                ..AccessFlags::default()
            }
        );
        assert_eq!(of(readers, ORGANISATION), AccessFlags::default());

        // A writer without read gains it: engine edit implies read.
        let writers = object_access(&holding(&[ORGANISATIONS_WRITE_PERMISSION]));
        let full = of(writers, ORGANISATION);
        assert!(
            full.read
                && full.create
                && full.edit
                && full.delete
                && full.view_all
                && full.modify_all
                && !full.customise,
            "{full:?}"
        );
        assert_eq!(of(writers, PERSON), AccessFlags::default());

        // Settings customise both objects and read their records.
        let settings = object_access(&holding(&[SETTINGS_MANAGE_PERMISSION]));
        for object in [PERSON, ORGANISATION] {
            assert_eq!(
                of(settings, object),
                AccessFlags {
                    read: true,
                    customise: true,
                    ..AccessFlags::default()
                }
            );
        }

        let all = object_access(&holding(&[
            PEOPLE_WRITE_PERMISSION,
            SETTINGS_MANAGE_PERMISSION,
        ]));
        let person = of(all, PERSON);
        assert!(person.modify_all && person.customise, "{person:?}");
    }
}
