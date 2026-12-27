use crate::{problem, AppState};
use axum::{
    extract::{rejection::JsonRejection, Path, State},
    http::StatusCode,
    response::IntoResponse,
    Extension, Json,
};
use platform_db::{PluginCandidateRecord, PluginDesiredState, PluginLifecycleError};
use platform_objects::service::MutationContext;
use platform_objects::MutationSource;
use plugin_contract::languages::Language;

/// A plugin's lifecycle changes its objects as the platform does (#233),
/// next to the member who asked for it.
fn system_context(correlation_id: Uuid) -> MutationContext {
    MutationContext::new(correlation_id).with_source(MutationSource::system())
}
use platform_objects::store::PostgresObjectStore;
use platform_objects::{ObjectCaller, ObjectError, ObjectService};
use plugin_registry::{activation::ActivationInputs, DiscoveryFailure, RegistryPolicy};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tower_http::request_id::RequestId;
use uuid::Uuid;

#[derive(Debug, Clone)]
struct ActivePlugin {
    manifest: plugin_contract::Manifest,
    effective_permissions: BTreeSet<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct PluginActivationProjection {
    revision: String,
    active: BTreeMap<String, ActivePlugin>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct NavigationContribution {
    id: String,
    label: String,
    route: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    icon: Option<String>,
    order: i32,
}

impl PluginActivationProjection {
    pub(crate) fn revision(&self) -> &str {
        &self.revision
    }

    /// Manifests of the plugins active in this workspace, by plugin id.
    pub(crate) fn active_manifests(&self) -> impl Iterator<Item = &plugin_contract::Manifest> {
        self.active.values().map(|plugin| &plugin.manifest)
    }

    pub(crate) fn is_active(&self, plugin_id: &str) -> bool {
        self.active.contains_key(plugin_id)
    }

    pub(crate) fn permissions_for(&self, plugin_id: &str) -> Option<&BTreeSet<String>> {
        self.active
            .get(plugin_id)
            .map(|plugin| &plugin.effective_permissions)
    }

    pub(crate) fn owns_page(&self, page_id: &str) -> bool {
        self.active.values().any(|plugin| {
            plugin
                .manifest
                .ui
                .pages
                .iter()
                .any(|page| page.id == page_id)
        })
    }

    pub(crate) fn owns_resource(&self, resource_id: &str) -> bool {
        self.active.values().any(|plugin| {
            plugin
                .manifest
                .ui
                .resources
                .iter()
                .any(|resource| resource.id == resource_id)
        })
    }

    pub(crate) fn navigation(&self, language: Option<Language>) -> Vec<NavigationContribution> {
        let mut navigation = self
            .active
            .values()
            .flat_map(|plugin| {
                plugin
                    .manifest
                    .ui
                    .navigation
                    .iter()
                    .filter(|item| {
                        item.permission.as_ref().is_none_or(|permission| {
                            plugin.effective_permissions.contains(permission)
                        }) && safe_navigation_route(&item.route)
                    })
                    .map(|item| NavigationContribution {
                        id: item.id.clone(),
                        label: plugin
                            .manifest
                            .translated(
                                language,
                                &format!("ui.navigation.{}.label", item.id),
                                &item.label,
                            )
                            .to_owned(),
                        route: item.route.clone(),
                        icon: item.icon.clone(),
                        order: item.order,
                    })
            })
            .collect::<Vec<_>>();
        navigation.sort_by(|left, right| {
            left.order
                .cmp(&right.order)
                .then_with(|| left.id.cmp(&right.id))
        });
        navigation
    }

    pub(crate) fn permissions(&self) -> Vec<String> {
        self.active
            .values()
            .flat_map(|plugin| plugin.effective_permissions.iter().cloned())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }
}

pub(crate) async fn activation_projection(
    state: &AppState,
    workspace: &platform_db::WorkspaceAccess,
) -> Result<PluginActivationProjection, PluginLifecycleError> {
    let Some(pool) = state.pool.as_ref() else {
        return Err(PluginLifecycleError::Database(sqlx::Error::PoolClosed));
    };
    let records =
        platform_db::list_tenant_plugin_activation_records(pool, workspace.tenant_id).await?;
    Ok(build_activation_projection(records, &workspace.permissions))
}

pub(crate) fn build_activation_projection(
    mut records: Vec<platform_db::TenantPluginActivationRecord>,
    caller_permissions: &BTreeSet<String>,
) -> PluginActivationProjection {
    records.sort_by(|left, right| left.plugin_id.cmp(&right.plugin_id));
    let mut revision_hasher = Sha256::new();
    for record in &records {
        hash_revision_part(&mut revision_hasher, Some(&record.plugin_id));
        hash_revision_part(&mut revision_hasher, record.installation_state.as_deref());
        hash_revision_part(&mut revision_hasher, record.active_version.as_deref());
        hash_revision_part(&mut revision_hasher, record.lifecycle_state.as_deref());
        hash_revision_part(&mut revision_hasher, record.verified_digest.as_deref());
        revision_hasher.update(record.revision.timestamp_micros().to_le_bytes());
    }
    for permission in caller_permissions {
        hash_revision_part(&mut revision_hasher, Some(permission));
    }
    let revision = format!("{:x}", revision_hasher.finalize());
    let mut active = BTreeMap::new();
    for record in records {
        let Some(manifest) =
            plugin_registry::activation::resolve_active_manifest(ActivationInputs {
                plugin_id: &record.plugin_id,
                installation_state: record.installation_state.as_deref(),
                active_version: record.active_version.as_deref(),
                manifest: record.manifest.as_ref(),
                lifecycle_state: record.lifecycle_state.as_deref(),
                verified_digest: record.verified_digest.as_deref(),
            })
        else {
            continue;
        };
        let declared_permissions = manifest
            .permissions
            .iter()
            .map(|permission| permission.id.as_str())
            .collect::<BTreeSet<_>>();
        let effective_permissions = caller_permissions
            .iter()
            .filter(|permission| declared_permissions.contains(permission.as_str()))
            .cloned()
            .collect();
        active.insert(
            record.plugin_id,
            ActivePlugin {
                manifest,
                effective_permissions,
            },
        );
    }
    PluginActivationProjection { revision, active }
}

fn hash_revision_part(hasher: &mut Sha256, value: Option<&str>) {
    match value {
        Some(value) => {
            hasher.update([1]);
            hasher.update(value.len().to_le_bytes());
            hasher.update(value.as_bytes());
        }
        None => hasher.update([0]),
    }
}

fn safe_navigation_route(route: &str) -> bool {
    route.starts_with('/')
        && !route.starts_with("//")
        && !route.contains("..")
        && !route.contains('\\')
        && !route.chars().any(char::is_control)
}

pub(crate) fn spawn_initialiser(
    pool: sqlx::PgPool,
    settings: platform_config::PluginSettings,
    storage_backend: plugin_contract::StorageBackend,
) {
    tokio::spawn(async move {
        loop {
            match initialise(&pool, &settings, storage_backend).await {
                Ok(()) => {
                    tracing::info!("plugin registry initialised");
                    return;
                }
                Err(error) => {
                    tracing::warn!(
                        error_type = %std::any::type_name_of_val(&error),
                        "plugin registry unavailable; retrying initialisation"
                    );
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
            }
        }
    });
}

pub(crate) async fn initialise(
    pool: &sqlx::PgPool,
    settings: &platform_config::PluginSettings,
    storage_backend: plugin_contract::StorageBackend,
) -> anyhow::Result<()> {
    // Registering replaces a version's stored manifest, which migrations
    // may still read (ADR 0040's grants), so it waits for them.
    if !platform_db::core_migrations_current(pool).await? {
        anyhow::bail!("core migrations have not run yet");
    }
    let policy = RegistryPolicy {
        reserved_namespaces: settings.reserved_namespaces.clone(),
        trusted_core_repositories: settings.trusted_core_repositories.clone(),
        trusted_provenance_hosts: settings.trusted_provenance_hosts.clone(),
        storage_backend,
    };
    let paths = settings
        .manifest_paths
        .iter()
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    let report = plugin_registry::discover(&paths, &policy);
    for failure in &report.failures {
        record_failure(pool, failure).await?;
        tracing::warn!(
            plugin_id = failure.plugin_id.as_deref().unwrap_or("unknown"),
            control = failure.control,
            detail = failure.detail,
            "plugin candidate rejected"
        );
    }
    for plugin in report.accepted {
        platform_db::register_plugin_candidate(
            pool,
            &PluginCandidateRecord {
                plugin_id: plugin.manifest.id.clone(),
                version: plugin.manifest.version.to_string(),
                manifest: serde_json::to_value(&plugin.manifest)?,
                manifest_path: plugin.manifest_path.to_string_lossy().into_owned(),
                artifact_path: Some(plugin.artifact_path.to_string_lossy().into_owned()),
                declared_digest: plugin.manifest.supply_chain.artifact_digest.clone(),
                verified_digest: Some(plugin.verified_digest),
                lifecycle_state: "health_checked".into(),
                failure_control: None,
                failure_detail: None,
            },
        )
        .await?;
    }
    Ok(())
}

async fn record_failure(
    pool: &sqlx::PgPool,
    failure: &DiscoveryFailure,
) -> Result<(), PluginLifecycleError> {
    platform_db::record_plugin_discovery_failure(
        pool,
        failure.plugin_id.as_deref(),
        failure.version.as_deref(),
        &failure.manifest_path.to_string_lossy(),
        failure.control,
    )
    .await
}

pub(crate) async fn list(
    State(state): State<AppState>,
    Extension(principal): Extension<crate::auth::WorkspacePrincipal>,
    Path(workspace_id): Path<Uuid>,
) -> impl IntoResponse {
    debug_assert_eq!(principal.workspace.tenant_id, workspace_id);
    let Some(pool) = state.pool.as_ref() else {
        return unavailable();
    };
    match platform_db::list_tenant_plugins(pool, workspace_id).await {
        Ok(data) => (StatusCode::OK, Json(serde_json::json!({"data": data}))).into_response(),
        Err(error) => {
            tracing::error!(error_type = %std::any::type_name_of_val(&error), "plugin catalogue query failed");
            unavailable()
        }
    }
}

pub(crate) async fn enable(
    State(state): State<AppState>,
    Extension(principal): Extension<crate::auth::WorkspacePrincipal>,
    Extension(request_id): Extension<RequestId>,
    Path((workspace_id, plugin_id)): Path<(Uuid, String)>,
) -> impl IntoResponse {
    transition(
        &state,
        &principal,
        workspace_id,
        &plugin_id,
        PluginDesiredState::Enabled,
        crate::correlation_id(&request_id),
    )
    .await
}

pub(crate) async fn disable(
    State(state): State<AppState>,
    Extension(principal): Extension<crate::auth::WorkspacePrincipal>,
    Extension(request_id): Extension<RequestId>,
    Path((workspace_id, plugin_id)): Path<(Uuid, String)>,
) -> impl IntoResponse {
    transition(
        &state,
        &principal,
        workspace_id,
        &plugin_id,
        PluginDesiredState::Disabled,
        crate::correlation_id(&request_id),
    )
    .await
}

/// `POST .../plugins/{plugin}/remove`: makes a disabled plugin inactive and
/// starts the extension retention window. Reinstalling within the window
/// keeps the values; afterwards the worker purges them.
pub(crate) async fn remove(
    State(state): State<AppState>,
    Extension(principal): Extension<crate::auth::WorkspacePrincipal>,
    Extension(request_id): Extension<RequestId>,
    Path((workspace_id, plugin_id)): Path<(Uuid, String)>,
) -> impl IntoResponse {
    transition(
        &state,
        &principal,
        workspace_id,
        &plugin_id,
        PluginDesiredState::Removed,
        crate::correlation_id(&request_id),
    )
    .await
}

/// `GET .../plugins/{plugin}/capabilities`: what this workspace granted the
/// plugin, what its installed version declares, and the event types it
/// declares but has not been granted, whose consumers wait (ADR 0040).
pub(crate) async fn capabilities(
    State(state): State<AppState>,
    Extension(principal): Extension<crate::auth::WorkspacePrincipal>,
    Path((workspace_id, plugin_id)): Path<(Uuid, String)>,
) -> axum::response::Response {
    debug_assert_eq!(principal.workspace.tenant_id, workspace_id);
    let Some(pool) = state.pool.as_ref() else {
        return unavailable();
    };
    match platform_db::tenant_plugin_capabilities(pool, workspace_id, &plugin_id).await {
        Ok((granted, declared)) => (
            StatusCode::OK,
            Json(capability_view(&plugin_id, granted, declared)),
        )
            .into_response(),
        Err(error) => capability_error(error),
    }
}

/// A grant of event types: those named, which the installed version must
/// declare, and why.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CapabilityGrant {
    event_consume: Vec<String>,
    reason: String,
}

/// The shortest and longest reason a grant takes, as for every change an
/// administrator makes that widens what runs (ADR 0039 §10).
const REASON_CHARS: std::ops::RangeInclusive<usize> = 10..=500;

/// `POST .../plugins/{plugin}/capabilities` with `{"event_consume": [...],
/// "reason": "..."}`: grants the plugin event types its installed version
/// declares, so its consumers of them run, and audits the grant (ADR 0040).
pub(crate) async fn grant_capabilities(
    State(state): State<AppState>,
    Extension(principal): Extension<crate::auth::WorkspacePrincipal>,
    Extension(request_id): Extension<RequestId>,
    Path((workspace_id, plugin_id)): Path<(Uuid, String)>,
    input: Result<Json<CapabilityGrant>, JsonRejection>,
) -> axum::response::Response {
    debug_assert_eq!(principal.workspace.tenant_id, workspace_id);
    let invalid = |detail: &str| {
        problem(
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation.failed",
            detail,
        )
        .into_response()
    };
    let Ok(Json(input)) = input else {
        return invalid("name the event types to grant and the reason");
    };
    let reason = match checked_grant(&input) {
        Ok(reason) => reason,
        Err(detail) => return invalid(detail),
    };
    let Some(pool) = state.pool.as_ref() else {
        return unavailable();
    };
    match platform_db::grant_plugin_event_consumption(
        pool,
        workspace_id,
        principal.session.user.id,
        &plugin_id,
        &input.event_consume,
        reason,
        Some(crate::correlation_id(&request_id)),
    )
    .await
    {
        Ok(granted) => {
            match platform_db::tenant_plugin_capabilities(pool, workspace_id, &plugin_id).await {
                Ok((granted, declared)) => (
                    StatusCode::OK,
                    Json(capability_view(&plugin_id, granted, declared)),
                )
                    .into_response(),
                Err(_) => (
                    StatusCode::OK,
                    Json(serde_json::json!({"plugin_id": plugin_id, "granted": granted})),
                )
                    .into_response(),
            }
        }
        Err(error) => capability_error(error),
    }
}

/// The grant's trimmed reason, or why the grant is refused before it
/// reaches the registry.
fn checked_grant(input: &CapabilityGrant) -> Result<&str, &'static str> {
    let reason = input.reason.trim();
    if !REASON_CHARS.contains(&reason.chars().count()) {
        return Err("give a reason of 10 to 500 characters");
    }
    if reason.chars().any(char::is_control) {
        return Err("write the reason on one line, without control characters");
    }
    if input.event_consume.is_empty() {
        return Err("name at least one event type");
    }
    Ok(reason)
}

/// The capabilities answer: granted, declared, and what waits.
fn capability_view(
    plugin_id: &str,
    granted: serde_json::Value,
    declared: serde_json::Value,
) -> serde_json::Value {
    let events = |capabilities: &serde_json::Value| -> BTreeSet<String> {
        capabilities
            .get("event_consume")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|event| event.as_str().map(str::to_owned))
            .collect()
    };
    let pending: Vec<String> = events(&declared)
        .difference(&events(&granted))
        .cloned()
        .collect();
    serde_json::json!({
        "plugin_id": plugin_id,
        "granted": granted,
        "declared": declared,
        "pending": {"event_consume": pending},
    })
}

