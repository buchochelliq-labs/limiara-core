//! The native chrome follows the member's theme (ADR 0047 §7, slice 8).
//!
//! The web shell resolves the member's theme and mode, then sends the few
//! colours the native parts draw with:
//!
//! - `PUT /api/device/appearance` with
//!   `{"mode": "system"|"light"|"dark", "light": {"canvas", "primary"},
//!   "dark": {"canvas", "primary"}}`, each colour `#rrggbb`.
//!
//! The shell checks it strictly, keeps it in the app's directory so the next
//! launch starts in it, and hands it to the platform's [`Chrome`]: the
//! window behind the page takes the canvas, so nothing flashes white
//! before the page paints; the status bar, the keyboard and system sheets
//! follow the member's light or dark choice; and system sheets take the
//! primary colour as their accent. Theme text never reaches native code:
//! only the mode and four parsed colours do.

use http::{Method, Request, Response, StatusCode};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};

/// The route the web shell sends the resolved appearance to.
pub const APPEARANCE_PATH: &str = "/api/device/appearance";

/// The file in the app's directory that keeps the last appearance.
pub const APPEARANCE_FILE: &str = "appearance.json";

/// The largest body the route reads: the real one is under 200 bytes.
const MAX_BODY: usize = 1024;

/// Whether the app follows the device's light or dark setting, or keeps to one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    System,
    Light,
    Dark,
}

/// A colour as `#rrggbb`, and nothing else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    fn parse(text: &str) -> Option<Self> {
        let digits = text.strip_prefix('#')?;
        if digits.len() != 6 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let channel = |at: usize| u8::from_str_radix(digits.get(at..at + 2)?, 16).ok();
        Some(Self(channel(0)?, channel(2)?, channel(4)?))
    }

    /// The colour as `#rrggbb`, in lower case.
    pub fn hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.0, self.1, self.2)
    }
}

impl Serialize for Rgb {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.hex())
    }
}

impl<'de> Deserialize<'de> for Rgb {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Rgb::parse(&text).ok_or_else(|| serde::de::Error::custom("a colour is #rrggbb"))
    }
}

/// The colours the native parts draw with, in one mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Colours {
    /// Behind the page, before it paints.
    pub canvas: Rgb,
    /// The accent of system sheets.
    pub primary: Rgb,
}

/// The member's resolved appearance, as the native parts need it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeAppearance {
    pub mode: Mode,
    pub light: Colours,
    pub dark: Colours,
}

/// The platform's native chrome.
pub trait Chrome: Send + Sync {
    /// Applies `appearance` to the app's windows. Called from any thread.
    fn apply(&self, appearance: &NativeAppearance) -> Result<(), String>;
}

/// Where the shell keeps the appearance, and the platform's chrome.
#[derive(Clone, Default)]
pub struct AppearanceState {
    directory: Option<PathBuf>,
    /// One write of the kept file at a time, so overlapping changes never
    /// share its partial file (review on #432).
    writing: Arc<Mutex<()>>,
    applier: Option<Applier>,
}

/// Applies appearances on a thread of its own, newest first. The phone's
/// chrome waits for the main thread, which may be the caller: the app's
/// setup runs there, so waiting for it there would never end (review on
/// #432).
#[derive(Clone)]
struct Applier(Arc<Mutex<mpsc::Sender<NativeAppearance>>>);

impl Applier {
    fn start(chrome: Arc<dyn Chrome>) -> Option<Self> {
        let (send, receive) = mpsc::channel::<NativeAppearance>();
        let started = std::thread::Builder::new()
            .name("appearance".into())
            .spawn(move || {
                // Ends once every sender is gone.
                while let Ok(mut appearance) = receive.recv() {
                    // Only the newest of a burst is applied.
                    while let Ok(newer) = receive.try_recv() {
                        appearance = newer;
                    }
                    if let Err(error) = chrome.apply(&appearance) {
                        eprintln!("the appearance was not applied: {error}");
                    }
                }
            });
        match started {
            Ok(_) => Some(Self(Arc::new(Mutex::new(send)))),
            Err(error) => {
                eprintln!("the appearance's thread did not start: {}", error.kind());
                None
            }
        }
    }

