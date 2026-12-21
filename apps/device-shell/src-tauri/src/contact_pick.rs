//! Pick from Contacts for guided create: the member picks one contact
//! from the phone's own Contacts, and the step fills in from it (through
//! `device-contacts` on iOS).
//!
//! - `GET /api/device/contact-pick` answers whether picking can be used
//!   here: `{"available": bool}`.
//! - `POST /api/device/contact-pick` shows the picker (a POST: it shows
//!   the member something) and answers `{"contact": null}` when they
//!   cancel, or the contact's checked parts.
//!
//! The shell guards the pick, whatever the web asks:
//!
//! - **One pick at a time**: a second while the picker is open is refused.
//! - **The contact is untrusted**: every text is trimmed, stripped of
//!   control characters and cut to the platform's limits; emails are
//!   checked loosely; at most a few phones, emails and addresses are kept;
//!   the country is checked against ISO 3166-1. Phones are kept as typed:
//!   the server normalises them when the record is saved.
//! - **Nothing is kept or logged**: picking saves nothing (the member
//!   edits and saves the step as usual), and only a failure's message is
//!   logged, never contact data.

use http::{Method, Request, Response, StatusCode};
use platform_objects::address::{is_country, LINE_MAX, LOCALITY_MAX, POSTCODE_MAX};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// The shell route for picking a contact.
pub const CONTACT_PICK_PATH: &str = "/api/device/contact-pick";

/// The most characters of a person's first or last name, as Contacts'
/// people keep them.
pub const PERSON_NAME_MAX: usize = 120;
/// The most characters of an organisation's name: a record name.
pub const ORGANISATION_NAME_MAX: usize = platform_objects::values::NAME_MAX;
/// The most characters of an email address (RFC 5321's path limit).
pub const EMAIL_MAX: usize = 254;
/// The most characters of a phone number as typed.
pub const PHONE_MAX: usize = 40;
/// The most characters of a phone's, email's or address's label.
pub const LABEL_MAX: usize = 40;
/// The most phones, emails or addresses answered for one contact.
pub const MOST_EACH: usize = 10;

/// One contact as the platform gave it, before it is checked.
pub use device_contacts::Contact;

/// Where contacts come from: the phone's picker. A pick blocks until the
/// member picks one or cancels.
pub trait ContactPicker: Send + Sync {
    fn pick(&self) -> Result<Option<Contact>, String>;
}

/// The shell's Pick from Contacts: the picker, when the device has one,
/// and whether it is open.
pub struct ContactPicks {
    picker: Option<Arc<dyn ContactPicker>>,
    open: Arc<AtomicBool>,
}

/// Lets the next pick start once this one is answered, however it ends.
struct Open(Arc<AtomicBool>);

impl Drop for Open {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl ContactPicks {
    /// Picks through `picker`, when the device has one.
    pub fn new(picker: Option<Arc<dyn ContactPicker>>) -> Self {
        Self {
            picker,
            open: Arc::new(AtomicBool::new(false)),
        }
    }

    /// A device with no picker: Pick from Contacts is never offered.
    pub fn none() -> Self {
        Self::new(None)
    }

