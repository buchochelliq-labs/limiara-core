//! The Limiara app shell for desktop and mobile (ADR 0024 §5).
//!
//! The shell's webview loads the same React shell as the browser, from the
//! `limiara://` scheme. One handler answers that scheme:
//!
//! - `/api/device/session` is the app's sign-in (ADR 0029): its state, and
//!   signing in, out and into the demonstration workspace, run by
//!   `platform_device::app::Controller`;
//! - `/api/device/local` lists, creates, opens and deletes local workspaces
//!   (`local`), each delete after the phone's own owner check;
//! - `/api/device/appearance` takes the member's resolved appearance, keeps
//!   it for the next launch and applies it to the native chrome
//!   (`appearance`);
//! - `/api/device/contacts/add` opens the phone's New Contact screen
//!   from a record, when the workspace allows it (`contact_add`);
//! - `/api/device/message` opens the phone's Messages with a text
//!   already written, on the iPhone app only (`message_open`);
//! - `/api/device/arrival` keeps the member's arrival prompt setting and
//!   answers the questions the phone raises on arriving, on the iPhone app
//!   only (`arrival`);
//! - `/api/device/activity` keeps the member's setting for the activity in
//!   progress on the lock screen, says what the workspace declares, and
//!   answers a tap on it (`activity`);
//! - `/api/device/reminders` keeps the member's setting for the notices
//!   some minutes before their own records, and answers a tap on one, on
//!   the iPhone app only (`reminders`);
//! - `/api/device/navigation` opens directions to a place in the member's
//!   own maps app, on the iPhone app only (`navigation`);
//! - `/api/device/map` draws records on the phone's own map, in the
//!   rectangle a page leaves for it, on the iPhone app only (`maps`);
//! - `/api/device/photos` takes and chooses photos for a record's field, on
//!   the iPhone app only, and `/api/device/files` says which images are still
//!   on their way to a record (`photos`);
//! - `/api/device/energy` answers the phone's battery reports, exports
//!   them, and turns sharing their daily summaries with the signed-in
//!   workspace on and off (`energy`);
//! - the rest of `/api/...` goes to the local command bridge
//!   (`platform-device`), which answers with the server's own routes over
//!   the replica on the device, or `401 auth.signed_out` while no workspace
//!   is open;
//! - everything else is the embedded web build, with `index.html` for the
//!   shell's client-side routes.
//!
//! Because both come from one origin, the web shell's relative `/api/v1`
//! requests reach the bridge unchanged, and nothing else can: there is no
//! port, no network listener and no third-party script in the origin.

use http::header::{CACHE_CONTROL, CONTENT_TYPE};
use http::{HeaderValue, Method, Request, Response, StatusCode};
use platform_device::app::{Controller, SignInError};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

pub mod activity;
pub mod address;
pub mod address_engines;
pub mod app;
pub mod appearance;
pub mod arrival;
pub mod backup;
pub mod contact_add;
pub mod contact_pick;
pub mod country_region;
pub mod device_region;
pub mod energy;
pub mod extend;
pub mod fixture;
pub mod images;
pub mod keychain;
pub mod local;
pub mod maps;
pub mod message_open;
pub mod navigation;
#[cfg(any(mobile, test))]
pub mod phone;
pub mod photos;
pub mod place_lists;
pub mod probe;
pub mod reminders;
pub mod speech;

/// The app's own sign-in route, answered by the shell rather than the
/// bridge, so it works while no workspace is open.
pub const SESSION_PATH: &str = "/api/device/session";

/// The scheme the webview loads the shell from.
pub const SCHEME: &str = "limiara";

/// The shell's content security policy. Scripts, styles, images and
/// requests come only from the shell's own origin; nothing frames it and
/// nothing is embedded. Inline styles stay allowed because the React shell
/// sets `style` attributes.
pub const CONTENT_SECURITY_POLICY: &str = "default-src 'self'; script-src 'self'; \
style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src 'self'; \
object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

/// One embedded file of the web build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub bytes: Vec<u8>,
    pub mime_type: String,
}

/// Where the shell finds the web build: Tauri's embedded assets in the app,
/// a map in tests.
pub trait Assets: Send + Sync {
    fn get(&self, path: &str) -> Option<Asset>;
}

