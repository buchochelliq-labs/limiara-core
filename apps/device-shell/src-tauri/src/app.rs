//! The app itself: the window over the `limiara://` scheme, shared by the
//! desktop binary and the mobile entry point (Tauri builds the iOS and
//! Android apps from this library).

use crate::extend::{ExtensionError, ExtraPlugin, ExtraPlugins};
use crate::{start_url, Asset, Assets, Shell, SCHEME};
use platform_device::app::{AppSettings, Browser, Controller, Redirects, Services};
use std::sync::Arc;
use tauri::{AppHandle, Manager, Runtime, WebviewUrl, WebviewWindowBuilder};

/// The redirect URI desktop builds register in
/// `platform.devices.redirect_uris` (ADR 0029).
#[cfg(desktop)]
const DESKTOP_REDIRECT_URI: &str = "http://127.0.0.1:47185/callback";

/// The web build embedded in the app by `tauri::generate_context!`.
struct Embedded<R: Runtime>(AppHandle<R>);

impl<R: Runtime> Assets for Embedded<R> {
    fn get(&self, path: &str) -> Option<Asset> {
        self.0
            .asset_resolver()
            .get(path.to_owned())
            .map(|asset| Asset {
                bytes: asset.bytes,
                mime_type: asset.mime_type,
            })
    }
}

/// The member's default browser: the system browser RFC 8252 asks for, with
/// their existing sign-in at the identity provider.
#[cfg(desktop)]
struct SystemBrowser;

#[cfg(desktop)]
impl Browser for SystemBrowser {
    fn open(&self, url: &str) -> Result<(), String> {
        open::that_detached(url).map_err(|error| error.to_string())
    }
}

/// This build's redirect URI and the ports that open the browser and
/// receive the redirect.
type SignInPorts = (String, Arc<dyn Browser>, Arc<dyn Redirects>);

/// Desktop: the default browser and a loopback redirect (RFC 8252 §7.3).
#[cfg(desktop)]
fn sign_in_ports<R: Runtime>(_app: &tauri::App<R>) -> Result<SignInPorts, String> {
    let redirect_uri =
        std::env::var("LIMIARA_REDIRECT_URI").unwrap_or_else(|_| DESKTOP_REDIRECT_URI.to_owned());
    let redirects = platform_device::app::LoopbackRedirects::new(&redirect_uri)
        .map_err(|error| format!("the redirect URI is invalid: {error}"))?;
    Ok((redirect_uri, Arc::new(SystemBrowser), Arc::new(redirects)))
}

/// Phones: `ASWebAuthenticationSession` or a Custom Tab, redirecting to the
/// app's private-use scheme, its application id (RFC 8252 §7.1).
#[cfg(mobile)]
fn sign_in_ports(app: &tauri::App<tauri::Wry>) -> Result<SignInPorts, String> {
    let browser = app
        .try_state::<device_browser::Browser<tauri::Wry>>()
        .ok_or("the sign-in browser plugin did not start")?
        .inner()
        .clone();
    let sign_in = Arc::new(crate::phone::BrowserSignIn::new(
        app.config().identifier.clone(),
        Arc::new(move |url: &str, scheme: &str| {
            browser
                .authenticate(url, scheme)
                .map_err(|error| error.to_string())
        }),
    ));
    let redirect_uri = sign_in.redirect_uri();
    let opener: Arc<dyn Browser> = sign_in.clone();
    let receiver: Arc<dyn Redirects> = sign_in;
    Ok((redirect_uri, opener, receiver))
}

/// Hands the platform's push events to the controller (ADR 0030 §5): the
/// APNs token goes to the server, and each content-free push runs one
/// budgeted sync, whose outcome completes the push for iOS.
#[cfg(target_os = "ios")]
fn follow_push(app: &tauri::App<tauri::Wry>, controller: Arc<Controller>) {
    use device_push::Event;
    use platform_device::app::PushProvider;
    let Some(push) = app
        .try_state::<device_push::Push<tauri::Wry>>()
        .map(|push| push.inner().clone())
    else {
        return;
    };
    let follow = move || loop {
        match push.next() {
            Ok(Event::Token { token }) => {
                // Sent again whenever a workspace opens, so a failure here
                // costs nothing.
                let _ = tauri::async_runtime::block_on(
                    controller.register_push(PushProvider::Apns, &token),
                );
            }
            Ok(Event::Wake { id, received_at }) => {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|since| since.as_secs_f64())
                    .unwrap_or(received_at);
                let result = match crate::phone::wake_budget(received_at, now) {
                    Some(budget) => {
                        let outcome = tauri::async_runtime::block_on(controller.wake(budget));
                        // What the sync moved, or a wipe cleared, reaches
                        // the phone before iOS stops the app again.
                        tauri::async_runtime::block_on(
                            controller.reminders_handed(crate::phone::NOTICES_BUDGET),
                        );
                        crate::phone::finished(&outcome)
                    }
                    // Its time ran out while an earlier wake synced.
                    None => device_push::Finished::Failed,
                };
                let _ = push.finish(id, result);
            }
            // Without the push entitlement, the app syncs when it is opened.
            Ok(Event::Unavailable { .. }) => {}
            Err(_) => return,
        }
    };
    let _ = std::thread::Builder::new()
        .name("push".into())
        .spawn(follow);
}

/// The desktop window follows the member's appearance: its light or dark
/// style, and the canvas behind the page.
#[cfg(desktop)]
struct WindowChrome<R: Runtime>(AppHandle<R>);

#[cfg(desktop)]
impl<R: Runtime> crate::appearance::Chrome for WindowChrome<R> {
    fn apply(&self, appearance: &crate::appearance::NativeAppearance) -> Result<(), String> {
        use crate::appearance::Mode;
        let Some(window) = self.0.get_webview_window("main") else {
            return Ok(());
        };
        let theme = match appearance.mode {
            Mode::System => None,
            Mode::Light => Some(tauri::Theme::Light),
            Mode::Dark => Some(tauri::Theme::Dark),
        };
        window.set_theme(theme).map_err(|error| error.to_string())?;
        let dark = match appearance.mode {
            Mode::Dark => true,
            Mode::Light => false,
            Mode::System => matches!(window.theme(), Ok(tauri::Theme::Dark)),
        };
        let canvas = if dark {
            appearance.dark.canvas
        } else {
            appearance.light.canvas
        };
        window
            .set_background_color(Some(tauri::window::Color(
                canvas.0, canvas.1, canvas.2, 255,
            )))
            .map_err(|error| error.to_string())
    }
}

/// The phone's chrome follows the member's appearance, through the system
/// plugin: the window's light or dark style, its background and its tint.
#[cfg(target_os = "ios")]
struct PhoneChrome(device_system::System<tauri::Wry>);

#[cfg(target_os = "ios")]
impl crate::appearance::Chrome for PhoneChrome {
    fn apply(&self, appearance: &crate::appearance::NativeAppearance) -> Result<(), String> {
        self.0
            .appearance(appearance)
            .map_err(|error| error.to_string())
    }
}

/// The phone's owner check, through the system plugin's `LAContext`.
#[cfg(target_os = "ios")]
struct PhoneOwnerCheck(device_system::System<tauri::Wry>);

#[cfg(target_os = "ios")]
#[async_trait::async_trait]
impl crate::local::OwnerCheck for PhoneOwnerCheck {
    async fn available(&self) -> bool {
        let system = self.0.clone();
        tauri::async_runtime::spawn_blocking(move || system.owner_check_available())
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or(false)
    }

