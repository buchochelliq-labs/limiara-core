//! What an administrator does with a workspace's migration besides copying,
//! catching up and cutting over (ADR 0035 §2): abandoning a copy before
//! cutover, and the stable codes the administrator route and command answer
//! with.

use crate::{Migration, MigrationError, ORGANISATION, PERSON};
use chrono::Utc;
use contacts_plugin::store::Actor;
use contacts_plugin::{EngineMigration, EngineMigrationPhase};
use platform_objects::import::IMPORT_BATCH_MAX;
use platform_objects::{MutationContext, ObjectError};
use serde::Serialize;
use serde_json::json;
use uuid::Uuid;

/// The migration is in a phase that does not allow what was asked.
pub const MIGRATION_PHASE: &str = "contacts.migration_phase";
/// The dry run blocks the start; the report says why.
pub const MIGRATION_BLOCKED: &str = "contacts.migration_blocked";
/// The engine refused a record or field the migration wrote.
pub const MIGRATION_REFUSED: &str = "contacts.migration_refused";
/// Cutover is not turned on for this server.
pub const MIGRATION_CUTOVER_UNAVAILABLE: &str = "contacts.migration_cutover_unavailable";
/// Contacts is not enabled for the workspace, so the cutover does not run.
pub const MIGRATION_PLUGIN_DISABLED: &str = "contacts.migration_plugin_disabled";
/// The activity timeline was still projecting changes made before the
/// freeze; writes resumed, and the cutover can run again.
pub const MIGRATION_ACTIVITY_BEHIND: &str = "contacts.migration_activity_behind";
/// The final pass under the freeze did not settle; writes resumed, and the
/// cutover can run again.
pub const MIGRATION_UNSETTLED: &str = "contacts.migration_unsettled";
/// The verification under the freeze failed; writes resumed, and the
/// report says what differs.
pub const MIGRATION_VERIFICATION_FAILED: &str = "contacts.migration_verification_failed";
/// The state row holds a checkpoint this tool did not write.
pub const MIGRATION_STATE: &str = "contacts.migration_state";
/// The 30-day window for rolling back after cutover has passed.
pub const MIGRATION_ROLLBACK_CLOSED: &str = "contacts.migration_rollback_closed";
/// Rolling back would lose values; the report lists them, and the
/// rollback runs once the administrator accepts them.
pub const MIGRATION_ROLLBACK_LOSSY: &str = "contacts.migration_rollback_lossy";
/// A store failed; retrying is safe.
pub const MIGRATION_UNAVAILABLE: &str = "contacts.migration_unavailable";

/// What abandoning a copy removed from the engine.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct AbandonReport {
    pub organisations: u64,
    pub people: u64,
}

impl MigrationError {
    /// The stable code an administrator sees for this error.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Phase(_) => MIGRATION_PHASE,
            Self::Blocked(_) => MIGRATION_BLOCKED,
            Self::CutoverUnavailable => MIGRATION_CUTOVER_UNAVAILABLE,
            Self::PluginDisabled => MIGRATION_PLUGIN_DISABLED,
            Self::ActivityBehind(_) => MIGRATION_ACTIVITY_BEHIND,
            Self::Unsettled(_) => MIGRATION_UNSETTLED,
            Self::VerificationFailed(_) => MIGRATION_VERIFICATION_FAILED,
            Self::State => MIGRATION_STATE,
            Self::RollbackClosed => MIGRATION_ROLLBACK_CLOSED,
            Self::RollbackLossy(_) => MIGRATION_ROLLBACK_LOSSY,
            Self::Engine(
                ObjectError::Validation(_)
                | ObjectError::Refused(..)
                | ObjectError::Conflict(_)
                | ObjectError::VersionConflict,
            ) => MIGRATION_REFUSED,
            Self::Engine(_) | Self::Contacts(_) => MIGRATION_UNAVAILABLE,
        }
    }
}

impl Migration {
    /// Gives up a copy before cutover: every record the engine's Contacts
    /// objects hold is removed, people first, and the workspace goes back
    /// to `legacy`, as before the copy. The fields and rules the copy
    /// added stay on the dormant objects, out of service, for a later copy
    /// to use. It can be repeated, so a removal that stops part way is
    /// finished by asking again. It is refused once the engine serves the
    /// workspace, and under a freeze once the cutover's verification
    /// passed; a freeze whose cutover stopped earlier can be abandoned,
    /// which lets writes resume. Run no copy or catch-up meanwhile.
    pub async fn abandon(&self) -> Result<AbandonReport, MigrationError> {
        let current = self.state().await?;
        if let Some(state) = &current {
            // A freeze whose cutover stopped before its verification
            // passed has granted and woken nothing: abandoning it is how
            // writes resume should the cutover not be run again.
            let stopped_freeze = state.phase == EngineMigrationPhase::Frozen
                && !crate::cutover::checkpoint_of(state)?.cutover_verified;
            if state.phase == EngineMigrationPhase::Engine
                || (state.phase == EngineMigrationPhase::Frozen && !stopped_freeze)
            {
                return Err(MigrationError::Phase(state.phase));
            }
        }
        let correlation = MutationContext::new(Uuid::now_v7());
        let mut report = AbandonReport::default();
        for object in [PERSON, ORGANISATION] {
            // Without the object there is nothing to remove from it.
            let ids = match self.engine.imported_record_ids(object).await {
                Ok(ids) => ids,
                Err(ObjectError::NotFound) => continue,
                Err(other) => return Err(other.into()),
            };
            for batch in ids.chunks(IMPORT_BATCH_MAX) {
                let removed = self
                    .engine
                    .remove_imported_records(object, batch, correlation)
                    .await?;
                if object == PERSON {
                    report.people += removed;
                } else {
                    report.organisations += removed;
                }
            }
        }
        if let Some(state) = current {
            if state.phase != EngineMigrationPhase::Legacy {
                let legacy = EngineMigration {
                    phase: EngineMigrationPhase::Legacy,
                    checkpoint: json!({}),
                    checksums: json!({}),
                    cutover_at: None,
                    rollback_deadline: None,
                    updated_at: Utc::now(),
                    ..state.clone()
                };
                let mut tx = self.contacts.begin(self.tenant, Actor::System).await?;
                tx.save_engine_migration(self.tenant, &legacy, Some(state.version))
                    .await?;
                tx.commit().await?;
            }
        }
        Ok(report)
    }
}
