import Contacts
import ContactsUI
import Tauri
import UIKit

/// A postal address for the New Contact screen, already checked by the
/// shell.
class NewAddressArgs: Decodable {
    let street: String
    let postalCode: String
    let city: String
    let state: String
    let isoCountryCode: String
}

/// What the New Contact screen is filled with, already checked by the
/// shell: plain text only.
class NewContactArgs: Decodable {
    let givenName: String
    let familyName: String
    let phoneNumbers: [String]
    let emailAddresses: [String]
    let postalAddress: NewAddressArgs?
}

/// The phone's own Contacts for the shell, both ways, and never with a
/// Contacts permission or a usage string:
///
/// - `pick`: one contact the member picks, for guided create (ADR 0046).
///   The system's picker runs out of the app's process: the app sees only
///   the one contact the member chose.
/// - `add`: the system's New Contact screen (ADR 0052), filled with the
///   parts the shell gives. The system saves the contact when the member
///   taps Done; the app learns only whether they saved or cancelled, never
///   reads the address book, and never writes to it itself. The
///   organisation is left empty.
///
/// The native half is thin: it moves plain text, with no business logic
/// and no messages of its own. The shell (`src/contact_pick.rs`,
/// `src/contact_add.rs`) checks every part, both ways. Every API used is
/// older than the app's deployment target (iOS 14): the picker and
/// `CNContactViewController(forNewContact:)` need iOS 9.
class ContactsPlugin: Plugin, CNContactPickerDelegate, CNContactViewControllerDelegate {
    /// The pick waiting for the member: one at a time.
    private var picking: Invoke?
    /// The New Contact screen waiting for the member: one at a time.
    private var adding: Invoke?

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

    /// Shows the system's New Contact screen filled with the given parts,
    /// and answers `{"result": "saved"}` once the member taps Done, or
    /// `{"result": "cancelled"}`.
    @objc public func add(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(NewContactArgs.self)
        DispatchQueue.main.async {
            // A screen left waiting is answered first, as cancelled.
            self.adding?.resolve(["result": "cancelled"])
            self.adding = nil
            guard let presenter = ContactsPlugin.presenter() else {
                invoke.reject("no view to present the new contact screen from")
                return
            }
            let screen = CNContactViewController(forNewContact: ContactsPlugin.contact(from: args))
            screen.delegate = self
            screen.allowsActions = false
            let navigation = UINavigationController(rootViewController: screen)
            // Full screen: a swipe down cannot leave it unanswered.
            navigation.modalPresentationStyle = .fullScreen
            self.adding = invoke
            presenter.present(navigation, animated: true)
        }
    }

    func contactViewController(_ viewController: CNContactViewController, didCompleteWith contact: CNContact?) {
        // Done hands back the saved contact; Cancel hands back none. The
        // contact itself is not read.
        let result = contact == nil ? "cancelled" : "saved"
        viewController.navigationController?.dismiss(animated: true)
        guard let invoke = adding else { return }
        adding = nil
        invoke.resolve(["result": result])
    }

    /// The new contact, from the shell's checked parts. The organisation is
    /// never set.
    private static func contact(from args: NewContactArgs) -> CNMutableContact {
        let contact = CNMutableContact()
        contact.givenName = args.givenName
        contact.familyName = args.familyName
        contact.phoneNumbers = args.phoneNumbers.map {
            CNLabeledValue(label: nil, value: CNPhoneNumber(stringValue: $0))
        }
        contact.emailAddresses = args.emailAddresses.map {
            CNLabeledValue(label: nil, value: $0 as NSString)
        }
        if let parts = args.postalAddress {
            let address = CNMutablePostalAddress()
            address.street = parts.street
            address.postalCode = parts.postalCode
            address.city = parts.city
            address.state = parts.state
            address.isoCountryCode = parts.isoCountryCode.lowercased()
            if !parts.isoCountryCode.isEmpty,
               let country = Locale.current.localizedString(forRegionCode: parts.isoCountryCode) {
                address.country = country
            }
            contact.postalAddresses = [CNLabeledValue(label: nil, value: address)]
        }
        return contact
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
