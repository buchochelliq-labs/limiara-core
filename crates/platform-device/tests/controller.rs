//! The controller's side of the replica change feed and the route context
//! (ADR 0034 §9): opening a workspace rebuilds subscribers, sign-out and a
//! wipe end the workspace with `workspace_cleared` before its storage goes,
//! and nothing of it follows. Plugins reach both only through the grant.

use axum::routing::post;
use platform_device::app::{
    AppSettings, Browser, Controller, DeviceProfile, LoopbackRedirects, MemoryVault, ProfileMember,
    ProfileWorkspace, Services, SessionVault, StoredSession,
};
use platform_device::capabilities::PluginDeclaration;
use platform_device::feed::{ChangeSubscription, ClearReason, RebuildReason, ReplicaChange};
use platform_device::route::RoutePattern;
use platform_device::MemoryKeys;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

struct NoBrowser;

impl Browser for NoBrowser {
    fn open(&self, _url: &str) -> Result<(), String> {
        Err("no browser in tests".into())
    }
}

fn stored(server: String, workspace: Uuid) -> StoredSession {
    StoredSession {
        server,
        refresh_token: "refresh".into(),
        offline_limit_seconds: 3_600,
        profile: DeviceProfile {
            device_id: Uuid::now_v7(),
            member: ProfileMember {
                id: Uuid::now_v7(),
                display_name: "Ada Lovelace".into(),
                email: None,
                permissions: BTreeSet::new(),
                roles: BTreeSet::new(),
                role_ids: Vec::new(),
            },
            workspace: ProfileWorkspace {
                id: workspace,
                name: "Analytical Engines".into(),
            },
        },
        assistant: Default::default(),
    }
}

async fn controller(
    directory: &std::path::Path,
    session: StoredSession,
) -> (Arc<Controller>, Arc<MemoryVault>) {
    controller_on(directory, session, "desktop").await
}

async fn controller_on(
    directory: &std::path::Path,
    session: StoredSession,
    platform: &str,
) -> (Arc<Controller>, Arc<MemoryVault>) {
    let vault = Arc::new(MemoryVault::default());
    vault.save(&session).await.expect("saved");
    let controller = Controller::new(
        directory,
        AppSettings {
            redirect_uri: "http://127.0.0.1:47185/callback".into(),
            device_name: "Test".into(),
            platform: platform.into(),
        },
        Services {
            vault: vault.clone(),
            keys: Arc::new(MemoryKeys::new()),
            local_workspaces: Arc::new(platform_device::app::MemoryLocalWorkspaces::default()),
            local_keys: Arc::new(platform_device::app::MemoryLocalKeys::default()),
            backup_keys: Arc::new(platform_device::backup::MemoryBackupKeys::default()),
            backup_folders: Arc::new(platform_device::auto_backup::NoBackupFolders),
            browser: Arc::new(NoBrowser),
            redirects: Arc::new(
                LoopbackRedirects::new("http://127.0.0.1:47185/callback").expect("loopback"),
            ),
        },
    );
    (controller, vault)
}

fn subscribe(controller: &Controller) -> ChangeSubscription {
    controller
        .grant(
            &PluginDeclaration::new("feed-test", &["device.replica_changes"]).expect("declaration"),
        )
        .replica_changes()
        .expect("declared")
}

/// The events until `last`, or until none comes for a while.
async fn until(
    subscription: &mut ChangeSubscription,
    last: &ReplicaChange,
) -> Vec<(Option<Uuid>, ReplicaChange)> {
    let mut seen = Vec::new();
    while let Some(event) = subscription.next_within(Duration::from_secs(20)).await {
        let done = &event.change == last;
        seen.push((event.workspace, event.change));
        if done {
            break;
        }
    }
    seen
}

