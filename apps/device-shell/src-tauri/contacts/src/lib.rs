//! The platform's own contacts for the shell, through ContactsUI on iOS.
//! There is no native half elsewhere yet, so other platforms have no
//! handle.
//!
//! - **Pick** (ADR 0046): one contact the member picks, for guided create.
//!   The system's picker runs out of the app's process, so the app sees
//!   only the one contact the member chose, and hands back its parts as
//!   plain text.
//! - **Add** (ADR 0052): the system's New Contact screen, filled with the
//!   parts the shell gives it. The member saves it with **Done** or leaves
//!   with **Cancel**; the app learns only which, never reads the address
//!   book, and never writes to it itself.
//!
//! Neither needs a Contacts permission or a usage string. The native half
//! is thin and holds no business logic: the shell (`src/contact_pick.rs`,
//! `src/contact_add.rs`) allows one at a time and checks every part, both
//! ways. It is not a capability plugins can declare or be granted: only
//! the shell calls it.

use serde::{Deserialize, Serialize};
use tauri::plugin::{Builder, TauriPlugin};
use tauri::Runtime;

/// The plugin's name; Tauri derives the `links` key from it.
pub const NAME: &str = "device-contacts";

/// The platform's message when the native half could not be reached or
/// the picker could not be shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContactsError(pub String);

impl std::fmt::Display for ContactsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for ContactsError {}

/// A phone number or email address, with the label the phone shows
/// ("mobile", "work"), as the platform gives them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Labelled {
    pub label: Option<String>,
    pub value: Option<String>,
}

/// A postal address, part by part, as the platform gives it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PostalAddress {
    pub label: Option<String>,
    /// The street lines, possibly several, as the member typed them.
    pub street: Option<String>,
    pub postal_code: Option<String>,
    pub city: Option<String>,
    pub state: Option<String>,
    /// ISO 3166-1 alpha-2, as the platform gives it.
    pub iso_country_code: Option<String>,
}

/// The contact the member picked. Every part is untrusted and may be
/// missing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Contact {
    pub given_name: Option<String>,
    pub family_name: Option<String>,
    pub organization_name: Option<String>,
    pub phone_numbers: Vec<Labelled>,
    pub email_addresses: Vec<Labelled>,
    pub postal_addresses: Vec<PostalAddress>,
}

/// A postal address for the New Contact screen, part by part, already
/// checked by the shell.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewAddress {
    /// The street lines, joined with a line break.
    pub street: String,
    pub postal_code: String,
    pub city: String,
    pub state: String,
    /// ISO 3166-1 alpha-2, upper case, or empty.
    pub iso_country_code: String,
}

/// What the New Contact screen is filled with, already checked by the
/// shell: inert text only. The organisation is never filled in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewContact {
    pub given_name: String,
    pub family_name: String,
    pub phone_numbers: Vec<String>,
    pub email_addresses: Vec<String>,
    pub postal_address: Option<NewAddress>,
}

/// How the member left the New Contact screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Added {
    /// They tapped **Done**: the system saved the contact.
    Saved,
    /// They tapped **Cancel**: nothing was saved.
    Cancelled,
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
#[derive(Deserialize)]
struct AddAnswer {
    result: Added,
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
#[derive(Deserialize)]
struct Picked {
    #[serde(default)]
    contact: Option<Contact>,
}

#[cfg(target_os = "ios")]
mod mobile {
    use super::{AddAnswer, Added, Contact, ContactsError, NewContact, Picked};
    use tauri::Runtime;

    /// The plugin's handle. A pick blocks until the member chooses a
    /// contact or cancels.
    pub struct Contacts<R: Runtime>(pub(crate) tauri::plugin::PluginHandle<R>);

    impl<R: Runtime> std::fmt::Debug for Contacts<R> {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("Contacts")
        }
    }

    impl<R: Runtime> Clone for Contacts<R> {
        fn clone(&self) -> Self {
            Self(self.0.clone())
        }
    }

