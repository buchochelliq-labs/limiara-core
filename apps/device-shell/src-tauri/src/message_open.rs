//! Opening the phone's own Messages app with a text already written
//! (ADR 0041 §9). Limiara sends nothing: the member reads, changes and
//! sends the text themselves, and nothing is recorded as sent.
//!
//! - `GET /api/device/message` answers `{"available": bool}`: whether this
//!   device opens Messages. Only the iPhone app does.
//! - `POST /api/device/message` with `{"to", "body"}` opens Messages to
//!   that number with that text, and answers `{"opened": bool}`: whether
//!   the phone took the link.
//!
//! The shell guards it, whatever the web asks:
//!
//! - **One scheme, built here**: the request carries a number and a text,
//!   never a link. The link is built in [`MessageLink::new`] as
//!   `sms:<number>&body=<text>` and checked against that one shape by the
//!   system plugin's `MessageLink::checked`, whose type is the only thing
//!   the native call takes. The phone checks the same shape once more.
//! - **A number is a number**: an optional leading `+` and 7 to 15 digits,
//!   as the engine writes it. Anything else, a second number, a scheme or
//!   a parameter among them, is `400 message.invalid`.
//! - **The text is inert**: plain text of at most [`BODY_MAX`] characters
//!   as the engine writes a message (no control, hidden, direction or
//!   private-use character, no line separator; the two joiners stay),
//!   percent-encoded in full, so nothing in it adds a recipient, a
//!   parameter or another scheme.
//! - **Nothing is kept**: neither the number nor the text is logged,
//!   audited or stored; only a failure's message is logged.

use http::{Method, Request, Response, StatusCode};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

/// The shell route that opens Messages.
pub const MESSAGE_PATH: &str = "/api/device/message";

/// The most characters of a text: the engine cuts a message to 300.
pub const BODY_MAX: usize = plugin_contract::messages::MAX_MESSAGE_CHARS;
/// The fewest and the most digits of a number, as the engine writes one.
pub const NUMBER_DIGITS: std::ops::RangeInclusive<usize> = 7..=15;
/// The most bytes of a request.
const REQUEST_MAX: usize = 8 * 1024;

/// Why a number and a text make no link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkError {
    /// Not an optional `+` and 7 to 15 digits.
    Number,
    /// Empty, too long, or not plain text.
    Body,
    /// What was built is not a message link of the one shape.
    Scheme,
}

impl std::fmt::Display for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Number => "the number is not a phone number",
            Self::Body => "the text is empty, too long or not plain text",
            Self::Scheme => "only a message link can be opened",
        })
    }
}

impl std::error::Error for LinkError {}

/// An `sms:` link the shell built from a number and a text: the only thing
/// an opener is given. What it holds passed the system plugin's own check
/// of a message link's shape, the type its native call takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageLink(device_system::MessageLink);

fn is_number(to: &str) -> bool {
    let digits = to.strip_prefix('+').unwrap_or(to);
    NUMBER_DIGITS.contains(&digits.len()) && digits.bytes().all(|byte| byte.is_ascii_digit())
}

impl MessageLink {
    /// The link that opens Messages to `to` with `body` written.
    pub fn new(to: &str, body: &str) -> Result<Self, LinkError> {
        if !is_number(to) {
            return Err(LinkError::Number);
        }
        // Plain text as the engine writes a message: no control, hidden,
        // direction or private-use character, no line or paragraph
        // separator, and no space but the space itself.
        if body.trim().is_empty()
            || body.chars().count() > BODY_MAX
            || body.chars().any(|c| {
                platform_objects::message_refused_char(c) || (c.is_whitespace() && c != ' ')
            })
        {
            return Err(LinkError::Body);
        }
        let mut link = format!("sms:{to}&body=");
        for byte in body.bytes() {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
                link.push(char::from(byte));
            } else {
                link.push_str(&format!("%{byte:02X}"));
            }
        }
        device_system::MessageLink::checked(&link)
            .map(Self)
            .map_err(|_| LinkError::Scheme)
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// The link as the system plugin's native call takes it.
    pub fn checked(&self) -> &device_system::MessageLink {
        &self.0
    }
}

/// The phone's way to open Messages: whether it took the link.
///
/// The error is the platform's own message: it is only logged, never
/// shown or matched on, so it stays a message.
pub trait MessageOpener: Send + Sync {
    fn open(&self, link: &MessageLink) -> Result<bool, String>;
}

/// What is logged when the phone's call fails: the platform's reason when
/// it is a plain word or code, and never anything that could hold a
/// number or a text.
fn failure_line(error: &str) -> String {
    let plain = error.len() <= 80
        && error
            .chars()
            .all(|c| c.is_ascii_alphabetic() || matches!(c, '_' | '-' | '.' | ' '));
    if plain {
        format!("messages could not be opened: {error}")
    } else {
        "messages could not be opened".to_owned()
    }
}

