//! Speech for voice answers and voice notes (ADR 0051 §2): the phone's
//! own recogniser, with on-device recognition required (through
//! `device-speech` on iOS). Nothing the member says leaves the phone, and
//! no recording is kept.
//!
//! - `GET /api/device/speech?language=pt-PT` answers whether the language
//!   can be recognised on this device: `{"available": bool}`. It asks the
//!   member nothing; the web offers the microphone only when it is true.
//! - `POST /api/device/speech` with `{"language": "pt-PT"}` listens once
//!   (a POST: it asks for the microphone the first time) and answers
//!   `{"transcript": "…"}`, or `{"transcript": null}` when nothing was
//!   heard.
//! - `POST /api/device/speech/stop` is the member's Done: the listen under
//!   way stops and answers what it heard. `204` either way.
//!
//! The shell guards the listen, whatever the web asks:
//!
//! - **One listen at a time**: a second while one is under way is refused.
//! - **The language is checked**: a short language tag only.
//! - **The transcript is untrusted**: control characters are dropped,
//!   runs of space are made one, and it is cut to [`TRANSCRIPT_MAX`].
//! - **Nothing is kept or logged**: the transcript only fills what the
//!   member then edits and saves, and only a failure's message is logged,
//!   never what was said.

use device_speech::Heard;
use http::{Method, Request, Response, StatusCode};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// The shell route for listening.
pub const SPEECH_PATH: &str = "/api/device/speech";
/// The shell route for stopping the listen under way.
pub const SPEECH_STOP_PATH: &str = "/api/device/speech/stop";

/// The most characters of one transcript: well over a minute of speech.
pub const TRANSCRIPT_MAX: usize = 4_000;
/// The most characters of a language tag.
pub const LANGUAGE_MAX: usize = 35;

/// The phone's recogniser. `listen` blocks until the member stops, falls
/// silent or reaches the minute.
pub trait Recognizer: Send + Sync {
    fn available(&self, language: &str) -> Result<bool, String>;
    fn listen(&self, language: &str) -> Result<Heard, String>;
    fn stop(&self) -> Result<(), String>;
}

/// The shell's speech: the recogniser, when the device has one, and
/// whether it is listening.
pub struct Listening {
    recognizer: Option<Arc<dyn Recognizer>>,
    busy: Arc<AtomicBool>,
}

/// Lets the next listen start once this one is answered, however it ends.
struct Busy(Arc<AtomicBool>);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl Listening {
    /// Listens through `recognizer`, when the device has one.
    pub fn new(recognizer: Option<Arc<dyn Recognizer>>) -> Self {
        Self {
            recognizer,
            busy: Arc::new(AtomicBool::new(false)),
        }
    }

    /// A device with no recogniser: the microphone is never offered.
    pub fn none() -> Self {
        Self::new(None)
    }

    /// Answers one request to [`SPEECH_PATH`] or [`SPEECH_STOP_PATH`].
    pub async fn respond(&self, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
        if request.uri().path() == SPEECH_STOP_PATH {
            return self.stop(request).await;
        }
        match *request.method() {
            Method::GET => self.available(request).await,
            Method::POST => self.listen(request).await,
            _ => crate::plain(StatusCode::METHOD_NOT_ALLOWED),
        }
    }

    async fn available(&self, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
        let language = request.uri().query().and_then(|query| {
            url::form_urlencoded::parse(query.as_bytes())
                .find(|(key, _)| key == "language")
                .map(|(_, value)| value.into_owned())
        });
        let Some(language) = language.as_deref().and_then(language_tag) else {
            return invalid_language();
        };
        let Some(recognizer) = self.recognizer.clone() else {
            return crate::json_response(StatusCode::OK, &json!({"available": false}));
        };
        let available = tokio::task::spawn_blocking(move || recognizer.available(&language)).await;
        let available = match available {
            Ok(Ok(available)) => available,
            Ok(Err(error)) => {
                eprintln!("speech availability failed: {error}");
                false
            }
            Err(error) => {
                eprintln!("speech availability failed: {error}");
                false
            }
        };
        crate::json_response(StatusCode::OK, &json!({"available": available}))
    }

    async fn listen(&self, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
        let language = serde_json::from_slice::<Value>(request.body())
            .ok()
            .and_then(|body| body.get("language")?.as_str().and_then(language_tag));
        let Some(language) = language else {
            return invalid_language();
        };
        let Some(recognizer) = self.recognizer.clone() else {
            return unavailable();
        };
        if self.busy.swap(true, Ordering::SeqCst) {
            return crate::problem(
                StatusCode::CONFLICT,
                "speech.busy",
                "the phone is already listening; finish that first",
            );
        }
        let busy = Busy(self.busy.clone());
        let heard = tokio::task::spawn_blocking(move || recognizer.listen(&language)).await;
        drop(busy);
        match heard {
            Ok(Ok(Heard::Transcript(text))) => {
                crate::json_response(StatusCode::OK, &json!({"transcript": transcript(&text)}))
            }
            Ok(Ok(Heard::Denied)) => crate::problem(
                StatusCode::FORBIDDEN,
                "speech.denied",
                "the microphone or speech recognition is turned off for this app in Settings",
            ),
            Ok(Ok(Heard::Unavailable)) => unavailable(),
            // The platform's message carries nothing that was said.
            Ok(Err(error)) => {
                eprintln!("listening failed: {error}");
                failed()
            }
            Err(error) => {
                eprintln!("listening failed: {error}");
                failed()
            }
        }
    }