    async fn verify(&self, reason: &str) -> crate::local::OwnerVerdict {
        use crate::local::OwnerVerdict;
        let system = self.0.clone();
        let reason = reason.to_owned();
        match tauri::async_runtime::spawn_blocking(move || system.verify_owner(&reason)).await {
            Ok(Ok(device_system::OwnerCheck::Passed)) => OwnerVerdict::Passed,
            Ok(Ok(device_system::OwnerCheck::Declined)) => OwnerVerdict::Declined,
            Ok(Ok(device_system::OwnerCheck::Unavailable { message })) => {
                OwnerVerdict::Unavailable(message)
            }
            // Anything but a pass keeps the workspace. The plugin's own
            // error stays in the log, not on the screen.
            Ok(Err(error)) => {
                eprintln!("the owner check could not be asked: {error}");
                OwnerVerdict::Unavailable("the phone could not ask now".into())
            }
            Err(error) => {
                eprintln!("the owner check could not be asked: {error}");
                OwnerVerdict::Unavailable("the phone could not ask now".into())
            }
        }
    }
}

/// The export sheet and the file picker, through the system plugin.
#[cfg(target_os = "ios")]
struct PhoneFiles(device_system::System<tauri::Wry>);

#[cfg(target_os = "ios")]
#[async_trait::async_trait]
impl crate::backup::Files for PhoneFiles {
    fn available(&self) -> bool {
        true
    }

    async fn share(&self, path: &std::path::Path) -> crate::backup::Shared {
        use crate::backup::Shared;
        let system = self.0.clone();
        let path = path.to_string_lossy().into_owned();
        match tauri::async_runtime::spawn_blocking(move || system.share(&path)).await {
            Ok(Ok(device_system::Shared::Shared)) => Shared::Shared,
            Ok(Ok(device_system::Shared::Cancelled)) => Shared::Cancelled,
            Ok(Ok(device_system::Shared::Unavailable { message })) => Shared::Unavailable(message),
            Ok(Err(error)) => {
                eprintln!("the export sheet could not be shown: {error}");
                Shared::Unavailable("the phone could not show the export sheet".into())
            }
            Err(error) => {
                eprintln!("the export sheet could not be shown: {error}");
                Shared::Unavailable("the phone could not show the export sheet".into())
            }
        }
    }

    async fn choose_folder(&self) -> crate::backup::ChosenFolder {
        use crate::backup::ChosenFolder;
        let system = self.0.clone();
        match tauri::async_runtime::spawn_blocking(move || system.choose_folder()).await {
            Ok(Ok(device_system::FolderPick::Chosen { bookmark, name })) => {
                ChosenFolder::Chosen { bookmark, name }
            }
            Ok(Ok(device_system::FolderPick::Cancelled)) => ChosenFolder::Cancelled,
            Ok(Ok(device_system::FolderPick::Unavailable { message })) => {
                ChosenFolder::Unavailable(message)
            }
            Ok(Err(error)) => {
                eprintln!("the folder picker could not be shown: {error}");
                ChosenFolder::Unavailable("the phone could not show the folder picker".into())
            }
            Err(error) => {
                eprintln!("the folder picker could not be shown: {error}");
                ChosenFolder::Unavailable("the phone could not show the folder picker".into())
            }
        }
    }

    async fn pick(&self) -> crate::backup::Picked {
        use crate::backup::Picked;
        let system = self.0.clone();
        match tauri::async_runtime::spawn_blocking(move || system.pick_file()).await {
            Ok(Ok(device_system::Picked::Picked { path })) => Picked::File(path.into()),
            Ok(Ok(device_system::Picked::Cancelled)) => Picked::Cancelled,
            Ok(Ok(device_system::Picked::Unavailable { message })) => Picked::Unavailable(message),
            Ok(Err(error)) => {
                eprintln!("the file picker could not be shown: {error}");
                Picked::Unavailable("the phone could not show the file picker".into())
            }
            Err(error) => {
                eprintln!("the file picker could not be shown: {error}");
                Picked::Unavailable("the phone could not show the file picker".into())
            }
        }
    }
}

/// Where backup keys can be kept for the member's other devices: iCloud
/// Keychain on a phone (ADR 0024, "Keys"); nowhere on other devices yet.
fn shared_backup_keys() -> Option<Arc<dyn platform_device::backup::SharedBackupKeys>> {
    #[cfg(target_os = "ios")]
    return Some(Arc::new(crate::keychain::ICloudKeychain::default()));
    #[cfg(not(target_os = "ios"))]
    None
}

/// The folder automatic backups go to, through the system plugin, which
/// resolves the bookmark and writes under file coordination.
#[cfg(target_os = "ios")]
struct PhoneFolders {
    system: device_system::System<tauri::Wry>,
    /// A call to the platform is still running. A file provider can hold
    /// one past the controller's wait; until it returns, later calls fail
    /// at once rather than queue behind it.
    busy: Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(target_os = "ios")]
impl PhoneFolders {
    fn new(system: device_system::System<tauri::Wry>) -> Self {
        Self {
            system,
            busy: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    /// Runs `call` on a blocking thread, unless an earlier call is still
    /// running.
    async fn call<T: Send + 'static>(
        &self,
        call: impl FnOnce(device_system::System<tauri::Wry>) -> T + Send + 'static,
    ) -> Result<T, platform_device::auto_backup::FolderError> {
        use std::sync::atomic::Ordering;
        let busy_message = || {
            platform_device::auto_backup::FolderError::Failed(
                "the folder is still busy with an earlier backup".into(),
            )
        };
        if self.busy.swap(true, Ordering::SeqCst) {
            return Err(busy_message());
        }
        let system = self.system.clone();
        let busy = self.busy.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let answer = call(system);
            busy.store(false, Ordering::SeqCst);
            answer
        })
        .await
        .map_err(|error| {
            eprintln!("the backup folder could not be reached: {error}");
            platform_device::auto_backup::FolderError::Failed(
                "the phone could not reach the folder".into(),
            )
        })
    }
}

#[cfg(target_os = "ios")]
fn folder_error(
    problem: device_system::FolderProblem,
) -> platform_device::auto_backup::FolderError {
    use platform_device::auto_backup::FolderError;
    match problem {
        device_system::FolderProblem::Gone => FolderError::Gone,
        device_system::FolderProblem::Refused => FolderError::Refused,
        device_system::FolderProblem::Failed(message) => FolderError::Failed(message),
    }
}

#[cfg(target_os = "ios")]
#[async_trait::async_trait]
impl platform_device::auto_backup::BackupFolders for PhoneFolders {
    async fn write(
        &self,
        bookmark: &[u8],
        file: &std::path::Path,
        name: &str,
    ) -> Result<platform_device::auto_backup::FolderWrite, platform_device::auto_backup::FolderError>
    {
        use platform_device::auto_backup::{FolderError, FolderWrite};
        let bookmark = bookmark.to_vec();
        let path = file.to_string_lossy().into_owned();
        let name = name.to_owned();
        match self
            .call(move |system| system.write_to_folder(&bookmark, &path, &name))
            .await?
        {
            Ok(Ok(written)) => Ok(FolderWrite {
                names: written.names,
                refreshed: written.refreshed,
            }),
            Ok(Err(problem)) => Err(folder_error(problem)),
            Err(error) => {
                eprintln!("the backup folder could not be written: {error}");
                Err(FolderError::Failed(
                    "the phone could not write to the folder".into(),
                ))
            }
        }
    }

