import Contacts
import ContactsUI
import Tauri
import UIKit

/// One contact the member picks from the phone's own Contacts, for the
/// shell's guided create. The system's picker runs out of the app's
/// process: the app sees only the one contact the member chose, and needs
/// no Contacts permission and no usage string for it. Nothing is read
/// from the contacts store and nothing is kept.
///
/// The native half is thin: it hands back the contact's parts as plain
/// text, with no business logic and no messages of its own. The shell
/// (`src/contact_pick.rs`) checks every part.
class ContactsPlugin: Plugin, CNContactPickerDelegate {
    /// The pick waiting for the member: one at a time.
    private var picking: Invoke?

    /// Shows the system's contact picker for one contact, and answers
    /// `{"contact": null}` when the member cancels.
    @objc public func pick(_ invoke: Invoke) {
        DispatchQueue.main.async {
            // A pick left waiting is answered first, as cancelled.
            self.picking?.resolve(["contact": NSNull()])
            self.picking = nil
            guard let presenter = ContactsPlugin.presenter() else {
                invoke.reject("no view to present the contact picker from")
                return
            }
            let picker = CNContactPickerViewController()
            picker.delegate = self
            self.picking = invoke
            presenter.present(picker, animated: true)
        }
    }

    func contactPicker(_ picker: CNContactPickerViewController, didSelect contact: CNContact) {
        guard let invoke = picking else { return }
        picking = nil
        let answer: JsonObject = ["contact": ContactsPlugin.parts(of: contact)]
        invoke.resolve(answer)
    }

    func contactPickerDidCancel(_ picker: CNContactPickerViewController) {
        picking?.resolve(["contact": NSNull()])
        picking = nil
    }

    /// The view controller on top, to present from. None while it is
    /// appearing or going away: UIKit would drop a presentation then, and
    /// the call would never be answered.
    private static func presenter() -> UIViewController? {
        let windows = UIApplication.shared.connectedScenes
            .compactMap { $0 as? UIWindowScene }
            .flatMap { $0.windows }
        var top = (windows.first { $0.isKeyWindow } ?? windows.first)?.rootViewController
        while let presented = top?.presentedViewController {
            top = presented
        }
        guard let ready = top, !ready.isBeingDismissed, !ready.isBeingPresented else {
            return nil
        }
        return ready
    }

    /// The label as the phone shows it ("mobile", "work"), or empty.
    private static func label(_ raw: String?) -> String {
        guard let raw = raw else { return "" }
        return CNLabeledValue<NSString>.localizedString(forLabel: raw)
    }

    /// The contact's parts, as plain text. A key the picker did not fetch
    /// is read as empty rather than raising.
    private static func parts(of contact: CNContact) -> JsonObject {
        var parts: JsonObject = [:]
        if contact.isKeyAvailable(CNContactGivenNameKey) {
            parts["givenName"] = contact.givenName
        }
        if contact.isKeyAvailable(CNContactFamilyNameKey) {
            parts["familyName"] = contact.familyName
        }
        if contact.isKeyAvailable(CNContactOrganizationNameKey) {
            parts["organizationName"] = contact.organizationName
        }
        if contact.isKeyAvailable(CNContactPhoneNumbersKey) {
            let phones: [JsonObject] = contact.phoneNumbers.map {
                ["label": label($0.label), "value": $0.value.stringValue]
            }
            parts["phoneNumbers"] = phones
        }
        if contact.isKeyAvailable(CNContactEmailAddressesKey) {
            let emails: [JsonObject] = contact.emailAddresses.map {
                ["label": label($0.label), "value": String($0.value)]
            }
            parts["emailAddresses"] = emails
        }
        if contact.isKeyAvailable(CNContactPostalAddressesKey) {
            let addresses: [JsonObject] = contact.postalAddresses.map {
                let address = $0.value
                return [
                    "label": label($0.label),
                    "street": address.street,
                    "postalCode": address.postalCode,
                    "city": address.city,
                    "state": address.state,
                    "isoCountryCode": address.isoCountryCode,
                ]
            }
            parts["postalAddresses"] = addresses
        }
        return parts
    }
}

@_cdecl("init_plugin_device_contacts")
func initPlugin() -> Plugin {
    return ContactsPlugin()
}