    impl<R: Runtime> Contacts<R> {
        /// Shows the system's picker for one contact: the contact the
        /// member picked, or `None` when they cancelled.
        pub fn pick(&self) -> Result<Option<Contact>, ContactsError> {
            self.0
                .run_mobile_plugin::<Picked>("pick", ())
                .map(|picked| picked.contact)
                .map_err(|error| ContactsError(error.to_string()))
        }

        /// Shows the system's New Contact screen filled with `contact`:
        /// whether the member saved it or cancelled.
        pub fn add(&self, contact: &NewContact) -> Result<Added, ContactsError> {
            self.0
                .run_mobile_plugin::<AddAnswer>("add", contact)
                .map(|answer| answer.result)
                .map_err(|error| ContactsError(error.to_string()))
        }
    }
}

#[cfg(target_os = "ios")]
pub use mobile::Contacts;

/// The Swift entry point the iOS half exports. Tauri's binding declares it
/// through FFI, the crate's only `unsafe`, as in `device-places`.
#[cfg(target_os = "ios")]
#[allow(unsafe_code)]
mod ios_binding {
    tauri::ios_plugin_binding!(init_plugin_device_contacts);

    /// The generated binding is private to this module; Tauri calls it.
    pub(super) fn entry_point() -> unsafe fn() -> *const std::ffi::c_void {
        init_plugin_device_contacts
    }
}

/// The plugin. On iOS it registers the native half and manages a
/// [`Contacts`]; elsewhere it manages nothing.
pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::<R>::new(NAME)
        .setup(|_app, _api| {
            #[cfg(target_os = "ios")]
            {
                use tauri::Manager;
                let handle = _api.register_ios_plugin(ios_binding::entry_point())?;
                _app.manage(mobile::Contacts(handle));
            }
            Ok(())
        })
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_contact_arrives_part_by_part() {
        let picked: Picked = serde_json::from_value(json!({"contact": {
            "givenName": "Ana", "familyName": "Silva", "organizationName": "",
            "phoneNumbers": [{"label": "mobile", "value": "912 345 678"}],
            "emailAddresses": [{"label": "home", "value": "ana@example.com"}],
            "postalAddresses": [{
                "label": "home", "street": "Rua das Flores 12", "postalCode": "1200-195",
                "city": "Lisboa", "state": "", "isoCountryCode": "pt"
            }]
        }}))
        .expect("contact");
        let contact = picked.contact.expect("a contact");
        assert_eq!(contact.given_name.as_deref(), Some("Ana"));
        assert_eq!(
            contact.phone_numbers[0].value.as_deref(),
            Some("912 345 678")
        );
        assert_eq!(
            contact.postal_addresses[0].iso_country_code.as_deref(),
            Some("pt")
        );
        // Cancelling is `null`, and parts may be missing.
        let none: Picked = serde_json::from_value(json!({"contact": null})).expect("none");
        assert!(none.contact.is_none());
        let bare: Contact = serde_json::from_value(json!({"familyName": "Costa"})).expect("bare");
        assert!(bare.phone_numbers.is_empty() && bare.given_name.is_none());
    }

    #[test]
    fn a_new_contact_goes_as_plain_parts_and_comes_back_as_saved_or_cancelled() {
        let contact = NewContact {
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
        };
        assert_eq!(
            serde_json::to_value(&contact).expect("json"),
            json!({
                "givenName": "Ana", "familyName": "Silva",
                "phoneNumbers": ["+351912345678"], "emailAddresses": ["ana@example.com"],
                "postalAddress": {
                    "street": "Rua das Flores 12", "postalCode": "1200-195", "city": "Lisboa",
                    "state": "", "isoCountryCode": "PT"
                }
            })
        );
        let saved: AddAnswer = serde_json::from_value(json!({"result": "saved"})).expect("saved");
        assert_eq!(saved.result, Added::Saved);
        let cancelled: AddAnswer =
            serde_json::from_value(json!({"result": "cancelled"})).expect("cancelled");
        assert_eq!(cancelled.result, Added::Cancelled);
        assert!(serde_json::from_value::<AddAnswer>(json!({"result": "maybe"})).is_err());
    }
}