    async fn delete(
        &self,
        bookmark: &[u8],
        names: &[String],
    ) -> Result<(), platform_device::auto_backup::FolderError> {
        use platform_device::auto_backup::FolderError;
        let bookmark = bookmark.to_vec();
        let names = names.to_vec();
        match self
            .call(move |system| system.delete_from_folder(&bookmark, &names))
            .await?
        {
            Ok(outcome) => outcome.map_err(folder_error),
            Err(error) => {
                eprintln!("old backups could not be deleted: {error}");
                Err(FolderError::Failed(
                    "the phone could not delete from the folder".into(),
                ))
            }
        }
    }
}

/// Where exports are written before the export sheet offers them: the
/// app's temporary directory, which no device backup holds, under complete
/// file protection. If it cannot be protected, exports are not offered.
#[cfg(target_os = "ios")]
fn with_phone_files(shell: Shell, system: &device_system::System<tauri::Wry>) -> Shell {
    let scratch = std::env::temp_dir().join("exports");
    match system.protect(&scratch.to_string_lossy()) {
        Ok(()) => shell.with_files(Arc::new(PhoneFiles(system.clone())), scratch),
        Err(error) => {
            eprintln!("the exports' directory could not be protected: {error}");
            shell
        }
    }
}

/// The battery reports the phone keeps, read through the system plugin.
#[cfg(target_os = "ios")]
struct PhoneEnergy(device_system::System<tauri::Wry>);

#[cfg(target_os = "ios")]
impl crate::energy::EnergySource for PhoneEnergy {
    fn reports(&self) -> Result<Vec<device_system::EnergyReport>, String> {
        self.0.energy_reports().map_err(|error| error.to_string())
    }

    fn export(&self, path: &std::path::Path) -> Result<usize, String> {
        let path = path
            .to_str()
            .ok_or_else(|| "the export's path is not UTF-8".to_owned())?;
        self.0
            .energy_export(path)
            .map_err(|error| error.to_string())
    }
}

/// Complete file protection for the folders of workspaces' sealed files,
/// through the system plugin, which on a phone also checks that a new file
/// takes it (ADR 0055 §4).
#[cfg(target_os = "ios")]
struct PhoneProtection(device_system::System<tauri::Wry>);

#[cfg(target_os = "ios")]
#[async_trait::async_trait]
impl platform_device::FileProtection for PhoneProtection {
    async fn protect(&self, folder: &std::path::Path) -> bool {
        let Some(folder) = folder.to_str().map(str::to_owned) else {
            return false;
        };
        let system = self.0.clone();
        // The plugin's call waits for its answer.
        let protected = tauri::async_runtime::spawn_blocking(move || system.protect(&folder)).await;
        match protected {
            Ok(Ok(())) => true,
            Ok(Err(error)) => {
                eprintln!("a workspace's files could not be protected: {error}");
                false
            }
            Err(_) => false,
        }
    }
}

/// The system's own maps, through the places plugin.
#[cfg(target_os = "ios")]
struct PhonePlaces(device_places::Places<tauri::Wry>);

#[cfg(target_os = "ios")]
impl crate::address_engines::DeviceMaps for PhonePlaces {
    fn suggest(
        &self,
        text: &str,
        region: Option<device_places::Region>,
    ) -> Result<Vec<device_places::Suggestion>, device_places::PlacesError> {
        self.0.suggest(text, region)
    }

    fn find(&self, text: &str) -> Result<Option<device_places::Place>, device_places::PlacesError> {
        self.0.find(text)
    }
}

/// Region in the phone's settings, through the system plugin.
#[cfg(target_os = "ios")]
struct PhoneRegion(device_system::System<tauri::Wry>);

#[cfg(target_os = "ios")]
#[async_trait::async_trait]
impl crate::device_region::DeviceRegion for PhoneRegion {
    async fn region(&self) -> Option<String> {
        let system = self.0.clone();
        tauri::async_runtime::spawn_blocking(move || system.region())
            .await
            .ok()?
            .ok()?
    }
}

/// This platform's name in the workspace's address lookup setting; `None`
/// on a desktop, which has none there yet (ADR 0046 §4.3).
const ADDRESS_PLATFORM: Option<&str> = if cfg!(target_os = "ios") {
    Some("ios")
} else if cfg!(target_os = "android") {
    Some("android")
} else {
    None
};

/// What this platform offers to build an address engine from, and the
/// country it is set to: all that address lookup needs of a new platform.
#[cfg(not(target_os = "ios"))]
fn address_offers(
    _app: &tauri::App<tauri::Wry>,
) -> (
    crate::address_engines::Platform,
    Arc<dyn crate::device_region::DeviceRegion>,
) {
    (
        crate::address_engines::Platform::default(),
        Arc::new(crate::device_region::NoRegion),
    )
}

#[cfg(target_os = "ios")]
fn address_offers(
    app: &tauri::App<tauri::Wry>,
) -> (
    crate::address_engines::Platform,
    Arc<dyn crate::device_region::DeviceRegion>,
) {
    use tauri::Manager as _;
    let maps = app
        .try_state::<device_places::Places<tauri::Wry>>()
        .map(|places| {
            Arc::new(PhonePlaces(places.inner().clone()))
                as Arc<dyn crate::address_engines::DeviceMaps>
        });
    let region: Arc<dyn crate::device_region::DeviceRegion> =
        match app.try_state::<device_system::System<tauri::Wry>>() {
            Some(system) => Arc::new(PhoneRegion(system.inner().clone())),
            None => Arc::new(crate::device_region::NoRegion),
        };
    (crate::address_engines::Platform { maps }, region)
}

/// Address lookup on this platform: its address engine, if it has one, with
/// the limits in the plugin's configuration and today's count beside the
/// app's data. It is on only while the open workspace's setting for the
/// platform is (ADR 0046 §4.3).
fn address_lookups(
    app: &tauri::App<tauri::Wry>,
    platform: &'static str,
    directory: &std::path::Path,
    controller: Arc<Controller>,
) -> crate::address::Lookups {
    let (offers, region) = address_offers(app);
    crate::address::Lookups::new(
        crate::address_engines::engine_for(platform, offers),
        Arc::new(crate::address::WorkspaceSwitch::new(controller, platform).with_region(region)),
        crate::address::Limits::from_config(app.config().plugins.0.get(device_places::NAME)),
        Some(directory.join("address-lookups.json")),
    )
    .with_lists(crate::place_lists::Lists::built_in())
}

/// One contact from the phone's Contacts, through the contacts plugin.
#[cfg(target_os = "ios")]
struct PhoneContacts(device_contacts::Contacts<tauri::Wry>);

#[cfg(target_os = "ios")]
impl crate::contact_pick::ContactPicker for PhoneContacts {
    fn pick(&self) -> Result<Option<device_contacts::Contact>, String> {
        self.0.pick().map_err(|error| error.0)
    }
}

/// The phone's camera and photo picker (ADR 0055 §7).
#[cfg(target_os = "ios")]
struct PhonePhotos(device_photos::Photos<tauri::Wry>);

#[cfg(target_os = "ios")]
impl crate::photos::Camera for PhonePhotos {
    fn available(&self) -> Result<device_photos::Available, String> {
        self.0.available().map_err(|error| error.0)
    }
    fn take(&self) -> Result<device_photos::Taken, String> {
        self.0.take().map_err(|error| error.0)
    }
    fn choose(&self, limit: usize) -> Result<device_photos::Chosen, String> {
        self.0.choose(limit).map_err(|error| error.0)
    }
    fn next(&self) -> Result<device_photos::Taken, String> {
        self.0.next().map_err(|error| error.0)
    }
    fn finish(&self) -> Result<(), String> {
        self.0.finish().map_err(|error| error.0)
    }
}