    /// Answers one request to the route.
    pub async fn respond(&self, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
        match *request.method() {
            Method::GET => {
                return crate::json_response(
                    StatusCode::OK,
                    &json!({"available": self.picker.is_some()}),
                )
            }
            Method::POST => {}
            _ => return crate::plain(StatusCode::METHOD_NOT_ALLOWED),
        }
        let Some(picker) = self.picker.clone() else {
            return crate::problem(
                StatusCode::SERVICE_UNAVAILABLE,
                "contact_pick.unavailable",
                "this device cannot pick from its contacts; type the details",
            );
        };
        if self.open.swap(true, Ordering::SeqCst) {
            return crate::problem(
                StatusCode::CONFLICT,
                "contact_pick.busy",
                "the contacts are already open; pick a contact there, or close them",
            );
        }
        let open = Open(self.open.clone());
        let picked = tokio::task::spawn_blocking(move || picker.pick()).await;
        drop(open);
        match picked {
            Ok(Ok(contact)) => crate::json_response(
                StatusCode::OK,
                &json!({"contact": contact.and_then(checked)}),
            ),
            // The platform's message names no contact: only it is logged.
            Ok(Err(error)) => {
                eprintln!("contact pick failed: {error}");
                failed()
            }
            Err(error) => {
                eprintln!("contact pick failed: {error}");
                failed()
            }
        }
    }
}

fn failed() -> Response<Vec<u8>> {
    crate::problem(
        StatusCode::BAD_GATEWAY,
        "contact_pick.failed",
        "the contacts could not be opened; type the details, or try again",
    )
}

/// `value` trimmed, without control characters, cut to `most` characters;
/// `None` when nothing is left.
fn part(value: Option<&str>, most: usize) -> Option<String> {
    let cleaned: String = value?
        .chars()
        .filter(|character| !character.is_control())
        .collect();
    let cut: String = cleaned.trim().chars().take(most).collect();
    let cut = cut.trim_end().to_owned();
    (!cut.is_empty()).then_some(cut)
}

/// The street as given: not composed or reordered, only each of its
/// lines cleaned, blank lines dropped, and the lines joined with commas
/// into one address line, within its limit.
fn street(value: Option<&str>) -> Option<String> {
    let lines: Vec<String> = value?
        .lines()
        .filter_map(|line| part(Some(line), LINE_MAX))
        .collect();
    part(Some(&lines.join(", ")), LINE_MAX)
}

/// An email that looks like one: one `@`, something either side, a dot in
/// the domain and no spaces. The server checks it again on save.
fn email(value: Option<&str>) -> Option<String> {
    let text = part(value, usize::MAX)?;
    let (local, domain) = text.split_once('@')?;
    let looks = text.chars().count() <= EMAIL_MAX
        && !local.is_empty()
        && !domain.contains('@')
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !text.chars().any(char::is_whitespace);
    looks.then_some(text)
}

fn labelled(
    entries: &[device_contacts::Labelled],
    check: impl Fn(Option<&str>) -> Option<String>,
) -> Vec<Value> {
    entries
        .iter()
        .filter_map(|entry| {
            let value = check(entry.value.as_deref())?;
            let label = part(entry.label.as_deref(), LABEL_MAX).unwrap_or_default();
            Some(json!({"label": label, "value": value}))
        })
        .take(MOST_EACH)
        .collect()
}

/// A contact's parts checked as untrusted data, in the shape the step
/// fills in; `None` when nothing usable is left.
fn checked(contact: Contact) -> Option<Value> {
    let given = part(contact.given_name.as_deref(), PERSON_NAME_MAX);
    let family = part(contact.family_name.as_deref(), PERSON_NAME_MAX);
    let organisation = part(contact.organization_name.as_deref(), ORGANISATION_NAME_MAX);
    let phones = labelled(&contact.phone_numbers, |value| part(value, PHONE_MAX));
    let emails = labelled(&contact.email_addresses, email);
    let addresses: Vec<Value> = contact
        .postal_addresses
        .iter()
        .filter_map(|address| {
            let line1 = street(address.street.as_deref());
            let postcode = part(address.postal_code.as_deref(), POSTCODE_MAX);
            let locality = part(address.city.as_deref(), LOCALITY_MAX);
            let region = part(address.state.as_deref(), LOCALITY_MAX);
            let country = address
                .iso_country_code
                .as_deref()
                .map(|code| code.trim().to_ascii_uppercase())
                .filter(|code| is_country(code));
            if line1.is_none() && postcode.is_none() && locality.is_none() {
                return None;
            }
            let label = part(address.label.as_deref(), LABEL_MAX).unwrap_or_default();
            Some(json!({
                "label": label,
                "line1": line1,
                "postcode": postcode,
                "locality": locality,
                "region": region,
                "country": country,
            }))
        })
        .take(MOST_EACH)
        .collect();
    if given.is_none()
        && family.is_none()
        && organisation.is_none()
        && phones.is_empty()
        && emails.is_empty()
        && addresses.is_empty()
    {
        return None;
    }
    Some(json!({
        "givenName": given,
        "familyName": family,
        "organisation": organisation,
        "phones": phones,
        "emails": emails,
        "addresses": addresses,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use device_contacts::{Labelled, PostalAddress};
    use std::sync::Mutex;
    use std::time::Duration;

    /// A picker that answers what it is given, once let go.
    struct Fake {
        answer: Result<Option<Contact>, String>,
        hold: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
    }

    impl ContactPicker for Fake {
        fn pick(&self) -> Result<Option<Contact>, String> {
            if let Some(hold) = self.hold.lock().expect("hold").take() {
                let _ = hold.recv_timeout(Duration::from_secs(5));
            }
            self.answer.clone()
        }
    }

    fn picks(answer: Result<Option<Contact>, String>) -> ContactPicks {
        ContactPicks::new(Some(Arc::new(Fake {
            answer,
            hold: Mutex::new(None),
        })))
    }

    fn request(method: Method) -> Request<Vec<u8>> {
        Request::builder()
            .method(method)
            .uri(CONTACT_PICK_PATH)
            .body(Vec::new())
            .expect("request")
    }

    async fn answer(picks: &ContactPicks, method: Method) -> (StatusCode, Value) {
        let response = picks.respond(&request(method)).await;
        let body = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
        (response.status(), body)
    }

    fn ana() -> Contact {
        Contact {
            given_name: Some(" Ana ".into()),
            family_name: Some("Silva".into()),
            organization_name: Some(String::new()),
            phone_numbers: vec![Labelled {
                label: Some("mobile".into()),
                value: Some("912 345 678".into()),
            }],
            email_addresses: vec![Labelled {
                label: Some("home".into()),
                value: Some("ana@example.com".into()),
            }],
            postal_addresses: vec![PostalAddress {
                label: Some("home".into()),
                street: Some("Rua das Flores 12".into()),
                postal_code: Some("1200-195".into()),
                city: Some("Lisboa".into()),
                state: None,
                iso_country_code: Some("pt".into()),
            }],
        }
    }

    #[tokio::test]
    async fn only_a_device_with_a_picker_offers_it() {
        let none = ContactPicks::none();
        assert_eq!(
            answer(&none, Method::GET).await,
            (StatusCode::OK, json!({"available": false}))
        );
        let (status, body) = answer(&none, Method::POST).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["code"], json!("contact_pick.unavailable"));
        let some = picks(Ok(None));
        assert_eq!(
            answer(&some, Method::GET).await,
            (StatusCode::OK, json!({"available": true}))
        );
        let (status, _) = answer(&some, Method::PUT).await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    }

    #[tokio::test]
    async fn a_picked_contact_is_answered_checked() {
        let (status, body) = answer(&picks(Ok(Some(ana()))), Method::POST).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            json!({"contact": {
                "givenName": "Ana", "familyName": "Silva", "organisation": null,
                "phones": [{"label": "mobile", "value": "912 345 678"}],
                "emails": [{"label": "home", "value": "ana@example.com"}],
                "addresses": [{
                    "label": "home", "line1": "Rua das Flores 12", "postcode": "1200-195",
                    "locality": "Lisboa", "region": null, "country": "PT"
                }]
            }})
        );
        // Cancelling picks nothing.
        let (status, body) = answer(&picks(Ok(None)), Method::POST).await;
        assert_eq!((status, body), (StatusCode::OK, json!({"contact": null})));
        // A contact with nothing usable is none.
        let (_, body) = answer(
            &picks(Ok(Some(Contact {
                given_name: Some(" \u{7} ".into()),
                ..Contact::default()
            }))),
            Method::POST,
        )
        .await;
        assert_eq!(body, json!({"contact": null}));
    }

    #[tokio::test]
    async fn a_failure_says_so() {
        let (status, body) = answer(&picks(Err("no view".into())), Method::POST).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert_eq!(body["code"], json!("contact_pick.failed"));
    }

    #[tokio::test]
    async fn one_pick_at_a_time() {
        let (release, hold) = std::sync::mpsc::channel();
        let picks = Arc::new(ContactPicks::new(Some(Arc::new(Fake {
            answer: Ok(Some(ana())),
            hold: Mutex::new(Some(hold)),
        }))));
        let first = {
            let picks = picks.clone();
            tokio::spawn(async move { picks.respond(&request(Method::POST)).await.status() })
        };
        while !picks.open.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        let (status, body) = answer(&picks, Method::POST).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["code"], json!("contact_pick.busy"));
        release.send(()).expect("release");
        assert_eq!(first.await.expect("first"), StatusCode::OK);
        // Once answered, the next pick may start.
        let (status, _) = answer(&picks, Method::POST).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[test]
    fn the_contact_is_untrusted() {
        let long = "x".repeat(500);
        let contact = Contact {
            given_name: Some(format!("A\u{0}na{long}")),
            family_name: None,
            organization_name: Some(format!(" Flores\u{1b} Lda {long}")),
            phone_numbers: (0..15)
                .map(|n| Labelled {
                    label: None,
                    value: Some(format!("+351 91{n} {long}")),
                })
                .collect(),
            email_addresses: vec![
                Labelled {
                    label: Some("work".into()),
                    value: Some("not an email".into()),
                },
                Labelled {
                    label: None,
                    value: Some(format!("{long}@example.com")),
                },
                Labelled {
                    label: None,
                    value: Some(" ana@exemplo.pt ".into()),
                },
            ],
            postal_addresses: vec![
                PostalAddress {
                    street: Some(format!("Rua Augusta 1\n\n3.º Esq\u{0}{long}")),
                    postal_code: Some("9".repeat(POSTCODE_MAX + 5)),
                    city: Some(long.clone()),
                    iso_country_code: Some("XX".into()),
                    ..PostalAddress::default()
                },
                PostalAddress {
                    label: Some("other".into()),
                    ..PostalAddress::default()
                },
            ],
        };
        let checked = checked(contact).expect("something usable");
        let given = checked["givenName"].as_str().expect("given");
        assert!(given.starts_with("Ana") && given.chars().count() == PERSON_NAME_MAX);
        let organisation = checked["organisation"].as_str().expect("organisation");
        assert!(!organisation.chars().any(char::is_control));
        assert_eq!(organisation.chars().count(), ORGANISATION_NAME_MAX);
        let phones = checked["phones"].as_array().expect("phones");
        assert_eq!(phones.len(), MOST_EACH);
        assert!(phones
            .iter()
            .all(|phone| phone["value"].as_str().map(str::len) == Some(PHONE_MAX)));
        // Only what looks like an email, at most 254 characters, trimmed.
        assert_eq!(
            checked["emails"],
            json!([{"label": "", "value": "ana@exemplo.pt"}])
        );
        // An address with nothing usable is dropped; lines are kept in
        // order, cleaned, within their limits.
        let addresses = checked["addresses"].as_array().expect("addresses");
        assert_eq!(addresses.len(), 1);
        let line = addresses[0]["line1"].as_str().expect("line");
        assert!(line.starts_with("Rua Augusta 1, 3.º Esq") && !line.contains('\u{0}'));
        assert_eq!(line.chars().count(), LINE_MAX);
        assert_eq!(
            addresses[0]["postcode"].as_str().map(str::len),
            Some(POSTCODE_MAX)
        );
        assert_eq!(
            addresses[0]["locality"]
                .as_str()
                .map(|text| text.chars().count()),
            Some(LOCALITY_MAX)
        );
        assert_eq!(addresses[0]["country"], Value::Null);
    }
}
