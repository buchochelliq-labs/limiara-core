//! The administrator operation that moves a workspace's Contacts records to
//! the object engine (ADR 0035 §2): `GET .../contacts/migration` reads where
//! it stands, `POST .../contacts/migration` with an `action` runs a step.
//! Both need `platform.plugins.manage`. The same steps run from the
//! `contacts-migration` command, which suits workspaces too large to copy
//! within one request.

use crate::{auth::WorkspacePrincipal, AppState};
use axum::{
    extract::{rejection::JsonRejection, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    Extension, Json,
};
use contacts_engine_migration::{Migration, MigrationError};
use contacts_plugin::store::{ContactsStore, PostgresContactsStore};
use platform_objects::store::PostgresObjectStore;
use platform_objects::{ObjectError, ObjectStore};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::Arc;
use uuid::Uuid;

/// A step of the migration, as `POST .../contacts/migration` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Action {
    /// Reads everything and writes nothing.
    DryRun,
    /// The first copy, after a dry run with nothing blocking; resumes an
    /// interrupted one.
    Start,
    /// Brings the copy level with Contacts.
    CatchUp,
    /// Compares both sides.
    Verify,
    /// Where the migration stands.
    Status,
    /// Before cutover, gives up the copy; after it, within 30 days, hands
    /// the workspace back to the Contacts store, refusing with the values
    /// it would lose unless `accept_losses` is set.
    Rollback,
    /// Freezes Contacts writes, runs the final pass and verification, gives
    /// roles their object permissions, and switches the workspace to the
    /// engine. Refused unless the server turns cutover on.
    Cutover,
}

impl Action {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        serde_json::from_value(Value::String(value.replace('-', "_"))).ok()
    }
}

#[derive(Deserialize)]
pub(crate) struct ActionInput {
    action: Action,
    /// For `rollback` after cutover: the losses its refusal listed are
    /// accepted.
    #[serde(default)]
    accept_losses: bool,
}

/// Runs one step for `tenant_id` as `actor` and answers its report.
/// `accept_losses` lets a rollback after cutover lose the values its
/// refusal listed. `cutover_enabled` is the server's
/// `platform.migrations.cutover_enabled`.
pub(crate) async fn run(
    pool: &sqlx::PgPool,
    tenant_id: Uuid,
    actor: Uuid,
    action: Action,
    accept_losses: bool,
    cutover_enabled: bool,
) -> Result<Value, MigrationProblem> {
    if action == Action::Cutover && !cutover_enabled {
        return Err(MigrationError::CutoverUnavailable.into());
    }
    let members: BTreeSet<Uuid> = platform_db::workspace_members(pool, tenant_id)
        .await
        .map_err(|_| MigrationProblem::Unavailable)?
        .into_iter()
        .map(|member| member.id)
        .collect();
    let contacts: Arc<dyn ContactsStore> = Arc::new(PostgresContactsStore::new(pool.clone()));
    let objects: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(pool.clone()));
    let migration = Migration::new(contacts, objects, tenant_id, actor, members);
    let report = match action {
        Action::DryRun => to_value(migration.dry_run().await?),
        Action::Start => to_value(migration.copy().await?),
        Action::CatchUp => to_value(migration.catch_up().await?),
        Action::Verify => to_value(migration.verify().await?),
        Action::Status => status(migration.state().await?),
        Action::Rollback => to_value(migration.rollback(accept_losses).await?),
        Action::Cutover => {
            // The wake brings Contacts' objects into service: only for a
            // workspace that has Contacts enabled.
            let enabled = platform_db::tenant_plugin_enabled(pool, tenant_id, "platform.contacts")
                .await
                .map_err(|_| MigrationProblem::Unavailable)?;
            if !enabled {
                return Err(MigrationError::PluginDisabled.into());
            }
            let roles = platform_db::workspace_role_permissions(pool, tenant_id)
                .await
                .map_err(|_| MigrationProblem::Unavailable)?;
            to_value(migration.cutover(&roles).await?)
        }
    };
    Ok(report)
}

fn to_value(report: impl serde::Serialize) -> Value {
    serde_json::to_value(report).unwrap_or(Value::Null)
}

