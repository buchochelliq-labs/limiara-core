//! Add to Contacts (ADR 0052 §3): the member saves a record's person to the
//! phone's own Contacts, through the system's New Contact screen (through
//! `device-contacts` on iOS).
//!
//! - `GET /api/device/contacts/add` answers `{"available": bool, "on":
//!   bool}`: whether this device has the New Contact screen, and whether
//!   the open workspace allows Add to Contacts (`contacts_export_ios`).
//! - `POST /api/device/contacts/add` shows the screen filled with the
//!   values given and answers `{"result": "saved"}` once the member taps
//!   **Done**, or `{"result": "cancelled"}`. It returns nothing from the
//!   address book.
//!
//! The shell guards it, whatever the web asks:
//!
//! - **Off unless the workspace allows it**: refused with
//!   `403 contacts_add.off` while the open workspace's setting is off, or
//!   no workspace is open, read afresh for every request from the settings
//!   the device already keeps.
//! - **Only the record's own readable values**: the record is read again
//!   through the bridge as the member, and every name, phone, email and
//!   address part sent must be one of its values the member can read: a
//!   value the member may not read, or a masked one, is never on it, and
//!   anything else is refused with `422 contacts_add.value_not_on_record`.
//! - **Inert, checked and limited**: plain text only, no control
//!   characters, a name of at most 255 characters, at most five phones and
//!   five emails within the platform's field limits, one address in the
//!   platform's shape; anything else is `400 contacts_add.invalid`. The
//!   organisation is never filled in.
//! - **One screen at a time**: a second while one is open is
//!   `409 contacts_add.busy`.
//! - **Audited on Done only**: a save is recorded through the bridge as the
//!   member (`record.exported_to_device_contacts`, ADR 0052 §4), naming the
//!   record and never a value; a synced device keeps it for the next sync.
//!   A Cancel records nothing. Nothing is logged but a failure's message.

use crate::problem;
use http::{Method, Request, Response, StatusCode};
use platform_objects::address::{is_country, LINE_MAX, LOCALITY_MAX, POSTCODE_MAX};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// The shell route for Add to Contacts.
pub const CONTACT_ADD_PATH: &str = "/api/device/contacts/add";

/// The most characters of a name, given and family together: a record
/// name's limit.
pub const NAME_MAX: usize = platform_objects::values::NAME_MAX;
/// The most phone numbers, and the most email addresses, sent.
pub const MOST_EACH: usize = 5;
/// The most characters of a phone number as typed.
pub const PHONE_MAX: usize = platform_objects::phone::MAX_TYPED;
/// The most characters of an email address: the email field's limit.
pub const EMAIL_MAX: usize = 320;
/// The most characters of an object's API name or a record's id.
const ID_MAX: usize = 255;
/// The most bytes of a request.
const BODY_MAX: usize = 16 * 1024;

pub use device_contacts::{Added, NewAddress, NewContact};

/// The phone's New Contact screen. Showing it blocks until the member
/// taps Done or Cancel.
pub trait ContactAdder: Send + Sync {
    fn add(&self, contact: &NewContact) -> Result<Added, String>;
}

/// What Add to Contacts needs of the open workspace, as its member.
#[async_trait::async_trait]
pub trait ExportWorkspace: Send + Sync {
    /// Whether the open workspace allows Add to Contacts; `None` when no
    /// workspace is open or its settings cannot be read.
    async fn allowed(&self) -> Option<bool>;
    /// The record as the member reads it (`GET .../records/{id}`), or
    /// `None` when they cannot read it.
    async fn record(&self, object: &str, record: &str) -> Option<Value>;
    /// Records one save, with no values.
    async fn exported(&self, object: &str, record: &str) -> Result<(), String>;
}

/// The controller answers as the open workspace's member, through the
/// bridge, as the web would.
#[async_trait::async_trait]
impl ExportWorkspace for platform_device::app::Controller {
    async fn allowed(&self) -> Option<bool> {
        self.workspace_settings()
            .await
            .map(|settings| settings.contacts_export_ios)
    }