/// Photos on the phone. A released app has none until its fields may hold
/// them: the plugin starts in debug builds only (`run_with`).
#[cfg(target_os = "ios")]
fn phone_photos(app: &tauri::App<tauri::Wry>) -> crate::photos::Photos {
    use tauri::Manager as _;
    let camera = app
        .try_state::<device_photos::Photos<tauri::Wry>>()
        .map(|photos| {
            Arc::new(PhonePhotos(photos.inner().clone())) as Arc<dyn crate::photos::Camera>
        });
    // Also in a released app, which has no picker: an earlier build may have.
    crate::photos::Photos::new(camera).clearing(std::env::temp_dir())
}

/// Pick from Contacts on the phone: the system's contact picker.
#[cfg(target_os = "ios")]
fn phone_contact_pick(app: &tauri::App<tauri::Wry>) -> crate::contact_pick::ContactPicks {
    use tauri::Manager as _;
    let picker = app
        .try_state::<device_contacts::Contacts<tauri::Wry>>()
        .map(|contacts| {
            Arc::new(PhoneContacts(contacts.inner().clone()))
                as Arc<dyn crate::contact_pick::ContactPicker>
        });
    crate::contact_pick::ContactPicks::new(picker)
}

#[cfg(target_os = "ios")]
impl crate::contact_add::ContactAdder for PhoneContacts {
    fn add(&self, contact: &device_contacts::NewContact) -> Result<device_contacts::Added, String> {
        self.0.add(contact).map_err(|error| error.0)
    }
}

/// Add to Contacts on the phone: the system's New Contact screen, for the
/// open workspace's member.
#[cfg(target_os = "ios")]
fn phone_contact_add(
    app: &tauri::App<tauri::Wry>,
    controller: Arc<platform_device::app::Controller>,
) -> crate::contact_add::ContactAdds {
    use tauri::Manager as _;
    let adder = app
        .try_state::<device_contacts::Contacts<tauri::Wry>>()
        .map(|contacts| {
            Arc::new(PhoneContacts(contacts.inner().clone()))
                as Arc<dyn crate::contact_add::ContactAdder>
        });
    crate::contact_add::ContactAdds::new(adder, controller)
}

/// Messages on the phone, through the system plugin.
#[cfg(target_os = "ios")]
struct PhoneMessages(device_system::System<tauri::Wry>);

#[cfg(target_os = "ios")]
impl crate::message_open::MessageOpener for PhoneMessages {
    fn open(&self, link: &crate::message_open::MessageLink) -> Result<bool, String> {
        self.0.open_message(link.checked()).map_err(|error| error.0)
    }
}

/// Opening Messages on the phone: only the iPhone app has it.
#[cfg(target_os = "ios")]
fn phone_message_open(
    system: Option<&device_system::System<tauri::Wry>>,
) -> crate::message_open::MessageOpens {
    crate::message_open::MessageOpens::new(system.map(|system| {
        Arc::new(PhoneMessages(system.clone())) as Arc<dyn crate::message_open::MessageOpener>
    }))
}

/// Directions on the phone, through the system plugin.
#[cfg(target_os = "ios")]
struct PhoneDirections(device_system::System<tauri::Wry>);

#[cfg(target_os = "ios")]
impl crate::navigation::Navigator for PhoneDirections {
    fn apps(&self) -> Result<Vec<device_system::DirectionsApp>, String> {
        self.0.directions_apps().map_err(|error| error.0)
    }

    fn open(&self, link: &device_system::DirectionsLink) -> Result<bool, String> {
        self.0.open_directions(link).map_err(|error| error.0)
    }
}

/// Opening directions on the phone: only the iPhone app has it.
#[cfg(target_os = "ios")]
fn phone_navigation(
    system: Option<&device_system::System<tauri::Wry>>,
) -> crate::navigation::Navigation {
    crate::navigation::Navigation::new(system.map(|system| {
        Arc::new(PhoneDirections(system.clone())) as Arc<dyn crate::navigation::Navigator>
    }))
}

/// The phone's recogniser, through the speech plugin.
#[cfg(target_os = "ios")]
struct PhoneSpeech(device_speech::Speech<tauri::Wry>);

#[cfg(target_os = "ios")]
impl crate::speech::Recognizer for PhoneSpeech {
    fn available(&self, language: &str) -> Result<bool, String> {
        self.0.available(language).map_err(|error| error.0)
    }
    fn listen(&self, language: &str) -> Result<device_speech::Heard, String> {
        self.0.listen(language).map_err(|error| error.0)
    }
    fn stop(&self) -> Result<(), String> {
        self.0.stop().map_err(|error| error.0)
    }
}

/// Speech on the phone: the system's recogniser, on the device only.
#[cfg(target_os = "ios")]
fn phone_speech(app: &tauri::App<tauri::Wry>) -> crate::speech::Listening {
    use tauri::Manager as _;
    let recognizer = app
        .try_state::<device_speech::Speech<tauri::Wry>>()
        .map(|speech| {
            Arc::new(PhoneSpeech(speech.inner().clone())) as Arc<dyn crate::speech::Recognizer>
        });
    crate::speech::Listening::new(recognizer)
}

/// The phone's circles, through the arrival plugin.
#[cfg(target_os = "ios")]
struct PhoneCircles(device_arrival::Arrival<tauri::Wry>);

#[cfg(target_os = "ios")]
impl crate::arrival::Circles for PhoneCircles {
    fn watch(
        &self,
        watching: &device_arrival::Watching,
    ) -> Result<(), device_arrival::ArrivalError> {
        self.0.watch(watching)
    }

    fn permission(&self) -> Result<device_arrival::Permission, device_arrival::ArrivalError> {
        self.0.permission()
    }

    fn request(&self) -> Result<device_arrival::Permission, device_arrival::ArrivalError> {
        self.0.request()
    }
}

/// The arrival prompt on the phone (ADR 0041 §13): the plugin gets the
/// `device.arrival` grant and nothing else, is handed each watch list,
/// and its reports go to the controller. Without the plugin or the grant
/// the device has no prompt.
#[cfg(target_os = "ios")]
fn phone_arrival(
    app: &tauri::App<tauri::Wry>,
    controller: Arc<Controller>,
) -> crate::arrival::Arrivals {
    use tauri::Manager as _;
    let Some(native) = app
        .try_state::<device_arrival::Arrival<tauri::Wry>>()
        .map(|arrival| arrival.inner().clone())
    else {
        return crate::arrival::Arrivals::none();
    };
    let handle = match crate::arrival::declaration()
        .and_then(|declaration| controller.grant(&declaration).arrival())
    {
        Ok(handle) => handle,
        Err(error) => {
            eprintln!("the arrival plugin did not start: {error}");
            return crate::arrival::Arrivals::none();
        }
    };
    let circles: Arc<dyn crate::arrival::Circles> = Arc::new(PhoneCircles(native.clone()));
    let reports = handle.clone();
    tauri::async_runtime::spawn(crate::arrival::follow(
        handle,
        circles.clone(),
        controller.clone(),
    ));
    let follow = move || {
        let mut delay = std::time::Duration::from_millis(250);
        loop {
            match native.next() {
                Ok(device_arrival::Event::Entered { token }) => reports.entered(&token),
                Ok(device_arrival::Event::Accepted { token }) => reports.accepted(&token),
                Ok(device_arrival::Event::Left { token }) => reports.left(&token),
                Ok(device_arrival::Event::Active) => {
                    // Inside the runtime, where a refresh can be asked for.
                    let controller = controller.clone();
                    tauri::async_runtime::block_on(controller.arrival_foreground());
                }
                Err(error) => {
                    eprintln!("the arrival plugin could not be read: {error}");
                    std::thread::sleep(delay);
                    delay = (delay * 2).min(std::time::Duration::from_secs(30));
                    continue;
                }
            }
            delay = std::time::Duration::from_millis(250);
        }
    };
    if let Err(error) = std::thread::Builder::new()
        .name("device-arrival".into())
        .spawn(follow)
    {
        eprintln!("the arrival plugin's reports could not be followed: {error}");
    }
    crate::arrival::Arrivals::new(Some(circles))
}