fn status(state: Option<contacts_plugin::EngineMigration>) -> Value {
    match state {
        None => json!({ "phase": "legacy" }),
        Some(state) => json!({
            "phase": state.phase.as_str(),
            "checkpoint": state.checkpoint,
            "checksums": state.checksums,
            "cutover_at": state.cutover_at,
            "rollback_deadline": state.rollback_deadline,
            "updated_at": state.updated_at,
        }),
    }
}

/// Why a step did not run, as the route and the command report it.
#[derive(Debug)]
pub(crate) enum MigrationProblem {
    Migration(MigrationError),
    Unavailable,
}

impl From<MigrationError> for MigrationProblem {
    fn from(error: MigrationError) -> Self {
        Self::Migration(error)
    }
}

impl MigrationProblem {
    pub(crate) fn code(&self) -> &'static str {
        match self {
            Self::Migration(error) => error.code(),
            Self::Unavailable => contacts_engine_migration::MIGRATION_UNAVAILABLE,
        }
    }

    pub(crate) fn status(&self) -> StatusCode {
        match self {
            Self::Migration(
                MigrationError::Phase(_)
                | MigrationError::Blocked(_)
                | MigrationError::CutoverUnavailable
                | MigrationError::PluginDisabled
                | MigrationError::VerificationFailed(_)
                | MigrationError::RollbackClosed
                | MigrationError::RollbackLossy(_),
            ) => StatusCode::CONFLICT,
            Self::Migration(MigrationError::Engine(
                ObjectError::Validation(_)
                | ObjectError::Refused(..)
                | ObjectError::Conflict(_)
                | ObjectError::VersionConflict,
            )) => StatusCode::CONFLICT,
            Self::Migration(MigrationError::State) => StatusCode::INTERNAL_SERVER_ERROR,
            Self::Migration(_) | Self::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
        }
    }

    /// The problem document: the stable code, a fixed sentence, and what
    /// the administrator needs to act on it.
    pub(crate) fn body(&self) -> Value {
        let status = self.status();
        let (detail, extra) = match self {
            Self::Migration(MigrationError::Phase(phase)) => (
                "the migration's phase does not allow this step",
                json!({ "phase": phase.as_str() }),
            ),
            Self::Migration(MigrationError::Blocked(report)) => (
                "the dry run found something to fix first",
                json!({ "report": to_value(report.as_ref()) }),
            ),
            Self::Migration(MigrationError::CutoverUnavailable) => {
                ("cutover is not turned on for this server", json!({}))
            }
            Self::Migration(MigrationError::PluginDisabled) => (
                "Contacts is not enabled for this workspace; enable it before the cutover",
                json!({}),
            ),
            Self::Migration(MigrationError::ActivityBehind(pending)) => (
                "the activity timeline is still catching up; writes resumed, run cutover again",
                json!({ "pending": pending }),
            ),
            Self::Migration(MigrationError::Unsettled(report)) => (
                "the final pass still found changes; writes resumed, run cutover again",
                json!({ "report": to_value(report.as_ref()) }),
            ),
            Self::Migration(MigrationError::VerificationFailed(report)) => (
                "the verification found differences; writes resumed",
                json!({ "report": to_value(report.as_ref()) }),
            ),
            Self::Migration(MigrationError::Engine(
                ObjectError::Validation(issues) | ObjectError::Refused(_, issues),
            )) => (
                "the engine refused what the migration wrote; fix it through the Contacts API",
                json!({ "errors": to_value(issues) }),
            ),
            Self::Migration(MigrationError::Engine(ObjectError::Conflict(code))) => (
                "the engine refused what the migration wrote",
                json!({ "engine_code": code }),
            ),
            Self::Migration(MigrationError::Engine(ObjectError::VersionConflict)) => (
                "a record changed while the migration wrote it; run the step again",
                json!({}),
            ),
            Self::Migration(MigrationError::State) => {
                ("the migration state is unreadable", json!({}))
            }
            Self::Migration(MigrationError::RollbackClosed) => (
                "the 30 days for rolling back after cutover have passed",
                json!({}),
            ),
            Self::Migration(MigrationError::RollbackLossy(losses)) => (
                "rolling back would lose these values; run rollback again accepting them",
                json!({ "losses": to_value(losses) }),
            ),
            Self::Migration(_) | Self::Unavailable => (
                "the migration is temporarily unavailable; run the step again",
                json!({}),
            ),
        };
        let mut body = json!({
            "type": "about:blank",
            "title": status.canonical_reason().unwrap_or("error"),
            "status": status.as_u16(),
            "code": self.code(),
            "detail": detail,
        });
        if let (Some(body), Value::Object(extra)) = (body.as_object_mut(), extra) {
            body.extend(extra);
        }
        body
    }
}