fn capability_error(error: PluginLifecycleError) -> axum::response::Response {
    match error {
        PluginLifecycleError::NotInstalled => problem(
            StatusCode::NOT_FOUND,
            "plugin.not_installed",
            "the plugin is not installed in this workspace",
        )
        .into_response(),
        PluginLifecycleError::UndeclaredCapability => problem(
            StatusCode::UNPROCESSABLE_ENTITY,
            "plugin.capability_undeclared",
            "the plugin's installed version does not declare every event type named",
        )
        .into_response(),
        error => {
            tracing::error!(error_type = %std::any::type_name_of_val(&error), "plugin capabilities unavailable");
            unavailable()
        }
    }
}

async fn transition(
    state: &AppState,
    principal: &crate::auth::WorkspacePrincipal,
    workspace_id: Uuid,
    plugin_id: &str,
    desired: PluginDesiredState,
    correlation_id: Uuid,
) -> axum::response::Response {
    let Some(pool) = state.pool.as_ref() else {
        return unavailable();
    };
    // The registry transition and the objects' settlement are separate
    // transactions, so requests for the same plugin in one workspace run
    // one at a time: otherwise an enable could resume objects after a
    // later disable suspended them. The lock lives in its own transaction,
    // released when it ends, even if this request is dropped.
    let mut serial = match pool.begin().await {
        Ok(serial) => serial,
        Err(_) => return unavailable(),
    };
    if sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('plugin_objects:' || $1::text || ':' || $2, 0))")
        .bind(workspace_id)
        .bind(plugin_id)
        .execute(&mut *serial)
        .await
        .is_err()
    {
        return unavailable();
    }
    let response = transition_serialised(
        state,
        principal,
        workspace_id,
        plugin_id,
        desired,
        correlation_id,
    )
    .await;
    // Nothing was written in this transaction; ending it releases the lock.
    let _ = serial.rollback().await;
    response
}