    async fn stop(&self, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
        if request.method() != Method::POST {
            return crate::plain(StatusCode::METHOD_NOT_ALLOWED);
        }
        if let Some(recognizer) = self.recognizer.clone() {
            if self.busy.load(Ordering::SeqCst) {
                match tokio::task::spawn_blocking(move || recognizer.stop()).await {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => eprintln!("stopping listening failed: {error}"),
                    Err(error) => eprintln!("stopping listening failed: {error}"),
                }
            }
        }
        crate::plain(StatusCode::NO_CONTENT)
    }
}

fn invalid_language() -> Response<Vec<u8>> {
    crate::problem(
        StatusCode::BAD_REQUEST,
        "speech.language_invalid",
        "the language must be a language tag, such as pt-PT",
    )
}

fn unavailable() -> Response<Vec<u8>> {
    crate::problem(
        StatusCode::SERVICE_UNAVAILABLE,
        "speech.unavailable",
        "this phone cannot recognise this language on the phone; type instead",
    )
}

fn failed() -> Response<Vec<u8>> {
    crate::problem(
        StatusCode::BAD_GATEWAY,
        "speech.failed",
        "the phone could not listen; type instead, or try again",
    )
}

/// `value` when it is a short language tag: a primary language of two or
/// three letters, then subtags of letters and digits, joined by hyphens.
fn language_tag(value: &str) -> Option<String> {
    if value.is_empty() || value.len() > LANGUAGE_MAX {
        return None;
    }
    let mut parts = value.split('-');
    let primary = parts.next()?;
    let primary_ok =
        (2..=3).contains(&primary.len()) && primary.chars().all(|c| c.is_ascii_alphabetic());
    let rest_ok = parts.all(|part| {
        (1..=8).contains(&part.len()) && part.chars().all(|c| c.is_ascii_alphanumeric())
    });
    (primary_ok && rest_ok).then(|| value.to_owned())
}

