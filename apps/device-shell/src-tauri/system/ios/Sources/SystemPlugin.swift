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

class MarkArgs: Decodable {
    let action: String
    let begin: Bool
    let id: UInt64
}

class DiagnosticsArgs: Decodable {
    let local_workspaces: Int
    let last_synced_at: String?
    let storage_bytes: Int64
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
    @objc public func protect(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(PathArgs.self)
        let manager = FileManager.default
        let attributes: [FileAttributeKey: Any] = [.protectionKey: FileProtectionType.complete]
        do {
            try manager.createDirectory(
                atPath: args.path, withIntermediateDirectories: true, attributes: attributes)
            // Items that already have the class are left alone: while the
            // phone is locked they cannot be changed, and need not be.
            func protect(_ item: String) throws {
                let current = try manager.attributesOfItem(atPath: item)[.protectionKey]
                    as? FileProtectionType
                if current != .complete {
                    try manager.setAttributes(attributes, ofItemAtPath: item)
                }
            }
            try protect(args.path)
            if let contents = manager.enumerator(atPath: args.path) {
                for case let name as String in contents {
                    try protect((args.path as NSString).appendingPathComponent(name))
                }
            }
            #if targetEnvironment(simulator)
                // The simulator does not enforce protection classes, so the
                // class is set but not checked there.
                invoke.resolve()
            #else
                let applied = try manager.attributesOfItem(atPath: args.path)[.protectionKey]
                    as? FileProtectionType
                if applied == .complete {
                    invoke.resolve()
                } else {
                    invoke.reject("the directory did not take complete protection")
                }
            #endif
        } catch {
            invoke.reject(error.localizedDescription)
        }
    }

    /// Begins or ends a signpost for one of the app's actions, so MetricKit
    /// reports what it cost. `id` tells overlapping actions apart. Unknown
    /// names are refused and not marked.
    @objc public func mark(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(MarkArgs.self)
        guard let name = signpostName(args.action) else {
            invoke.reject("unknown action")
            return
        }
        let id = OSSignpostID(args.id == 0 ? 1 : args.id)
        mxSignpost(args.begin ? .begin : .end, log: actionLog, name: name, signpostID: id)
        invoke.resolve()
    }

    /// The MetricKit reports kept on the phone, newest first: summaries
    /// only, with measurements and the app's version.
    @objc public func energyReports(_ invoke: Invoke) {
        invoke.resolve(["reports": energy.summaries()])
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