/// The phone's lock screen, through the notices plugin.
#[cfg(target_os = "ios")]
struct PhoneLockScreen(device_notices::Notices<tauri::Wry>);

#[cfg(target_os = "ios")]
impl crate::activity::LockScreen for PhoneLockScreen {
    fn show(
        &self,
        show: &device_notices::Show,
    ) -> Result<device_notices::Outcome, device_notices::NoticesError> {
        self.0.show(show)
    }

    fn state(&self) -> Result<device_notices::State, device_notices::NoticesError> {
        self.0.state()
    }
}

#[cfg(target_os = "ios")]
impl crate::reminders::NoticeCenter for PhoneLockScreen {
    fn set(&self, list: &device_notices::NoticeList) -> Result<(), device_notices::NoticesError> {
        self.0.set(list)
    }

    fn state(&self) -> Result<device_notices::NoticeState, device_notices::NoticesError> {
        self.0.allowed()
    }

    fn request(&self) -> Result<device_notices::NoticeState, device_notices::NoticesError> {
        self.0.ask()
    }
}

/// The activity in progress on the phone and the notices before the
/// member's own records (ADR 0054): the plugin gets the `device.activity`
/// and `device.notices` grants and nothing else and is handed what to
/// show; its report that the app came in front goes to the controller, and
/// a tap on a notice to the reminders. Without the plugin or the grants
/// the device shows nothing.
#[cfg(target_os = "ios")]
fn phone_notices(
    app: &tauri::App<tauri::Wry>,
    controller: Arc<Controller>,
) -> (crate::activity::Activities, crate::reminders::Reminders) {
    use tauri::Manager as _;
    let none = || {
        (
            crate::activity::Activities::none(),
            crate::reminders::Reminders::none(),
        )
    };
    let Some(native) = app
        .try_state::<device_notices::Notices<tauri::Wry>>()
        .map(|notices| notices.inner().clone())
    else {
        return none();
    };
    let granted = crate::activity::declaration().and_then(|declaration| {
        let grant = controller.grant(&declaration);
        Ok((grant.activity()?, grant.notices()?, grant.notices()?))
    });
    let (handle, notices, taps) = match granted {
        Ok(handles) => handles,
        Err(error) => {
            eprintln!("the notices plugin did not start: {error}");
            return none();
        }
    };
    let screen: Arc<dyn crate::activity::LockScreen> = Arc::new(PhoneLockScreen(native.clone()));
    let center: Arc<dyn crate::reminders::NoticeCenter> = Arc::new(PhoneLockScreen(native.clone()));
    tauri::async_runtime::spawn(crate::activity::follow(handle.clone(), screen.clone()));
    tauri::async_runtime::spawn(crate::reminders::follow(notices, center.clone()));
    let follow = move || {
        let mut delay = std::time::Duration::from_millis(250);
        loop {
            match native.next() {
                Ok(device_notices::Event::Active) => {
                    // Inside the runtime, where a read can be asked for.
                    let controller = controller.clone();
                    tauri::async_runtime::block_on(async {
                        // First what is on screen: the lease may have run
                        // out while the app slept.
                        controller.local_services().maps().refresh().await;
                        controller.activity_foreground().await;
                        controller.reminders_foreground().await;
                    });
                }
                // Waits for the page: it names no record.
                Ok(device_notices::Event::Tapped { id }) => taps.tapped(&id),
                Err(error) => {
                    // The code, and the platform's words only when they
                    // are plain: never a label or a time.
                    eprintln!("{}", crate::activity::failure_line(&error));
                    std::thread::sleep(delay);
                    delay = (delay * 2).min(std::time::Duration::from_secs(30));
                    continue;
                }
            }
            delay = std::time::Duration::from_millis(250);
        }
    };
    if let Err(error) = std::thread::Builder::new()
        .name("device-notices".into())
        .spawn(follow)
    {
        eprintln!("the notices plugin's reports could not be followed: {error}");
    }
    (
        crate::activity::Activities::new(screen, handle),
        crate::reminders::Reminders::new(center),
    )
}

/// The phone's map, through the maps plugin.
#[cfg(target_os = "ios")]
struct PhoneMap(device_maps::Maps<tauri::Wry>);

#[cfg(target_os = "ios")]
impl crate::maps::Surface for PhoneMap {
    fn company(&self) -> &'static str {
        "Apple"
    }

    fn state(&self) -> Result<device_maps::State, device_maps::MapsError> {
        self.0.state()
    }

    fn draw(&self, draw: &device_maps::Draw) -> Result<(), device_maps::MapsError> {
        self.0.draw(draw)
    }

    fn position(
        &self,
        map: u64,
        shown: bool,
    ) -> Result<device_maps::Position, device_maps::MapsError> {
        self.0.position(map, shown)
    }

    fn locatable(&self) -> Result<device_maps::Locatable, device_maps::MapsError> {
        self.0.locatable()
    }

    fn route(
        &self,
        to: device_maps::RouteTo,
    ) -> Result<device_maps::Route, device_maps::MapsError> {
        self.0.route(to)
    }

    fn end_way(&self) -> Result<(), device_maps::MapsError> {
        self.0.end_way()
    }
}

/// The map under a page (ADR 0041 §10): the plugin gets the `device.map`
/// grant and nothing else, is handed what to draw, and its reports go back
/// to the map's service. Without the plugin or the grant the device has no
/// map.
#[cfg(target_os = "ios")]
fn phone_maps(app: &tauri::App<tauri::Wry>, controller: &Controller) -> crate::maps::Maps {
    use tauri::Manager as _;
    let Some(native) = app
        .try_state::<device_maps::Maps<tauri::Wry>>()
        .map(|maps| maps.inner().clone())
    else {
        return crate::maps::Maps::default();
    };
    let granted = crate::maps::declaration().and_then(|declaration| {
        let grant = controller.grant(&declaration);
        Ok((grant.map()?, grant.map()?))
    });
    let (drawings, reports) = match granted {
        Ok(handles) => handles,
        Err(error) => {
            eprintln!("the maps plugin did not start: {error}");
            return crate::maps::Maps::default();
        }
    };
    let surface: Arc<dyn crate::maps::Surface> = Arc::new(PhoneMap(native.clone()));
    tauri::async_runtime::spawn(crate::maps::follow(drawings, surface.clone()));
    let follow = move || {
        let mut delay = std::time::Duration::from_millis(250);
        loop {
            match native.next() {
                Ok(event) => crate::maps::heard(&reports, event),
                Err(error) => {
                    // Its code only: never what it was handed.
                    eprintln!("the maps plugin could not be read: {error}");
                    std::thread::sleep(delay);
                    delay = (delay * 2).min(std::time::Duration::from_secs(30));
                    continue;
                }
            }
            delay = std::time::Duration::from_millis(250);
        }
    };
    if let Err(error) = std::thread::Builder::new()
        .name("device-maps".into())
        .spawn(follow)
    {
        eprintln!("the maps plugin's reports could not be followed: {error}");
    }
    crate::maps::Maps::new(surface)
}