async fn transition_serialised(
    state: &AppState,
    principal: &crate::auth::WorkspacePrincipal,
    workspace_id: Uuid,
    plugin_id: &str,
    desired: PluginDesiredState,
    correlation_id: Uuid,
) -> axum::response::Response {
    let Some(pool) = state.pool.as_ref() else {
        return unavailable();
    };
    let actor_id = principal.session.user.id;
    // Engine objects the plugin declares (ADR 0033 §2) are installed before
    // the plugin is enabled, so a refused installation leaves it as it was.
    let mut installed = if desired == PluginDesiredState::Enabled {
        match install_plugin_objects(pool, workspace_id, actor_id, plugin_id, correlation_id).await
        {
            Ok(installed) => installed,
            Err(response) => return response,
        }
    } else {
        None
    };
    match platform_db::transition_tenant_plugin(
        pool,
        workspace_id,
        actor_id,
        plugin_id,
        desired,
        Some(correlation_id),
    )
    .await
    {
        Ok(plugin) => {
            // A newer candidate may have been activated meanwhile; its
            // objects are installed before they come into service.
            if desired == PluginDesiredState::Enabled
                && installed
                    .as_ref()
                    .is_some_and(|(version, _)| *version != plugin.version)
            {
                match install_plugin_objects(
                    pool,
                    workspace_id,
                    actor_id,
                    plugin_id,
                    correlation_id,
                )
                .await
                {
                    Ok(newer) => installed = newer,
                    Err(response) => return response,
                }
            }
            if let Err(response) = settle_plugin_objects(
                pool,
                workspace_id,
                actor_id,
                plugin_id,
                desired,
                installed.as_ref().map(|(_, manifest)| manifest),
                correlation_id,
            )
            .await
            {
                return response;
            }
            state
                .ui_delivery
                .invalidate_workspace(&workspace_id.to_string());
            let activation_revision = match activation_projection(state, &principal.workspace).await
            {
                Ok(projection) => Some(projection.revision().to_owned()),
                Err(error) => {
                    tracing::error!(error_type = %std::any::type_name_of_val(&error), "plugin transitioned but activation revision could not be reloaded");
                    None
                }
            };
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "id": plugin.id,
                    "name": plugin.name,
                    "version": plugin.version,
                    "state": plugin.state,
                    "verified_digest": plugin.verified_digest,
                    "activation_revision": activation_revision,
                })),
            )
                .into_response()
        }
        Err(PluginLifecycleError::NotFound) => problem(
            StatusCode::NOT_FOUND,
            "plugin.not_found",
            "plugin not found",
        )
        .into_response(),
        Err(PluginLifecycleError::NoUsableCandidate) => problem(
            StatusCode::CONFLICT,
            "plugin.no_usable_candidate",
            "plugin has no verified usable candidate",
        )
        .into_response(),
        Err(PluginLifecycleError::RemovalRequiresDisabled) => problem(
            StatusCode::CONFLICT,
            "plugin.remove_requires_disabled",
            "disable the plugin before removing it",
        )
        .into_response(),
        Err(PluginLifecycleError::TransitionInProgress) => problem(
            StatusCode::CONFLICT,
            "plugin.transition_in_progress",
            "plugin lifecycle transition is already in progress",
        )
        .into_response(),
        Err(PluginLifecycleError::Database(error)) => {
            tracing::error!(error_type = %std::any::type_name_of_val(&error), "plugin transition failed");
            unavailable()
        }
        Err(PluginLifecycleError::InvalidRecoveryCount) => {
            tracing::error!("plugin transition returned an invalid recovery result");
            unavailable()
        }
        Err(PluginLifecycleError::NotInstalled | PluginLifecycleError::UndeclaredCapability) => {
            tracing::error!("plugin transition returned a capability grant error");
            unavailable()
        }
    }
}