impl IntoResponse for MigrationProblem {
    fn into_response(self) -> Response {
        if self.status().is_server_error() {
            tracing::error!(code = self.code(), "contacts migration step failed");
        }
        (self.status(), Json(self.body())).into_response()
    }
}

/// The command's name: `api contacts-migration <action> --workspace <id>
/// --actor <id>`.
pub(crate) const COMMAND: &str = "contacts-migration";

const USAGE: &str = "usage: api contacts-migration <dry-run|start|catch-up|verify|status|rollback|cutover> --workspace <workspace id> --actor <administrator's user id> [--accept-losses]";

/// What the command was asked.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Invocation {
    action: Action,
    workspace: Uuid,
    actor: Uuid,
    /// `--accept-losses`, for a rollback after cutover.
    accept_losses: bool,
}

pub(crate) fn parse_command(arguments: &[String]) -> Option<Invocation> {
    let mut action = None;
    let mut workspace = None;
    let mut actor = None;
    let mut accept_losses = false;
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        match argument.as_str() {
            "--workspace" => workspace = Uuid::parse_str(rest.next()?).ok(),
            "--actor" => actor = Uuid::parse_str(rest.next()?).ok(),
            "--accept-losses" => accept_losses = true,
            other if action.is_none() => action = Some(Action::parse(other)?),
            _ => return None,
        }
    }
    let action = action?;
    if accept_losses && action != Action::Rollback {
        return None;
    }
    Some(Invocation {
        action,
        workspace: workspace?,
        actor: actor?,
        accept_losses,
    })
}

/// Runs the command and answers its exit status: the report or the problem
/// goes to standard output as JSON. The actor must be a member of the
/// workspace holding `platform.plugins.manage`, as for the route; the
/// command is for an operator who can already reach the database, and names
/// the administrator the work is done for in the engine's evidence.
pub(crate) async fn command(
    pool: &sqlx::PgPool,
    cutover_enabled: bool,
    arguments: &[String],
) -> i32 {
    let Some(invocation) = parse_command(arguments) else {
        eprintln!("{USAGE}");
        return 2;
    };
    match platform_db::member_access(pool, invocation.workspace, invocation.actor).await {
        Ok(Some((permissions, _))) if permissions.contains("platform.plugins.manage") => {}
        Ok(_) => {
            eprintln!("the actor must be a member of the workspace with platform.plugins.manage");
            return 2;
        }
        Err(error) => {
            eprintln!("cause: {error}");
            println!("{}", MigrationProblem::Unavailable.body());
            return 1;
        }
    }
    match run(
        pool,
        invocation.workspace,
        invocation.actor,
        invocation.action,
        invocation.accept_losses,
        cutover_enabled,
    )
    .await
    {
        Ok(report) => {
            println!("{}", json!({ "data": report }));
            0
        }
        Err(problem) => {
            if let MigrationProblem::Migration(error) = &problem {
                if problem.status().is_server_error() {
                    eprintln!("cause: {error}");
                }
            }
            println!("{}", problem.body());
            1
        }
    }
}

fn answer(result: Result<Value, MigrationProblem>) -> Response {
    match result {
        Ok(report) => (
            [(header::CACHE_CONTROL, "private, no-store")],
            Json(json!({ "data": report })),
        )
            .into_response(),
        Err(problem) => problem.into_response(),
    }
}

