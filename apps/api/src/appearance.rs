//! A member's appearance in a workspace (ADR 0047 §8): the theme and the
//! mode they chose, kept in the workspace so the choice follows them to
//! their other browsers. The member is the caller, taken from the session,
//! so one member never reads or changes another's choice. Choosing needs
//! no permission (§9).

use crate::{auth::WorkspacePrincipal, problem, AppState};
use axum::{
    extract::{rejection::JsonRejection, State},
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Extension, Json,
};
use platform_db::{MemberAppearance, APPEARANCE_MODES};
use plugin_contract::themes::valid_theme_id;
use serde::Deserialize;
use serde_json::{json, Value};

/// The mode a member who has not chosen gets: the device's setting.
const DEFAULT_MODE: &str = "system";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AppearanceChange {
    /// A theme id, or `null` for the workspace's default. Required, though
    /// it may be null.
    #[serde(deserialize_with = "present")]
    theme: Option<String>,
    mode: String,
}

/// A field that must be present, even as `null`.
fn present<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Option::<String>::deserialize(deserializer)
}

fn body(appearance: Option<MemberAppearance>) -> Value {
    match appearance {
        Some(MemberAppearance { theme, mode }) => {
            json!({"chosen": true, "theme": theme, "mode": mode})
        }
        None => json!({"chosen": false, "theme": null, "mode": DEFAULT_MODE}),
    }
}