/// Writes the diagnostics the Settings app shows: how many local
/// workspaces there are, when a synced one last synced, and how much the
/// workspaces under `workspaces` take on the phone.
#[cfg(target_os = "ios")]
fn report_diagnostics(
    system: &device_system::System<tauri::Wry>,
    controller: &Controller,
    workspaces: &std::path::Path,
) {
    let (count, status) = tauri::async_runtime::block_on(async {
        (
            controller
                .local_workspaces()
                .await
                .map(|list| list.len())
                .unwrap_or(0),
            controller.status().await,
        )
    });
    let _ = system.report(&device_system::Diagnostics {
        local_workspaces: count,
        last_synced_at: status.last_synced_at.map(|at| at.to_rfc3339()),
        storage_bytes: crate::storage_used(workspaces),
    });
}

/// The member's settings that the controller applies: when syncing waits.
#[cfg(target_os = "ios")]
fn apply_sync_preferences(controller: &Controller, preferences: &device_system::Preferences) {
    controller.set_sync_on_mobile_data(preferences.sync_on_mobile_data);
    controller.set_sync_only_while_charging(preferences.sync_only_while_charging);
}

/// The member's settings that the app's screens show.
#[cfg(target_os = "ios")]
fn apply_shell_preferences(shell: &Shell, preferences: &device_system::Preferences) {
    shell.suggest_address(preferences.server_address.as_deref());
    shell.remind_no_backup(preferences.remind_no_backup);
    shell.default_owner_name(preferences.default_owner_name.as_deref());
}

/// The local workspaces' directory gets complete file protection (ADR
/// 0024, "On the phone"); without it they are not created or opened.
#[cfg(target_os = "ios")]
fn protect_local(system: &device_system::System<tauri::Wry>, directory: &str) -> Option<String> {
    match system.protect(directory) {
        Ok(()) => None,
        Err(error) => {
            eprintln!("the local workspaces' directory could not be protected: {error}");
            Some(crate::local::unprotected_reason(&error.to_string()))
        }
    }
}

/// The marks of unfinished wipes can be made while the phone is locked,
/// when a server may order one. `local` is the directory beside theirs.
/// Without it a wipe deletes the stored session first.
#[cfg(target_os = "ios")]
fn marks_while_locked(system: &device_system::System<tauri::Wry>, local: &str) {
    let marks = std::path::Path::new(local).with_file_name(platform_device::app::WIPING_DIRECTORY);
    if let Err(error) = system.writable_while_locked(&marks.to_string_lossy()) {
        eprintln!("the directory of unfinished wipes could not be prepared: {error}");
    }
}

/// Follows what the phone reports: the network (syncing waits on mobile
/// data when the member turned it off), the phone locking (the local
/// files close before iOS makes them unreadable, and reopen once it
/// unlocks) and changed settings. An error is logged and the thread waits
/// and asks again: it must not stop, or locking would leave files open.
#[cfg(target_os = "ios")]
fn follow_system(
    system: device_system::System<tauri::Wry>,
    shell: Shell,
    local: String,
    diagnostics: Arc<crate::Coalesced>,
) {
    use device_system::Event;
    let follow = move || {
        let mut delay = std::time::Duration::from_millis(250);
        loop {
            let controller = shell.controller().clone();
            match system.next() {
                Ok(Event::Network { metered }) => controller.set_network(metered),
                Ok(Event::Power { charging }) => controller.set_power(charging),
                Ok(Event::ProtectedData { available: false }) => {
                    tauri::async_runtime::block_on(controller.suspend_local());
                    diagnostics.ask();
                }
                Ok(Event::ProtectedData { available: true }) => {
                    tauri::async_runtime::block_on(controller.resume_local());
                    // Back in front of the member: shared battery summaries
                    // go now if they are due, in a task of the runtime's.
                    tauri::async_runtime::block_on(async { controller.share_energy_when_due() });
                    marks_while_locked(&system, &local);
                    // A launch while the phone was locked could not
                    // protect the directory: try again now.
                    if shell.local_is_unavailable() {
                        match protect_local(&system, &local) {
                            None => shell.local_available(),
                            Some(reason) => shell.local_unavailable(reason),
                        }
                    }
                }
                Ok(Event::Background { id }) => back_up_in_background(&system, controller, id),
                Ok(Event::Preferences(preferences)) => {
                    apply_sync_preferences(&controller, &preferences);
                    apply_shell_preferences(&shell, &preferences);
                }
                Err(error) => {
                    eprintln!("the system plugin's events: {error}");
                    std::thread::sleep(delay);
                    delay = (delay * 2).min(std::time::Duration::from_secs(30));
                    continue;
                }
            }
            delay = std::time::Duration::from_millis(250);
        }
    };
    let _ = std::thread::Builder::new()
        .name("system".into())
        .spawn(follow);
}

/// The app went to the background: backs the open local workspace up if
/// it changed, then gives back the time the phone held. On a thread of its
/// own, so the phone locking meanwhile still closes the workspace's files
/// at once. If iOS takes the time back first, the backup stays marked
/// pending and the next trigger makes it.
#[cfg(target_os = "ios")]
fn back_up_in_background(
    system: &device_system::System<tauri::Wry>,
    controller: Arc<Controller>,
    id: u64,
) {
    let system = system.clone();
    let spawned = std::thread::Builder::new()
        .name("background backup".into())
        .spawn(move || {
            let outcome = tauri::async_runtime::block_on(
                controller.auto_backup(platform_device::auto_backup::BackupTrigger::Background),
            );
            // A failure is kept for the bar; the code is all that is logged.
            if let Err(error) = outcome {
                eprintln!("the background backup could not start: {}", error.code());
            }
            if let Err(error) = system.background_done(id) {
                eprintln!("the background time could not be given back: {error}");
            }
        });
    if let Err(error) = spawned {
        eprintln!("the background backup could not start: {error}");
    }
}

/// Debug builds: grants the route probe what it declared and hands it each
/// route change (ADR 0034 §9). On a phone, the probe's native half records
/// them, and a simulated route can be asked for (see
/// [`watch_simulated_routes`]).
fn start_route_probe(app: &tauri::App<tauri::Wry>, shell: Shell) {
    #[cfg(mobile)]
    let probe = app
        .try_state::<device_route_probe::Probe<tauri::Wry>>()
        .map(|probe| probe.inner().clone());
    #[cfg(desktop)]
    let probe = app
        .try_state::<device_route_probe::Probe>()
        .map(|probe| probe.inner().clone());
    let Some(probe) = probe else {
        return;
    };
    // The controller hands out only what the probe declared.
    let Ok(routes) = crate::probe::declaration()
        .map_err(|error| error.to_string())
        .and_then(|declaration| {
            shell
                .controller()
                .grant(&declaration)
                .route_context()
                .map_err(|error| error.to_string())
        })
    else {
        return;
    };
    let follower = probe.clone();
    let _ = std::thread::Builder::new()
        .name("route-probe".into())
        .spawn(move || {
            tauri::async_runtime::block_on(crate::probe::follow(routes, |route| {
                // A route the native half missed is followed by the next.
                let _ = follower.deliver(route);
            }));
        });
    #[cfg(mobile)]
    watch_simulated_routes(probe, shell);
    #[cfg(desktop)]
    let _ = shell;
}

