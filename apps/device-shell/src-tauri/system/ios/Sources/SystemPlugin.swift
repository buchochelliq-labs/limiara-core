import Foundation
import LocalAuthentication
import MetricKit
import Network
import Tauri
import UIKit
import os

class ReasonArgs: Decodable {
    let reason: String
}

class PathArgs: Decodable {
    let path: String
}

class LinkArgs: Decodable {
    let link: String
}

class BackgroundArgs: Decodable {
    let id: Int
}

class DiagnosticsArgs: Decodable {
    let local_workspaces: Int
    let last_synced_at: String?
    let storage_bytes: Int64
}

/// Short names for file protection classes, for the codes `protect`
/// answers.
enum Protection {
    static func code(_ type: FileProtectionType?) -> String {
        guard let type = type else { return "unreported" }
        switch type {
        case .complete: return "complete"
        case .completeUnlessOpen: return "unless_open"
        case .completeUntilFirstUserAuthentication: return "after_first_unlock"
        case FileProtectionType.none: return "none"
        default: return "other"
        }
    }
}

/// The keys the Settings bundle (`Settings.bundle/Root.plist`) writes and
/// shows. Preferences only: no secret and no security switch.
private enum Key {
    static let serverAddress = "server_address"
    static let syncOnMobileData = "sync_on_mobile_data"
    static let startInLocalWorkspace = "start_in_local_workspace"
    static let syncOnlyWhileCharging = "sync_only_while_charging"
    static let remindNoBackup = "remind_no_backup"
    static let defaultOwnerName = "default_owner_name"
    static let storage = "diagnostics_storage"
    static let version = "about_version"
    static let build = "about_build"
    static let localWorkspaces = "diagnostics_local_workspaces"
    static let lastSynced = "diagnostics_last_synced"
}

/// The phone's side of local workspaces and the app's settings (ADR 0024,
/// "Standalone workspaces"): the owner check, complete file protection,
/// the network, the protected-data state, and the Settings bundle's values.
class SystemPlugin: Plugin {
    private let lock = NSLock()
    private var events: [JsonObject] = []
    private var waiting: Invoke?
    private let monitor = NWPathMonitor()
    private var metered: Bool?
    private var charging: Bool?
    private var observers: [NSObjectProtocol] = []
    /// MetricKit's daily reports, kept on the phone (ADR 0024,
    /// `docs/operations/battery.md`).
    private let energy = EnergyReports()
    private let sheets = FileSheets()
    private let folder = BackupFolder()
    /// The background time held for each time the app went to the
    /// background, by the id its event carried. Main thread only.
    private var backgroundTasks: [Int: UIBackgroundTaskIdentifier] = [:]
    private var backgroundCount = 0

    override init() {
        super.init()
        let defaults = UserDefaults.standard
        // What the Settings app shows before the member changes anything;
        // registered defaults are never written back.
        defaults.register(defaults: [
            Key.syncOnMobileData: true,
            Key.startInLocalWorkspace: false,
            Key.syncOnlyWhileCharging: false,
            Key.remindNoBackup: true,
        ])
        let info = Bundle.main.infoDictionary ?? [:]
        defaults.set(info["CFBundleShortVersionString"] as? String ?? "", forKey: Key.version)
        defaults.set(info["CFBundleVersion"] as? String ?? "", forKey: Key.build)

        monitor.pathUpdateHandler = { [weak self] path in
            self?.network(metered: path.isExpensive)
        }
        monitor.start(queue: DispatchQueue(label: "device.system.network"))

        let center = NotificationCenter.default
        // Battery monitoring is the app's to turn on; the state it reports
        // is all the app reads.
        DispatchQueue.main.async { [weak self] in
            UIDevice.current.isBatteryMonitoringEnabled = true
            self?.power(UIDevice.current.batteryState)
        }
        observers.append(
            center.addObserver(
                forName: UIDevice.batteryStateDidChangeNotification, object: nil, queue: .main
            ) { [weak self] _ in
                self?.power(UIDevice.current.batteryState)
            })
        observers.append(
            center.addObserver(
                forName: UIApplication.protectedDataWillBecomeUnavailableNotification,
                object: nil, queue: nil
            ) { [weak self] _ in
                self?.emit(["kind": "protected_data", "available": false])
            })
        observers.append(
            center.addObserver(
                forName: UIApplication.protectedDataDidBecomeAvailableNotification,
                object: nil, queue: nil
            ) { [weak self] _ in
                self?.emit(["kind": "protected_data", "available": true])
            })
        // Going to the background: a little time is held so the app can
        // back up a changed local workspace, until it says it is done or
        // iOS takes the time back.
        observers.append(
            center.addObserver(
                forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: .main
            ) { [weak self] _ in
                self?.wentToBackground()
            })
        observers.append(
            center.addObserver(
                forName: UserDefaults.didChangeNotification, object: nil, queue: nil
            ) { [weak self] _ in
                guard let self = self else { return }
                var event = self.currentPreferences()
                event["kind"] = "preferences"
                self.emit(event)
            })
    }