    fn apply(&self, appearance: NativeAppearance) {
        if let Ok(send) = self.0.lock() {
            let _ = send.send(appearance);
        }
    }
}

impl AppearanceState {
    /// Keeps appearances in `directory`, when there is one, and applies
    /// them through `chrome`, when there is one.
    pub fn new(directory: Option<PathBuf>, chrome: Option<Arc<dyn Chrome>>) -> Self {
        Self {
            directory,
            writing: Arc::new(Mutex::new(())),
            applier: chrome.and_then(Applier::start),
        }
    }

    /// Applies the appearance kept from the last launch, if any, before
    /// the page has sent one. It never waits for the platform.
    pub fn apply_remembered(&self) {
        let (Some(directory), Some(applier)) = (&self.directory, &self.applier) else {
            return;
        };
        if let Some(appearance) = remembered(directory) {
            applier.apply(appearance);
        }
    }

    /// Answers `PUT /api/device/appearance`. It never waits for the
    /// platform: the appearance is kept, then applied on the chrome's own
    /// thread.
    pub fn respond(&self, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
        if request.method() != Method::PUT {
            return status(StatusCode::METHOD_NOT_ALLOWED);
        }
        let parsed = (request.body().len() <= MAX_BODY)
            .then(|| serde_json::from_slice::<NativeAppearance>(request.body()).ok())
            .flatten();
        let Some(appearance) = parsed else {
            return crate::problem(
                StatusCode::BAD_REQUEST,
                "device.appearance_invalid",
                "send a mode and the canvas and primary colours by day and at night, each #rrggbb",
            );
        };
        // The look is a convenience: neither keeping it nor applying it
        // stops the page, so a failure is only logged.
        if let Err(error) = self.keep(&appearance) {
            eprintln!("the appearance was not kept: {}", error.kind());
        }
        if let Some(applier) = &self.applier {
            applier.apply(appearance);
        }
        status(StatusCode::NO_CONTENT)
    }

    fn keep(&self, appearance: &NativeAppearance) -> std::io::Result<()> {
        let Some(directory) = &self.directory else {
            return Ok(());
        };
        let _writing = self
            .writing
            .lock()
            .map_err(|_| std::io::Error::other("the appearance's lock was poisoned"))?;
        remember(directory, appearance)
    }
}

/// The appearance kept from the last time the web shell sent one, if it
/// can be read: a file that is missing or not one is nothing.
pub fn remembered(directory: &Path) -> Option<NativeAppearance> {
    let text = std::fs::read(directory.join(APPEARANCE_FILE)).ok()?;
    serde_json::from_slice(&text).ok()
}

fn remember(directory: &Path, appearance: &NativeAppearance) -> std::io::Result<()> {
    let text = serde_json::to_vec(appearance).map_err(std::io::Error::other)?;
    std::fs::create_dir_all(directory)?;
    // Written whole, then moved over the old one, so a launch never reads
    // half a file.
    let partial = directory.join(format!("{APPEARANCE_FILE}.partial"));
    std::fs::write(&partial, text)?;
    std::fs::rename(partial, directory.join(APPEARANCE_FILE))
}