/// A CI runner cannot tap through the web shell, so a debug phone build
/// reports a simulated route when `simulate-route` appears, and takes a photo
/// when `simulate-photo` does (ADR 0055), in the probe's
/// directory: the app's temporary directory on iOS, its cache directory on
/// Android. The route goes through the `limiara://` scheme, as the web
/// shell's would, and the outcome joins the probe's trail through the
/// native half, which writes every line of it: a line written here as well
/// could land on the same offset as the route's and vanish.
#[cfg(mobile)]
fn watch_simulated_routes(probe: device_route_probe::Probe<tauri::Wry>, shell: Shell) {
    let _ = std::thread::Builder::new()
        .name("route-probe-simulation".into())
        .spawn(move || {
            let Ok(directory) = probe.directory() else {
                return;
            };
            loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
                let asked = async {
                    let photo = crate::probe::simulate_photo_if_asked(&shell, &directory).await;
                    match photo {
                        Some(line) => Some(line),
                        None => crate::probe::simulate_if_asked(&shell, &directory).await,
                    }
                };
                let Some(line) = tauri::async_runtime::block_on(asked) else {
                    continue;
                };
                if let Err(error) = probe.note(&line) {
                    eprintln!("the route probe's trail could not take {line:?}: {error}");
                }
            }
        });
}

/// The platform the server records for the device (ADR 0029).
fn platform() -> &'static str {
    if cfg!(target_os = "ios") {
        "ios"
    } else if cfg!(target_os = "android") {
        "android"
    } else {
        "desktop"
    }
}

/// How the device shows in the member's device list.
fn device_name() -> String {
    let host = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_default();
    let host = host.trim();
    if !host.is_empty() {
        host.chars().take(80).collect()
    } else if cfg!(mobile) {
        "Limiara phone".into()
    } else {
        "Limiara desktop".into()
    }
}

/// Builds and runs the app: the desktop binary's `main`, and the entry point
/// the iOS and Android projects call. An app crate that links native
/// plugins of its own builds the app with [`AppBuilder`] and its own Tauri
/// configuration instead, and turns this crate's `entry-point` feature off,
/// so that its own entry point is the only one.
#[cfg(feature = "entry-point")]
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    AppBuilder::new().run(tauri::generate_context!());
}

/// An extra native plugin for [`AppBuilder`]: its start function gets the
/// Tauri app and the plugin's grant.
pub type AppPlugin = ExtraPlugin<tauri::App<tauri::Wry>>;

/// The app with native plugins beyond the shell's own (`crate::extend`).
/// Each plugin is registered with Tauri before the app starts and started
/// once the controller has reopened what the device holds, with the grant
/// its declaration earns and nothing more.
#[derive(Debug, Default)]
pub struct AppBuilder {
    plugins: ExtraPlugins<tauri::App<tauri::Wry>>,
}

impl AppBuilder {
    /// The shell with its own plugins only.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a native plugin. A name the shell or an earlier plugin
    /// already uses is refused.
    pub fn plugin(mut self, plugin: AppPlugin) -> Result<Self, ExtensionError> {
        self.plugins.add(plugin)?;
        Ok(self)
    }

    /// The extra plugins' names, in the order they were added.
    pub fn plugin_names(&self) -> Vec<&str> {
        self.plugins.names()
    }

    /// Builds and runs the app with `context`, the app crate's
    /// `tauri::generate_context!()`.
    pub fn run(self, context: tauri::Context<tauri::Wry>) {
        run_with(self.plugins, context);
    }
}