    deinit {
        monitor.cancel()
        observers.forEach { NotificationCenter.default.removeObserver($0) }
    }

    private func network(metered: Bool) {
        lock.lock()
        let changed = self.metered != metered
        self.metered = metered
        lock.unlock()
        if changed {
            emit(["kind": "network", "metered": metered])
        }
    }

    /// Unknown counts as charging, as on devices that never say.
    private func power(_ state: UIDevice.BatteryState) {
        let charging = state != .unplugged
        lock.lock()
        let changed = self.charging != charging
        self.charging = charging
        lock.unlock()
        if changed {
            emit(["kind": "power", "charging": charging])
        }
    }

    /// Main thread only.
    private func wentToBackground() {
        backgroundCount += 1
        let id = backgroundCount
        let task = UIApplication.shared.beginBackgroundTask(withName: "Back up a local workspace") {
            [weak self] in
            self?.endBackground(id)
        }
        if task != .invalid {
            backgroundTasks[id] = task
        }
        emit(["kind": "background", "id": id])
    }

    /// Main thread only.
    private func endBackground(_ id: Int) {
        if let task = backgroundTasks.removeValue(forKey: id) {
            UIApplication.shared.endBackgroundTask(task)
        }
    }

    private func emit(_ event: JsonObject) {
        lock.lock()
        if let invoke = waiting {
            waiting = nil
            lock.unlock()
            invoke.resolve(event)
        } else {
            events.append(event)
            lock.unlock()
        }
    }

    private func currentPreferences() -> JsonObject {
        let defaults = UserDefaults.standard
        var preferences: JsonObject = [
            "sync_on_mobile_data": defaults.bool(forKey: Key.syncOnMobileData),
            "start_in_local_workspace": defaults.bool(forKey: Key.startInLocalWorkspace),
            "sync_only_while_charging": defaults.bool(forKey: Key.syncOnlyWhileCharging),
            "remind_no_backup": defaults.bool(forKey: Key.remindNoBackup),
        ]
        if let address = defaults.string(forKey: Key.serverAddress) {
            preferences["server_address"] = address
        }
        if let name = defaults.string(forKey: Key.defaultOwnerName) {
            preferences["default_owner_name"] = name
        }
        return preferences
    }

    /// Answers with the next event, now or when one arrives.
    @objc public func next(_ invoke: Invoke) {
        lock.lock()
        if events.isEmpty {
            waiting?.reject("another reader took over")
            waiting = invoke
            lock.unlock()
        } else {
            let event = events.removeFirst()
            lock.unlock()
            invoke.resolve(event)
        }
    }

    @objc public func preferences(_ invoke: Invoke) {
        invoke.resolve(currentPreferences())
    }