/// What the web sends: a number and a text, and nothing else.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenRequest {
    to: String,
    body: String,
}

/// The shell's opening of Messages, when the device has one.
pub struct MessageOpens {
    opener: Option<Arc<dyn MessageOpener>>,
}

impl MessageOpens {
    /// Opens through `opener`, when the device has one.
    pub fn new(opener: Option<Arc<dyn MessageOpener>>) -> Self {
        Self { opener }
    }

    /// A device that opens no Messages: an action there only saves.
    pub fn none() -> Self {
        Self::new(None)
    }

    /// Answers one request to the route.
    pub async fn respond(&self, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
        match *request.method() {
            Method::GET => {
                return crate::json_response(
                    StatusCode::OK,
                    &json!({"available": self.opener.is_some()}),
                )
            }
            Method::POST => {}
            _ => return crate::plain(StatusCode::METHOD_NOT_ALLOWED),
        }
        let Some(opener) = self.opener.clone() else {
            return crate::problem(
                StatusCode::SERVICE_UNAVAILABLE,
                "message.unavailable",
                "this device does not open Messages",
            );
        };
        let invalid =
            |detail: &str| crate::problem(StatusCode::BAD_REQUEST, "message.invalid", detail);
        if request.body().len() > REQUEST_MAX {
            return invalid("the request is too long");
        }
        let Ok(asked) = serde_json::from_slice::<OpenRequest>(request.body()) else {
            return invalid("send a number and a text");
        };
        let link = match MessageLink::new(&asked.to, &asked.body) {
            Ok(link) => link,
            Err(error) => return invalid(&error.to_string()),
        };
        // The platform call blocks until the phone answers.
        let opened = tokio::task::spawn_blocking(move || opener.open(&link)).await;
        match opened {
            Ok(Ok(opened)) => crate::json_response(StatusCode::OK, &json!({"opened": opened})),
            Ok(Err(error)) => {
                eprintln!("{}", failure_line(&error));
                crate::json_response(StatusCode::OK, &json!({"opened": false}))
            }
            Err(_) => crate::json_response(StatusCode::OK, &json!({"opened": false})),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn a_link_is_one_number_and_a_text_encoded_in_full() {
        let link = MessageLink::new("+351912345678", "Olá Maria & Co? É já: 5%").expect("a link");
        assert_eq!(
            link.as_str(),
            "sms:+351912345678&body=Ol%C3%A1%20Maria%20%26%20Co%3F%20%C3%89%20j%C3%A1%3A%205%25"
        );
        // What it built is what the native call's type holds.
        assert_eq!(link.checked().as_str(), link.as_str());
        // A text cannot add a recipient, a parameter or a scheme.
        let sly =
            MessageLink::new("912345678", "x&body=y,+351999 sms:1 tel:2 ?a=b").expect("a link");
        let body = sly
            .as_str()
            .strip_prefix("sms:912345678&body=")
            .expect("the one form");
        assert!(
            body.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'%'),
            "{body}"
        );
    }

    #[test]
    fn a_malformed_number_is_refused() {
        for to in [
            "",
            "+",
            "123456",
            "1234567890123456",
            "++351912345678",
            "+351 912 345 678",
            "912345678,913000000",
            "912345678;913000000",
            "912345678&body=x",
            "tel:912345678",
            "sms:912345678",
            "https://example.test",
            "912345678?x",
            "٩١٢٣٤٥٦٧٨",
            "9123456a",
        ] {
            assert_eq!(MessageLink::new(to, "Hi"), Err(LinkError::Number), "{to:?}");
        }
        for body in [
            "",
            "  ",
            "line\nbreak",
            "tab\there",
            "bell\u{7}",
            // Direction overrides and isolates, hidden and private-use
            // characters, and the line and paragraph separators.
            "a\u{202e}b",
            "a\u{2066}b",
            "a\u{200b}b",
            "a\u{feff}b",
            "a\u{2028}b",
            "a\u{2029}b",
            "a\u{e000}b",
            "a\u{a0}b",
        ] {
            assert_eq!(
                MessageLink::new("912345678", body),
                Err(LinkError::Body),
                "{body:?}"
            );
        }
        // The two joiners stay: an emoji sequence and a joined script.
        for body in ["👩\u{200d}🔧 a caminho", "می\u{200c}خواهم"] {
            assert!(MessageLink::new("912345678", body).is_ok(), "{body:?}");
        }
        let long = "a".repeat(BODY_MAX + 1);
        assert_eq!(MessageLink::new("912345678", &long), Err(LinkError::Body));
    }

    struct Phone(Mutex<Vec<String>>, bool);

    impl MessageOpener for Phone {
        fn open(&self, link: &MessageLink) -> Result<bool, String> {
            self.0.lock().expect("lock").push(link.as_str().to_owned());
            Ok(self.1)
        }
    }

    /// A phone whose platform call fails.
    struct Broken;

    impl MessageOpener for Broken {
        fn open(&self, _: &MessageLink) -> Result<bool, String> {
            Err("link_refused".to_owned())
        }
    }

    #[tokio::test]
    async fn a_failing_phone_and_a_long_request_open_nothing() {
        let broken = MessageOpens::new(Some(Arc::new(Broken) as Arc<dyn MessageOpener>));
        let failed = broken
            .respond(&request(
                Method::POST,
                r#"{"to":"+351912345678","body":"Hi Maria"}"#,
            ))
            .await;
        assert_eq!(failed.status(), StatusCode::OK);
        assert_eq!(answer(&failed), json!({"opened": false}));
        // What is logged of a failure names neither the number nor the text.
        let logged = failure_line("link_refused");
        assert_eq!(logged, "messages could not be opened: link_refused");
        // A platform message that echoes the link is not logged as it is.
        let echoed = failure_line("cannot open sms:+351912345678&body=Hi%20Maria");
        assert!(
            !echoed.contains("351912345678") && !echoed.contains("Maria"),
            "{echoed}"
        );

        let phone = Arc::new(Phone(Mutex::new(Vec::new()), true));
        let opens = MessageOpens::new(Some(phone.clone() as Arc<dyn MessageOpener>));
        let long = format!(
            r#"{{"to":"912345678","body":"Hi","pad":"{}"}}"#,
            "a".repeat(8 * 1024)
        );
        let refused = opens.respond(&request(Method::POST, &long)).await;
        assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
        assert_eq!(answer(&refused)["code"], "message.invalid");
        assert!(phone.0.lock().expect("lock").is_empty());
    }

    fn request(method: Method, body: &str) -> Request<Vec<u8>> {
        Request::builder()
            .method(method)
            .uri(MESSAGE_PATH)
            .body(body.as_bytes().to_vec())
            .expect("request")
    }

    fn answer(response: &Response<Vec<u8>>) -> serde_json::Value {
        serde_json::from_slice(response.body()).expect("JSON")
    }

    #[tokio::test]
    async fn the_command_opens_only_what_it_built() {
        // A device with no Messages says so and opens nothing.
        let none = MessageOpens::none();
        let state = none.respond(&request(Method::GET, "")).await;
        assert_eq!(answer(&state), json!({"available": false}));
        let refused = none
            .respond(&request(Method::POST, r#"{"to":"912345678","body":"Hi"}"#))
            .await;
        assert_eq!(refused.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(answer(&refused)["code"], "message.unavailable");

        let phone = Arc::new(Phone(Mutex::new(Vec::new()), true));
        let opens = MessageOpens::new(Some(phone.clone() as Arc<dyn MessageOpener>));
        let state = opens.respond(&request(Method::GET, "")).await;
        assert_eq!(answer(&state), json!({"available": true}));
        // A link, another scheme, a second number or anything unexpected
        // is refused, and nothing reaches the phone.
        for body in [
            r#"{"url":"tel:+351912345678"}"#,
            r#"{"to":"912345678","body":"Hi","url":"https://example.test"}"#,
            r#"{"to":"tel:912345678","body":"Hi"}"#,
            r#"{"to":"https://example.test","body":"Hi"}"#,
            r#"{"to":"912345678,913000000","body":"Hi"}"#,
            r#"{"to":"912345678","body":""}"#,
            r#"{"to":912345678,"body":"Hi"}"#,
            "not json",
        ] {
            let refused = opens.respond(&request(Method::POST, body)).await;
            assert_eq!(refused.status(), StatusCode::BAD_REQUEST, "{body}");
            assert_eq!(answer(&refused)["code"], "message.invalid", "{body}");
        }
        assert!(phone.0.lock().expect("lock").is_empty());
        let opened = opens
            .respond(&request(
                Method::POST,
                r#"{"to":"+351912345678","body":"Hi Maria, on my way."}"#,
            ))
            .await;
        assert_eq!(opened.status(), StatusCode::OK);
        assert_eq!(answer(&opened), json!({"opened": true}));
        assert_eq!(
            *phone.0.lock().expect("lock"),
            ["sms:+351912345678&body=Hi%20Maria%2C%20on%20my%20way."]
        );
        // A phone that did not take the link says so; the web then shows
        // its own link instead of saying the text is ready.
        let stubborn = MessageOpens::new(Some(
            Arc::new(Phone(Mutex::new(Vec::new()), false)) as Arc<dyn MessageOpener>
        ));
        let not_opened = stubborn
            .respond(&request(Method::POST, r#"{"to":"912345678","body":"Hi"}"#))
            .await;
        assert_eq!(answer(&not_opened), json!({"opened": false}));
        assert_eq!(
            opens.respond(&request(Method::DELETE, "")).await.status(),
            StatusCode::METHOD_NOT_ALLOWED
        );
    }
}