/// The object engine acting as `plugin_id`'s installer in one workspace,
/// on behalf of the member who changed the plugin's state (ADR 0033 §2).
fn plugin_installer(
    pool: &sqlx::PgPool,
    workspace_id: Uuid,
    actor_id: Uuid,
    plugin_id: &str,
) -> ObjectService {
    ObjectService::new(
        Arc::new(PostgresObjectStore::new(pool.clone())),
        ObjectCaller::plugin_installer(workspace_id, actor_id, plugin_id),
    )
}

/// Creates or migrates the engine objects the plugin's usable candidate
/// declares, and returns that candidate's version. A refused installation
/// is audited and answered with its stable code; the plugin is not enabled.
///
/// Transaction boundary: the installation is one object-engine
/// transaction, separate from the plugin registry's transition. The engine
/// opens its own transactions through its storage port, which keeps it
/// independent of the registry's tables. The steps are ordered so every
/// state in between is safe and every step is idempotent: new objects are
/// created suspended, the transition enables the plugin, and only then are
/// they resumed (`settle_plugin_objects`). A failure at any point leaves the
/// plugin not enabled or its objects hidden, and repeating the request
/// finishes the work.
async fn install_plugin_objects(
    pool: &sqlx::PgPool,
    workspace_id: Uuid,
    actor_id: Uuid,
    plugin_id: &str,
    correlation_id: Uuid,
) -> Result<Option<(String, plugin_contract::Manifest)>, axum::response::Response> {
    let candidate = match platform_db::usable_plugin_candidate(pool, workspace_id, plugin_id).await
    {
        Ok(candidate) => candidate,
        Err(error) => {
            tracing::error!(error_type = %std::any::type_name_of_val(&error), "plugin candidate query failed");
            return Err(unavailable());
        }
    };
    // Without a usable candidate the transition reports why.
    let Some((version, manifest)) = candidate else {
        return Ok(None);
    };
    let manifest: plugin_contract::Manifest = match serde_json::from_value(manifest) {
        Ok(manifest) => manifest,
        Err(_) => {
            tracing::error!(plugin_id, "stored plugin manifest could not be read");
            return Err(unavailable());
        }
    };
    // Every plugin goes through the engine's installer: it installs the
    // plugin's objects and its fields on other plugins' objects (ADR 0035
    // G6), and does nothing for a plugin that has neither.
    let engine = plugin_installer(pool, workspace_id, actor_id, plugin_id);
    match engine
        .install_plugin_objects(&manifest, system_context(correlation_id))
        .await
    {
        Ok(installed) => {
            if !installed.is_empty() {
                tracing::info!(
                    plugin_id,
                    created_objects = installed.created_objects.len(),
                    updated_objects = installed.updated_objects.len(),
                    created_fields = installed.created_fields.len(),
                    updated_fields = installed.updated_fields.len(),
                    "plugin objects installed"
                );
            }
            // A workspace action or rule of the same name keeps the
            // plugin's out: said, never silent.
            for skipped in &installed.skipped {
                tracing::warn!(
                    plugin_id,
                    skipped = %skipped,
                    code = "plugin_objects.declaration_skipped",
                    "plugin quick action or validation rule kept out by the workspace"
                );
            }
            Ok(Some((version, manifest)))
        }
        Err(error) => {
            let (code, detail) = match &error {
                ObjectError::Conflict(code) => (
                    *code,
                    "the plugin's objects cannot be installed in this workspace",
                ),
                ObjectError::Validation(issues) => {
                    for issue in issues {
                        tracing::warn!(plugin_id, field = %issue.field, code = issue.code, "plugin object refused");
                    }
                    refusal(issues)
                }
                other => {
                    tracing::error!(error_type = %std::any::type_name_of_val(other), "plugin object installation failed");
                    return Err(unavailable());
                }
            };
            if let Err(error) = platform_db::record_plugin_transition_rejected(
                pool,
                workspace_id,
                actor_id,
                plugin_id,
                PluginDesiredState::Enabled,
                code,
                Some(correlation_id),
            )
            .await
            {
                tracing::error!(error_type = %std::any::type_name_of_val(&error), "plugin installation refusal could not be audited");
            }
            Err(problem(StatusCode::CONFLICT, code, detail).into_response())
        }
    }
}