impl Assets for HashMap<String, Asset> {
    fn get(&self, path: &str) -> Option<Asset> {
        HashMap::get(self, path).cloned()
    }
}

/// Answers the `limiara://` scheme.
#[derive(Clone)]
pub struct Shell {
    controller: Arc<Controller>,
    assets: Arc<dyn Assets>,
    /// Where the demonstration workspace's file goes.
    directory: PathBuf,
    /// The phone's owner check, asked before every delete.
    owner: Arc<dyn local::OwnerCheck>,
    device: Arc<RwLock<DeviceState>>,
    /// Told after a local workspace is created or deleted.
    local_changed: Option<Arc<dyn Fn() + Send + Sync>>,
    /// The phone's battery reports, where the platform keeps them.
    energy: Option<Arc<dyn energy::EnergySource>>,
    /// Address lookup from the platform's maps, paced and capped.
    address: Arc<address::Lookups>,
    /// Pick from Contacts, through the platform's contact picker.
    contact_pick: Arc<contact_pick::ContactPicks>,
    /// Add to Contacts, through the platform's New Contact screen.
    contact_add: Arc<contact_add::ContactAdds>,
    /// Opening Messages with a text written, where the device has it
    /// (ADR 0041 §9): only the iPhone app.
    message_open: Arc<message_open::MessageOpens>,
    /// Directions in the member's own maps app (ADR 0041 §3).
    navigation: Arc<navigation::Navigation>,
    /// Speech recognised on the phone only (ADR 0051 §2).
    speech: Arc<speech::Listening>,
    /// The arrival prompt, where the device has it (ADR 0041 §13): only
    /// the iPhone app.
    arrival: Arc<arrival::Arrivals>,
    /// The activity in progress on the lock screen, where the device has
    /// it (ADR 0054): only the iPhone app.
    activity: Arc<activity::Activities>,
    /// The notices before the member's own records, where the device has
    /// them.
    reminders: Arc<reminders::Reminders>,
    /// The map under a page, where the device draws one (ADR 0041 §10):
    /// only the iPhone app.
    maps: Arc<maps::Maps>,
    /// The camera and the photo picker, where the device has them (ADR 0055
    /// §7): only the iPhone app.
    photos: Arc<photos::Photos>,
    /// The platform's file sheets, for manual exports and restore.
    files: backup::FileState,
    /// An automatic backup after a change is on its way: later changes
    /// do not ask for another until it is done.
    backup_asked: Arc<std::sync::atomic::AtomicBool>,
    /// Where the member's appearance is kept, and the platform's chrome.
    appearance: appearance::AppearanceState,
}

/// What the platform told the shell.
#[derive(Debug)]
struct DeviceState {
    /// The address the member set in the platform's settings, offered on
    /// the sign-in screen. Only a suggestion: signing in still goes
    /// through the browser.
    suggested_address: Option<String>,
    /// Why local workspaces cannot be used here, if so: on iOS, when their
    /// directory could not be given complete file protection.
    local_unavailable: Option<String>,
    /// Remind the member, each time a local workspace opens, that it has
    /// no backup.
    remind_no_backup: bool,
    /// The name the form for a new local workspace starts with.
    default_owner_name: Option<String>,
}

impl Default for DeviceState {
    fn default() -> Self {
        Self {
            suggested_address: None,
            local_unavailable: None,
            remind_no_backup: true,
            default_owner_name: None,
        }
    }
}

/// Runs slow work off the calling thread, at most one at a time, folding
/// the requests made while one waits into it: a burst of changes costs one
/// more run, not one each.
pub struct Coalesced {
    work: Box<dyn Fn() + Send + Sync>,
    pending: std::sync::atomic::AtomicBool,
    running: std::sync::Mutex<()>,
}

impl Coalesced {
    pub fn new(work: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            work: Box::new(work),
            pending: std::sync::atomic::AtomicBool::new(false),
            running: std::sync::Mutex::new(()),
        })
    }

    /// Asks for a run; returns at once.
    pub fn ask(self: &Arc<Self>) {
        use std::sync::atomic::Ordering;
        // One already waits: it will see what changed.
        if self.pending.swap(true, Ordering::SeqCst) {
            return;
        }
        let this = self.clone();
        std::thread::spawn(move || {
            let _running = this
                .running
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            this.pending.store(false, Ordering::SeqCst);
            (this.work)();
        });
    }
}