    async fn record(&self, object: &str, record: &str) -> Option<Value> {
        let bridge = self.bridge()?;
        let request = Request::builder()
            .method(Method::GET)
            .uri(record_path(bridge.workspace_id(), object, record))
            .header(http::header::ACCEPT, "application/json")
            .body(Vec::new())
            .ok()?;
        let response = bridge.handle(request).await;
        if response.status() != StatusCode::OK {
            return None;
        }
        serde_json::from_slice(response.body()).ok()
    }

    async fn exported(&self, object: &str, record: &str) -> Result<(), String> {
        let bridge = self
            .bridge()
            .ok_or_else(|| "no workspace is open".to_owned())?;
        let body = serde_json::to_vec(&json!({"exported_at": chrono::Utc::now()}))
            .map_err(|error| error.to_string())?;
        let request = Request::builder()
            .method(Method::POST)
            .uri(format!(
                "{}/device-contacts-exports",
                record_path(bridge.workspace_id(), object, record)
            ))
            .header(http::header::CONTENT_TYPE, "application/json")
            .body(body)
            .map_err(|error| error.to_string())?;
        let response = bridge.handle(request).await;
        if response.status().is_success() {
            Ok(())
        } else {
            Err(format!("the save was not recorded: {}", response.status()))
        }
    }
}

/// The bridge path of one record. `object` and `record` are checked
/// ([`identifier`]) before they get here, so they cannot name another
/// route.
fn record_path(workspace: uuid::Uuid, object: &str, record: &str) -> String {
    format!("/api/v1/workspaces/{workspace}/objects/{object}/records/{record}")
}

/// The shell's Add to Contacts: the New Contact screen, when the device
/// has one, the open workspace, and whether a screen is open.
pub struct ContactAdds {
    adder: Option<Arc<dyn ContactAdder>>,
    workspace: Arc<dyn ExportWorkspace>,
    open: Arc<AtomicBool>,
}

/// Lets the next screen open once this one is answered, however it ends.
struct Open(Arc<AtomicBool>);

impl Drop for Open {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// No workspace: nothing is allowed.
struct NoWorkspace;

#[async_trait::async_trait]
impl ExportWorkspace for NoWorkspace {
    async fn allowed(&self) -> Option<bool> {
        None
    }
    async fn record(&self, _: &str, _: &str) -> Option<Value> {
        None
    }
    async fn exported(&self, _: &str, _: &str) -> Result<(), String> {
        Err("no workspace is open".to_owned())
    }
}

/// What the web sends: the values to show, already chosen from what the
/// member can read.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AddRequest {
    object: String,
    record: String,
    #[serde(default)]
    given_name: String,
    #[serde(default)]
    family_name: String,
    #[serde(default)]
    phones: Vec<String>,
    #[serde(default)]
    emails: Vec<String>,
    #[serde(default)]
    address: Option<AddressRequest>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct AddressRequest {
    #[serde(default)]
    line1: String,
    #[serde(default)]
    line2: String,
    #[serde(default)]
    postcode: String,
    #[serde(default)]
    locality: String,
    #[serde(default)]
    region: String,
    #[serde(default)]
    country: String,
}

impl AddressRequest {
    fn parts(&self) -> [(&'static str, &str); 6] {
        [
            ("line1", &self.line1),
            ("line2", &self.line2),
            ("postcode", &self.postcode),
            ("locality", &self.locality),
            ("region", &self.region),
            ("country", &self.country),
        ]
    }
}

impl ContactAdds {
    /// Adds through `adder`, when the device has one, for `workspace`.
    pub fn new(adder: Option<Arc<dyn ContactAdder>>, workspace: Arc<dyn ExportWorkspace>) -> Self {
        Self {
            adder,
            workspace,
            open: Arc::new(AtomicBool::new(false)),
        }
    }

    /// A device without the New Contact screen: never offered.
    pub fn none() -> Self {
        Self::new(None, Arc::new(NoWorkspace))
    }