/// What refused an installation: a fault in the package's translations by
/// its own code (ADR 0042 §4), anything else as invalid objects.
fn refusal(issues: &[platform_objects::ValidationIssue]) -> (&'static str, &'static str) {
    issues
        .iter()
        .find(|issue| issue.code.starts_with("plugin.translation_"))
        .map_or(
            (
                platform_objects::plugin_objects::PLUGIN_OBJECTS_INVALID,
                "the plugin declares objects the object engine refuses",
            ),
            |issue| {
                (
                    issue.code,
                    "the plugin's names in another language are refused",
                )
            },
        )
}

/// Brings the plugin's objects in line with its new state: in service when
/// it is enabled, suspended otherwise. Both directions are idempotent, so a
/// failure here is answered with a retryable error and the same request
/// settles it.
async fn settle_plugin_objects(
    pool: &sqlx::PgPool,
    workspace_id: Uuid,
    actor_id: Uuid,
    plugin_id: &str,
    desired: PluginDesiredState,
    manifest: Option<&plugin_contract::Manifest>,
    correlation_id: Uuid,
) -> Result<(), axum::response::Response> {
    let engine = plugin_installer(pool, workspace_id, actor_id, plugin_id);
    let context = system_context(correlation_id);
    let settled = match desired {
        PluginDesiredState::Enabled => {
            let resumed = engine.resume_plugin_objects(plugin_id, context).await;
            // The plugin's reports (ADR 0037 §5) read its objects, so they
            // are added once those are in service.
            // Items of its apps naming a dependency's object or report the
            // workspace lacks are never shown (ADR 0041 §6); say which.
            if let (Ok(_), Some(manifest)) = (&resumed, manifest) {
                report_unresolved_app_items(&engine, manifest).await;
            }
            match (resumed, manifest) {
                (Ok(_), Some(manifest)) if !manifest.reports.is_empty() => engine
                    .put_plugin_reports(manifest, context)
                    .await
                    .map(|installed| {
                        if !installed.created.is_empty() || !installed.updated.is_empty() {
                            tracing::info!(
                                plugin_id,
                                created_reports = installed.created.len(),
                                updated_reports = installed.updated.len(),
                                skipped_reports = installed.skipped.len(),
                                "plugin reports installed"
                            );
                        }
                        Vec::new()
                    }),
                (resumed, _) => resumed,
            }
        }
        PluginDesiredState::Disabled | PluginDesiredState::Removed => {
            let suspended = engine.suspend_plugin_objects(plugin_id, context).await;
            // Its labels in other languages go with a removed plugin (ADR
            // 0042 §4); its objects and their records stay out of service.
            match suspended {
                Ok(_) if desired == PluginDesiredState::Removed => engine
                    .remove_plugin_translations(plugin_id, context)
                    .await
                    .map(|()| Vec::new()),
                suspended => suspended,
            }
        }
    };
    match settled {
        Ok(_) => Ok(()),
        Err(error) => {
            tracing::error!(error_type = %std::any::type_name_of_val(&error), "plugin objects could not follow the plugin's state");
            Err(problem(
                StatusCode::SERVICE_UNAVAILABLE,
                "plugin.objects_unavailable",
                "the plugin's state changed but its objects did not follow; repeat the request",
            )
            .into_response())
        }
    }
}

