//! What an administrator does with a workspace's migration besides copying
//! and catching up (ADR 0035 §2): abandoning a copy before cutover, the
//! cutover step that slice 5 makes available, and the stable codes the
//! administrator route and command answer with.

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
/// Cutover comes with slice 5 of ADR 0035.
pub const MIGRATION_CUTOVER_UNAVAILABLE: &str = "contacts.migration_cutover_unavailable";
/// The state row holds a checkpoint this tool did not write.
pub const MIGRATION_STATE: &str = "contacts.migration_state";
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
            Self::State => MIGRATION_STATE,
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
    /// finished by asking again; it is refused once writes are frozen or
    /// the engine serves the workspace. Run no copy or catch-up meanwhile.
    pub async fn abandon(&self) -> Result<AbandonReport, MigrationError> {
        let current = self.state().await?;
        if let Some(state) = &current {
            if matches!(
                state.phase,
                EngineMigrationPhase::Frozen | EngineMigrationPhase::Engine
            ) {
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

    /// Cuts the workspace over to the engine (ADR 0035 §2, step 4). The
    /// freeze, final pass and switch come with slice 5; until then it is
    /// refused, whatever the phase.
    pub async fn cutover(&self) -> Result<(), MigrationError> {
        Err(MigrationError::CutoverUnavailable)
    }
}