    /// The country chosen as Region in the phone's settings. It is read from
    /// the locale's region only: never its language, the time zone, the
    /// position, the network or the SIM.
    @objc public func region(_ invoke: Invoke) {
        let code: String?
        if #available(iOS 16, *) {
            code = Locale.current.region?.identifier
        } else {
            code = Locale.current.regionCode
        }
        var answer: JsonObject = [:]
        if let code = code { answer["region"] = code }
        invoke.resolve(answer)
    }

    /// Whether the phone has an owner check to ask for: Face ID, Touch ID
    /// or, failing those, the passcode.
    @objc public func ownerCheckAvailable(_ invoke: Invoke) {
        var error: NSError?
        let available = LAContext().canEvaluatePolicy(
            .deviceOwnerAuthentication, error: &error)
        invoke.resolve(["available": available])
    }

    /// Asks for the owner check through the system's prompt. Only a pass
    /// resolves as `passed`; the app never sees the passcode or the face.
    @objc public func verifyOwner(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(ReasonArgs.self)
        let context = LAContext()
        var error: NSError?
        guard context.canEvaluatePolicy(.deviceOwnerAuthentication, error: &error) else {
            invoke.resolve([
                "outcome": "unavailable",
                "message": error?.localizedDescription ?? "this phone has no passcode",
            ])
            return
        }
        context.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: args.reason) {
            passed, error in
            if passed {
                invoke.resolve(["outcome": "passed"])
                return
            }
            switch (error as? LAError)?.code {
            case .some(.passcodeNotSet), .some(.biometryNotAvailable),
                .some(.biometryNotEnrolled), .some(.biometryLockout):
                invoke.resolve([
                    "outcome": "unavailable",
                    "message": error?.localizedDescription ?? "the owner check is unavailable",
                ])
            default:
                invoke.resolve(["outcome": "declined"])
            }
        }
    }

    /// Creates `path` if needed and gives it, and everything in it, the
    /// complete protection class: unreadable while the phone is locked.
    /// Files created in it later take the directory's class.
    ///
    /// What is in a workspace's folder of sealed files (`<id>.files`) is
    /// passed over from the directory above, since there can be thousands:
    /// such a folder is given here itself before its first file is written.
    @objc public func protect(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(PathArgs.self)
        let manager = FileManager.default
        let attributes: [FileAttributeKey: Any] = [.protectionKey: FileProtectionType.complete]
        // Each failure answers a stable code (`Protection.code`), never the
        // system's text, which can carry the container's path.
        do {
            try manager.createDirectory(
                atPath: args.path, withIntermediateDirectories: true, attributes: attributes)
        } catch {
            Self.log("create_failed", error)
            invoke.reject("create_failed")
            return
        }
        // Items that already have the class are left alone: while the
        // phone is locked they cannot be changed, and need not be.
        func protect(_ item: String) throws {
            let current = try manager.attributesOfItem(atPath: item)[.protectionKey]
                as? FileProtectionType
            if current != .complete {
                try manager.setAttributes(attributes, ofItemAtPath: item)
            }
        }
        do {
            try protect(args.path)
            if let contents = manager.enumerator(atPath: args.path) {
                for case let name as String in contents {
                    do {
                        try protect((args.path as NSString).appendingPathComponent(name))
                    } catch CocoaError.fileReadNoSuchFile, CocoaError.fileNoSuchFile {
                        // Deleted since it was listed, as a sweep or SQLite
                        // may: nothing is left to protect. Any other failure
                        // still fails.
                        continue
                    }
                    if name.hasSuffix(".files") {
                        contents.skipDescendants()
                    }
                }
            }
        } catch {
            Self.log("set_failed", error)
            invoke.reject("set_failed")
            return
        }
        #if targetEnvironment(simulator)
            // The simulator does not enforce protection classes, so the
            // class is set but not checked there.
            invoke.resolve()
        #else
            // What must hold is that the files the workspaces create here
            // (the database, its journal) take complete protection: a new
            // file inherits the directory's class. A directory's own class
            // need not read back, so a new file is what is checked.
            let probe = (args.path as NSString).appendingPathComponent(".protection-check")
            try? manager.removeItem(atPath: probe)
            // Created as SQLite creates its files, with a plain `open`:
            // `createFile` writes through a temporary file and a rename.
            let descriptor = Darwin.open(probe, O_CREAT | O_EXCL | O_WRONLY, 0o600)
            guard descriptor >= 0 else {
                NSLog("device-system protect: check_failed errno %d", errno)
                invoke.reject("check_failed")
                return
            }
            Darwin.close(descriptor)
            let file = (try? manager.attributesOfItem(atPath: probe))?[.protectionKey] as? FileProtectionType
            try? manager.removeItem(atPath: probe)
            if file == .complete {
                invoke.resolve()
            } else {
                let folder = (try? manager.attributesOfItem(atPath: args.path))?[.protectionKey]
                    as? FileProtectionType
                invoke.reject("not_applied:folder=\(Protection.code(folder)),file=\(Protection.code(file))")
            }
        #endif
    }

    /// Creates `path` if needed and gives it the class whose files the app
    /// can create while the phone is locked, once it was unlocked since it
    /// started. A directory made inside a protected one would otherwise take
    /// complete protection, under which no file can be created then. Only
    /// for files that hold nothing: what is already inside keeps its class.
    @objc public func writableWhileLocked(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(PathArgs.self)
        let manager = FileManager.default
        do {
            if !manager.fileExists(atPath: args.path) {
                try manager.createDirectory(
                    atPath: args.path, withIntermediateDirectories: false)
            }
            try manager.setAttributes(
                [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication],
                ofItemAtPath: args.path)
        } catch {
            Self.log("writable_failed", error)
            invoke.reject("set_failed")
            return
        }
        invoke.resolve()
    }

    /// The system's error for a failed step, for the device's log: its
    /// domain and code, which carry no path.
    private static func log(_ step: String, _ error: Error) {
        let error = error as NSError
        NSLog("device-system protect: %@ %@ %ld", step, error.domain, error.code)
    }

    /// The MetricKit reports kept on the phone, newest first: summaries
    /// only, with measurements, the app's version and the phone's model
    /// and iOS version. `device` is this phone's model identifier and iOS
    /// version now, for reports kept before their summaries carried them.
    @objc public func energyReports(_ invoke: Invoke) {
        invoke.resolve([
            "reports": energy.summaries(),
            "device": ["model": EnergyReports.model, "os_version": EnergyReports.osVersion],
        ])
    }

    /// Writes the reports kept, with MetricKit's own payloads, to `path`
    /// for the export sheet, and answers how many it holds. A failure
    /// answers a stable code, never the system's text.
    @objc public func energyExport(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(PathArgs.self)
        guard let written = energy.export(to: URL(fileURLWithPath: args.path)) else {
            invoke.reject("write_failed")
            return
        }
        invoke.resolve(["written": written])
    }

    /// Offers a file the app wrote through the export sheet.
    @objc public func share(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(PathArgs.self)
        sheets.share(invoke, path: args.path)
    }

    /// Asks the member to pick a file, and answers the path of the copy
    /// the picker made.
    @objc public func pickFile(_ invoke: Invoke) {
        sheets.pick(invoke)
    }

    /// Asks the member to choose a folder for automatic backups, and
    /// answers a bookmark to it.
    @objc public func chooseFolder(_ invoke: Invoke) {
        folder.choose(invoke)
    }

    /// Copies a backup the app wrote into the chosen folder.
    @objc public func writeToFolder(_ invoke: Invoke) throws {
        folder.write(invoke, try invoke.parseArgs(FolderWriteArgs.self))
    }

    /// Deletes backups from the chosen folder.
    @objc public func deleteFromFolder(_ invoke: Invoke) throws {
        folder.delete(invoke, try invoke.parseArgs(FolderDeleteArgs.self))
    }

    /// Whether `link` is a message link of the one shape the shell builds:
    /// `sms:`, an optional `+` and 7 to 15 digits, `&body=`, and a text of
    /// unreserved characters and whole percent-escapes, of at most 4096
    /// bytes in all. The shell checked it; this checks it again.
    static func isMessageLink(_ link: String) -> Bool {
        let bytes = Array(link.utf8)
        let prefix = Array("sms:".utf8)
        let separator = Array("&body=".utf8)
        guard bytes.count <= 4096, bytes.starts(with: prefix) else { return false }
        var at = prefix.count
        if at < bytes.count, bytes[at] == UInt8(ascii: "+") { at += 1 }
        let digitsFrom = at
        while at < bytes.count, bytes[at] >= UInt8(ascii: "0"), bytes[at] <= UInt8(ascii: "9") { at += 1 }
        guard (7...15).contains(at - digitsFrom) else { return false }
        guard bytes[at...].starts(with: separator) else { return false }
        at += separator.count
        return isEncoded(bytes[at...])
    }

    /// Whether `bytes` are unreserved characters and whole percent-escapes,
    /// and at least one: nothing in them can add to a link.
    static func isEncoded(_ bytes: ArraySlice<UInt8>) -> Bool {
        guard !bytes.isEmpty else { return false }
        var at = bytes.startIndex
        func hex(_ byte: UInt8) -> Bool {
            return (byte >= UInt8(ascii: "0") && byte <= UInt8(ascii: "9"))
                || (byte >= UInt8(ascii: "a") && byte <= UInt8(ascii: "f"))
                || (byte >= UInt8(ascii: "A") && byte <= UInt8(ascii: "F"))
        }
        func unreserved(_ byte: UInt8) -> Bool {
            return hex(byte)
                || (byte >= UInt8(ascii: "g") && byte <= UInt8(ascii: "z"))
                || (byte >= UInt8(ascii: "G") && byte <= UInt8(ascii: "Z"))
                || byte == UInt8(ascii: "-") || byte == UInt8(ascii: ".")
                || byte == UInt8(ascii: "_") || byte == UInt8(ascii: "~")
        }
        while at < bytes.endIndex {
            if bytes[at] == UInt8(ascii: "%") {
                guard at + 2 < bytes.endIndex, hex(bytes[at + 1]), hex(bytes[at + 2]) else { return false }
                at += 3
            } else if unreserved(bytes[at]) {
                at += 1
            } else {
                return false
            }
        }
        return true
    }

    /// Opens the phone's Messages with the link the shell built: a
    /// message link of the one shape and nothing else. Answers whether
    /// the phone took it.
    @objc public func openMessage(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(LinkArgs.self)
        guard SystemPlugin.isMessageLink(args.link), let url = URL(string: args.link), url.scheme == "sms" else {
            invoke.reject("link_refused")
            return
        }
        DispatchQueue.main.async {
            UIApplication.shared.open(url, options: [:]) { opened in
                invoke.resolve(["opened": opened])
            }
        }
    }

    /// The links each directions app documents, as what stands before and
    /// after where to: the same as the shell's.
    private static let directionsLinks: [(before: String, after: String)] = [
        ("https://maps.apple.com/?daddr=", "&dirflg=d"),
        (
            "https://www.google.com/maps/dir/?api=1&destination=",
            "&travelmode=driving&dir_action=navigate"
        ),
        ("https://waze.com/ul?ll=", "&navigate=yes"),
        ("https://waze.com/ul?q=", "&navigate=yes"),
    ]

    /// Whether `link` is one of those links with a place in it and nothing
    /// else. The shell checked it; this checks it again.
    static func isDirectionsLink(_ link: String) -> Bool {
        let bytes = Array(link.utf8)
        guard bytes.count <= 2048 else { return false }
        return directionsLinks.contains { shape in
            let before = Array(shape.before.utf8)
            let after = Array(shape.after.utf8)
            guard bytes.count > before.count + after.count,
                bytes.starts(with: before),
                bytes.suffix(after.count).elementsEqual(after)
            else { return false }
            return isEncoded(bytes[before.count..<(bytes.count - after.count)])
        }
    }

    /// The directions apps on this phone. Apple Maps comes with iOS, which
    /// offers to put it back when it was deleted. The others are asked for
    /// by the schemes `LSApplicationQueriesSchemes` names, and nothing else.
    @objc public func directionsApps(_ invoke: Invoke) {
        DispatchQueue.main.async {
            var apps = ["apple"]
            for (app, scheme) in [("google", "comgooglemaps://"), ("waze", "waze://")] {
                if let url = URL(string: scheme), UIApplication.shared.canOpenURL(url) {
                    apps.append(app)
                }
            }
            let answer: JsonObject = ["apps": apps]
            invoke.resolve(answer)
        }
    }

    /// Opens directions with the link the shell built, in the app it
    /// belongs to. Answers whether the phone took it.
    @objc public func openDirections(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(LinkArgs.self)
        guard SystemPlugin.isDirectionsLink(args.link), let url = URL(string: args.link) else {
            invoke.reject("link_refused")
            return
        }
        DispatchQueue.main.async {
            UIApplication.shared.open(url, options: [:]) { opened in
                invoke.resolve(["opened": opened])
            }
        }
    }

    /// Gives back the background time held when the app went to the
    /// background with this id.
    @objc public func backgroundDone(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(BackgroundArgs.self)
        DispatchQueue.main.async { [weak self] in
            self?.endBackground(args.id)
            invoke.resolve()
        }
    }

    /// Applies the member's appearance to the app's windows.
    @objc public func appearance(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(AppearanceArgs.self)
        DispatchQueue.main.async {
            if let code = NativeChrome.apply(args) {
                invoke.reject(code)
            } else {
                invoke.resolve()
            }
        }
    }

    /// Writes the diagnostics the Settings app shows: a count, a time and
    /// a size.
    @objc public func report(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(DiagnosticsArgs.self)
        let defaults = UserDefaults.standard
        defaults.set(String(args.local_workspaces), forKey: Key.localWorkspaces)
        defaults.set(args.last_synced_at ?? "Never", forKey: Key.lastSynced)
        defaults.set(
            ByteCountFormatter.string(fromByteCount: args.storage_bytes, countStyle: .file),
            forKey: Key.storage)
        invoke.resolve()
    }
}

@_cdecl("init_plugin_device_system")
func initPlugin() -> Plugin {
    return SystemPlugin()
}