/// Logs the app items of `manifest` that name a dependency's object or
/// report the workspace does not have, and the objects and fields of
/// dependencies its guided creates name that the workspace lacks. They are
/// left out for every member, so enabling goes ahead.
async fn report_unresolved_app_items(engine: &ObjectService, manifest: &plugin_contract::Manifest) {
    match engine.check_plugin_apps(manifest).await {
        Ok(issues) => {
            for issue in issues {
                tracing::warn!(plugin_id = %manifest.id, app = %issue.app, item = %issue.item, code = issue.code, "plugin app item unresolved");
            }
        }
        Err(error) => {
            tracing::warn!(error_type = %std::any::type_name_of_val(&error), "plugin apps could not be checked");
        }
    }
    // So are the objects and fields of dependencies its guided creates name
    // (ADR 0046 §8): no member is asked for them.
    match engine.check_plugin_guided_creates(manifest).await {
        Ok(issues) => {
            for issue in issues {
                tracing::warn!(plugin_id = %manifest.id, guided_create = %issue.guided_create, item = %issue.item, code = issue.code, "plugin guided create item unresolved");
            }
        }
        Err(error) => {
            tracing::warn!(error_type = %std::any::type_name_of_val(&error), "plugin guided creates could not be checked");
        }
    }
}

fn unavailable() -> axum::response::Response {
    problem(
        StatusCode::SERVICE_UNAVAILABLE,
        "plugin.registry_unavailable",
        "plugin registry is unavailable",
    )
    .into_response()
}