/// Never cached: it is one member's own choice.
fn private(body: Value) -> Response {
    let mut response = Json(body).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn unavailable() -> Response {
    problem(
        StatusCode::SERVICE_UNAVAILABLE,
        "platform.unavailable",
        "the platform is unavailable",
    )
    .into_response()
}

/// The caller's appearance in the workspace; `chosen` is false until they
/// choose one.
pub(crate) async fn get_appearance(
    State(state): State<AppState>,
    Extension(principal): Extension<WorkspacePrincipal>,
) -> Response {
    let Some(pool) = state.pool.as_ref() else {
        return unavailable();
    };
    match platform_db::member_appearance(
        pool,
        principal.workspace.tenant_id,
        principal.session.user.id,
    )
    .await
    {
        Ok(appearance) => private(body(appearance)),
        Err(_) => unavailable(),
    }
}

/// Keeps the caller's appearance in the workspace.
pub(crate) async fn set_appearance(
    State(state): State<AppState>,
    Extension(principal): Extension<WorkspacePrincipal>,
    change: Result<Json<AppearanceChange>, JsonRejection>,
) -> Response {
    let invalid = || {
        problem(
            StatusCode::BAD_REQUEST,
            "appearance.invalid",
            "a theme id or null, and a mode of system, light or dark",
        )
        .into_response()
    };
    let Ok(Json(change)) = change else {
        return invalid();
    };
    if !APPEARANCE_MODES.contains(&change.mode.as_str())
        || !change.theme.as_deref().is_none_or(valid_theme_id)
    {
        return invalid();
    }
    let Some(pool) = state.pool.as_ref() else {
        return unavailable();
    };
    let appearance = MemberAppearance {
        theme: change.theme,
        mode: change.mode,
    };
    match platform_db::set_member_appearance(
        pool,
        principal.workspace.tenant_id,
        principal.session.user.id,
        &appearance,
    )
    .await
    {
        Ok(true) => private(body(Some(appearance))),
        // The boundary saw a member; the membership went since.
        Ok(false) => problem(
            StatusCode::NOT_FOUND,
            "workspace.not_found",
            "workspace not found",
        )
        .into_response(),
        Err(_) => unavailable(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request, middleware, routing::get, Router};
    use tower::ServiceExt;
    use uuid::Uuid;

    #[test]
    fn a_theme_id_is_the_built_in_theme_or_a_plugins_theme() {
        for id in [
            "original",
            "example.themes:harbour",
            "acme-looks_2:late_shift",
        ] {
            assert!(valid_theme_id(id), "{id}");
        }
        let long = format!("{}:harbour", "p".repeat(300));
        for id in [
            "",
            "harbour",
            ":harbour",
            "example.themes:",
            "example.themes:Harbour",
            "Example.themes:harbour",
            "example.themes:harbour;color:red",
            "example themes:harbour",
            "<script>:harbour",
            long.as_str(),
        ] {
            assert!(!valid_theme_id(id), "{id}");
        }
    }

    #[test]
    fn a_member_who_has_not_chosen_gets_the_default_and_the_device_setting() {
        assert_eq!(
            body(None),
            json!({"chosen": false, "theme": null, "mode": "system"})
        );
        assert_eq!(
            body(Some(MemberAppearance {
                theme: Some("example.themes:meadow".into()),
                mode: "dark".into()
            })),
            json!({"chosen": true, "theme": "example.themes:meadow", "mode": "dark"})
        );
    }

    /// The route against real PostgreSQL: a member keeps and reads only
    /// their own choice, per workspace; a bad choice is refused and keeps
    /// nothing; a non-member is not told the workspace exists; the row is
    /// under forced RLS and goes with the membership. Run with
    /// `bash scripts/test-plugin-runtime.sh`.
    #[tokio::test]
    #[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
    async fn appearance_against_postgres() {
        let connect = |variable: &str| {
            let url = std::env::var(variable).unwrap_or_else(|_| panic!("{variable}"));
            async move {
                sqlx::postgres::PgPoolOptions::new()
                    .max_connections(2)
                    .connect(&url)
                    .await
                    .expect("connect")
            }
        };
        let app_pool = connect("PLATFORM_TEST_DATABASE_URL").await;
        let migrator = connect("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
        let (first, second) = (Uuid::now_v7(), Uuid::now_v7());
        for (tenant, name) in [(first, "Appearance one"), (second, "Appearance two")] {
            sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, $2)")
                .bind(tenant)
                .bind(name)
                .execute(&migrator)
                .await
                .expect("tenant");
        }
        // Ada is in both workspaces, Grace in the first, Linus in neither.
        let (ada, grace, linus) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        for (user, name, tenants) in [
            (ada, "Ada", vec![first, second]),
            (grace, "Grace", vec![first]),
            (linus, "Linus", vec![]),
        ] {
            sqlx::query("INSERT INTO users (id, display_name) VALUES ($1, $2)")
                .bind(user)
                .bind(name)
                .execute(&migrator)
                .await
                .expect("user");
            sqlx::query(
                "INSERT INTO sessions (id, token_hash, user_id, expires_at) \
                 VALUES ($1, $2, $3, now() + interval '1 hour')",
            )
            .bind(Uuid::now_v7())
            .bind(crate::auth::hash_secret(&format!("appearance-{user}")))
            .bind(user)
            .execute(&migrator)
            .await
            .expect("session");
            for tenant in tenants {
                sqlx::query("INSERT INTO memberships (tenant_id, user_id) VALUES ($1, $2)")
                    .bind(tenant)
                    .bind(user)
                    .execute(&migrator)
                    .await
                    .expect("membership");
            }
        }
        let state = AppState {
            pool: Some(app_pool.clone()),
            ..AppState::default()
        };
        let app = Router::new()
            .route(
                "/api/v1/workspaces/:workspace_id/me/appearance",
                get(get_appearance).put(set_appearance),
            )
            .route_layer(middleware::from_fn_with_state(
                state.clone(),
                crate::auth::workspace_boundary,
            ))
            .with_state(state);
        let call = |user: Uuid, tenant: Uuid, change: Option<Value>| {
            let app = app.clone();
            async move {
                let request = Request::builder()
                    .method(if change.is_some() { "PUT" } else { "GET" })
                    .uri(format!("/api/v1/workspaces/{tenant}/me/appearance"))
                    .header(
                        header::COOKIE,
                        format!("platform_session=appearance-{user}"),
                    )
                    .header(header::CONTENT_TYPE, "application/json");
                let body = change.map_or_else(Body::empty, |change| Body::from(change.to_string()));
                let response = app
                    .oneshot(request.body(body).expect("request"))
                    .await
                    .expect("response");
                let status = response.status();
                let cache = response
                    .headers()
                    .get(header::CACHE_CONTROL)
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_owned);
                let body = axum::body::to_bytes(response.into_body(), 4096)
                    .await
                    .expect("body");
                (
                    status,
                    cache,
                    serde_json::from_slice::<Value>(&body).unwrap_or(Value::Null),
                )
            }
        };
        let unchosen = json!({"chosen": false, "theme": null, "mode": "system"});

        // Nothing chosen yet.
        let (status, cache, body) = call(ada, first, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(cache.as_deref(), Some("no-store"));
        assert_eq!(body, unchosen);

        // Ada chooses in the first workspace, and reads it back.
        let harbour = json!({"theme": "example.themes:harbour", "mode": "dark"});
        let (status, cache, body) = call(ada, first, Some(harbour)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(cache.as_deref(), Some("no-store"));
        let chosen = json!({"chosen": true, "theme": "example.themes:harbour", "mode": "dark"});
        assert_eq!(body, chosen);
        assert_eq!(call(ada, first, None).await.2, chosen);

        // It is hers alone, and this workspace's alone.
        assert_eq!(call(grace, first, None).await.2, unchosen);
        assert_eq!(call(ada, second, None).await.2, unchosen);

        // Choosing again replaces it; null is the workspace's default.
        let (status, _, body) =
            call(ada, first, Some(json!({"theme": null, "mode": "light"}))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let light = json!({"chosen": true, "theme": null, "mode": "light"});
        assert_eq!(call(ada, first, None).await.2, light);

        // A bad choice is refused with a stable code and keeps nothing.
        for bad in [
            json!({"theme": "example.themes:harbour", "mode": "sepia"}),
            json!({"theme": "harbour;color:red", "mode": "dark"}),
            json!({"theme": 7, "mode": "dark"}),
            json!({"mode": "dark", "theme": null, "user_id": grace}),
            json!({"theme": "original"}),
            json!({"mode": "dark"}),
        ] {
            let (status, _, body) = call(ada, first, Some(bad.clone())).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
            assert_eq!(body["code"], "appearance.invalid", "{bad}");
        }
        assert_eq!(call(ada, first, None).await.2, light);

        // Someone outside the workspace is not told it exists.
        for outsider in [(grace, second), (linus, first)] {
            let (status, _, body) = call(outsider.0, outsider.1, None).await;
            assert_eq!(status, StatusCode::NOT_FOUND);
            assert_eq!(body["code"], "workspace.not_found");
            let original = json!({"theme": "original", "mode": "dark"});
            let (status, _, _) = call(outsider.0, outsider.1, Some(original)).await;
            assert_eq!(status, StatusCode::NOT_FOUND);
        }

        // A device signs in with its own token for the member, and reads and
        // keeps the same choice as their browser; an API client may not.
        let device = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO devices (tenant_id, id, user_id, name, platform, created_at, last_seen_at) \
             VALUES ($1, $2, $3, 'Phone', 'ios', now(), now())",
        )
        .bind(first)
        .bind(device)
        .bind(grace)
        .execute(&migrator)
        .await
        .expect("device");
        let device_token = format!("device-{device}");
        sqlx::query(
            "INSERT INTO device_tokens (tenant_id, token_hash, device, kind, created_at, expires_at) \
             VALUES ($1, $2, $3, 'access', now(), now() + interval '1 hour')",
        )
        .bind(first)
        .bind(crate::auth::hash_secret(&device_token))
        .bind(device)
        .execute(&migrator)
        .await
        .expect("device token");
        let bearer = |token: String, change: Option<Value>| {
            let app = app.clone();
            async move {
                let request = Request::builder()
                    .method(if change.is_some() { "PUT" } else { "GET" })
                    .uri(format!("/api/v1/workspaces/{first}/me/appearance"))
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .header(header::CONTENT_TYPE, "application/json");
                let body = change.map_or_else(Body::empty, |change| Body::from(change.to_string()));
                let response = app
                    .oneshot(request.body(body).expect("request"))
                    .await
                    .expect("response");
                let status = response.status();
                let body = axum::body::to_bytes(response.into_body(), 4096)
                    .await
                    .expect("body");
                (
                    status,
                    serde_json::from_slice::<Value>(&body).unwrap_or(Value::Null),
                )
            }
        };
        let (status, body) = bearer(device_token.clone(), None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body, unchosen);
        let meadow = json!({"theme": "example.themes:meadow", "mode": "dark"});
        let (status, body) = bearer(device_token.clone(), Some(meadow)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        // Her browser now reads what her phone chose.
        assert_eq!(
            call(grace, first, None).await.2,
            json!({"chosen": true, "theme": "example.themes:meadow", "mode": "dark"})
        );
        let (status, body) = bearer("not-a-token".into(), None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");

        // Tenant isolation is forced on the table, for the app's role too.
        let (enabled, forced): (bool, bool) = sqlx::query_as(
            "SELECT relrowsecurity, relforcerowsecurity FROM pg_class \
             WHERE relname = 'member_appearance'",
        )
        .fetch_one(&migrator)
        .await
        .expect("rls");
        assert!(enabled && forced);
        let unscoped: i64 = sqlx::query_scalar("SELECT count(*) FROM member_appearance")
            .fetch_one(&app_pool)
            .await
            .expect("count");
        assert_eq!(unscoped, 0, "no rows without a tenant context");

        // The choice goes with the membership.
        sqlx::query("DELETE FROM memberships WHERE tenant_id = $1 AND user_id = $2")
            .bind(first)
            .bind(ada)
            .execute(&migrator)
            .await
            .expect("leave");
        let kept: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM member_appearance WHERE tenant_id = $1 AND user_id = $2",
        )
        .bind(first)
        .bind(ada)
        .fetch_one(&migrator)
        .await
        .expect("kept");
        assert_eq!(kept, 0);
    }
}