fn run_with(plugins: ExtraPlugins<tauri::App<tauri::Wry>>, context: tauri::Context<tauri::Wry>) {
    let shell: Arc<std::sync::OnceLock<Shell>> = Arc::new(std::sync::OnceLock::new());
    let handler_shell = shell.clone();
    let exit_shell = shell.clone();
    // A tap on the activity that opened the app before its shell was
    // built waits here for it.
    #[cfg(target_os = "ios")]
    let early_tap = Arc::new(std::sync::atomic::AtomicBool::new(false));
    #[cfg(target_os = "ios")]
    let setup_tap = early_tap.clone();
    let mut builder = tauri::Builder::default()
        .plugin(device_keystore::init())
        .plugin(device_browser::init())
        .plugin(device_push::init())
        .plugin(device_system::init())
        .plugin(device_places::init())
        .plugin(device_contacts::init())
        .plugin(device_speech::init())
        .plugin(device_arrival::init())
        .plugin(device_notices::init())
        .plugin(device_maps::init());
    // The route probe is a test plugin (ADR 0034 §9): debug builds only.
    if cfg!(debug_assertions) {
        builder = builder.plugin(device_route_probe::init());
        // The camera and the photo picker, until released apps may hold
        // photos (ADR 0055, slice 5).
        builder = builder.plugin(device_photos::init());
    }
    let mut extra = Vec::new();
    let pending = plugins.register(|plugin| extra.push(plugin));
    for plugin in extra {
        builder = builder.plugin_boxed(plugin);
    }
    let result = builder
        .register_asynchronous_uri_scheme_protocol(SCHEME, move |_context, request, responder| {
            let shell = handler_shell.clone();
            tauri::async_runtime::spawn(async move {
                let response = match shell.get() {
                    Some(shell) => shell.respond(request).await,
                    None => {
                        let mut response = http::Response::new(Vec::new());
                        *response.status_mut() = http::StatusCode::SERVICE_UNAVAILABLE;
                        response
                    }
                };
                responder.respond(response);
            });
        })
        .setup(move |app| {
            let directory = app.path().app_data_dir()?;
            let (redirect_uri, browser, redirects) = sign_in_ports(app)?;
            let keychain = crate::keychain::Keychain::default();
            #[cfg(target_os = "android")]
            let keychain = {
                use tauri::Manager as _;
                let store = app
                    .try_state::<device_keystore::Store<tauri::Wry>>()
                    .ok_or("the Android Keystore plugin did not start")?;
                let keychain = keychain.with_store(store.inner().clone());
                // Debug builds prove the Keystore round trip at launch; CI
                // then checks that only ciphertext reached the app's files.
                if cfg!(debug_assertions) {
                    tauri::async_runtime::block_on(keychain.probe())?;
                }
                keychain
            };
            let keychain = Arc::new(keychain);
            // Local workspaces' files are unreadable while the phone is
            // locked (ADR 0024, "Standalone workspaces"). Without that
            // protection they are not created or opened.
            #[cfg(target_os = "ios")]
            let system = app
                .try_state::<device_system::System<tauri::Wry>>()
                .map(|system| system.inner().clone());
            #[cfg(target_os = "ios")]
            let local_directory = directory
                .join("workspaces")
                .join("local")
                .to_string_lossy()
                .into_owned();
            #[cfg(target_os = "ios")]
            let local_unavailable = match &system {
                Some(system) => protect_local(system, &local_directory),
                None => Some("the app's system plugin did not start".to_owned()),
            };
            // After that, which makes the directory they are both in.
            #[cfg(target_os = "ios")]
            if let Some(system) = &system {
                marks_while_locked(system, &local_directory);
            }
            // Automatic backups go to a folder only where the platform
            // can reach one (ADR 0024, "Automatic backups").
            let backup_folders: Arc<dyn platform_device::auto_backup::BackupFolders> =
                Arc::new(platform_device::auto_backup::NoBackupFolders);
            #[cfg(target_os = "ios")]
            let backup_folders: Arc<dyn platform_device::auto_backup::BackupFolders> = match &system
            {
                Some(system) => Arc::new(PhoneFolders::new(system.clone())),
                None => backup_folders,
            };
            let controller = Controller::new(
                directory.join("workspaces"),
                AppSettings {
                    redirect_uri,
                    device_name: device_name(),
                    platform: platform().into(),
                },
                Services {
                    vault: keychain.clone(),
                    local_workspaces: keychain.clone(),
                    local_keys: Arc::new(crate::keychain::LocalKeys((*keychain).clone())),
                    backup_keys: Arc::new(crate::keychain::BackupKeys(
                        (*keychain).clone(),
                        shared_backup_keys(),
                    )),
                    backup_folders,
                    keys: keychain,
                    browser,
                    redirects,
                },
            );
            // The member's settings apply before any network.
            #[cfg(target_os = "ios")]
            let preferences = system
                .as_ref()
                .and_then(|system| system.preferences().ok())
                .unwrap_or_default();
            #[cfg(target_os = "ios")]
            {
                apply_sync_preferences(&controller, &preferences);
                // Metered and on battery until the phone reports the
                // network and power, which it does as soon as the system
                // plugin follows them: a start on mobile data, or on
                // battery with syncing only while charging, does not sync
                // first.
                controller.set_network(true);
                controller.set_power(false);
            }
            // Each action is marked for MetricKit's battery reports, from
            // before the first sync.
            // MetricKit signposts, at each action's boundaries.
            #[cfg(target_os = "ios")]
            controller.set_marks(crate::energy::Signposts::new(device_system::signpost));
            // A signature is made again before it is kept (ADR 0055 §6).
            controller.set_signature_images(Arc::new(crate::images::Signatures));
            // Without it no file is kept: never one that is unprotected.
            #[cfg(target_os = "ios")]
            if let Some(system) = &system {
                controller.set_file_protection(Arc::new(PhoneProtection(system.clone())));
            }
            // The daily summaries the member may share with the workspace,
            // from the reports the phone keeps.
            #[cfg(target_os = "ios")]
            if let Some(system) = &system {
                controller.set_energy_days(Arc::new(crate::energy::ShareableDays(Arc::new(
                    PhoneEnergy(system.clone()),
                ))));
            }
            // Reopens a signed-in workspace before any network.
            tauri::async_runtime::block_on(controller.resume());
            #[cfg(target_os = "ios")]
            if preferences.start_in_local_workspace && local_unavailable.is_none() {
                // Opens nothing while signed in, or when there is none.
                let _ = tauri::async_runtime::block_on(controller.open_recent_local());
            }
            #[cfg(target_os = "ios")]
            follow_push(app, controller.clone());
            let assets: Arc<dyn Assets> = Arc::new(Embedded(app.handle().clone()));
            // The window behind the page, the light or dark style and the
            // accent follow the member's theme (ADR 0047 §7). Android has no
            // chrome yet: the page paints its own.
            #[cfg(target_os = "ios")]
            let chrome: Option<Arc<dyn crate::appearance::Chrome>> = system
                .clone()
                .map(|system| Arc::new(PhoneChrome(system)) as Arc<dyn crate::appearance::Chrome>);
            #[cfg(desktop)]
            let chrome: Option<Arc<dyn crate::appearance::Chrome>> =
                Some(Arc::new(WindowChrome(app.handle().clone())));
            #[cfg(target_os = "android")]
            let chrome: Option<Arc<dyn crate::appearance::Chrome>> = None;
            let opened = Shell::new(controller, assets, directory.join("demonstration"))
                .with_appearance(Some(directory.clone()), chrome);
            let opened = match ADDRESS_PLATFORM {
                Some(platform) => {
                    let controller = opened.controller().clone();
                    let lookups = address_lookups(app, platform, &directory, controller);
                    opened.with_address(lookups, platform)
                }
                None => opened,
            };
            #[cfg(target_os = "ios")]
            let opened = {
                if let Some(reason) = local_unavailable {
                    opened.local_unavailable(reason);
                }
                apply_shell_preferences(&opened, &preferences);
                let controller = opened.controller().clone();
                let arrival = phone_arrival(app, controller.clone());
                let (activity, reminders) = phone_notices(app, controller.clone());
                let maps = phone_maps(app, &controller);
                let opened = opened
                    .with_contact_add(phone_contact_add(app, controller))
                    .with_contact_pick(phone_contact_pick(app))
                    .with_photos(phone_photos(app))
                    .with_message_open(phone_message_open(system.as_ref()))
                    .with_navigation(phone_navigation(system.as_ref()))
                    .with_speech(phone_speech(app))
                    .with_arrival(arrival)
                    .with_activity(activity)
                    .with_reminders(reminders)
                    .with_maps(maps);
                let workspaces = directory.join("workspaces");
                match system {
                    Some(system) => {
                        // Walking the workspaces takes time: off the main
                        // thread, and once for a burst of changes.
                        let diagnostics = {
                            let system = system.clone();
                            let controller = opened.controller().clone();
                            crate::Coalesced::new(move || {
                                report_diagnostics(&system, &controller, &workspaces)
                            })
                        };
                        diagnostics.ask();
                        let changed = diagnostics.clone();
                        let opened = opened
                            .with_owner_check(Arc::new(PhoneOwnerCheck(system.clone())))
                            .with_energy(Arc::new(PhoneEnergy(system.clone())))
                            .on_local_change(Arc::new(move || changed.ask()));
                        let opened = with_phone_files(opened, &system);
                        follow_system(system, opened.clone(), local_directory, diagnostics);
                        opened
                    }
                    None => opened,
                }
            };
            if cfg!(debug_assertions) {
                start_route_probe(app, opened.clone());
            }
            // Extra plugins start once the controller has reopened what
            // the device holds, each with its own grant.
            let controller = opened.controller().clone();
            for (name, outcome) in pending.start(app, |declaration| controller.grant(declaration)) {
                if let Err(error) = outcome {
                    eprintln!("the plugin {name} did not start: {error}");
                }
            }
            let _ = shell.set(opened);
            #[cfg(target_os = "ios")]
            if setup_tap.swap(false, std::sync::atomic::Ordering::SeqCst) {
                if let Some(shell) = shell.get() {
                    shell.activity_tapped();
                }
            }
            let url = start_url()
                .parse()
                .map_err(|error| format!("the start URL is invalid: {error}"))?;
            let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::CustomProtocol(url))
                .title("Limiara");
            // A size is for desktop windows only. On a phone the window must
            // fill the screen: iOS gives a window a fixed size in points
            // when it is given one, which left a 1200 by 800 point page,
            // cut off on the right, with a black band below it.
            #[cfg(desktop)]
            let window = window.inner_size(1200.0, 800.0);
            window.build()?;
            // The app starts in the member's last theme, before the page
            // sends it again.
            if let Some(shell) = shell.get() {
                shell.apply_remembered_appearance();
            }
            Ok(())
        })
        .build(context);
    let app = match result {
        Ok(app) => app,
        Err(error) => {
            eprintln!("Limiara could not start: {error}");
            std::process::exit(1);
        }
    };
    app.run(move |_handle, event| {
        // A tap on the activity in progress opens the app with the
        // activity's own URL, which names nothing (ADR 0054 §2): the page
        // is told, and opens the list the record is in.
        #[cfg(target_os = "ios")]
        if let tauri::RunEvent::Opened { urls } = &event {
            if urls.iter().any(|url| crate::activity::is_tap(url.as_str())) {
                match exit_shell.get() {
                    Some(shell) => shell.activity_tapped(),
                    None => early_tap.store(true, std::sync::atomic::Ordering::SeqCst),
                }
            }
        }
        // The app is quitting: every workspace file is closed now, while
        // the process is whole. A file left to close on its connection's
        // own thread can race the process's exit handlers.
        if let tauri::RunEvent::Exit = event {
            if let Some(shell) = exit_shell.get() {
                tauri::async_runtime::block_on(shell.controller().shut_down());
            }
        }
    });
}