#[tokio::test]
async fn sign_out_ends_the_workspace_with_workspace_cleared() {
    let directory = tempfile::tempdir().expect("dir");
    let workspace = Uuid::now_v7();
    // A server that cannot be reached: the replica opens offline, and
    // sign-out goes ahead without it.
    let (controller, vault) = controller(
        directory.path(),
        stored("http://127.0.0.1:1".into(), workspace),
    )
    .await;
    let mut feed = subscribe(&controller);
    let routes = controller
        .grant(&PluginDeclaration::new("route-test", &["device.route_context"]).expect("declared"));
    let routes = routes.route_context().expect("declared");

    controller.resume().await;
    let bridge = controller.bridge().expect("the replica opens offline");
    let response = bridge
        .handle(
            http::Request::builder()
                .method("POST")
                .uri(format!("/api/v1/workspaces/{workspace}/ui/route"))
                .header("content-type", "application/json")
                .body(br#"{"route":"home"}"#.to_vec())
                .expect("request"),
        )
        .await;
    assert_eq!(response.status(), 204);
    assert_eq!(
        routes.current().map(|route| (route.workspace, route.route)),
        Some((workspace, RoutePattern::Home))
    );

    controller.sign_out().await;
    let cleared = ReplicaChange::WorkspaceCleared {
        reason: ClearReason::SignedOut,
    };
    let events = until(&mut feed, &cleared).await;
    assert_eq!(
        events.first(),
        Some(&(
            None,
            ReplicaChange::Rebuild {
                reason: RebuildReason::Subscribed
            }
        )),
        "{events:?}"
    );
    assert_eq!(
        events.get(1),
        Some(&(
            Some(workspace),
            ReplicaChange::Rebuild {
                reason: RebuildReason::Opened
            }
        )),
        "{events:?}"
    );
    assert_eq!(
        events.last(),
        Some(&(Some(workspace), cleared)),
        "{events:?}"
    );
    // It is the last event for the workspace.
    assert!(feed.next_within(Duration::from_millis(500)).await.is_none());
    assert_eq!(controller.local_services().feed().workspace(), None);
    // The route went with it, and so did the stored session.
    assert_eq!(routes.current(), None);
    assert!(vault.load().await.expect("vault").is_none());
    controller.shut_down().await;
}

#[tokio::test]
async fn a_wipe_ends_the_workspace_with_workspace_cleared() {
    // A server that refuses the device and asks for its copy to be wiped.
    let app = axum::Router::new().route(
        "/oauth/token",
        post(|| async {
            (
                axum::http::StatusCode::BAD_REQUEST,
                axum::Json(serde_json::json!({"error": "invalid_grant", "wipe": true})),
            )
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("port");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move { axum::serve(listener, app).await });

    let directory = tempfile::tempdir().expect("dir");
    let workspace = Uuid::now_v7();
    let (controller, vault) = controller(
        directory.path(),
        stored(format!("http://{address}"), workspace),
    )
    .await;
    let mut feed = subscribe(&controller);
    // The sync loop's first request meets the refusal and wipes.
    controller.resume().await;
    let cleared = ReplicaChange::WorkspaceCleared {
        reason: ClearReason::Wiped,
    };
    let events = until(&mut feed, &cleared).await;
    assert_eq!(
        events.last(),
        Some(&(Some(workspace), cleared)),
        "{events:?}"
    );
    assert!(feed.next_within(Duration::from_millis(500)).await.is_none());
    assert!(controller.bridge().is_none());
    assert!(vault.load().await.expect("vault").is_none());
    controller.shut_down().await;
}

#[tokio::test]
async fn plugins_get_only_the_capabilities_they_declared() {
    let directory = tempfile::tempdir().expect("dir");
    let (controller, _) = controller(
        directory.path(),
        stored("http://127.0.0.1:1".into(), Uuid::now_v7()),
    )
    .await;
    let probe = controller
        .grant(&PluginDeclaration::new("probe", &["device.route_context"]).expect("declared"));
    assert_eq!(
        probe
            .replica_changes()
            .map(|_| ())
            .map_err(|error| error.code()),
        Err("device.capability_not_granted")
    );
    assert!(probe.route_context().is_ok());
    assert_eq!(
        probe.assistant().map(|_| ()).map_err(|error| error.code()),
        Err("device.capability_not_granted")
    );
    assert_eq!(
        PluginDeclaration::new("probe", &["device.camera"]).map_err(|error| error.code()),
        Err("device.capability_unknown")
    );
    controller.shut_down().await;
}

async fn ask(
    bridge: &platform_device::assistant::AssistantBridge,
    assistant: platform_objects::Assistant,
) -> Option<platform_device::assistant::errors::AssistantCode> {
    use platform_device::assistant::{AssistantRequest, Operation};
    bridge
        .call(AssistantRequest::new(assistant, true, Operation::Describe))
        .await
        .into_result()
        .err()
        .map(|error| error.code)
}

#[tokio::test]
async fn the_assistant_bridge_follows_the_signed_in_workspace() {
    use platform_device::assistant::errors::AssistantCode;
    use platform_device::assistant::DeviceAssistantSettings;
    use platform_objects::Assistant;
    let directory = tempfile::tempdir().expect("dir");
    let (phone, vault) = controller_on(
        directory.path(),
        stored("http://127.0.0.1:1".into(), Uuid::now_v7()),
        "ios",
    )
    .await;
    let bridge = phone
        .grant(&PluginDeclaration::new("siri", &["device.assistant"]).expect("declared"))
        .assistant()
        .expect("granted");
    // Before the workspace opens, and for the wrong assistant.
    assert_eq!(
        ask(&bridge, Assistant::Siri).await,
        Some(AssistantCode::SignedOut)
    );
    phone.resume().await;
    assert_eq!(
        ask(&bridge, Assistant::Gemini).await,
        Some(AssistantCode::Invalid)
    );
    // Open, with no policy taken yet: assistant access is off.
    assert_eq!(
        ask(&bridge, Assistant::Siri).await,
        Some(AssistantCode::Disabled)
    );
    // The member's device setting is kept with the session.
    assert_eq!(
        phone.assistant_settings(),
        DeviceAssistantSettings::default()
    );
    let off = DeviceAssistantSettings {
        assistant_access: false,
        indexing: true,
    };
    phone.set_assistant_settings(off).await.expect("saved");
    assert_eq!(
        vault
            .load()
            .await
            .expect("vault")
            .map(|stored| stored.assistant),
        Some(off)
    );
    assert_eq!(phone.assistant_settings(), off);
    // Sign-out closes it before the replica goes.
    phone.sign_out().await;
    assert_eq!(
        ask(&bridge, Assistant::Siri).await,
        Some(AssistantCode::SignedOut)
    );

    // The desktop has no assistant.
    let directory = tempfile::tempdir().expect("dir");
    let (desktop, _) = controller(
        directory.path(),
        stored("http://127.0.0.1:1".into(), Uuid::now_v7()),
    )
    .await;
    desktop.resume().await;
    let bridge = desktop
        .grant(&PluginDeclaration::new("any", &["device.assistant"]).expect("declared"))
        .assistant()
        .expect("granted");
    assert_eq!(
        ask(&bridge, Assistant::Siri).await,
        Some(AssistantCode::Invalid)
    );
    desktop.sign_out().await;
    phone.shut_down().await;
    desktop.shut_down().await;
}

/// On mobile data with syncing on it turned off, the sync loop sends
/// nothing; once the phone is on another network it syncs at once.
#[tokio::test]
async fn syncing_waits_for_another_network_when_mobile_data_is_off() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let syncs = Arc::new(AtomicUsize::new(0));
    let counted = syncs.clone();
    // The server is down for everything: the profile watch and the held
    // loop's token check fail quietly, but a sync attempt reports its
    // failure, so the status tells whether the loop tried.
    let app = axum::Router::new().fallback(move |uri: axum::http::Uri| {
        let counted = counted.clone();
        async move {
            if ["/objects/changes", "/composite", "/sync/"]
                .iter()
                .any(|part| uri.path().contains(part))
            {
                counted.fetch_add(1, Ordering::SeqCst);
            }
            axum::http::StatusCode::SERVICE_UNAVAILABLE
        }
    });
    let address = serve(app).await;

    let directory = tempfile::tempdir().expect("dir");
    let (controller, _) = controller_on(
        directory.path(),
        stored(format!("http://{address}"), Uuid::now_v7()),
        "ios",
    )
    .await;
    controller.set_sync_on_mobile_data(false);
    controller.set_network(true);
    controller.resume().await;
    // The replica opens offline; syncing waits.
    assert!(controller.bridge().is_some());
    assert!(controller.status().await.sync_held);
    assert_eq!(
        controller.wake(Duration::from_secs(5)).await,
        Ok(platform_device::app::WakeOutcome::Held)
    );
    tokio::time::sleep(Duration::from_millis(800)).await;
    let status = controller.status().await;
    assert_eq!(status.sync_error, None, "synced on mobile data");
    assert_eq!(syncs.load(Ordering::SeqCst), 0, "synced on mobile data");

    // Wi-Fi: the loop tries to sync.
    controller.set_network(false);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while controller.status().await.sync_error.is_none() {
        assert!(tokio::time::Instant::now() < deadline, "never synced");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!controller.status().await.sync_held);
    controller.shut_down().await;
}

/// Holding syncing is not going offline: a device revoked while it waits
/// for another network is still wiped, through a token refresh, and
/// nothing is synced meanwhile.
#[tokio::test]
async fn a_device_revoked_while_syncing_waits_is_still_wiped() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let syncs = Arc::new(AtomicUsize::new(0));
    let counted = syncs.clone();
    let app = axum::Router::new()
        .route(
            "/oauth/token",
            post(|| async {
                (
                    axum::http::StatusCode::BAD_REQUEST,
                    axum::Json(serde_json::json!({"error": "invalid_grant", "wipe": true})),
                )
            }),
        )
        .fallback(move || {
            let counted = counted.clone();
            async move {
                counted.fetch_add(1, Ordering::SeqCst);
                axum::http::StatusCode::SERVICE_UNAVAILABLE
            }
        });
    let address = serve(app).await;

    let directory = tempfile::tempdir().expect("dir");
    let (controller, vault) = controller_on(
        directory.path(),
        stored(format!("http://{address}"), Uuid::now_v7()),
        "ios",
    )
    .await;
    controller.set_sync_on_mobile_data(false);
    controller.set_network(true);
    controller.resume().await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while vault.load().await.expect("vault").is_some() {
        assert!(tokio::time::Instant::now() < deadline, "never wiped");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(syncs.load(Ordering::SeqCst), 0, "synced on mobile data");
    controller.shut_down().await;
}

/// In the background the held loop does not run: a wake while syncing is
/// held still refreshes the token, so a revoked phone on battery is wiped
/// at the next push rather than when it is next opened or plugged in.
#[tokio::test]
async fn a_held_wake_still_wipes_a_revoked_device() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let revoked = Arc::new(AtomicBool::new(false));
    let syncs = Arc::new(AtomicUsize::new(0));
    let (flag, counted) = (revoked.clone(), syncs.clone());
    let app = axum::Router::new()
        .route(
            "/oauth/token",
            post(move || {
                let flag = flag.clone();
                async move {
                    if flag.load(Ordering::SeqCst) {
                        (
                            axum::http::StatusCode::BAD_REQUEST,
                            axum::Json(serde_json::json!({"error": "invalid_grant", "wipe": true})),
                        )
                    } else {
                        (
                            axum::http::StatusCode::SERVICE_UNAVAILABLE,
                            axum::Json(serde_json::json!({})),
                        )
                    }
                }
            }),
        )
        .fallback(move || {
            let counted = counted.clone();
            async move {
                counted.fetch_add(1, Ordering::SeqCst);
                axum::http::StatusCode::SERVICE_UNAVAILABLE
            }
        });
    let address = serve(app).await;

    let directory = tempfile::tempdir().expect("dir");
    let (controller, vault) = controller_on(
        directory.path(),
        stored(format!("http://{address}"), Uuid::now_v7()),
        "ios",
    )
    .await;
    controller.set_sync_only_while_charging(true);
    controller.set_power(false);
    controller.resume().await;
    // The held loop's first check has run and found the device in order.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(vault.load().await.expect("vault").is_some());

    revoked.store(true, Ordering::SeqCst);
    assert_eq!(
        controller.wake(Duration::from_secs(5)).await,
        Ok(platform_device::app::WakeOutcome::Wiped)
    );
    assert!(vault.load().await.expect("vault").is_none());
    assert_eq!(syncs.load(Ordering::SeqCst), 0, "synced on battery");
    controller.shut_down().await;
}

/// A held wake's budget bounds how long it waits, never the refresh
/// itself: a rotation the server has made is kept even when its answer
/// comes after the budget, so the spent token is never sent again (which
/// would revoke the device).
#[tokio::test]
async fn a_held_wake_keeps_a_rotation_that_outlasts_its_budget() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let workspace = Uuid::now_v7();
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let app = axum::Router::new().route(
        "/oauth/token",
        post(move || {
            let counted = counted.clone();
            async move {
                let call = counted.fetch_add(1, Ordering::SeqCst) + 1;
                // The held loop's first check answers at once; the wake's
                // refresh answers after its budget.
                if call > 1 {
                    tokio::time::sleep(Duration::from_millis(800)).await;
                }
                axum::Json(serde_json::json!({
                    "access_token": format!("access-{call}"),
                    "refresh_token": format!("refresh-{call}"),
                    "token_type": "Bearer",
                    "expires_in": 900,
                    "workspace_id": workspace,
                    "device_id": Uuid::now_v7(),
                    "offline_limit_seconds": 3_600,
                }))
            }
        }),
    );
    let address = serve(app).await;

    let directory = tempfile::tempdir().expect("dir");
    let (controller, vault) = controller_on(
        directory.path(),
        stored(format!("http://{address}"), workspace),
        "ios",
    )
    .await;
    controller.set_sync_only_while_charging(true);
    controller.set_power(false);
    controller.resume().await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        vault
            .load()
            .await
            .expect("vault")
            .expect("session")
            .refresh_token,
        "refresh-1"
    );

    assert_eq!(
        controller.wake(Duration::from_millis(100)).await,
        Ok(platform_device::app::WakeOutcome::Held)
    );
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        vault
            .load()
            .await
            .expect("vault")
            .expect("session")
            .refresh_token,
        "refresh-2",
        "the rotation the server made was dropped"
    );
    controller.shut_down().await;
}

