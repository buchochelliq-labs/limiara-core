//! `Deprecation` and `Sunset` headers on the v1 Contacts API (ADR 0035 §3).
//!
//! Once a workspace's people and organisations are served by the object
//! engine, the v1 Contacts routes and the prototype OData endpoint are a
//! deprecated compatibility layer over it. Their responses then say so:
//! `Deprecation` (RFC 9745) is the workspace's cutover, and `Sunset`
//! (RFC 8594) six months later, the earliest the v1 API may be removed
//! (decided 2026-12-02). A workspace still served by Contacts' own store
//! gets neither: nothing has changed for it yet.

use crate::{auth::WorkspacePrincipal, AppState};
use axum::{
    extract::{Request, State},
    http::{HeaderName, HeaderValue},
    middleware::Next,
    response::Response,
    Extension,
};
use chrono::{DateTime, Months, Utc};
use contacts_plugin::store::{Actor, ContactsStore, PostgresContactsStore};
use contacts_plugin::{ContactsError, EngineMigrationPhase};
use uuid::Uuid;

/// How long after its cutover a workspace's v1 API may be removed, at the
/// earliest.
const SUNSET_AFTER: Months = Months::new(6);

/// Whether `path` is one of the deprecated v1 Contacts routes: the people,
/// organisation and custom-field routes and the OData endpoint, but not the
/// migration's own administration route, which is not part of v1.
pub(crate) fn is_v1_contacts(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/api/v1/workspaces/") else {
        return false;
    };
    let mut segments = rest.split('/');
    // The workspace id.
    if segments.next().is_none_or(str::is_empty) {
        return false;
    }
    match (segments.next(), segments.next()) {
        (Some("contacts"), Some(resource)) => resource != "migration" && !resource.is_empty(),
        (Some("odata"), Some(resource)) => resource == "contacts" || resource == "$metadata",
        _ => false,
    }
}

/// The two headers for a workspace cut over at `cutover`.
pub(crate) fn headers(cutover: DateTime<Utc>) -> Option<[(HeaderName, HeaderValue); 2]> {
    let sunset = cutover.checked_add_months(SUNSET_AFTER)?;
    Some([
        (
            HeaderName::from_static("deprecation"),
            HeaderValue::from_str(&format!("@{}", cutover.timestamp())).ok()?,
        ),
        (
            HeaderName::from_static("sunset"),
            HeaderValue::from_str(&sunset.format("%a, %d %b %Y %H:%M:%S GMT").to_string()).ok()?,
        ),
    ])
}

/// When the workspace's people and organisations moved to the engine, if
/// they have.
pub(crate) async fn cutover(
    state: &AppState,
    tenant_id: Uuid,
) -> Result<Option<DateTime<Utc>>, ContactsError> {
    let Some(pool) = state.pool.as_ref() else {
        return Ok(None);
    };
    let store = PostgresContactsStore::new(pool.clone());
    let mut tx = store.begin(tenant_id, Actor::System).await?;
    let migration = tx.engine_migration(tenant_id).await?;
    tx.commit().await?;
    Ok(migration
        .filter(|state| state.phase == EngineMigrationPhase::Engine)
        .and_then(|state| state.cutover_at))
}

/// Adds the headers to successful v1 Contacts responses of a workspace on
/// the engine. A failed lookup leaves the response as it is: the headers
/// inform, they never fail a request.
pub(crate) async fn deprecation(
    State(state): State<AppState>,
    principal: Option<Extension<WorkspacePrincipal>>,
    request: Request,
    next: Next,
) -> Response {
    let v1 = is_v1_contacts(request.uri().path());
    let mut response = next.run(request).await;
    // Only answers the caller was allowed: a refusal says nothing about
    // the workspace's migration.
    let (true, true, Some(Extension(principal))) = (v1, response.status().is_success(), principal)
    else {
        return response;
    };
    if let Some(found) = cutover(&state, principal.workspace.tenant_id)
        .await
        .ok()
        .flatten()
        .and_then(headers)
    {
        response.headers_mut().extend(found);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_v1_contacts_routes_are_deprecated() {
        let workspace = "/api/v1/workspaces/018f0000-0000-7000-8000-000000000001";
        for path in [
            "/contacts/people",
            "/contacts/people/per000000000000001/activity",
            "/contacts/organisations",
            "/contacts/custom-fields/person",
            "/contacts/custom-fields/definitions/018f0000-0000-7000-8000-000000000009",
            "/odata/contacts/people",
            "/odata/$metadata",
        ] {
            assert!(is_v1_contacts(&format!("{workspace}{path}")), "{path}");
        }
        for path in [
            "/contacts/migration",
            "/contacts",
            "/contacts/",
            "/objects/platform.contacts:person/records",
            "/odata/other",
            "/ui/contributions",
        ] {
            assert!(!is_v1_contacts(&format!("{workspace}{path}")), "{path}");
        }
        assert!(!is_v1_contacts("/api/v1/workspaces//contacts/people"));
        assert!(!is_v1_contacts("/health/ready"));
    }

    #[test]
    fn deprecated_at_cutover_and_sunset_six_months_later() {
        let cutover = DateTime::parse_from_rfc3339("2026-12-02T10:30:00Z")
            .expect("time")
            .with_timezone(&Utc);
        let [(deprecation, deprecated), (sunset, sunset_at)] = headers(cutover).expect("headers");
        assert_eq!(deprecation.as_str(), "deprecation");
        assert_eq!(deprecated.to_str().expect("text"), "@1796207400");
        assert_eq!(sunset.as_str(), "sunset");
        assert_eq!(
            sunset_at.to_str().expect("text"),
            "Wed, 02 Jun 2027 10:30:00 GMT"
        );
    }
}