pub(crate) fn entrypoint_unavailable() -> axum::response::Response {
    problem(
        StatusCode::NOT_FOUND,
        "resource.unavailable",
        "the requested resource is unavailable",
    )
    .into_response()
}

pub(crate) fn activation_unavailable() -> axum::response::Response {
    problem(
        StatusCode::SERVICE_UNAVAILABLE,
        "platform.unavailable",
        "service temporarily unavailable",
    )
    .into_response()
}

#[cfg(test)]
pub(crate) fn contacts_test_projection(
    enabled: bool,
    permissions: &[&str],
) -> PluginActivationProjection {
    let manifest = plugin_contract::Manifest::parse_toml(include_str!(
        "../../../plugins/contacts/plugin.toml"
    ))
    .expect("Contacts fixture manifest is valid");
    let digest = manifest
        .supply_chain
        .artifact_digest
        .clone()
        .expect("Contacts fixture declares its digest");
    build_activation_projection(
        vec![platform_db::TenantPluginActivationRecord {
            plugin_id: manifest.id.clone(),
            installation_state: Some(if enabled { "enabled" } else { "disabled" }.into()),
            active_version: Some(manifest.version.to_string()),
            manifest: Some(serde_json::to_value(manifest).expect("fixture serializes")),
            lifecycle_state: Some("health_checked".into()),
            verified_digest: Some(digest),
            granted_capabilities: serde_json::json!({}),
            revision: chrono::Utc::now(),
        }],
        &permissions
            .iter()
            .map(|permission| (*permission).to_owned())
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;

    const PEOPLE_READ: &str = "contacts.people.read";
    const PEOPLE_WRITE: &str = "contacts.people.write";

    fn fixture_record() -> platform_db::TenantPluginActivationRecord {
        let manifest = plugin_contract::Manifest::parse_toml(include_str!(
            "../../../plugins/contacts/plugin.toml"
        ))
        .expect("Contacts fixture manifest is valid");
        let digest = manifest
            .supply_chain
            .artifact_digest
            .clone()
            .expect("Contacts fixture declares its digest");
        platform_db::TenantPluginActivationRecord {
            plugin_id: manifest.id.clone(),
            installation_state: Some("enabled".into()),
            active_version: Some(manifest.version.to_string()),
            manifest: Some(serde_json::to_value(manifest).expect("fixture serializes")),
            lifecycle_state: Some("health_checked".into()),
            verified_digest: Some(digest),
            granted_capabilities: serde_json::json!({}),
            revision: chrono::Utc::now(),
        }
    }

    #[test]
    fn grants_need_a_reason_and_an_event_type() {
        let grant = |events: &[&str], reason: &str| CapabilityGrant {
            event_consume: events.iter().map(|event| (*event).to_owned()).collect(),
            reason: reason.to_owned(),
        };
        let event = "platform.contacts.person-created.v1";
        assert_eq!(
            checked_grant(&grant(&[event], "  approved by the owner  ")),
            Ok("approved by the owner")
        );
        for reason in ["", "  too short ", &"x".repeat(501)] {
            assert_eq!(
                checked_grant(&grant(&[event], reason)),
                Err("give a reason of 10 to 500 characters")
            );
        }
        assert_eq!(
            checked_grant(&grant(&[event], "approved by\nthe owner")),
            Err("write the reason on one line, without control characters")
        );
        assert_eq!(
            checked_grant(&grant(&[], "approved by the owner")),
            Err("name at least one event type")
        );
        assert!(
            serde_json::from_value::<CapabilityGrant>(serde_json::json!({
                "event_consume": [event],
                "reason": "approved by the owner",
                "event_publish": [event],
            }))
            .is_err()
        );
    }

    #[test]
    fn the_capabilities_answer_lists_what_waits() {
        let view = capability_view(
            "platform.contacts",
            serde_json::json!({"event_consume": ["a.one.v1"]}),
            serde_json::json!({"event_consume": ["a.one.v1", "a.two.v1"], "audit": true}),
        );
        assert_eq!(
            view["pending"],
            serde_json::json!({"event_consume": ["a.two.v1"]})
        );
        assert_eq!(view["plugin_id"], "platform.contacts");
        let none = capability_view("p", serde_json::json!({}), serde_json::json!({}));
        assert_eq!(none["pending"], serde_json::json!({"event_consume": []}));
    }

    fn permissions(values: &[&str]) -> BTreeSet<String> {
        values.iter().map(|value| (*value).into()).collect()
    }

    #[test]
    fn enabled_verified_plugin_projects_manifest_navigation_and_targets() {
        let projection =
            build_activation_projection(vec![fixture_record()], &permissions(&[PEOPLE_READ]));
        assert!(projection.is_active("platform.contacts"));
        assert!(projection.owns_page("platform.contacts.people-directory"));
        assert!(projection.owns_resource("platform.contacts.person"));
        assert_eq!(
            projection.navigation(None),
            vec![NavigationContribution {
                id: "contacts".into(),
                label: "People".into(),
                route: "/contacts".into(),
                icon: Some("people".into()),
                order: 100,
            }]
        );
        assert_eq!(projection.permissions(), vec![PEOPLE_READ.to_owned()]);
    }

    #[test]
    fn lifecycle_filtering_precedes_caller_permission_filtering() {
        let reduced =
            build_activation_projection(vec![fixture_record()], &permissions(&[PEOPLE_WRITE]));
        assert!(reduced.is_active("platform.contacts"));
        assert!(reduced.navigation(None).is_empty());
        assert_eq!(reduced.permissions(), vec![PEOPLE_WRITE.to_owned()]);
        assert_eq!(
            reduced.permissions_for("platform.contacts"),
            Some(&permissions(&[PEOPLE_WRITE]))
        );

        let mut disabled_record = fixture_record();
        disabled_record.installation_state = Some("disabled".into());
        let disabled = build_activation_projection(
            vec![disabled_record.clone()],
            &permissions(&[PEOPLE_READ, PEOPLE_WRITE]),
        );
        assert!(!disabled.is_active("platform.contacts"));
        assert!(disabled.navigation(None).is_empty());

        disabled_record.installation_state = Some("enabled".into());
        let re_enabled = build_activation_projection(
            vec![disabled_record],
            &permissions(&[PEOPLE_READ, PEOPLE_WRITE]),
        );
        assert!(re_enabled.is_active("platform.contacts"));
        assert_eq!(re_enabled.navigation(None).len(), 1);
    }

    #[test]
    fn unresolved_registry_inputs_fail_closed() {
        let mut unhealthy = fixture_record();
        unhealthy.lifecycle_state = Some("staged".into());
        assert!(
            !build_activation_projection(vec![unhealthy], &permissions(&[PEOPLE_READ]))
                .is_active("platform.contacts")
        );

        let mut malformed = fixture_record();
        malformed.manifest = Some(serde_json::json!({"id": "platform.contacts"}));
        assert!(
            !build_activation_projection(vec![malformed], &permissions(&[PEOPLE_READ]))
                .is_active("platform.contacts")
        );

        let mut mismatched_digest = fixture_record();
        mismatched_digest.verified_digest = Some(format!("sha256:{}", "0".repeat(64)));
        assert!(!build_activation_projection(
            vec![mismatched_digest],
            &permissions(&[PEOPLE_READ])
        )
        .is_active("platform.contacts"));
    }

    #[test]
    fn unsafe_navigation_from_a_registry_record_is_not_projected() {
        let mut record = fixture_record();
        let manifest = record.manifest.as_mut().expect("fixture manifest");
        manifest["ui"]["navigation"][0]["route"] = serde_json::json!("//attacker.invalid");
        let projection = build_activation_projection(vec![record], &permissions(&[PEOPLE_READ]));
        assert!(projection.is_active("platform.contacts"));
        assert!(projection.navigation(None).is_empty());
    }

    #[test]
    fn a_plugins_navigation_is_named_in_the_language_asked() {
        let manifest = plugin_contract::Manifest::parse_package(
            include_str!("../../../plugins/contacts/plugin.toml"),
            [(
                "pt",
                include_str!("../../../plugins/contacts/locales/pt.toml"),
            )],
        )
        .expect("Contacts");
        let mut record = fixture_record();
        record.manifest = Some(serde_json::to_value(manifest).expect("serializes"));
        let projection =
            build_activation_projection(vec![record], &[PEOPLE_READ.to_owned()].into());
        let names = |tag| {
            projection
                .navigation(Language::exact(tag))
                .into_iter()
                .map(|item| (item.id, item.label))
                .collect::<Vec<_>>()
        };
        let people = |label: &str| vec![("contacts".to_owned(), label.to_owned())];
        assert_eq!(names("en"), people("People"));
        assert_eq!(names("pt-PT"), people("Pessoas"));
    }

    #[test]
    fn a_refused_translation_is_reported_by_its_own_code() {
        let issue = |code| platform_objects::ValidationIssue::new("locales/pt", code, "refused");
        let other = issue("objects.name_invalid");
        let translation = issue("plugin.translation_unknown_key");
        assert_eq!(
            refusal(std::slice::from_ref(&other)).0,
            "plugin.objects_invalid"
        );
        assert_eq!(
            refusal(&[other, translation]).0,
            "plugin.translation_unknown_key"
        );
    }

    #[tokio::test]
    async fn unavailable_entrypoints_and_storage_failures_have_stable_safe_responses() {
        let hidden = entrypoint_unavailable();
        assert_eq!(hidden.status(), StatusCode::NOT_FOUND);
        let hidden_body = to_bytes(hidden.into_body(), 16 * 1024)
            .await
            .expect("bounded problem body");
        let hidden_text =
            String::from_utf8(hidden_body.to_vec()).expect("problem response is UTF-8");
        assert!(hidden_text.contains("resource.unavailable"));
        assert!(!hidden_text.contains("contacts"));
        assert!(!hidden_text.contains("disabled"));

        let unavailable = activation_unavailable();
        assert_eq!(unavailable.status(), StatusCode::SERVICE_UNAVAILABLE);
        let unavailable_body = to_bytes(unavailable.into_body(), 16 * 1024)
            .await
            .expect("bounded problem body");
        let unavailable_text =
            String::from_utf8(unavailable_body.to_vec()).expect("problem response is UTF-8");
        assert!(unavailable_text.contains("platform.unavailable"));
        assert!(!unavailable_text.contains("plugin"));
    }
}