fn status(code: StatusCode) -> Response<Vec<u8>> {
    let mut response = Response::new(Vec::new());
    *response.status_mut() = code;
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Recorded(Mutex<Vec<NativeAppearance>>);

    impl Chrome for Recorded {
        fn apply(&self, appearance: &NativeAppearance) -> Result<(), String> {
            self.0.lock().expect("recorded").push(*appearance);
            Ok(())
        }
    }

    /// Waits for the chrome's thread to apply `count` appearances.
    fn applied(chrome: &Recorded, count: usize) -> Vec<NativeAppearance> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let applied = chrome.0.lock().expect("recorded").clone();
            if applied.len() >= count {
                return applied;
            }
            assert!(std::time::Instant::now() < deadline, "applied {applied:?}");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    fn put(body: &str) -> Request<Vec<u8>> {
        Request::builder()
            .method(Method::PUT)
            .uri(APPEARANCE_PATH)
            .body(body.as_bytes().to_vec())
            .expect("request")
    }

    const NIGHT_SHIFT: &str = r##"{"mode":"dark","light":{"canvas":"#F7F5EF","primary":"#0d5c3b"},"dark":{"canvas":"#0b1210","primary":"#f2c14e"}}"##;

    #[test]
    fn the_appearance_is_applied_and_kept_for_the_next_launch() {
        let directory = tempfile::tempdir().expect("dir");
        let chrome = Arc::new(Recorded::default());
        let state = AppearanceState::new(Some(directory.path().to_owned()), Some(chrome.clone()));
        let answer = state.respond(&put(NIGHT_SHIFT));
        assert_eq!(answer.status(), StatusCode::NO_CONTENT);
        let expected = NativeAppearance {
            mode: Mode::Dark,
            light: Colours {
                canvas: Rgb(0xf7, 0xf5, 0xef),
                primary: Rgb(0x0d, 0x5c, 0x3b),
            },
            dark: Colours {
                canvas: Rgb(0x0b, 0x12, 0x10),
                primary: Rgb(0xf2, 0xc1, 0x4e),
            },
        };
        assert_eq!(applied(&chrome, 1), vec![expected]);
        assert_eq!(remembered(directory.path()), Some(expected));
        // Kept as parsed: lower-case hex, nothing else.
        let kept = std::fs::read_to_string(directory.path().join(APPEARANCE_FILE)).expect("file");
        assert!(kept.contains("\"#f7f5ef\""), "{kept}");
    }

    #[test]
    fn anything_but_a_mode_and_four_colours_is_refused() {
        let directory = tempfile::tempdir().expect("dir");
        let chrome = Arc::new(Recorded::default());
        let state = AppearanceState::new(Some(directory.path().to_owned()), Some(chrome.clone()));
        let colours = r##""light":{"canvas":"#ffffff","primary":"#000000"},"dark":{"canvas":"#000000","primary":"#ffffff"}"##;
        for body in [
            String::new(),
            "{}".to_owned(),
            format!(r#"{{"mode":"sepia",{colours}}}"#),
            NIGHT_SHIFT.replace("#0b1210", "red"),
            NIGHT_SHIFT.replace("#0b1210", "#0b121"),
            NIGHT_SHIFT.replace("#0b1210", "#0b12100"),
            NIGHT_SHIFT.replace("#0b1210", "#0b121g"),
            NIGHT_SHIFT.replace("#0b1210", "url(x)"),
            NIGHT_SHIFT.replace("\"mode\"", "\"label\":\"x\",\"mode\""),
            NIGHT_SHIFT.replace(
                "\"primary\":\"#f2c14e\"",
                "\"primary\":\"#f2c14e\",\"text\":\"#ffffff\"",
            ),
            format!(
                r#"{{"mode":"dark",{colours},"pad":"{}"}}"#,
                "x".repeat(MAX_BODY)
            ),
        ] {
            let answer = state.respond(&put(&body));
            assert_eq!(answer.status(), StatusCode::BAD_REQUEST, "{body}");
            let problem: serde_json::Value = serde_json::from_slice(answer.body()).expect("json");
            assert_eq!(problem["code"], "device.appearance_invalid", "{body}");
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(chrome.0.lock().expect("recorded").is_empty());
        assert_eq!(remembered(directory.path()), None);
    }

    #[test]
    fn only_put_is_answered() {
        let directory = tempfile::tempdir().expect("dir");
        let state = AppearanceState::new(Some(directory.path().to_owned()), None);
        for method in [Method::GET, Method::POST, Method::DELETE] {
            let request = Request::builder()
                .method(method.clone())
                .uri(APPEARANCE_PATH)
                .body(NIGHT_SHIFT.as_bytes().to_vec())
                .expect("request");
            let answer = state.respond(&request);
            assert_eq!(answer.status(), StatusCode::METHOD_NOT_ALLOWED, "{method}");
        }
        assert_eq!(remembered(directory.path()), None);
    }

    #[test]
    fn a_platform_without_chrome_still_keeps_it() {
        let directory = tempfile::tempdir().expect("dir");
        let state = AppearanceState::new(Some(directory.path().to_owned()), None);
        let answer = state.respond(&put(NIGHT_SHIFT));
        assert_eq!(answer.status(), StatusCode::NO_CONTENT);
        assert!(remembered(directory.path()).is_some());
    }

    /// A chrome that holds the thread that applies until it is let go, as
    /// the phone's does while the main thread is busy (review on #432).
    struct Held {
        release: Mutex<mpsc::Receiver<()>>,
        applied: Recorded,
    }

    impl Chrome for Held {
        fn apply(&self, appearance: &NativeAppearance) -> Result<(), String> {
            let _ = self.release.lock().expect("release").recv();
            self.applied.apply(appearance)
        }
    }

    fn held() -> (Arc<Held>, mpsc::Sender<()>) {
        let (release, wait) = mpsc::channel();
        let chrome = Arc::new(Held {
            release: Mutex::new(wait),
            applied: Recorded::default(),
        });
        (chrome, release)
    }

    /// Runs `step` on a thread of its own and says whether it finished
    /// within a second.
    fn returns(step: impl FnOnce() + Send + 'static) -> bool {
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            step();
            let _ = done.send(());
        });
        finished
            .recv_timeout(std::time::Duration::from_secs(1))
            .is_ok()
    }

    #[test]
    fn applying_never_waits_for_the_platform() {
        let directory = tempfile::tempdir().expect("dir");
        let (chrome, release) = held();
        let state = AppearanceState::new(Some(directory.path().to_owned()), Some(chrome.clone()));
        let first = state.clone();
        assert!(
            returns(move || {
                let _ = first.respond(&put(NIGHT_SHIFT));
            }),
            "the answer waited for the platform"
        );
        // Kept already, so a launch now starts in it.
        assert!(remembered(directory.path()).is_some());
        let launch = state.clone();
        assert!(
            returns(move || launch.apply_remembered()),
            "the launch waited for the platform"
        );
        // Once the platform is free, the newest appearance is applied.
        for _ in 0..3 {
            let _ = release.send(());
        }
        let applied = applied(&chrome.applied, 1);
        assert_eq!(applied.last().map(|kept| kept.mode), Some(Mode::Dark));
    }

    #[test]
    fn overlapping_changes_leave_a_whole_file() {
        let directory = tempfile::tempdir().expect("dir");
        let state = AppearanceState::new(Some(directory.path().to_owned()), None);
        let light = NIGHT_SHIFT.replace("\"mode\":\"dark\"", "\"mode\":\"light\"");
        let writers: Vec<_> = (0..8)
            .map(|writer| {
                let state = state.clone();
                let body = if writer % 2 == 0 {
                    NIGHT_SHIFT.to_owned()
                } else {
                    light.clone()
                };
                let appearance: NativeAppearance = serde_json::from_str(&body).expect("appearance");
                std::thread::spawn(move || {
                    for _ in 0..200 {
                        state.keep(&appearance).expect("every change is kept");
                    }
                })
            })
            .collect();
        for writer in writers {
            writer.join().expect("writer");
        }
        assert!(
            remembered(directory.path()).is_some(),
            "the kept file is not whole"
        );
    }

    #[test]
    fn an_unreadable_file_is_nothing() {
        let directory = tempfile::tempdir().expect("dir");
        std::fs::write(directory.path().join(APPEARANCE_FILE), "{\"mode\":").expect("write");
        assert_eq!(remembered(directory.path()), None);
    }
}