    /// Answers one request to the route. A `saved` answer means the open
    /// workspace's data changed (the save's audit entry).
    pub async fn respond(&self, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
        match *request.method() {
            Method::GET => {
                let available = self.adder.is_some();
                let on = available && self.workspace.allowed().await == Some(true);
                return crate::json_response(
                    StatusCode::OK,
                    &json!({"available": available, "on": on}),
                );
            }
            Method::POST => {}
            _ => return crate::plain(StatusCode::METHOD_NOT_ALLOWED),
        }
        let Some(adder) = self.adder.clone() else {
            return problem(
                StatusCode::SERVICE_UNAVAILABLE,
                "contacts_add.unavailable",
                "this device cannot add to its contacts",
            );
        };
        if self.workspace.allowed().await != Some(true) {
            return problem(
                StatusCode::FORBIDDEN,
                "contacts_add.off",
                "this workspace does not allow Add to Contacts",
            );
        }
        let Some(asked) = parse(request.body()) else {
            return problem(
                StatusCode::BAD_REQUEST,
                "contacts_add.invalid",
                "send a name, up to five phone numbers and email addresses, and one address",
            );
        };
        let Some(record) = self.workspace.record(&asked.object, &asked.record).await else {
            return problem(
                StatusCode::NOT_FOUND,
                "contacts_add.record_unavailable",
                "this record cannot be read; reload it and try again",
            );
        };
        if record.get("is_deleted") == Some(&Value::Bool(true)) || !on_record(&asked, &record) {
            return problem(
                StatusCode::UNPROCESSABLE_ENTITY,
                "contacts_add.value_not_on_record",
                "only the record's own values you can read can be added",
            );
        }
        if self.open.swap(true, Ordering::SeqCst) {
            return problem(
                StatusCode::CONFLICT,
                "contacts_add.busy",
                "a new contact is already open; save or cancel it first",
            );
        }
        let open = Open(self.open.clone());
        let contact = new_contact(&asked);
        let added = tokio::task::spawn_blocking(move || adder.add(&contact)).await;
        drop(open);
        match added {
            Ok(Ok(Added::Saved)) => {
                // Recorded on Done only. The contact is already saved, so a
                // failure here is logged and the member still told so.
                if let Err(error) = self.workspace.exported(&asked.object, &asked.record).await {
                    eprintln!("add to contacts: {error}");
                }
                crate::json_response(StatusCode::OK, &json!({"result": "saved"}))
            }
            Ok(Ok(Added::Cancelled)) => {
                crate::json_response(StatusCode::OK, &json!({"result": "cancelled"}))
            }
            // The platform's message names no contact: only it is logged.
            Ok(Err(error)) => {
                eprintln!("add to contacts failed: {error}");
                failed()
            }
            Err(error) => {
                eprintln!("add to contacts failed: {error}");
                failed()
            }
        }
    }
}

fn failed() -> Response<Vec<u8>> {
    problem(
        StatusCode::BAD_GATEWAY,
        "contacts_add.failed",
        "the new contact could not be opened; try again",
    )
}

/// An object API name or record id: letters, digits, `_`, `-`, `.` and
/// `:` only, so it names exactly one bridge path segment.
fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= ID_MAX
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':'))
        && value != "."
        && value != ".."
}

/// Plain text within `most` characters, with no control characters.
fn text(value: &str, most: usize) -> bool {
    value.chars().count() <= most && !value.chars().any(char::is_control)
}