/// The bytes the files under `directory` take, not following links. What
/// cannot be read counts as nothing: it is a figure for the member, not a
/// quota.
pub fn storage_used(directory: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return 0;
    };
    entries
        .filter_map(Result::ok)
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => storage_used(&entry.path()),
            Ok(kind) if kind.is_file() => entry.metadata().map(|meta| meta.len()).unwrap_or(0),
            _ => 0,
        })
        .sum()
}

impl Shell {
    pub fn new(
        controller: Arc<Controller>,
        assets: Arc<dyn Assets>,
        directory: impl Into<PathBuf>,
    ) -> Self {
        Self {
            controller,
            assets,
            directory: directory.into(),
            owner: Arc::new(local::NoOwnerCheck),
            device: Arc::new(RwLock::new(DeviceState::default())),
            local_changed: None,
            energy: None,
            address: Arc::new(address::Lookups::none()),
            contact_pick: Arc::new(contact_pick::ContactPicks::none()),
            message_open: Arc::new(message_open::MessageOpens::none()),
            navigation: Arc::new(navigation::Navigation::default()),
            contact_add: Arc::new(contact_add::ContactAdds::none()),
            speech: Arc::new(speech::Listening::none()),
            arrival: Arc::new(arrival::Arrivals::none()),
            activity: Arc::new(activity::Activities::none()),
            reminders: Arc::new(reminders::Reminders::none()),
            maps: Arc::new(maps::Maps::default()),
            photos: Arc::new(photos::Photos::none()),
            files: backup::FileState::none(),
            backup_asked: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            appearance: appearance::AppearanceState::default(),
        }
    }

    /// Where `PUT /api/device/appearance` keeps the member's appearance for
    /// the next launch, and the platform's chrome that applies it. Without
    /// them it is answered and neither kept nor applied.
    pub fn with_appearance(
        mut self,
        directory: Option<PathBuf>,
        chrome: Option<Arc<dyn appearance::Chrome>>,
    ) -> Self {
        self.appearance = appearance::AppearanceState::new(directory, chrome);
        self
    }

    /// Applies the appearance kept from the last launch, before the page
    /// sends one, so the app starts in the member's theme.
    pub fn apply_remembered_appearance(&self) {
        self.appearance.apply_remembered();
    }

    /// After a change to the open local workspace, backs it up to its
    /// folder if one is due (at most once a day, ADR 0024, "Automatic
    /// backups"), in a task of its own: the change's answer never waits for
    /// it. While one is on its way, later changes ask for nothing more;
    /// closing and going to the background catch them.
    pub(crate) fn back_up_after_change(&self) {
        use std::sync::atomic::Ordering;
        if self.backup_asked.swap(true, Ordering::SeqCst) {
            return;
        }
        let controller = self.controller.clone();
        let asked = self.backup_asked.clone();
        tokio::spawn(async move {
            let outcome = controller
                .auto_backup(platform_device::auto_backup::BackupTrigger::Changed)
                .await;
            asked.store(false, Ordering::SeqCst);
            // A failure is kept for the bar; the code is all that is logged.
            if let Err(error) = outcome {
                eprintln!("an automatic backup could not start: {}", error.code());
            }
        });
    }

