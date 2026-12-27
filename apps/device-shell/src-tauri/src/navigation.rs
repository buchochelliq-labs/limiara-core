//! Directions to a place in the member's own maps app (ADR 0041 §3), on the
//! iPhone app only.
//!
//! - `GET /api/device/navigation` answers `{"available", "apps"}`: whether
//!   this device opens directions, and the `{"id", "name"}` of the ones it
//!   has of Apple Maps, Google Maps and Waze.
//! - `POST /api/device/navigation` with `{"app", "to"}` opens turn-by-turn
//!   directions there, and answers `{"opened": bool}`: whether the phone
//!   took the link. `to` is `{"latitude", "longitude"}` or `{"address"}`.
//!
//! The shell guards it, whatever the web asks:
//!
//! - **Built here**: the request carries where to, never a link, and any
//!   other word in it is refused. The link is one of the few each app
//!   documents ([`device_system::DirectionsLink`]), whose type is the only
//!   thing the native call takes; the phone checks the same shapes again.
//! - **Nothing else is sent**: a place or an address, percent-encoded in
//!   full. No name, no record, and not where the member is.
//! - **Nothing is kept**: where to is neither logged nor stored. Which app
//!   the member chose is the web's to remember.

use device_system::{Destination, DirectionsApp, DirectionsLink};
use http::{Method, Request, Response, StatusCode};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

/// The shell route that opens directions.
pub const NAVIGATION_PATH: &str = "/api/device/navigation";
/// The most bytes of a request.
const REQUEST_MAX: usize = 4 * 1024;

/// The phone's way to open directions. An error is the platform's own
/// message and may quote the link: it is never shown or logged.
pub trait Navigator: Send + Sync {
    /// The apps it has.
    fn apps(&self) -> Result<Vec<DirectionsApp>, String>;
    /// Whether it took the link.
    fn open(&self, link: &DirectionsLink) -> Result<bool, String>;
}

/// Opens `link` in `app`, when the phone has it: the link of one that is
/// not there would open in the browser instead.
fn open_in(
    navigator: &dyn Navigator,
    app: DirectionsApp,
    link: &DirectionsLink,
) -> Result<bool, String> {
    Ok(navigator.apps()?.contains(&app) && navigator.open(link)?)
}

/// What the web sends: an app and where to, and nothing else.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenRequest {
    app: DirectionsApp,
    to: Destination,
}

/// The shell's opening of directions, when the device has it.
#[derive(Default)]
pub struct Navigation {
    navigator: Option<Arc<dyn Navigator>>,
}

impl Navigation {
    /// Opens through `navigator`, when the device has one. Without one the
    /// web keeps its plain links.
    pub fn new(navigator: Option<Arc<dyn Navigator>>) -> Self {
        Self { navigator }
    }

