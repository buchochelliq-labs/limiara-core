//! Which pages People and Organisations open (ADR 0035 §3, slice 6).
//!
//! Once a workspace's people and organisations are served by the object
//! engine, its navigation opens the generic engine pages for them, which
//! give the person page sharing, history, related lists, quick actions and
//! the Activity timeline. A workspace that published customisations of the
//! Contacts pages, or arranged the fields other plugins add to people or
//! organisations (G16), keeps the Contacts pages, served through the v1
//! compatibility API, until engine record layouts exist: moving it would
//! silently drop what its administrators arranged. A workspace still on
//! Contacts' own store keeps them too.
//!
//! Only the navigation entries change, and with them the items of the apps
//! plugins declare (ADR 0041 §6), so an app and the navigation open the same
//! pages. The Contacts routes keep working
//! for links saved earlier, through the compatibility API.

use crate::{objects::unavailable, AppState};
use axum::response::Response;
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

/// The page ids Contacts contributes, all under this prefix.
const CONTACTS_PAGE_PREFIX: &str = "platform.contacts.";
/// The ADR 0012 resources Contacts' objects serve, whose field layouts
/// arrange other plugins' fields on the Contacts pages.
const CONTACTS_RESOURCES: [&str; 2] =
    ["platform.contacts.person", "platform.contacts.organisation"];
/// Contacts' navigation routes and the engine pages that replace them.
const ENGINE_ROUTES: [(&str, &str); 2] = [
    ("/contacts", "/o/platform.contacts:person"),
    (
        "/contacts/organisations",
        "/o/platform.contacts:organisation",
    ),
];

/// Whether a workspace's People and Organisations open the engine pages:
/// it is on the engine and nothing it arranged needs the Contacts pages.
pub(crate) fn opens_engine_pages(on_engine: bool, customised: bool) -> bool {
    on_engine && !customised
}

/// Whether published patches or a saved field layout customise the
/// Contacts pages: `pages` are each page's id with its count of published
/// patches, `layouts` whether each Contacts resource has a saved layout.
pub(crate) fn customised<'a>(
    pages: impl IntoIterator<Item = (&'a str, usize)>,
    layouts: impl IntoIterator<Item = bool>,
) -> bool {
    pages
        .into_iter()
        .any(|(page, patches)| page.starts_with(CONTACTS_PAGE_PREFIX) && patches > 0)
        || layouts.into_iter().any(|saved| saved)
}

/// Points Contacts' navigation entries at the engine pages, keeping their
/// ids, labels, icons, order and permissions.
pub(crate) fn route_to_engine(navigation: &mut [Value]) {
    for item in navigation {
        let Some(route) = item.get("route").and_then(Value::as_str) else {
            continue;
        };
        if let Some((_, engine)) = ENGINE_ROUTES.iter().find(|(from, _)| *from == route) {
            item["route"] = Value::from(*engine);
        }
    }
}

/// Points the apps' People and Organisations items at the Contacts pages,
/// for a workspace whose navigation keeps them: the engine resolves an app's
/// items to its own pages. A view of them (`?view=`) is left out, because the
/// Contacts pages have none.
pub(crate) fn keep_contacts_pages(apps: &mut [Value]) {
    for app in apps {
        let Some(items) = app.get_mut("items").and_then(Value::as_array_mut) else {
            continue;
        };
        items.retain_mut(|item| {
            let Some(route) = item.get("route").and_then(Value::as_str) else {
                return true;
            };
            let (page, view) = match route.split_once('?') {
                Some((page, _)) => (page, true),
                None => (route, false),
            };
            let Some((contacts, _)) = ENGINE_ROUTES.iter().find(|(_, engine)| *engine == page)
            else {
                return true;
            };
            item["route"] = Value::from(*contacts);
            !view
        });
    }
}

/// Whether `tenant_id`'s People and Organisations open the engine pages. A
/// failed lookup is refused as unavailable: any answer would be a guess, and
/// one that differs from the last rebuilds the page the member is on.
pub(crate) async fn engine_pages(state: &AppState, tenant_id: Uuid) -> Result<bool, Response> {
    let Some(pool) = state.pool.as_ref() else {
        return Ok(false);
    };
    let cutover = crate::contacts_deprecation::cutover(state, tenant_id)
        .await
        .map_err(|_| {
            tracing::warn!("Contacts engine migration unavailable");
            unavailable()
        })?;
    if cutover.is_none() {
        return Ok(false);
    }
    let customised = customised(
        published_pages(pool, tenant_id)
            .await?
            .iter()
            .map(|(page, patches)| (page.as_str(), *patches)),
        saved_layouts(pool, tenant_id).await?,
    );
    Ok(opens_engine_pages(true, customised))
}

/// Each page's id with its count of published patches.
async fn published_pages(pool: &PgPool, tenant_id: Uuid) -> Result<Vec<(String, usize)>, Response> {
    let pages = platform_db::list_ui_metadata_page_states(pool, tenant_id)
        .await
        .map_err(|_| {
            tracing::warn!("Contacts page customisations unavailable");
            unavailable()
        })?;
    Ok(pages
        .iter()
        .map(|page| (page.page_id.clone(), page.published_patches().len()))
        .collect())
}

