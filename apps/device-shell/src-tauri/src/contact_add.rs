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
//! - **Only the record's own readable values, each in its own slot**: the
//!   record and its object's description are read again through the
//!   bridge as the member, and each value sent must be one the member can
//!   read from a field of its kind: a phone from a phone field, an email
//!   from an email field, the address from an address field, and the name
//!   from the record's name or a text field named as a name
//!   (`first_name`, `last_name`, `client_name` and the like). A value the
//!   member may not read, or a masked one, is never on it, and anything
//!   else is refused with `422 contacts_add.value_not_on_record`.
//! - **Inert, checked and limited**: plain text only, with no control,
//!   format (bidirectional overrides, zero-width), private-use or
//!   unassigned characters, as the platform's addresses refuse them; a
//!   given and a family name of at most 255 characters each, at most five
//!   phones and five emails within the platform's field limits, one
//!   address in the platform's shape; anything else is
//!   `400 contacts_add.invalid`. The organisation is never filled in.
//! - **One screen at a time**: a second while one is open is
//!   `409 contacts_add.busy`.
//! - **Audited on Done only**: a save is recorded through the bridge as the
//!   member (`records.record.exported_to_device_contacts`, ADR 0052 §4), naming the
//!   record and never a value, with an id of its own; a synced device keeps
//!   it for the next sync, and a local workspace records it at once. A
//!   failed attempt is tried again with the same id, so it is recorded
//!   once; if it still fails, the answer is
//!   `500 contacts_add.not_recorded`, never `saved`. A Cancel records
//!   nothing. Nothing is logged but a failure's message.

use crate::problem;
use http::{Method, Request, Response, StatusCode};
use platform_objects::address::{
    is_country, is_refused_char, LINE_MAX, LOCALITY_MAX, POSTCODE_MAX,
};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// The shell route for Add to Contacts.
pub const CONTACT_ADD_PATH: &str = "/api/device/contacts/add";

/// The most characters of a given name, and of a family name: a record
/// name's limit (ADR 0052 §3).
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
/// How many times a save is recorded before the shell gives up.
const RECORD_ATTEMPTS: u32 = 3;

pub use device_contacts::{Added, NewAddress, NewContact};

/// The phone's New Contact screen. Showing it blocks until the member
/// taps Done or Cancel.
///
/// The error is the platform's own message, as the native plugin gives it
/// (`device_contacts::Error`, shared with Pick from Contacts): it is only
/// logged, never shown or matched on, so it stays a message.
pub trait ContactAdder: Send + Sync {
    fn add(&self, contact: &NewContact) -> Result<Added, String>;
}

/// Why a save could not be recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportError {
    /// No workspace is open.
    NoWorkspace,
    /// The request to the bridge could not be made.
    Request,
    /// The workspace answered with this status.
    Refused(StatusCode),
}

impl std::fmt::Display for ExportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoWorkspace => f.write_str("no workspace is open"),
            Self::Request => f.write_str("the request could not be made"),
            Self::Refused(status) => write!(f, "the save was not recorded: {status}"),
        }
    }
}

impl std::error::Error for ExportError {}

/// What Add to Contacts needs of the open workspace, as its member.
#[async_trait::async_trait]
pub trait ExportWorkspace: Send + Sync {
    /// Whether the open workspace allows Add to Contacts; `None` when no
    /// workspace is open or its settings cannot be read.
    async fn allowed(&self) -> Option<bool>;
    /// The record as the member reads it (`GET .../records/{id}`), or
    /// `None` when they cannot read it.
    async fn record(&self, object: &str, record: &str) -> Option<Value>;
    /// The object's description as the member reads it
    /// (`GET .../objects/{object}`), for its fields' types.
    async fn object(&self, object: &str) -> Option<Value>;
    /// Records save `id`, with no values. The same `id` sent again is
    /// recorded once.
    async fn exported(&self, object: &str, record: &str, id: uuid::Uuid)
        -> Result<(), ExportError>;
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
        read(&bridge, record_path(bridge.workspace_id(), object, record)).await
    }

    async fn object(&self, object: &str) -> Option<Value> {
        let bridge = self.bridge()?;
        read(&bridge, object_path(bridge.workspace_id(), object)).await
    }

    async fn exported(
        &self,
        object: &str,
        record: &str,
        id: uuid::Uuid,
    ) -> Result<(), ExportError> {
        let bridge = self.bridge().ok_or(ExportError::NoWorkspace)?;
        let body = serde_json::to_vec(&json!({"id": id, "exported_at": chrono::Utc::now()}))
            .map_err(|_| ExportError::Request)?;
        let request = Request::builder()
            .method(Method::POST)
            .uri(format!(
                "{}/device-contacts-exports",
                record_path(bridge.workspace_id(), object, record)
            ))
            .header(http::header::CONTENT_TYPE, "application/json")
            .body(body)
            .map_err(|_| ExportError::Request)?;
        let response = bridge.handle(request).await;
        if response.status().is_success() {
            Ok(())
        } else {
            Err(ExportError::Refused(response.status()))
        }
    }
}

