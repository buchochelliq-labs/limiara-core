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
        energy: Default::default(),
        arrival: Default::default(),
        activity: Default::default(),
        reminders: Default::default(),
        ways_from_here: false,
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
    (controller_over(directory, vault.clone(), platform), vault)
}

fn controller_over(
    directory: &std::path::Path,
    vault: Arc<dyn SessionVault>,
    platform: &str,
) -> Arc<Controller> {
    Controller::new(
        directory,
        AppSettings {
            redirect_uri: "http://127.0.0.1:47185/callback".into(),
            device_name: "Test".into(),
            platform: platform.into(),
        },
        Services {
            vault,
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
    )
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

/// The phone's kept summaries, as the platform hands them over.
struct KeptDays(std::sync::Mutex<Vec<platform_sync::EnergyDay>>);

impl platform_device::energy_share::EnergyDays for KeptDays {
    fn days(&self) -> Result<Vec<platform_sync::EnergyDay>, String> {
        Ok(self.0.lock().expect("days").clone())
    }
}

fn energy_day(day: chrono::NaiveDate, cpu: f64) -> platform_sync::EnergyDay {
    platform_sync::EnergyDay {
        day,
        app_version: "0.4.0".into(),
        os_version: "18.2 (22C152)".into(),
        model: "iPhone16,1".into(),
        totals: platform_sync::EnergyTotals {
            cpu_seconds: cpu,
            ..platform_sync::EnergyTotals::default()
        },
        actions: vec![platform_sync::EnergyAction {
            name: "sync_push".into(),
            count: 3,
            cpu_seconds: 0.5,
            ..platform_sync::EnergyAction::default()
        }],
    }
}

/// What a stand-in server saw of the device's battery days.
#[derive(Default)]
struct EnergyServer {
    /// The days of each upload, and `None` for each deletion.
    calls: std::sync::Mutex<Vec<Option<Vec<String>>>>,
    /// Answer `503` to everything about battery days and to sign-out, as
    /// while offline.
    down: std::sync::atomic::AtomicBool,
    /// Hold each upload until `release`, or far longer than a sign-out
    /// waits.
    stall: std::sync::atomic::AtomicBool,
    release: tokio::sync::Notify,
    /// Notified as each upload arrives.
    uploading: tokio::sync::Notify,
    /// Each deletion of the days and each sign-out heard, in order.
    heard: std::sync::Mutex<Vec<&'static str>>,
}

async fn energy_server(workspace: Uuid) -> (std::net::SocketAddr, Arc<EnergyServer>) {
    use axum::extract::State;
    use axum::http::StatusCode;
    use std::sync::atomic::Ordering;
    let seen = Arc::new(EnergyServer::default());
    let app = axum::Router::new()
        .route(
            "/oauth/token",
            post(move || async move {
                axum::Json(serde_json::json!({
                    "access_token": "access-1",
                    "refresh_token": "refresh-1",
                    "token_type": "Bearer",
                    "expires_in": 900,
                    "workspace_id": workspace,
                    "device_id": Uuid::now_v7(),
                    "offline_limit_seconds": 3_600,
                }))
            }),
        )
        .route(
            "/api/v1/workspaces/:workspace/devices/current/energy",
            axum::routing::put(
                |State(seen): State<Arc<EnergyServer>>,
                 axum::Json(body): axum::Json<serde_json::Value>| async move {
                    seen.uploading.notify_one();
                    if seen.stall.load(Ordering::SeqCst) {
                        let _ =
                            tokio::time::timeout(Duration::from_secs(120), seen.release.notified())
                                .await;
                    }
                    if seen.down.load(Ordering::SeqCst) {
                        return (
                            StatusCode::SERVICE_UNAVAILABLE,
                            axum::Json(serde_json::json!({})),
                        );
                    }
                    let days: Vec<String> = body["days"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|day| day["day"].as_str().map(str::to_owned))
                        .collect();
                    let stored = days.len();
                    seen.calls.lock().expect("calls").push(Some(days));
                    (
                        StatusCode::OK,
                        axum::Json(serde_json::json!({"stored": stored})),
                    )
                },
            )
            .delete(|State(seen): State<Arc<EnergyServer>>| async move {
                if seen.down.load(Ordering::SeqCst) {
                    return StatusCode::SERVICE_UNAVAILABLE;
                }
                seen.calls.lock().expect("calls").push(None);
                seen.heard.lock().expect("heard").push("delete days");
                StatusCode::NO_CONTENT
            }),
        )
        .route(
            "/api/v1/workspaces/:workspace/devices/current",
            axum::routing::delete(|State(seen): State<Arc<EnergyServer>>| async move {
                if seen.down.load(Ordering::SeqCst) {
                    StatusCode::SERVICE_UNAVAILABLE
                } else {
                    seen.heard.lock().expect("heard").push("sign out");
                    StatusCode::NO_CONTENT
                }
            }),
        )
        .with_state(seen.clone());
    (serve(app).await, seen)
}

/// Sharing is off until the member turns it on; then each day the server
/// lacks goes once, and turning it off stops sending and deletes what was
/// sent, retried while the server cannot be reached.
#[tokio::test]
async fn battery_days_are_shared_only_once_turned_on_and_taken_back() {
    use std::sync::atomic::Ordering;
    let workspace = Uuid::now_v7();
    let (address, server) = energy_server(workspace).await;
    let directory = tempfile::tempdir().expect("dir");
    let (phone, vault) = controller_on(
        directory.path(),
        stored(format!("http://{address}"), workspace),
        "ios",
    )
    .await;
    let today = chrono::Utc::now().date_naive();
    let yesterday = today - chrono::Duration::days(1);
    let before = today - chrono::Duration::days(2);
    let kept = Arc::new(KeptDays(std::sync::Mutex::new(vec![
        energy_day(before, 1.0),
        energy_day(yesterday, 2.0),
    ])));
    phone.set_energy_days(kept.clone());
    // Signed out: nothing to share with.
    assert!(!phone.energy_sharing().await.available);
    assert_eq!(
        phone
            .set_energy_sharing(true)
            .await
            .map_err(|error| error.code()),
        Err("auth.signed_out")
    );

    phone.resume().await;
    let status = phone.energy_sharing().await;
    assert!(status.available);
    assert!(!status.on, "off by default");
    phone.share_energy_when_due();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(server.calls.lock().expect("calls").is_empty());

    // On: the answer comes at once, the days go right after, and are kept
    // as sent with the session.
    let status = phone.set_energy_sharing(true).await.expect("on");
    assert!(status.on);
    phone.energy_settled().await;
    let status = phone.energy_sharing().await;
    assert_eq!(status.sent_days, 2);
    assert_eq!(status.problem, None);
    assert!(status.last_sent_at.is_some());
    assert_eq!(
        *server.calls.lock().expect("calls"),
        vec![Some(vec![before.to_string(), yesterday.to_string()])]
    );
    let saved = vault.load().await.expect("vault").expect("session");
    assert!(saved.energy.on);
    assert_eq!(saved.energy.sent.len(), 2);

    // Asking again changes nothing, so starts no exchange: a new day
    // waits for the next round after a sync.
    kept.0.lock().expect("days").push(energy_day(today, 3.0));
    let status = phone.set_energy_sharing(true).await.expect("on");
    assert_eq!(status.sent_days, 2);
    phone.energy_settled().await;
    assert_eq!(server.calls.lock().expect("calls").len(), 1);

    // Off while the server cannot be reached: sending stops at once, and
    // the deletion stays pending, stored.
    server.down.store(true, Ordering::SeqCst);
    let status = phone.set_energy_sharing(false).await.expect("off");
    assert!(!status.on);
    assert!(status.deletion_pending);
    assert_eq!(status.sent_days, 0);
    phone.energy_settled().await;
    let status = phone.energy_sharing().await;
    assert!(status.deletion_pending);
    assert!(status.problem.is_some());
    let saved = vault.load().await.expect("vault").expect("session");
    assert!(!saved.energy.on);
    assert!(saved.energy.deletion_pending);
    let calls = server.calls.lock().expect("calls").len();

    // Reachable again: asking for off with the deletion pending sends
    // it, and nothing else.
    server.down.store(false, Ordering::SeqCst);
    phone.set_energy_sharing(false).await.expect("off");
    phone.energy_settled().await;
    let status = phone.energy_sharing().await;
    assert!(!status.deletion_pending);
    assert_eq!(status.problem, None);
    let after = server.calls.lock().expect("calls").clone();
    assert_eq!(after.len(), calls + 1);
    assert_eq!(after.last(), Some(&None));
    assert!(
        !vault
            .load()
            .await
            .expect("vault")
            .expect("session")
            .energy
            .deletion_pending
    );

    // Signing out forgets sharing with the session.
    phone.set_energy_sharing(true).await.expect("on");
    phone.energy_settled().await;
    phone.sign_out().await;
    assert!(vault.load().await.expect("vault").is_none());
    assert!(!phone.energy_sharing().await.available);
    phone.shut_down().await;
}

/// Signing out with sharing on asks the server to delete the days first;
/// when it cannot be reached, the notice says the days stay.
#[tokio::test]
async fn signing_out_deletes_the_shared_days_or_says_they_stay() {
    use std::sync::atomic::Ordering;
    for down in [false, true] {
        let workspace = Uuid::now_v7();
        let (address, server) = energy_server(workspace).await;
        let directory = tempfile::tempdir().expect("dir");
        let (phone, _) = controller_on(
            directory.path(),
            stored(format!("http://{address}"), workspace),
            "ios",
        )
        .await;
        let today = chrono::Utc::now().date_naive();
        phone.set_energy_days(Arc::new(KeptDays(std::sync::Mutex::new(vec![energy_day(
            today - chrono::Duration::days(1),
            1.0,
        )]))));
        phone.resume().await;
        phone.set_energy_sharing(true).await.expect("on");
        phone.energy_settled().await;
        server.down.store(down, Ordering::SeqCst);
        phone.sign_out().await;
        let notice = phone.status().await.notice.unwrap_or_default();
        if down {
            assert!(notice.contains("battery days"), "{notice}");
        } else {
            assert_eq!(server.calls.lock().expect("calls").last(), Some(&None));
            assert!(!notice.contains("battery days"), "{notice}");
        }
        phone.shut_down().await;
    }
}

/// An upload under way when the member signs out is stopped: it cannot
/// spend the time sign-out allows, so the deletion and then the sign-out
/// still reach the server.
#[tokio::test]
async fn signing_out_stops_an_upload_under_way() {
    use std::sync::atomic::Ordering;
    let workspace = Uuid::now_v7();
    let (address, server) = energy_server(workspace).await;
    let directory = tempfile::tempdir().expect("dir");
    let (phone, vault) = controller_on(
        directory.path(),
        stored(format!("http://{address}"), workspace),
        "ios",
    )
    .await;
    let today = chrono::Utc::now().date_naive();
    phone.set_energy_days(Arc::new(KeptDays(std::sync::Mutex::new(vec![energy_day(
        today - chrono::Duration::days(1),
        1.0,
    )]))));
    phone.resume().await;
    server.stall.store(true, Ordering::SeqCst);
    phone.set_energy_sharing(true).await.expect("on");
    server.uploading.notified().await;
    let started = tokio::time::Instant::now();
    phone.sign_out().await;
    assert!(
        started.elapsed() < Duration::from_secs(8),
        "sign-out waited {:?}",
        started.elapsed()
    );
    assert_eq!(
        *server.heard.lock().expect("heard"),
        ["delete days", "sign out"]
    );
    assert_eq!(
        phone.status().await.notice.as_deref(),
        Some("Signed out. This device's copy of the workspace was deleted.")
    );
    assert!(vault.load().await.expect("vault").is_none());
    tokio::time::timeout(Duration::from_secs(5), phone.energy_settled())
        .await
        .expect("the stopped share is uncounted");
    phone.shut_down().await;
}

/// An upload under way when sharing is turned off and on again cannot
/// leave its days marked sent: the deletion that follows removes them from
/// the server, so they are sent again.
#[tokio::test]
async fn days_deleted_after_a_quick_off_and_on_are_sent_again() {
    use std::sync::atomic::Ordering;
    let workspace = Uuid::now_v7();
    let (address, server) = energy_server(workspace).await;
    let directory = tempfile::tempdir().expect("dir");
    let (phone, _) = controller_on(
        directory.path(),
        stored(format!("http://{address}"), workspace),
        "ios",
    )
    .await;
    let yesterday = chrono::Utc::now().date_naive() - chrono::Duration::days(1);
    phone.set_energy_days(Arc::new(KeptDays(std::sync::Mutex::new(vec![energy_day(
        yesterday, 1.0,
    )]))));
    phone.resume().await;
    server.stall.store(true, Ordering::SeqCst);
    phone.set_energy_sharing(true).await.expect("on");
    server.uploading.notified().await;
    phone.set_energy_sharing(false).await.expect("off");
    phone.set_energy_sharing(true).await.expect("on again");
    server.stall.store(false, Ordering::SeqCst);
    server.release.notify_one();
    tokio::time::timeout(Duration::from_secs(20), phone.energy_settled())
        .await
        .expect("settled");
    let day = Some(vec![yesterday.to_string()]);
    assert_eq!(
        *server.calls.lock().expect("calls"),
        vec![day.clone(), None, day]
    );
    let status = phone.energy_sharing().await;
    assert!(status.on);
    assert!(!status.deletion_pending);
    assert_eq!(status.sent_days, 1);
    phone.shut_down().await;
}

/// A vault whose saves take a while once `slow` is set, as a keychain
/// under load can, saying when one has started; and that panics on saving
/// battery days sent while `panic_on_sent` is set.
#[derive(Default)]
struct SlowVault {
    inner: MemoryVault,
    slow: std::sync::atomic::AtomicBool,
    /// Notified as each slow save starts.
    saving: tokio::sync::Notify,
    panic_on_sent: std::sync::atomic::AtomicBool,
}

#[async_trait::async_trait]
impl SessionVault for SlowVault {
    async fn load(&self) -> Result<Option<StoredSession>, platform_device::app::VaultError> {
        self.inner.load().await
    }

    async fn save(&self, session: &StoredSession) -> Result<(), platform_device::app::VaultError> {
        if self.panic_on_sent.load(std::sync::atomic::Ordering::SeqCst)
            && !session.energy.sent.is_empty()
        {
            panic!("the vault failed while saving the days sent");
        }
        if self.slow.load(std::sync::atomic::Ordering::SeqCst) {
            self.saving.notify_one();
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
        self.inner.save(session).await
    }

    async fn delete(&self) -> Result<(), platform_device::app::VaultError> {
        self.inner.delete().await
    }
}

/// A save already past its check when sign-out starts finishes before the
/// stored session is deleted, so it cannot store the session again.
#[tokio::test]
async fn a_save_under_way_cannot_outlive_sign_out() {
    let workspace = Uuid::now_v7();
    let directory = tempfile::tempdir().expect("dir");
    let vault = Arc::new(SlowVault::default());
    vault
        .save(&stored("http://127.0.0.1:1".into(), workspace))
        .await
        .expect("saved");
    let phone = controller_over(directory.path(), vault.clone(), "ios");
    phone.set_energy_days(Arc::new(KeptDays(std::sync::Mutex::new(Vec::new()))));
    phone.resume().await;
    vault.slow.store(true, std::sync::atomic::Ordering::SeqCst);
    let saving = tokio::spawn({
        let phone = phone.clone();
        async move { phone.set_energy_sharing(true).await }
    });
    // The save has started, past the check that the session is open: the
    // sign-out begins while it is under way, whatever the timing.
    vault.saving.notified().await;
    phone.sign_out().await;
    let _ = saving.await.expect("joined");
    assert!(
        vault.load().await.expect("vault").is_none(),
        "the session was stored again after sign-out"
    );
    phone.shut_down().await;
}

/// A share that panics is still uncounted and unmarked: sharing goes on
/// after it, and waiting for shares to settle ends.
#[tokio::test]
async fn a_share_that_panics_does_not_stop_sharing() {
    use std::sync::atomic::Ordering;
    let workspace = Uuid::now_v7();
    let (address, server) = energy_server(workspace).await;
    let directory = tempfile::tempdir().expect("dir");
    let vault = Arc::new(SlowVault::default());
    vault
        .save(&stored(format!("http://{address}"), workspace))
        .await
        .expect("saved");
    let phone = controller_over(directory.path(), vault.clone(), "ios");
    let today = chrono::Utc::now().date_naive();
    let kept = Arc::new(KeptDays(std::sync::Mutex::new(vec![energy_day(
        today - chrono::Duration::days(3),
        1.0,
    )])));
    phone.set_energy_days(kept.clone());
    phone.resume().await;
    vault.panic_on_sent.store(true, Ordering::SeqCst);
    let settled = || async {
        tokio::time::timeout(Duration::from_secs(10), phone.energy_settled())
            .await
            .expect("the shares settled")
    };
    // Turned on: the forced share panics after its upload.
    phone.set_energy_sharing(true).await.expect("on");
    settled().await;
    // A round after a sync panics the same way.
    kept.0
        .lock()
        .expect("days")
        .push(energy_day(today - chrono::Duration::days(2), 2.0));
    phone.share_energy_when_due();
    settled().await;
    assert_eq!(server.calls.lock().expect("calls").len(), 2);
    // The next round still runs.
    vault.panic_on_sent.store(false, Ordering::SeqCst);
    kept.0
        .lock()
        .expect("days")
        .push(energy_day(today - chrono::Duration::days(1), 3.0));
    phone.share_energy_when_due();
    settled().await;
    assert_eq!(server.calls.lock().expect("calls").len(), 3);
    phone.shut_down().await;
}

/// A device that keeps no battery reports cannot share any.
#[tokio::test]
async fn sharing_needs_a_device_that_keeps_reports() {
    let directory = tempfile::tempdir().expect("dir");
    let (controller, _) = controller(
        directory.path(),
        stored("http://127.0.0.1:1".into(), Uuid::now_v7()),
    )
    .await;
    controller.resume().await;
    assert!(!controller.energy_sharing().await.available);
    assert_eq!(
        controller
            .set_energy_sharing(true)
            .await
            .map_err(|error| error.code()),
        Err("device.energy_not_kept")
    );
    controller.shut_down().await;
}