/// Whether each Contacts resource has a saved field layout.
async fn saved_layouts(pool: &PgPool, tenant_id: Uuid) -> Result<Vec<bool>, Response> {
    let mut layouts = Vec::with_capacity(CONTACTS_RESOURCES.len());
    for resource in CONTACTS_RESOURCES {
        let layout = platform_db::get_field_layout(pool, tenant_id, resource)
            .await
            .map_err(|_| {
                tracing::warn!("Contacts field layouts unavailable");
                unavailable()
            })?;
        layouts.push(layout.is_some());
    }
    Ok(layouts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_an_uncustomised_workspace_on_the_engine_opens_the_engine_pages() {
        assert!(opens_engine_pages(true, false));
        assert!(!opens_engine_pages(true, true));
        assert!(!opens_engine_pages(false, false));
        assert!(!opens_engine_pages(false, true));
    }

    #[test]
    fn published_contacts_patches_and_saved_layouts_are_customisations() {
        assert!(!customised([], [false, false]));
        // Pages published with nothing on them, and other plugins' pages,
        // change nothing for Contacts.
        assert!(!customised(
            [
                ("platform.contacts.person-detail", 0),
                ("example.loyalty.home", 3)
            ],
            [false, false]
        ));
        assert!(customised(
            [("platform.contacts.people-directory", 1)],
            [false, false]
        ));
        assert!(customised([], [false, true]));
        assert!(customised([], [true, false]));
    }

    #[test]
    fn contacts_navigation_points_at_the_engine_pages() {
        let mut navigation = vec![
            json!({"id": "contacts", "label": "People", "route": "/contacts", "icon": "people", "order": 100, "permission": "contacts.people.read"}),
            json!({"id": "contacts-organisations", "label": "Organisations", "route": "/contacts/organisations", "order": 110}),
            json!({"id": "objects.custom:project", "label": "Projects", "route": "/o/custom:project", "order": 1000}),
            json!({"id": "reports", "label": "Reports", "route": "/reports"}),
            json!({"id": "broken"}),
        ];
        route_to_engine(&mut navigation);
        assert_eq!(
            navigation[0],
            json!({"id": "contacts", "label": "People", "route": "/o/platform.contacts:person", "icon": "people", "order": 100, "permission": "contacts.people.read"})
        );
        assert_eq!(navigation[1]["route"], "/o/platform.contacts:organisation");
        assert_eq!(navigation[1]["label"], "Organisations");
        assert_eq!(navigation[2]["route"], "/o/custom:project");
        assert_eq!(navigation[3]["route"], "/reports");
        assert_eq!(navigation[4], json!({"id": "broken"}));
    }

    #[test]
    fn apps_keep_the_contacts_pages_with_the_navigation() {
        let mut apps = vec![
            json!({"id": "example.work:work", "label": "Work", "items": [
                {"id": "objects.example.work:job", "kind": "object", "label": "Jobs", "route": "/o/example.work:job", "object": "example.work:job"},
                {"id": "objects.example.work:job.board", "kind": "object", "label": "Jobs", "route": "/o/example.work:job?view=board", "object": "example.work:job", "view": "board"},
                {"id": "objects.platform.contacts:person", "kind": "object", "label": "Clients", "route": "/o/platform.contacts:person", "object": "platform.contacts:person"},
                {"id": "objects.platform.contacts:person.calendar", "kind": "object", "label": "Clients", "route": "/o/platform.contacts:person?view=calendar", "object": "platform.contacts:person", "view": "calendar"},
                {"id": "objects.platform.contacts:organisation", "kind": "object", "label": "Firms", "route": "/o/platform.contacts:organisation", "object": "platform.contacts:organisation"},
                {"id": "reports", "kind": "reports", "label": "Reports", "route": "/reports"},
                {"id": "broken"},
            ]}),
            json!({"id": "broken"}),
        ];
        keep_contacts_pages(&mut apps);
        assert_eq!(
            apps,
            [
                json!({"id": "example.work:work", "label": "Work", "items": [
                    {"id": "objects.example.work:job", "kind": "object", "label": "Jobs", "route": "/o/example.work:job", "object": "example.work:job"},
                    {"id": "objects.example.work:job.board", "kind": "object", "label": "Jobs", "route": "/o/example.work:job?view=board", "object": "example.work:job", "view": "board"},
                    {"id": "objects.platform.contacts:person", "kind": "object", "label": "Clients", "route": "/contacts", "object": "platform.contacts:person"},
                    {"id": "objects.platform.contacts:organisation", "kind": "object", "label": "Firms", "route": "/contacts/organisations", "object": "platform.contacts:organisation"},
                    {"id": "reports", "kind": "reports", "label": "Reports", "route": "/reports"},
                    {"id": "broken"},
                ]}),
                json!({"id": "broken"}),
            ]
        );
    }

    #[tokio::test]
    async fn a_failed_lookup_is_refused_and_never_moves_the_pages() {
        // Nothing listens there, so every lookup fails.
        let pool = sqlx::postgres::PgPoolOptions::new()
            .acquire_timeout(std::time::Duration::from_millis(200))
            .connect_lazy("postgres://nobody@127.0.0.1:1/none")
            .expect("a lazy pool");
        let state = AppState {
            pool: Some(pool),
            ..AppState::default()
        };
        let refused = engine_pages(&state, Uuid::now_v7())
            .await
            .expect_err("refused");
        assert_eq!(
            refused.status(),
            axum::http::StatusCode::SERVICE_UNAVAILABLE
        );
        let pool = state.pool.as_ref().expect("pool");
        for refused in [
            published_pages(pool, Uuid::now_v7()).await.map(|_| ()),
            saved_layouts(pool, Uuid::now_v7()).await.map(|_| ()),
        ] {
            assert_eq!(
                refused.expect_err("refused").status(),
                axum::http::StatusCode::SERVICE_UNAVAILABLE
            );
        }
        // Without a database there is nothing to look up.
        assert!(!engine_pages(&AppState::default(), Uuid::now_v7())
            .await
            .expect("no lookup"));
    }
}