/// What was heard as untrusted text: control characters dropped, runs of
/// space made one, trimmed and cut to [`TRANSCRIPT_MAX`]; `None` when
/// nothing is left.
fn transcript(value: &str) -> Option<String> {
    let words: Vec<&str> = value
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect();
    let joined: String = words.join(" ").chars().take(TRANSCRIPT_MAX).collect();
    let cut = joined.trim_end().to_owned();
    (!cut.is_empty()).then_some(cut)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::Duration;

    /// A recogniser that answers what it is given, once let go.
    struct Fake {
        available: bool,
        answer: Result<Heard, String>,
        hold: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
        languages: Mutex<Vec<String>>,
        stops: Mutex<usize>,
    }

    impl Recognizer for Fake {
        fn available(&self, language: &str) -> Result<bool, String> {
            self.languages
                .lock()
                .expect("languages")
                .push(language.to_owned());
            Ok(self.available)
        }
        fn listen(&self, language: &str) -> Result<Heard, String> {
            self.languages
                .lock()
                .expect("languages")
                .push(language.to_owned());
            if let Some(hold) = self.hold.lock().expect("hold").take() {
                let _ = hold.recv_timeout(Duration::from_secs(5));
            }
            self.answer.clone()
        }
        fn stop(&self) -> Result<(), String> {
            *self.stops.lock().expect("stops") += 1;
            Ok(())
        }
    }

    fn fake(answer: Result<Heard, String>) -> Arc<Fake> {
        Arc::new(Fake {
            available: true,
            answer,
            hold: Mutex::new(None),
            languages: Mutex::new(Vec::new()),
            stops: Mutex::new(0),
        })
    }

    fn request(method: Method, uri: &str, body: Value) -> Request<Vec<u8>> {
        Request::builder()
            .method(method)
            .uri(uri)
            .body(if body.is_null() {
                Vec::new()
            } else {
                body.to_string().into_bytes()
            })
            .expect("request")
    }

    async fn answer(listening: &Listening, request: Request<Vec<u8>>) -> (StatusCode, Value) {
        let response = listening.respond(&request).await;
        let body = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
        (response.status(), body)
    }

    fn listen_in(language: &str) -> Request<Vec<u8>> {
        request(Method::POST, SPEECH_PATH, json!({"language": language}))
    }

    #[tokio::test]
    async fn says_whether_a_language_is_recognised_on_the_phone_asking_nothing() {
        let recognizer = fake(Ok(Heard::Transcript(String::new())));
        let listening = Listening::new(Some(recognizer.clone()));
        let (status, body) = answer(
            &listening,
            request(
                Method::GET,
                "/api/device/speech?language=pt-PT",
                Value::Null,
            ),
        )
        .await;
        assert_eq!((status, body), (StatusCode::OK, json!({"available": true})));
        assert_eq!(*recognizer.languages.lock().expect("languages"), ["pt-PT"]);
        // A device without a recogniser never offers the microphone.
        let (status, body) = answer(
            &Listening::none(),
            request(Method::GET, "/api/device/speech?language=en", Value::Null),
        )
        .await;
        assert_eq!(
            (status, body),
            (StatusCode::OK, json!({"available": false}))
        );
    }

    #[tokio::test]
    async fn hands_back_what_was_heard_cleaned() {
        let listening = Listening::new(Some(fake(Ok(Heard::Transcript(
            "  the boiler\u{0}  pressure\n is low  ".to_owned(),
        )))));
        let (status, body) = answer(&listening, listen_in("pt-PT")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, json!({"transcript": "the boiler pressure is low"}));
        // Nothing heard is null, not an empty text.
        let quiet = Listening::new(Some(fake(Ok(Heard::Transcript(" \n ".to_owned())))));
        assert_eq!(
            answer(&quiet, listen_in("en")).await,
            (StatusCode::OK, json!({"transcript": null}))
        );
        // A very long transcript is cut.
        let long = Listening::new(Some(fake(Ok(Heard::Transcript("a ".repeat(5_000))))));
        let (_, body) = answer(&long, listen_in("en")).await;
        let text = body["transcript"].as_str().expect("text");
        assert!(text.chars().count() <= TRANSCRIPT_MAX);
    }

    #[tokio::test]
    async fn refusals_and_failures_have_their_own_codes() {
        for (heard, status, code) in [
            (Ok(Heard::Denied), StatusCode::FORBIDDEN, "speech.denied"),
            (
                Ok(Heard::Unavailable),
                StatusCode::SERVICE_UNAVAILABLE,
                "speech.unavailable",
            ),
            (
                Err("audio engine".to_owned()),
                StatusCode::BAD_GATEWAY,
                "speech.failed",
            ),
        ] {
            let listening = Listening::new(Some(fake(heard)));
            let (got, body) = answer(&listening, listen_in("en")).await;
            assert_eq!((got, body["code"].as_str()), (status, Some(code)));
        }
        let (status, body) = answer(&Listening::none(), listen_in("en")).await;
        assert_eq!(
            (status, body["code"].as_str()),
            (StatusCode::SERVICE_UNAVAILABLE, Some("speech.unavailable"))
        );
    }

    #[tokio::test]
    async fn takes_only_a_language_tag() {
        let recognizer = fake(Ok(Heard::Transcript("x".to_owned())));
        let listening = Listening::new(Some(recognizer.clone()));
        for bad in [
            json!({}),
            json!({"language": ""}),
            json!({"language": "p"}),
            json!({"language": "pt_PT"}),
            json!({"language": "pt-PT; rm"}),
            json!({"language": "../en"}),
            json!({"language": "x".repeat(40)}),
            json!({"language": 7}),
        ] {
            let (status, body) = answer(&listening, request(Method::POST, SPEECH_PATH, bad)).await;
            assert_eq!(
                (status, body["code"].as_str()),
                (StatusCode::BAD_REQUEST, Some("speech.language_invalid"))
            );
        }
        let (status, _) = answer(
            &listening,
            request(Method::GET, "/api/device/speech", Value::Null),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(recognizer.languages.lock().expect("languages").is_empty());
        for good in ["en", "pt-PT", "zh-Hans-CN", "es-419"] {
            assert_eq!(language_tag(good).as_deref(), Some(good));
        }
    }

    #[tokio::test]
    async fn listens_once_at_a_time_and_done_stops_it() {
        let (release, hold) = std::sync::mpsc::channel();
        let recognizer = Arc::new(Fake {
            available: true,
            answer: Ok(Heard::Transcript("hello".to_owned())),
            hold: Mutex::new(Some(hold)),
            languages: Mutex::new(Vec::new()),
            stops: Mutex::new(0),
        });
        let listening = Arc::new(Listening::new(Some(recognizer.clone())));
        let first = {
            let listening = listening.clone();
            tokio::spawn(async move { answer(&listening, listen_in("en")).await })
        };
        while !listening.busy.load(Ordering::SeqCst) {
            tokio::task::yield_now().await;
        }
        let (status, body) = answer(&listening, listen_in("en")).await;
        assert_eq!(
            (status, body["code"].as_str()),
            (StatusCode::CONFLICT, Some("speech.busy"))
        );
        let (status, _) = answer(
            &listening,
            request(Method::POST, SPEECH_STOP_PATH, Value::Null),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(*recognizer.stops.lock().expect("stops"), 1);
        let _ = release.send(());
        assert_eq!(
            first.await.expect("first"),
            (StatusCode::OK, json!({"transcript": "hello"}))
        );
        // Once answered, the next listen may start; Done with nothing under way does nothing.
        assert_eq!(answer(&listening, listen_in("en")).await.0, StatusCode::OK);
        let (status, _) = answer(
            &listening,
            request(Method::POST, SPEECH_STOP_PATH, Value::Null),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(*recognizer.stops.lock().expect("stops"), 1);
        let (status, _) = answer(
            &listening,
            request(Method::GET, SPEECH_STOP_PATH, Value::Null),
        )
        .await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    }
}