/// `GET .../contacts/migration`: the workspace's phase and checkpoint.
pub(crate) async fn get(
    State(state): State<AppState>,
    Extension(principal): Extension<WorkspacePrincipal>,
) -> Response {
    let Some(pool) = state.pool.as_ref() else {
        return MigrationProblem::Unavailable.into_response();
    };
    answer(
        run(
            pool,
            principal.workspace.tenant_id,
            principal.session.user.id,
            Action::Status,
            false,
            false,
        )
        .await,
    )
}

/// `POST .../contacts/migration` with `{"action": "..."}`: runs one step as
/// the administrator and answers its report.
pub(crate) async fn post(
    State(state): State<AppState>,
    Extension(principal): Extension<WorkspacePrincipal>,
    input: Result<Json<ActionInput>, JsonRejection>,
) -> Response {
    let Ok(Json(input)) = input else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "type": "about:blank",
                "title": "Bad Request",
                "status": 400,
                "code": "validation.failed",
                "detail": "name an action: dry_run, start, catch_up, verify, status, rollback or cutover",
            })),
        )
            .into_response();
    };
    let Some(pool) = state.pool.as_ref() else {
        return MigrationProblem::Unavailable.into_response();
    };
    answer(
        run(
            pool,
            principal.workspace.tenant_id,
            principal.session.user.id,
            input.action,
            input.accept_losses,
            state.settings.platform.migrations.cutover_enabled,
        )
        .await,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use contacts_plugin::EngineMigrationPhase;

    #[test]
    fn actions_parse_by_their_route_and_command_names() {
        assert_eq!(Action::parse("dry_run"), Some(Action::DryRun));
        assert_eq!(Action::parse("dry-run"), Some(Action::DryRun));
        assert_eq!(Action::parse("catch-up"), Some(Action::CatchUp));
        assert_eq!(Action::parse("rollback"), Some(Action::Rollback));
        assert_eq!(Action::parse("delete"), None);
    }

    #[test]
    fn the_command_needs_an_action_a_workspace_and_an_actor() {
        let workspace = Uuid::now_v7();
        let actor = Uuid::now_v7();
        let arguments =
            |text: String| -> Vec<String> { text.split_whitespace().map(str::to_owned).collect() };
        assert_eq!(
            parse_command(&arguments(format!(
                "catch-up --workspace {workspace} --actor {actor}"
            ))),
            Some(Invocation {
                action: Action::CatchUp,
                workspace,
                actor,
                accept_losses: false,
            })
        );
        assert_eq!(
            parse_command(&arguments(format!(
                "--actor {actor} --workspace {workspace} status"
            ))),
            Some(Invocation {
                action: Action::Status,
                workspace,
                actor,
                accept_losses: false,
            })
        );
        assert_eq!(
            parse_command(&arguments(format!(
                "rollback --workspace {workspace} --actor {actor} --accept-losses"
            ))),
            Some(Invocation {
                action: Action::Rollback,
                workspace,
                actor,
                accept_losses: true,
            })
        );
        for refused in [
            format!("--workspace {workspace} --actor {actor}"),
            format!("start --workspace {workspace}"),
            format!("start --workspace nope --actor {actor}"),
            format!("start stop --workspace {workspace} --actor {actor}"),
            format!("purge --workspace {workspace} --actor {actor}"),
            // Losses are accepted for a rollback only.
            format!("cutover --workspace {workspace} --actor {actor} --accept-losses"),
        ] {
            assert_eq!(
                parse_command(&arguments(refused.clone())),
                None,
                "{refused}"
            );
        }
    }

    /// A workspace without Contacts enabled is not cut over: the wake
    /// would bring its objects into service. Run with
    /// `bash scripts/test-plugin-runtime.sh`.
    #[tokio::test]
    #[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
    async fn cutover_against_postgres_needs_contacts_enabled() {
        let url = std::env::var("PLATFORM_TEST_DATABASE_URL").expect("PLATFORM_TEST_DATABASE_URL");
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(2)
            .connect(&url)
            .await
            .expect("connect");
        // A workspace nothing is installed for.
        let refused = run(
            &pool,
            Uuid::now_v7(),
            Uuid::now_v7(),
            Action::Cutover,
            false,
            true,
        )
        .await
        .expect_err("refused");
        assert_eq!(refused.code(), "contacts.migration_plugin_disabled");
        assert_eq!(refused.status(), StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn cutover_is_refused_unless_the_server_turns_it_on() {
        // Never connects: the refusal comes before any read.
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://nobody@127.0.0.1:1/none")
            .expect("a lazy pool");
        let refused = run(
            &pool,
            Uuid::now_v7(),
            Uuid::now_v7(),
            Action::Cutover,
            false,
            false,
        )
        .await
        .expect_err("refused");
        assert_eq!(refused.code(), "contacts.migration_cutover_unavailable");
        assert_eq!(refused.status(), StatusCode::CONFLICT);
        // The default configuration leaves it off.
        assert!(
            !crate::AppState::default()
                .settings
                .platform
                .migrations
                .cutover_enabled
        );
    }

    #[test]
    fn problems_carry_stable_codes_and_statuses() {
        let phase =
            MigrationProblem::Migration(MigrationError::Phase(EngineMigrationPhase::Copied));
        assert_eq!(phase.status(), StatusCode::CONFLICT);
        assert_eq!(phase.body()["code"], "contacts.migration_phase");
        assert_eq!(phase.body()["phase"], "copied");
        let cutover = MigrationProblem::Migration(MigrationError::CutoverUnavailable);
        assert_eq!(cutover.status(), StatusCode::CONFLICT);
        assert_eq!(
            cutover.body()["code"],
            "contacts.migration_cutover_unavailable"
        );
        let disabled = MigrationProblem::Migration(MigrationError::PluginDisabled);
        assert_eq!(disabled.status(), StatusCode::CONFLICT);
        assert_eq!(
            disabled.body()["code"],
            "contacts.migration_plugin_disabled"
        );
        let behind = MigrationProblem::Migration(MigrationError::ActivityBehind(3));
        assert_eq!(behind.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(behind.body()["code"], "contacts.migration_activity_behind");
        assert_eq!(behind.body()["pending"], 3);
        let closed = MigrationProblem::Migration(MigrationError::RollbackClosed);
        assert_eq!(closed.status(), StatusCode::CONFLICT);
        assert_eq!(closed.body()["code"], "contacts.migration_rollback_closed");
        let lossy = MigrationProblem::Migration(MigrationError::RollbackLossy(vec![
            contacts_engine_migration::Loss {
                object: contacts_engine_migration::PERSON,
                field: "custom:manager".into(),
                reason: contacts_engine_migration::LOSS_NO_DEFINITION,
                records: 2,
            },
        ]));
        assert_eq!(lossy.status(), StatusCode::CONFLICT);
        assert_eq!(lossy.body()["code"], "contacts.migration_rollback_lossy");
        assert_eq!(lossy.body()["losses"][0]["field"], "custom:manager");
        assert_eq!(lossy.body()["losses"][0]["records"], 2);
        let unsettled = MigrationProblem::Migration(MigrationError::Unsettled(Box::default()));
        assert_eq!(unsettled.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(unsettled.body()["code"], "contacts.migration_unsettled");
        let failed =
            MigrationProblem::Migration(MigrationError::VerificationFailed(Box::default()));
        assert_eq!(failed.status(), StatusCode::CONFLICT);
        assert_eq!(
            failed.body()["code"],
            "contacts.migration_verification_failed"
        );
        assert_eq!(failed.body()["report"]["passed"], false);
        let refused =
            MigrationProblem::Migration(MigrationError::Engine(ObjectError::Validation(vec![
                platform_objects::ValidationIssue::new(
                    "records/0/platform.contacts:telephone",
                    "records.phone_invalid",
                    "a telephone number",
                ),
            ])));
        assert_eq!(refused.status(), StatusCode::CONFLICT);
        assert_eq!(refused.body()["code"], "contacts.migration_refused");
        assert_eq!(
            refused.body()["errors"][0]["field"],
            "records/0/platform.contacts:telephone"
        );
        assert_eq!(
            MigrationProblem::Unavailable.status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }
}