/// The request, when it is in shape and within every limit.
fn parse(body: &[u8]) -> Option<AddRequest> {
    if body.len() > BODY_MAX {
        return None;
    }
    let asked: AddRequest = serde_json::from_slice(body).ok()?;
    let name_length = asked.given_name.chars().count() + asked.family_name.chars().count();
    let named = !asked.given_name.trim().is_empty() || !asked.family_name.trim().is_empty();
    let reachable = !asked.phones.is_empty() || !asked.emails.is_empty();
    let fine = identifier(&asked.object)
        && identifier(&asked.record)
        && named
        && name_length <= NAME_MAX
        && text(&asked.given_name, NAME_MAX)
        && text(&asked.family_name, NAME_MAX)
        && reachable
        && asked.phones.len() <= MOST_EACH
        && asked.emails.len() <= MOST_EACH
        && asked
            .phones
            .iter()
            .all(|phone| !phone.trim().is_empty() && text(phone, PHONE_MAX))
        && asked
            .emails
            .iter()
            .all(|email| email.contains('@') && text(email, EMAIL_MAX))
        && asked.address.as_ref().is_none_or(|address| {
            text(&address.line1, LINE_MAX)
                && text(&address.line2, LINE_MAX)
                && text(&address.postcode, POSTCODE_MAX)
                && text(&address.locality, LOCALITY_MAX)
                && text(&address.region, LOCALITY_MAX)
                && (address.country.is_empty() || is_country(&address.country))
                && address.parts().iter().any(|(_, part)| !part.is_empty())
        });
    fine.then_some(asked)
}

/// The record's keys that hold no value of its own.
const STANDARD_KEYS: [&str; 18] = [
    "id",
    "object",
    "owner",
    "created_at",
    "created_by",
    "updated_at",
    "updated_by",
    "touched_at",
    "version",
    "archived_at",
    "is_deleted",
    "deleted_at",
    "related",
    "related_objects",
    "access",
    "lookups_restored",
    "notes",
    "lookup_filter",
];

/// A masked text, as a member who may not read a name receives it.
fn masked(value: &str) -> bool {
    !value.is_empty() && value.chars().all(|c| c == '•' || c.is_whitespace())
}

/// Whether every value asked for is one of the record's own values the
/// member can read: unreadable fields are not in the record, and masked
/// values are objects or masks, never the text asked for.
fn on_record(asked: &AddRequest, record: &Value) -> bool {
    let Some(map) = record.as_object() else {
        return false;
    };
    let values: Vec<(&String, &Value)> = map
        .iter()
        .filter(|(key, _)| !STANDARD_KEYS.contains(&key.as_str()))
        .collect();
    let texts: Vec<&str> = values
        .iter()
        .filter_map(|(_, value)| value.as_str())
        .filter(|value| !masked(value))
        .collect();
    let has = |wanted: &str| wanted.is_empty() || texts.contains(&wanted);
    let addresses: Vec<&Map<String, Value>> = values
        .iter()
        .filter_map(|(_, value)| value.as_object())
        .filter(|value| !value.contains_key("masked"))
        .collect();
    let address_on = |address: &AddressRequest| {
        addresses.iter().any(|held| {
            address.parts().iter().all(|(part, wanted)| {
                let kept = held.get(*part).and_then(Value::as_str).unwrap_or_default();
                kept == *wanted
            })
        })
    };
    has(&asked.given_name)
        && has(&asked.family_name)
        && asked.phones.iter().all(|phone| has(phone))
        && asked.emails.iter().all(|email| has(email))
        && asked.address.as_ref().is_none_or(address_on)
}