async fn serve(app: axum::Router) -> std::net::SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("port");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move { axum::serve(listener, app).await });
    address
}

/// Mobile data alone holds nothing while the member allows it, and the
/// preference alone holds nothing on another network.
#[tokio::test]
async fn only_mobile_data_with_the_preference_off_holds_syncing() {
    let directory = tempfile::tempdir().expect("dir");
    let (controller, _) = controller(
        directory.path(),
        stored("http://127.0.0.1:1".into(), Uuid::now_v7()),
    )
    .await;
    assert!(controller.sync_allowed());
    controller.set_network(true);
    assert!(controller.sync_allowed());
    controller.set_network(false);
    controller.set_sync_on_mobile_data(false);
    assert!(controller.sync_allowed());
    controller.set_network(true);
    assert!(!controller.sync_allowed());
    controller.set_sync_on_mobile_data(true);
    assert!(controller.sync_allowed());
    controller.shut_down().await;
}

/// With syncing only while charging, a device on battery holds syncing,
/// and the status says what it waits for; mobile data is named first.
#[tokio::test]
async fn syncing_only_while_charging_waits_for_power() {
    use platform_device::app::SyncHold;
    let directory = tempfile::tempdir().expect("dir");
    let (controller, _) = controller(
        directory.path(),
        stored("http://127.0.0.1:1".into(), Uuid::now_v7()),
    )
    .await;
    // Devices that never report power count as charging.
    controller.set_sync_only_while_charging(true);
    assert!(controller.sync_allowed());
    controller.set_power(false);
    assert!(!controller.sync_allowed());
    controller.resume().await;
    let status = controller.status().await;
    assert!(status.sync_held);
    assert_eq!(status.sync_held_for, Some(SyncHold::Power));

    controller.set_sync_on_mobile_data(false);
    controller.set_network(true);
    assert_eq!(
        controller.status().await.sync_held_for,
        Some(SyncHold::MobileData)
    );
    controller.set_network(false);
    controller.set_power(true);
    assert!(controller.sync_allowed());
    assert_eq!(controller.status().await.sync_held_for, None);
    controller.set_power(false);
    assert_eq!(
        controller.wake(Duration::from_secs(1)).await,
        Ok(platform_device::app::WakeOutcome::Held)
    );
    controller.set_sync_only_while_charging(false);
    assert!(controller.sync_allowed());
    controller.shut_down().await;
}

/// Exiting closes the workspace's files but keeps them, their key and the
/// stored session: the next launch opens the same workspace.
#[tokio::test]
async fn shutting_down_closes_the_workspace_and_keeps_it() {
    let directory = tempfile::tempdir().expect("dir");
    let workspace = Uuid::now_v7();
    let (controller, vault) = controller(
        directory.path(),
        stored("http://127.0.0.1:1".into(), workspace),
    )
    .await;
    controller.resume().await;
    assert!(controller.bridge().is_some(), "the replica opens offline");

    controller.shut_down().await;
    assert!(controller.bridge().is_none());
    assert!(vault.load().await.expect("vault").is_some());

    controller.resume().await;
    assert!(controller.bridge().is_some(), "the workspace was kept");
    controller.shut_down().await;
}