    /// Waits for an automatic backup asked for after a change, for tests.
    #[doc(hidden)]
    pub async fn backups_settled(&self) {
        use std::sync::atomic::Ordering;
        while self.backup_asked.load(Ordering::SeqCst) {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        self.controller.backups_written().await;
    }

    /// Calls `listener` after a local workspace is created or deleted, as
    /// the phone's diagnostics count them.
    pub fn on_local_change(mut self, listener: Arc<dyn Fn() + Send + Sync>) -> Self {
        self.local_changed = Some(listener);
        self
    }

    /// The platform's owner check. Without one, deleting a local workspace
    /// is refused.
    pub fn with_owner_check(mut self, owner: Arc<dyn local::OwnerCheck>) -> Self {
        self.owner = owner;
        self
    }

    /// The platform's file sheets, and the app's own directory where
    /// exports are written before they are offered. Without them, exports
    /// and restore are refused.
    pub fn with_files(mut self, files: Arc<dyn backup::Files>, scratch: PathBuf) -> Self {
        self.files = backup::FileState::new(files, scratch);
        self
    }

    /// Where `GET /api/device/energy` reads the phone's battery reports.
    pub fn with_energy(mut self, energy: Arc<dyn energy::EnergySource>) -> Self {
        self.energy = Some(energy);
        self
    }

    /// Where `/api/device/address-lookup` looks addresses up.
    /// `platform` is its name in the workspace's address lookup setting.
    pub fn with_address(mut self, lookups: address::Lookups, platform: &'static str) -> Self {
        self.address = Arc::new(lookups);
        // The map and the arrival prompt look addresses up there too, on a
        // phone with maps of its own (ADR 0046 §4.4).
        if let Some(positions) = address::Positions::over(&self.address, platform) {
            self.controller
                .local_services()
                .positions()
                .set_source(Arc::new(positions));
        }
        self
    }

    /// Where `/api/device/speech` listens.
    pub fn with_speech(mut self, listening: speech::Listening) -> Self {
        self.speech = Arc::new(listening);
        self
    }

    /// Where `/api/device/contacts/add` opens the New Contact screen.
    pub fn with_contact_add(mut self, adds: contact_add::ContactAdds) -> Self {
        self.contact_add = Arc::new(adds);
        self
    }

    /// Where `/api/device/arrival` reaches the phone's circles.
    pub fn with_arrival(mut self, arrivals: arrival::Arrivals) -> Self {
        self.arrival = Arc::new(arrivals);
        self
    }

    /// Where `/api/device/reminders` reaches the phone's notices.
    pub fn with_reminders(mut self, reminders: reminders::Reminders) -> Self {
        self.reminders = Arc::new(reminders);
        self
    }

    /// Where `/api/device/map` reaches the phone's map.
    pub fn with_maps(mut self, maps: maps::Maps) -> Self {
        self.maps = Arc::new(maps);
        self
    }

    /// Where `/api/device/activity` reaches the phone's lock screen.
    pub fn with_activity(mut self, activities: activity::Activities) -> Self {
        self.activity = Arc::new(activities);
        self
    }

    /// The app was opened by a tap on its activity (ADR 0054 §2).
    pub fn activity_tapped(&self) {
        self.activity.tapped();
    }

    /// Where `/api/device/message` opens Messages.
    pub fn with_message_open(mut self, opens: message_open::MessageOpens) -> Self {
        self.message_open = Arc::new(opens);
        self
    }

    /// Where `/api/device/photos` takes and chooses photos.
    pub fn with_photos(mut self, photos: photos::Photos) -> Self {
        self.photos = Arc::new(photos);
        self
    }

    /// Where `/api/device/navigation` opens directions.
    pub fn with_navigation(mut self, navigation: navigation::Navigation) -> Self {
        self.navigation = Arc::new(navigation);
        self
    }

    /// Where `/api/device/contact-pick` picks a contact.
    pub fn with_contact_pick(mut self, picks: contact_pick::ContactPicks) -> Self {
        self.contact_pick = Arc::new(picks);
        self
    }

    /// The workspace address from the platform's settings, suggested on
    /// the sign-in screen; `None` or blank suggests nothing.
    pub fn suggest_address(&self, address: Option<&str>) {
        let address = address
            .map(str::trim)
            .filter(|address| !address.is_empty() && address.len() <= 2048)
            .map(str::to_owned);
        if let Ok(mut device) = self.device.write() {
            device.suggested_address = address;
        }
    }

    /// Whether to remind the member, each time a local workspace opens,
    /// that it has no backup.
    pub fn remind_no_backup(&self, remind: bool) {
        if let Ok(mut device) = self.device.write() {
            device.remind_no_backup = remind;
        }
    }

    /// The name the form for a new local workspace starts with, from the
    /// platform's settings. Only a suggestion, so one the controller would
    /// refuse (blank, too long, or with control or invisible formatting
    /// characters) suggests nothing.
    pub fn default_owner_name(&self, name: Option<&str>) {
        let name = name.and_then(platform_device::app::local_name);
        if let Ok(mut device) = self.device.write() {
            device.default_owner_name = name;
        }
    }

    /// Local workspaces cannot be used on this device, for `reason`: they
    /// are listed, but not created, opened or deleted.
    pub fn local_unavailable(&self, reason: impl Into<String>) {
        if let Ok(mut device) = self.device.write() {
            device.local_unavailable = Some(reason.into());
        }
    }

    /// Local workspaces can be used again, as once the phone protected
    /// their directory after all.
    pub fn local_available(&self) {
        if let Ok(mut device) = self.device.write() {
            device.local_unavailable = None;
        }
    }

    /// Whether local workspaces cannot be used on this device now.
    pub fn local_is_unavailable(&self) -> bool {
        self.device
            .read()
            .map(|device| device.local_unavailable.is_some())
            .unwrap_or(true)
    }

    pub fn controller(&self) -> &Arc<Controller> {
        &self.controller
    }

    /// Answers one request from the webview.
    pub async fn respond(&self, request: Request<Vec<u8>>) -> Response<Vec<u8>> {
        let path = request.uri().path().to_owned();
        if path == SESSION_PATH {
            return secure(no_store(self.session(request).await));
        }
        if path == appearance::APPEARANCE_PATH {
            return secure(no_store(self.appearance.respond(&request)));
        }
        if path == local::LOCAL_PATH || path.starts_with("/api/device/local/") {
            let unavailable = self
                .device
                .read()
                .ok()
                .and_then(|device| device.local_unavailable.clone());
            let routes = local::LocalRoutes {
                shell: self,
                controller: &self.controller,
                owner: self.owner.as_ref(),
                files: &self.files,
                unavailable,
                changed: self.local_changed.as_deref(),
            };
            let deleting = request.method() == Method::DELETE;
            let response = routes.respond(request).await;
            if deleting && response.status().is_success() {
                self.photos.clear_copies();
            }
            return secure(no_store(response));
        }
        if matches!(
            path.as_str(),
            address::LOOKUP_PATH
                | address::SUGGESTIONS_PATH
                | address::PLACE_PATH
                | place_lists::LIST_PATH
        ) {
            let response = self.address.respond(&request).await;
            return secure(no_store(response));
        }
        if path == speech::SPEECH_PATH || path == speech::SPEECH_STOP_PATH {
            let response = self.speech.respond(&request).await;
            return secure(no_store(response));
        }
        if path == contact_pick::CONTACT_PICK_PATH {
            let response = self.contact_pick.respond(&request).await;
            return secure(no_store(response));
        }
        if path == arrival::ARRIVAL_PATH || path == arrival::ARRIVAL_PROMPT_PATH {
            let response = self.arrival.respond(&self.controller, &request).await;
            return secure(no_store(response));
        }
        if path == activity::ACTIVITY_PATH || path == activity::ACTIVITY_OPENED_PATH {
            let response = self.activity.respond(&self.controller, &request).await;
            return secure(no_store(response));
        }
        if path == reminders::REMINDERS_PATH || path == reminders::REMINDERS_OPENED_PATH {
            let response = self.reminders.respond(&self.controller, &request).await;
            return secure(no_store(response));
        }
        if maps::Maps::answers(&path) {
            let response = self.maps.respond(&self.controller, &request).await;
            return secure(no_store(response));
        }
        if path == message_open::MESSAGE_PATH {
            // Messages opens over the app, and the phone starts an activity
            // only for an app in front: the change just saved is shown
            // first (ADR 0054 §4). It never stops Messages from opening.
            if request.method() == Method::POST {
                self.activity.before_leaving(&self.controller).await;
            }
            let response = self.message_open.respond(&request).await;
            return secure(no_store(response));
        }
        if path == navigation::NAVIGATION_PATH {
            let response = self.navigation.respond(&request).await;
            return secure(no_store(response));
        }
        if path == contact_add::CONTACT_ADD_PATH {
            let response = self.contact_add.respond(&request).await;
            let saved = request.method() == Method::POST
                && response.status().is_success()
                && serde_json::from_slice::<Value>(response.body())
                    .is_ok_and(|body| body["result"] == "saved");
            if saved {
                // A save was recorded: it goes with the next push, and in
                // the next backup of a local workspace.
                self.controller.local_change();
                self.back_up_after_change();
            }
            return secure(no_store(response));
        }
        if photos::Photos::answers(&path) {
            let shell = self.clone();
            // As after a write through the bridge, for each photo saved.
            let saved = move || {
                shell.controller.local_change();
                shell.back_up_after_change();
            };
            let response = self.photos.respond(&self.controller, &request, saved).await;
            return secure(no_store(response));
        }
        if path == energy::SHARING_PATH {
            let response = energy::sharing(&request, &self.controller).await;
            return secure(no_store(response));
        }
        if path == energy::EXPORT_PATH {
            let response = energy::export(request.method(), self.energy.clone(), &self.files).await;
            return secure(no_store(response));
        }
        if path == energy::ENERGY_PATH {
            // The platform answers on its own thread: off the runtime's.
            let method = request.method().clone();
            let source = self.energy.clone();
            let response =
                tokio::task::spawn_blocking(move || energy::respond(&method, source.as_deref()))
                    .await
                    .unwrap_or_else(|_| {
                        problem(
                            StatusCode::SERVICE_UNAVAILABLE,
                            "device.energy_unavailable",
                            "the phone's battery reports could not be read; try again",
                        )
                    });
            return secure(no_store(response));
        }
        if path == "/api" || path.starts_with("/api/") {
            // The route message (ADR 0034 §9) stays on the device: nothing
            // to push.
            let writes = !matches!(*request.method(), Method::GET | Method::HEAD)
                && !path.ends_with("/ui/route");
            // Named by the request's shape only, for the battery reports.
            let _mark = platform_device::marks::Mark::begin(
                self.controller.marks(),
                platform_device::marks::Action::of_request(request.method(), &path),
            );
            let response = match self.controller.bridge() {
                Some(bridge) => bridge.handle(request).await,
                None => problem(
                    StatusCode::UNAUTHORIZED,
                    "auth.signed_out",
                    "sign in to a workspace on this device",
                ),
            };
            if writes && response.status().is_success() {
                // The foreground sync pushes the change after a pause.
                self.controller.local_change();
                self.back_up_after_change();
            }
            return secure(no_store(response));
        }
        if !matches!(*request.method(), Method::GET | Method::HEAD) {
            return secure(plain(StatusCode::METHOD_NOT_ALLOWED));
        }
        match self.asset(&path) {
            Some(asset) => {
                // The page is loaded again: the map the one before it
                // showed is over, and nothing else would end it.
                if asset.mime_type.starts_with("text/html") {
                    self.controller.local_services().maps().page_loaded();
                }
                let mut response = Response::new(if request.method() == Method::HEAD {
                    Vec::new()
                } else {
                    asset.bytes
                });
                if let Ok(value) = HeaderValue::from_str(&asset.mime_type) {
                    response.headers_mut().insert(CONTENT_TYPE, value);
                }
                secure(response)
            }
            None => secure(plain(StatusCode::NOT_FOUND)),
        }
    }

    /// The file for a path; a path without a file extension is one of the
    /// shell's own routes, answered by `index.html`. Plugin object names
    /// hold a dot (`/o/platform.sales:lead`), so a dot alone does not make
    /// an extension: only letters and digits after the last one do.
    fn asset(&self, path: &str) -> Option<Asset> {
        if path.split('/').any(|segment| segment == "..") {
            return None;
        }
        let file = if path == "/" { "/index.html" } else { path };
        if let Some(asset) = self.assets.get(file) {
            return Some(asset);
        }
        let last = path.rsplit('/').next().unwrap_or_default();
        if let Some((_, extension)) = last.rsplit_once('.') {
            if !extension.is_empty() && extension.chars().all(|c| c.is_ascii_alphanumeric()) {
                return None;
            }
        }
        self.assets.get("/index.html")
    }

    /// `GET` the sign-in state; `POST {"address": …}` to sign in through the
    /// system browser, or `{"demo": true}` for the demonstration workspace;
    /// `DELETE` to cancel a sign-in or sign out, which deletes the device's
    /// copy of the workspace.
    async fn session(&self, request: Request<Vec<u8>>) -> Response<Vec<u8>> {
        let controller = &self.controller;
        match *request.method() {
            Method::GET => {}
            Method::POST => {
                let body: Value = serde_json::from_slice(request.body()).unwrap_or(Value::Null);
                let started = if body["demo"] == Value::Bool(true) {
                    match fixture::open(&self.directory).await {
                        Ok(host) => controller.show_demo(host),
                        Err(_) => {
                            return problem(
                                StatusCode::SERVICE_UNAVAILABLE,
                                "device.storage_unavailable",
                                "the demonstration workspace could not be opened",
                            )
                        }
                    }
                } else {
                    controller.start_sign_in(body["address"].as_str().unwrap_or_default())
                };
                match started {
                    Ok(()) => {}
                    Err(error @ SignInError::InvalidAddress) => {
                        return problem(
                            StatusCode::BAD_REQUEST,
                            "device.address_invalid",
                            &error.to_string(),
                        )
                    }
                    Err(error @ SignInError::Busy) => {
                        return problem(StatusCode::CONFLICT, "device.busy", &error.to_string())
                    }
                    Err(error @ SignInError::LocalWorkspace) => {
                        return problem(
                            StatusCode::CONFLICT,
                            "device.workspace_local",
                            &error.to_string(),
                        )
                    }
                }
            }
            Method::DELETE => controller.sign_out().await,
            _ => return plain(StatusCode::METHOD_NOT_ALLOWED),
        }
        json_response(StatusCode::OK, &self.status().await)
    }

    /// The controller's status with what the shell adds: the suggested
    /// address and the member's preferences. The session route and the
    /// local-workspace actions answer it alike, since the app replaces its
    /// status with whichever it gets.
    pub(crate) async fn status(&self) -> Value {
        let mut status = json!(self.controller.status().await);
        if let Ok(device) = self.device.read() {
            if let Some(address) = &device.suggested_address {
                status["suggested_address"] = Value::String(address.clone());
            }
            if let Some(name) = &device.default_owner_name {
                status["default_owner_name"] = Value::String(name.clone());
            }
            status["remind_no_backup"] = Value::Bool(device.remind_no_backup);
        }
        // The open local workspace's automatic backups, for its bar.
        if let Ok(backup) = self.controller.backup_status().await {
            status["auto_backup"] = json!(backup);
        }
        // Whether its backup key is in iCloud Keychain; absent on a device
        // without it.
        if let Ok(Some(shared)) = self.controller.key_sharing().await {
            status["key_sharing"] = Value::Bool(shared);
        }
        status
    }
}

pub(crate) fn json_response(status: StatusCode, body: &Value) -> Response<Vec<u8>> {
    let mut response = Response::new(serde_json::to_vec(body).unwrap_or_default());
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    response
}

/// A problem answer in the server's shape.
pub(crate) fn problem(status: StatusCode, code: &str, detail: &str) -> Response<Vec<u8>> {
    let mut response = json_response(
        status,
        &json!({"type": "about:blank", "status": status.as_u16(), "code": code, "detail": detail}),
    );
    response.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/problem+json"),
    );
    response
}

fn no_store(mut response: Response<Vec<u8>>) -> Response<Vec<u8>> {
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

pub(crate) fn plain(status: StatusCode) -> Response<Vec<u8>> {
    let mut response = Response::new(Vec::new());
    *response.status_mut() = status;
    response
}

/// The headers every response carries.
fn secure(mut response: Response<Vec<u8>>) -> Response<Vec<u8>> {
    let headers = response.headers_mut();
    headers.insert(
        "content-security-policy",
        HeaderValue::from_static(CONTENT_SECURITY_POLICY),
    );
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    response
}

/// The URL the main window opens. Windows and Android webviews reach custom
/// schemes as `http://<scheme>.localhost`.
pub fn start_url() -> &'static str {
    if cfg!(any(windows, target_os = "android")) {
        "http://limiara.localhost/"
    } else {
        "limiara://localhost/"
    }
}