/// What the New Contact screen is filled with: the checked values only,
/// and never an organisation.
fn new_contact(asked: &AddRequest) -> NewContact {
    NewContact {
        given_name: asked.given_name.trim().to_owned(),
        family_name: asked.family_name.trim().to_owned(),
        phone_numbers: asked.phones.clone(),
        email_addresses: asked.emails.clone(),
        postal_address: asked.address.as_ref().map(|address| NewAddress {
            street: [address.line1.as_str(), address.line2.as_str()]
                .into_iter()
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join("\n"),
            postal_code: address.postcode.clone(),
            city: address.locality.clone(),
            state: address.region.clone(),
            iso_country_code: address.country.clone(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// The New Contact screen, answering as the member would.
    struct Screen {
        answer: Result<Added, String>,
        shown: Mutex<Vec<NewContact>>,
    }

    impl ContactAdder for Screen {
        fn add(&self, contact: &NewContact) -> Result<Added, String> {
            self.shown.lock().expect("shown").push(contact.clone());
            self.answer.clone()
        }
    }

    /// The open workspace: its setting, the record as the member reads it,
    /// and the saves recorded.
    struct Workspace {
        allowed: Option<bool>,
        record: Option<Value>,
        exported: Mutex<Vec<(String, String)>>,
    }

    #[async_trait::async_trait]
    impl ExportWorkspace for Workspace {
        async fn allowed(&self) -> Option<bool> {
            self.allowed
        }
        async fn record(&self, _: &str, _: &str) -> Option<Value> {
            self.record.clone()
        }
        async fn exported(&self, object: &str, record: &str) -> Result<(), String> {
            self.exported
                .lock()
                .expect("exported")
                .push((object.to_owned(), record.to_owned()));
            Ok(())
        }
    }

    /// Ana's record as a member reads it: her email is masked for them,
    /// and a field they may not read is not there at all.
    fn ana() -> Value {
        json!({
            "id": "rec-1", "object": "plugin:person", "name": "Ana Silva",
            "plugin:first_name": "Ana", "plugin:last_name": "Silva",
            "plugin:telephone": "+351912345678",
            "plugin:mobile": "+351934567890",
            "plugin:email": "ana@example.com",
            "plugin:private_email": {"masked": "a•••@e•••.com", "revealable": false},
            "plugin:home": {"line1": "Rua das Flores 12", "postcode": "1200-195",
                            "locality": "Lisboa", "country": "PT"},
            "owner": {"id": "u-1", "name": "Rui"}, "is_deleted": false, "version": 3,
        })
    }

    struct Setup {
        adds: ContactAdds,
        screen: Arc<Screen>,
        workspace: Arc<Workspace>,
    }

    fn setup(answer: Result<Added, String>, allowed: Option<bool>, record: Option<Value>) -> Setup {
        let screen = Arc::new(Screen {
            answer,
            shown: Mutex::new(Vec::new()),
        });
        let workspace = Arc::new(Workspace {
            allowed,
            record,
            exported: Mutex::new(Vec::new()),
        });
        Setup {
            adds: ContactAdds::new(
                Some(screen.clone() as Arc<dyn ContactAdder>),
                workspace.clone(),
            ),
            screen,
            workspace,
        }
    }

    fn on(answer: Result<Added, String>) -> Setup {
        setup(answer, Some(true), Some(ana()))
    }

    fn post(body: Value) -> Request<Vec<u8>> {
        Request::builder()
            .method(Method::POST)
            .uri(CONTACT_ADD_PATH)
            .body(serde_json::to_vec(&body).expect("body"))
            .expect("request")
    }

    fn asked() -> Value {
        json!({
            "object": "plugin:person", "record": "rec-1",
            "givenName": "Ana", "familyName": "Silva",
            "phones": ["+351912345678"], "emails": ["ana@example.com"],
            "address": {"line1": "Rua das Flores 12", "postcode": "1200-195",
                        "locality": "Lisboa", "country": "PT"}
        })
    }

    async fn answer(adds: &ContactAdds, request: Request<Vec<u8>>) -> (StatusCode, Value) {
        let response = adds.respond(&request).await;
        let body = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
        (response.status(), body)
    }

    fn get() -> Request<Vec<u8>> {
        Request::builder()
            .method(Method::GET)
            .uri(CONTACT_ADD_PATH)
            .body(Vec::new())
            .expect("request")
    }

    #[tokio::test]
    async fn refused_while_the_workspace_setting_is_off() {
        for allowed in [Some(false), None] {
            let setup = setup(Ok(Added::Saved), allowed, Some(ana()));
            assert_eq!(
                answer(&setup.adds, get()).await,
                (StatusCode::OK, json!({"available": true, "on": false}))
            );
            let (status, body) = answer(&setup.adds, post(asked())).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{allowed:?}");
            assert_eq!(body["code"], json!("contacts_add.off"));
            assert!(setup.screen.shown.lock().expect("shown").is_empty());
            assert!(setup
                .workspace
                .exported
                .lock()
                .expect("exported")
                .is_empty());
        }
        let setup = on(Ok(Added::Saved));
        assert_eq!(
            answer(&setup.adds, get()).await,
            (StatusCode::OK, json!({"available": true, "on": true}))
        );
    }

    #[tokio::test]
    async fn refused_without_the_new_contact_screen() {
        let adds = ContactAdds::new(
            None,
            Arc::new(Workspace {
                allowed: Some(true),
                record: Some(ana()),
                exported: Mutex::new(Vec::new()),
            }),
        );
        assert_eq!(
            answer(&adds, get()).await,
            (StatusCode::OK, json!({"available": false, "on": false}))
        );
        let (status, body) = answer(&adds, post(asked())).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["code"], json!("contacts_add.unavailable"));
        let (status, _) = answer(&ContactAdds::none(), post(asked())).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        let put = Request::builder()
            .method(Method::PUT)
            .uri(CONTACT_ADD_PATH)
            .body(Vec::new())
            .expect("request");
        assert_eq!(answer(&adds, put).await.0, StatusCode::METHOD_NOT_ALLOWED);
    }

    #[tokio::test]
    async fn the_screen_shows_the_readable_values_and_no_organisation() {
        let setup = on(Ok(Added::Saved));
        let (status, body) = answer(&setup.adds, post(asked())).await;
        assert_eq!((status, body), (StatusCode::OK, json!({"result": "saved"})));
        let shown = setup.screen.shown.lock().expect("shown").clone();
        assert_eq!(
            shown,
            [NewContact {
                given_name: "Ana".into(),
                family_name: "Silva".into(),
                phone_numbers: vec!["+351912345678".into()],
                email_addresses: vec!["ana@example.com".into()],
                postal_address: Some(NewAddress {
                    street: "Rua das Flores 12".into(),
                    postal_code: "1200-195".into(),
                    city: "Lisboa".into(),
                    state: String::new(),
                    iso_country_code: "PT".into(),
                }),
            }]
        );
        // The full name alone, as a record without first and last names
        // has it, is a value of the record too.
        let mut full = asked();
        full["givenName"] = json!("Ana Silva");
        full["familyName"] = json!("");
        assert_eq!(answer(&setup.adds, post(full)).await.0, StatusCode::OK);
    }

    #[tokio::test]
    async fn only_readable_unmasked_values_of_the_record_are_sent() {
        let refused = [
            // A masked value, as the member receives it.
            ("emails", json!(["a•••@e•••.com"])),
            // The clear value of a masked field, from elsewhere.
            ("emails", json!(["ana.private@example.com"])),
            // A phone that is not the record's.
            ("phones", json!(["+351900000000"])),
            ("givenName", json!("Someone else")),
            (
                "address",
                json!({"line1": "Rua Augusta 1", "locality": "Lisboa"}),
            ),
        ];
        for (key, value) in refused {
            let setup = on(Ok(Added::Saved));
            let mut body = asked();
            body[key] = value.clone();
            let (status, problem) = answer(&setup.adds, post(body)).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{key}: {value}");
            assert_eq!(problem["code"], json!("contacts_add.value_not_on_record"));
            assert!(setup.screen.shown.lock().expect("shown").is_empty());
        }
        // A masked name is no name.
        let mut masked_name = ana();
        masked_name["name"] = json!("••••");
        masked_name["plugin:first_name"] = json!("••••");
        let masked = setup(Ok(Added::Saved), Some(true), Some(masked_name));
        let mut body = asked();
        body["givenName"] = json!("••••");
        body["familyName"] = json!("");
        assert_eq!(
            answer(&masked.adds, post(body)).await.0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
        // A record the member cannot read, or one deleted since.
        let unreadable = setup(Ok(Added::Saved), Some(true), None);
        let (status, problem) = answer(&unreadable.adds, post(asked())).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(problem["code"], json!("contacts_add.record_unavailable"));
        let mut deleted = ana();
        deleted["is_deleted"] = json!(true);
        let gone = setup(Ok(Added::Saved), Some(true), Some(deleted));
        assert_eq!(
            answer(&gone.adds, post(asked())).await.0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }

    #[tokio::test]
    async fn the_input_is_checked_and_limited() {
        let long = "x".repeat(NAME_MAX + 1);
        let bad = [
            json!({"object": "plugin:person"}),
            json!("not an object"),
            json!({"object": "../me", "record": "rec-1", "givenName": "Ana", "phones": ["1"]}),
            json!({"object": "plugin:person", "record": "rec/1", "givenName": "Ana", "phones": ["1"]}),
            json!({"object": "plugin:person", "record": "rec-1", "phones": ["+351912345678"]}),
            json!({"object": "plugin:person", "record": "rec-1", "givenName": "Ana"}),
            json!({"object": "plugin:person", "record": "rec-1", "givenName": long, "phones": ["1"]}),
            json!({"object": "plugin:person", "record": "rec-1", "givenName": "A\u{0}na", "phones": ["1"]}),
            json!({"object": "plugin:person", "record": "rec-1", "givenName": "Ana",
                   "phones": ["1", "2", "3", "4", "5", "6"]}),
            json!({"object": "plugin:person", "record": "rec-1", "givenName": "Ana",
                   "phones": ["9".repeat(PHONE_MAX + 1)]}),
            json!({"object": "plugin:person", "record": "rec-1", "givenName": "Ana",
                   "emails": ["not an email"]}),
            json!({"object": "plugin:person", "record": "rec-1", "givenName": "Ana",
                   "phones": ["1"], "address": {"country": "XX"}}),
            json!({"object": "plugin:person", "record": "rec-1", "givenName": "Ana",
                   "phones": ["1"], "address": {"line1": "x".repeat(LINE_MAX + 1)}}),
            json!({"object": "plugin:person", "record": "rec-1", "givenName": "Ana",
                   "phones": ["1"], "organisation": "Workspace Lda"}),
            json!({"object": "plugin:person", "record": "rec-1", "givenName": "Ana",
                   "phones": ["1"], "address": {"latitude": 38.7}}),
        ];
        for body in bad {
            let setup = on(Ok(Added::Saved));
            let (status, problem) = answer(&setup.adds, post(body.clone())).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert_eq!(problem["code"], json!("contacts_add.invalid"));
            assert!(setup.screen.shown.lock().expect("shown").is_empty());
        }
    }

    #[tokio::test]
    async fn done_is_audited_with_no_values() {
        let setup = on(Ok(Added::Saved));
        answer(&setup.adds, post(asked())).await;
        let exported = setup.workspace.exported.lock().expect("exported").clone();
        // Only the record: the trait has no way to carry a value.
        assert_eq!(exported, [("plugin:person".to_owned(), "rec-1".to_owned())]);
    }

    #[tokio::test]
    async fn cancel_records_nothing() {
        let setup = on(Ok(Added::Cancelled));
        let (status, body) = answer(&setup.adds, post(asked())).await;
        assert_eq!(
            (status, body),
            (StatusCode::OK, json!({"result": "cancelled"}))
        );
        assert_eq!(setup.screen.shown.lock().expect("shown").len(), 1);
        assert!(setup
            .workspace
            .exported
            .lock()
            .expect("exported")
            .is_empty());
    }

    #[tokio::test]
    async fn a_failure_says_so_and_records_nothing() {
        let setup = on(Err("no view".into()));
        let (status, body) = answer(&setup.adds, post(asked())).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert_eq!(body["code"], json!("contacts_add.failed"));
        assert!(setup
            .workspace
            .exported
            .lock()
            .expect("exported")
            .is_empty());
        // The screen is free again.
        assert!(!setup.adds.open.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn one_screen_at_a_time() {
        let setup = on(Ok(Added::Saved));
        setup.adds.open.store(true, Ordering::SeqCst);
        let (status, body) = answer(&setup.adds, post(asked())).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["code"], json!("contacts_add.busy"));
        assert!(setup.screen.shown.lock().expect("shown").is_empty());
    }
}