/// A read through the bridge as the member: the JSON body of a `200`.
async fn read(bridge: &platform_device::Bridge, path: String) -> Option<Value> {
    let request = Request::builder()
        .method(Method::GET)
        .uri(path)
        .header(http::header::ACCEPT, "application/json")
        .body(Vec::new())
        .ok()?;
    let response = bridge.handle(request).await;
    if response.status() != StatusCode::OK {
        return None;
    }
    serde_json::from_slice(response.body()).ok()
}

/// The bridge path of one record. `object` and `record` are checked
/// ([`identifier`]) before they get here, so they cannot name another
/// route.
fn record_path(workspace: uuid::Uuid, object: &str, record: &str) -> String {
    format!("{}/records/{record}", object_path(workspace, object))
}

/// The bridge path of one object, checked as [`record_path`]'s.
fn object_path(workspace: uuid::Uuid, object: &str) -> String {
    format!("/api/v1/workspaces/{workspace}/objects/{object}")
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
    async fn object(&self, _: &str) -> Option<Value> {
        None
    }
    async fn exported(&self, _: &str, _: &str, _: uuid::Uuid) -> Result<(), ExportError> {
        Err(ExportError::NoWorkspace)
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
        let (Some(record), Some(description)) = (
            self.workspace.record(&asked.object, &asked.record).await,
            self.workspace.object(&asked.object).await,
        ) else {
            return problem(
                StatusCode::NOT_FOUND,
                "contacts_add.record_unavailable",
                "this record cannot be read; reload it and try again",
            );
        };
        if record.get("is_deleted") == Some(&Value::Bool(true))
            || !on_record(&asked, &record, &description)
        {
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
                // Recorded on Done only, and `saved` only once recorded.
                if let Err(error) = self.record_save(&asked).await {
                    eprintln!("add to contacts: {error}");
                    return problem(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "contacts_add.not_recorded",
                        "the contact was saved, but the save could not be recorded",
                    );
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

impl ContactAdds {
    /// Records one save, trying again with the same id when an attempt
    /// fails, so it is recorded once.
    async fn record_save(&self, asked: &AddRequest) -> Result<(), ExportError> {
        let id = uuid::Uuid::now_v7();
        let mut attempt = 0;
        loop {
            match self
                .workspace
                .exported(&asked.object, &asked.record, id)
                .await
            {
                Ok(()) => return Ok(()),
                Err(error) => {
                    attempt += 1;
                    if attempt >= RECORD_ATTEMPTS {
                        return Err(error);
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(100 * u64::from(attempt)))
                        .await;
                }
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

/// Plain text within `most` characters, with none of the characters the
/// platform's addresses refuse: control, format (bidirectional overrides,
/// zero-width), private-use or unassigned ones, which would let a contact
/// show differently from what it holds.
fn text(value: &str, most: usize) -> bool {
    value.chars().count() <= most && !value.chars().any(is_refused_char)
}

/// The request, when it is in shape and within every limit.
fn parse(body: &[u8]) -> Option<AddRequest> {
    if body.len() > BODY_MAX {
        return None;
    }
    let asked: AddRequest = serde_json::from_slice(body).ok()?;
    let named = !asked.given_name.trim().is_empty() || !asked.family_name.trim().is_empty();
    let reachable = !asked.phones.is_empty() || !asked.emails.is_empty();
    let fine = identifier(&asked.object)
        && identifier(&asked.record)
        && named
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

/// A masked text, as a member who may not read a name receives it.
fn masked(value: &str) -> bool {
    !value.is_empty() && value.chars().all(|c| c == '•' || c.is_whitespace())
}

/// Whether a text field holds a name, by its local name, as the web reads
/// it (`contactKind`): `first_name`, `last_name`, `surname`, `client_name`
/// and the like; never an organisation's (`company`, `business_name`).
fn name_field(api_name: &str) -> bool {
    let local = api_name
        .rsplit_once(':')
        .map_or(api_name, |(_, local)| local)
        .to_ascii_lowercase();
    let stem = local
        .strip_suffix("name")
        .map(|stem| stem.strip_suffix('_').unwrap_or(stem));
    let organisation = |part: &str| {
        matches!(
            part,
            "organisation" | "organization" | "company" | "business"
        )
    };
    if organisation(&local) || stem.is_some_and(organisation) {
        return false;
    }
    local == "name"
        || local.ends_with("_name")
        || stem.is_some_and(|stem| {
            matches!(stem, "first" | "given" | "fore" | "last" | "family" | "sur")
        })
}

/// The record's readable values, by the slot they may fill.
#[derive(Default)]
struct Held<'a> {
    names: Vec<&'a str>,
    phones: Vec<&'a str>,
    emails: Vec<&'a str>,
    addresses: Vec<&'a Map<String, Value>>,
}

/// Whether every value asked for is one of the record's own values the
/// member can read, from a field of its kind: unreadable fields are not in
/// the record, and masked values are objects or masks, never the text
/// asked for.
fn on_record(asked: &AddRequest, record: &Value, description: &Value) -> bool {
    let Some(map) = record.as_object() else {
        return false;
    };
    let types: Map<String, Value> = description
        .get("fields")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|field| {
            Some((
                field.get("api_name")?.as_str()?.to_owned(),
                field.get("field_type")?.clone(),
            ))
        })
        .collect();
    let mut held = Held::default();
    if let Some(name) = map.get("name").and_then(Value::as_str) {
        if !masked(name) {
            held.names.push(name);
        }
    }
    for (key, value) in map {
        let Some(kind) = types.get(key).and_then(Value::as_str) else {
            continue;
        };
        if let Some(text) = value.as_str().filter(|text| !masked(text)) {
            match kind {
                "phone" => held.phones.push(text),
                "email" => held.emails.push(text),
                "text" if name_field(key) => held.names.push(text),
                _ => {}
            }
        } else if let Some(address) = value.as_object() {
            if kind == "address" && !address.contains_key("masked") {
                held.addresses.push(address);
            }
        }
    }
    let among = |wanted: &str, values: &[&str]| wanted.is_empty() || values.contains(&wanted);
    let address_on = |address: &AddressRequest| {
        held.addresses.iter().any(|kept| {
            address.parts().iter().all(|(part, wanted)| {
                kept.get(*part).and_then(Value::as_str).unwrap_or_default() == *wanted
            })
        })
    };
    among(&asked.given_name, &held.names)
        && among(&asked.family_name, &held.names)
        && asked.phones.iter().all(|phone| among(phone, &held.phones))
        && asked.emails.iter().all(|email| among(email, &held.emails))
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
        /// Every attempt to record a save, by its id.
        attempts: Mutex<Vec<uuid::Uuid>>,
        /// Attempts to record fail with this status.
        failing: Option<StatusCode>,
    }

    #[async_trait::async_trait]
    impl ExportWorkspace for Workspace {
        async fn allowed(&self) -> Option<bool> {
            self.allowed
        }
        async fn record(&self, _: &str, _: &str) -> Option<Value> {
            self.record.clone()
        }
        async fn object(&self, _: &str) -> Option<Value> {
            Some(person())
        }
        async fn exported(
            &self,
            object: &str,
            record: &str,
            id: uuid::Uuid,
        ) -> Result<(), ExportError> {
            self.attempts.lock().expect("attempts").push(id);
            if let Some(status) = self.failing {
                return Err(ExportError::Refused(status));
            }
            self.exported
                .lock()
                .expect("exported")
                .push((object.to_owned(), record.to_owned()));
            Ok(())
        }
    }

    /// The person object's description: its fields' types.
    fn person() -> Value {
        let field = |name: &str, kind: &str| json!({"api_name": name, "field_type": kind});
        json!({"api_name": "plugin:person", "fields": [
            field("plugin:first_name", "text"),
            field("plugin:last_name", "text"),
            field("plugin:company_name", "text"),
            field("plugin:tax_id", "text"),
            field("plugin:telephone", "phone"),
            field("plugin:mobile", "phone"),
            field("plugin:email", "email"),
            field("plugin:private_email", "email"),
            field("plugin:home", "address"),
        ]})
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
            "plugin:tax_id": "PT123456789",
            "plugin:company_name": "Silva Lda",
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
        setup_failing(answer, allowed, record, None)
    }

    fn setup_failing(
        answer: Result<Added, String>,
        allowed: Option<bool>,
        record: Option<Value>,
        failing: Option<StatusCode>,
    ) -> Setup {
        let screen = Arc::new(Screen {
            answer,
            shown: Mutex::new(Vec::new()),
        });
        let workspace = Arc::new(Workspace {
            allowed,
            record,
            exported: Mutex::new(Vec::new()),
            attempts: Mutex::new(Vec::new()),
            failing,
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
                attempts: Mutex::new(Vec::new()),
                failing: None,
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
            // Values of the record, in the wrong slot: a tax id as a phone,
            // a phone as a name, a company's name as a person's.
            ("phones", json!(["PT123456789"])),
            ("givenName", json!("+351912345678")),
            ("givenName", json!("Silva Lda")),
            ("phones", json!(["ana@example.com"])),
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
    async fn a_save_that_cannot_be_recorded_is_not_answered_saved() {
        let setup = setup_failing(
            Ok(Added::Saved),
            Some(true),
            Some(ana()),
            Some(StatusCode::INTERNAL_SERVER_ERROR),
        );
        let (status, body) = answer(&setup.adds, post(asked())).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
        assert_eq!(body["code"], json!("contacts_add.not_recorded"));
        // Tried again, always as the same save.
        let attempts = setup.workspace.attempts.lock().expect("attempts").clone();
        assert_eq!(attempts.len(), RECORD_ATTEMPTS as usize);
        assert!(attempts.iter().all(|id| *id == attempts[0]));
        assert!(!setup.adds.open.load(Ordering::SeqCst));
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

#[cfg(test)]
mod review_tests {
    use super::*;

    #[test]
    fn bidirectional_and_invisible_characters_are_refused() {
        for name in [
            "Ana\u{202E}avliS",
            "An\u{200B}a",
            "Ana\u{2066}",
            "Ana\u{E000}",
        ] {
            let body = json!({"object": "plugin:person", "record": "rec-1",
                              "givenName": name, "phones": ["1"]});
            assert!(
                parse(&serde_json::to_vec(&body).expect("body")).is_none(),
                "{name:?}"
            );
        }
        for phone in ["+351\u{202E}912", "+351\u{200B}912"] {
            let body = json!({"object": "plugin:person", "record": "rec-1",
                              "givenName": "Ana", "phones": [phone]});
            assert!(parse(&serde_json::to_vec(&body).expect("body")).is_none());
        }
    }

    #[test]
    fn each_name_part_may_be_as_long_as_a_record_name() {
        let full = |given: usize, family: usize| {
            json!({"object": "plugin:person", "record": "rec-1",
                   "givenName": "g".repeat(given), "familyName": "f".repeat(family),
                   "phones": ["1"]})
        };
        let fits = full(NAME_MAX, NAME_MAX);
        assert!(parse(&serde_json::to_vec(&fits).expect("body")).is_some());
        for (given, family) in [(NAME_MAX + 1, 1), (1, NAME_MAX + 1)] {
            let long = full(given, family);
            assert!(parse(&serde_json::to_vec(&long).expect("body")).is_none());
        }
    }

    #[test]
    fn name_fields_are_found_by_name() {
        for name in [
            "plugin:first_name",
            "custom:firstname",
            "custom:last_name",
            "custom:surname",
            "custom:forename",
            "custom:client_name",
            "name",
        ] {
            assert!(name_field(name), "{name}");
        }
        for name in [
            "custom:company",
            "custom:company_name",
            "custom:business_name",
            "custom:organisation",
            "custom:tax_id",
            "custom:nickname_note",
        ] {
            assert!(!name_field(name), "{name}");
        }
    }
}
