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
use std::path::Path;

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
    pub directory: Option<std::path::PathBuf>,
    pub chrome: Option<std::sync::Arc<dyn Chrome>>,
}

impl AppearanceState {
    /// Applies the appearance kept from the last launch, if any, before
    /// the page has sent one.
    pub fn apply_remembered(&self) {
        let (Some(directory), Some(chrome)) = (&self.directory, &self.chrome) else {
            return;
        };
        if let Some(appearance) = remembered(directory) {
            if let Err(error) = chrome.apply(&appearance) {
                eprintln!("the kept appearance was not applied: {error}");
            }
        }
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

/// Answers `PUT /api/device/appearance`.
pub fn respond(
    request: &Request<Vec<u8>>,
    directory: Option<&Path>,
    chrome: Option<&dyn Chrome>,
) -> Response<Vec<u8>> {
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
    // The look is a convenience: neither keeping it nor applying it stops
    // the page, so a failure is only logged.
    if let Some(directory) = directory {
        if let Err(error) = remember(directory, &appearance) {
            eprintln!("the appearance was not kept: {}", error.kind());
        }
    }
    if let Some(chrome) = chrome {
        if let Err(error) = chrome.apply(&appearance) {
            eprintln!("the appearance was not applied: {error}");
        }
    }
    status(StatusCode::NO_CONTENT)
}

fn status(code: StatusCode) -> Response<Vec<u8>> {
    let mut response = Response::new(Vec::new());
    *response.status_mut() = code;
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Recorded(Mutex<Vec<NativeAppearance>>);

    impl Chrome for Recorded {
        fn apply(&self, appearance: &NativeAppearance) -> Result<(), String> {
            self.0.lock().expect("recorded").push(*appearance);
            Ok(())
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
        let chrome = Recorded::default();
        let answer = respond(&put(NIGHT_SHIFT), Some(directory.path()), Some(&chrome));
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
        assert_eq!(*chrome.0.lock().expect("recorded"), vec![expected]);
        assert_eq!(remembered(directory.path()), Some(expected));
        // Kept as parsed: lower-case hex, nothing else.
        let kept = std::fs::read_to_string(directory.path().join(APPEARANCE_FILE)).expect("file");
        assert!(kept.contains("\"#f7f5ef\""), "{kept}");
    }

    #[test]
    fn anything_but_a_mode_and_four_colours_is_refused() {
        let directory = tempfile::tempdir().expect("dir");
        let chrome = Recorded::default();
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
            let answer = respond(&put(&body), Some(directory.path()), Some(&chrome));
            assert_eq!(answer.status(), StatusCode::BAD_REQUEST, "{body}");
            let problem: serde_json::Value = serde_json::from_slice(answer.body()).expect("json");
            assert_eq!(problem["code"], "device.appearance_invalid", "{body}");
        }
        assert!(chrome.0.lock().expect("recorded").is_empty());
        assert_eq!(remembered(directory.path()), None);
    }

    #[test]
    fn only_put_is_answered() {
        let directory = tempfile::tempdir().expect("dir");
        for method in [Method::GET, Method::POST, Method::DELETE] {
            let request = Request::builder()
                .method(method.clone())
                .uri(APPEARANCE_PATH)
                .body(NIGHT_SHIFT.as_bytes().to_vec())
                .expect("request");
            let answer = respond(&request, Some(directory.path()), None);
            assert_eq!(answer.status(), StatusCode::METHOD_NOT_ALLOWED, "{method}");
        }
        assert_eq!(remembered(directory.path()), None);
    }

    #[test]
    fn a_platform_without_chrome_still_keeps_it() {
        let directory = tempfile::tempdir().expect("dir");
        let answer = respond(&put(NIGHT_SHIFT), Some(directory.path()), None);
        assert_eq!(answer.status(), StatusCode::NO_CONTENT);
        assert!(remembered(directory.path()).is_some());
    }

    #[test]
    fn an_unreadable_file_is_nothing() {
        let directory = tempfile::tempdir().expect("dir");
        std::fs::write(directory.path().join(APPEARANCE_FILE), "{\"mode\":").expect("write");
        assert_eq!(remembered(directory.path()), None);
    }
}