    /// Answers one request to the route.
    pub async fn respond(&self, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
        let navigator = self.navigator.clone();
        match *request.method() {
            Method::GET => {
                let Some(navigator) = navigator else {
                    return crate::json_response(StatusCode::OK, &json!({"available": false}));
                };
                // The platform calls block until the phone answers.
                let apps = tokio::task::spawn_blocking(move || navigator.apps()).await;
                match apps {
                    Ok(Ok(apps)) => {
                        let apps: Vec<_> = apps
                            .iter()
                            .map(|app| json!({"id": app, "name": app.name()}))
                            .collect();
                        crate::json_response(
                            StatusCode::OK,
                            &json!({"available": !apps.is_empty(), "apps": apps}),
                        )
                    }
                    _ => {
                        eprintln!("the directions apps could not be read");
                        crate::json_response(StatusCode::OK, &json!({"available": false}))
                    }
                }
            }
            Method::POST => {
                let Some(navigator) = navigator else {
                    return crate::problem(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "navigation.unavailable",
                        "this device does not open directions",
                    );
                };
                let link = Some(request.body())
                    .filter(|body| body.len() <= REQUEST_MAX)
                    .and_then(|body| serde_json::from_slice::<OpenRequest>(body).ok())
                    .and_then(|asked| {
                        Some((asked.app, DirectionsLink::new(asked.app, &asked.to).ok()?))
                    });
                let Some((app, link)) = link else {
                    return crate::problem(
                        StatusCode::BAD_REQUEST,
                        "navigation.invalid",
                        "send an app, and a place or a short address",
                    );
                };
                let opened =
                    tokio::task::spawn_blocking(move || open_in(&*navigator, app, &link)).await;
                let opened = match opened {
                    Ok(Ok(opened)) => opened,
                    _ => {
                        eprintln!("directions could not be opened");
                        false
                    }
                };
                crate::json_response(StatusCode::OK, &json!({"opened": opened}))
            }
            _ => crate::plain(StatusCode::METHOD_NOT_ALLOWED),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::sync::Mutex;

    /// A phone with these apps, which records the links it opens.
    struct Phone(Vec<DirectionsApp>, Mutex<Vec<String>>, bool);

    impl Navigator for Phone {
        fn apps(&self) -> Result<Vec<DirectionsApp>, String> {
            Ok(self.0.clone())
        }

        fn open(&self, link: &DirectionsLink) -> Result<bool, String> {
            self.1.lock().expect("lock").push(link.as_str().to_owned());
            if self.2 {
                Ok(true)
            } else {
                Err(format!("cannot open {}", link.as_str()))
            }
        }
    }

    async fn call(navigation: &Navigation, method: Method, body: &str) -> (u16, Value) {
        let request = Request::builder()
            .method(method)
            .uri(NAVIGATION_PATH)
            .body(body.as_bytes().to_vec())
            .expect("request");
        let response = navigation.respond(&request).await;
        let answer = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
        (response.status().as_u16(), answer)
    }

    #[tokio::test]
    async fn it_says_which_apps_there_are_and_opens_the_one_chosen() {
        let apps = vec![DirectionsApp::Apple, DirectionsApp::Waze];
        let phone = Arc::new(Phone(apps, Mutex::new(Vec::new()), true));
        let navigation = Navigation::new(Some(phone.clone()));
        assert_eq!(
            call(&navigation, Method::GET, "").await,
            (
                200,
                json!({"available": true, "apps": [
                {"id": "apple", "name": "Apple Maps"}, {"id": "waze", "name": "Waze"}]})
            )
        );
        let asked = r#"{"app":"waze","to":{"latitude":38.7,"longitude":-9.1}}"#;
        assert_eq!(
            call(&navigation, Method::POST, asked).await,
            (200, json!({"opened": true}))
        );
        // Not one the phone does not have: its link would open in the
        // browser.
        let missing = r#"{"app":"google","to":{"latitude":38.7,"longitude":-9.1}}"#;
        assert_eq!(
            call(&navigation, Method::POST, missing).await,
            (200, json!({"opened": false}))
        );
        for body in [
            r#"{"app":"maps","to":{"address":"Rua 1"}}"#,
            r#"{"app":"waze","to":{"address":""}}"#,
            r#"{"app":"waze","to":{"address":"Rua 1"},"name":"Maria"}"#,
            r#"{"app":"waze","to":{"address":"Rua 1","name":"Maria"}}"#,
            r#"{"app":"waze","link":"https://example.test"}"#,
        ] {
            let (status, refused) = call(&navigation, Method::POST, body).await;
            assert_eq!(
                (status, &refused["code"]),
                (400, &json!("navigation.invalid")),
                "{body}"
            );
        }
        assert_eq!(
            *phone.1.lock().expect("lock"),
            ["https://waze.com/ul?ll=38.700000%2C-9.100000&navigate=yes"]
        );
    }

    #[tokio::test]
    async fn a_phone_that_refuses_and_a_device_without_one_open_nothing() {
        let phone = Phone(vec![DirectionsApp::Apple], Mutex::new(Vec::new()), false);
        let navigation = Navigation::new(Some(Arc::new(phone)));
        let asked = r#"{"app":"apple","to":{"address":"Rua 1"}}"#;
        assert_eq!(
            call(&navigation, Method::POST, asked).await,
            (200, json!({"opened": false}))
        );
        let none = Navigation::default();
        assert_eq!(
            call(&none, Method::GET, "").await,
            (200, json!({"available": false}))
        );
        let (status, refused) = call(&none, Method::POST, asked).await;
        assert_eq!(
            (status, &refused["code"]),
            (503, &json!("navigation.unavailable"))
        );
        assert_eq!(call(&none, Method::PUT, "").await.0, 405);
    }
}
