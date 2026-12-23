import Tauri
import UIKit
import WebKit

#if canImport(ActivityKit)
import ActivityKit
#endif

class ShownArgs: Decodable {
    let label: String
    let since: Int64
    let staleAt: Int64?
    let token: String
}

class ShowArgs: Decodable {
    let activity: ShownArgs?
}

/// Says which step ran, never a label, a time or a token.
private func say(_ message: String) {
    NSLog("[device.notices] %@", message)
}

/// What the phone shows on its lock screen for the app (ADR 0054).
///
/// The plugin holds no rule about what is in progress. The app hands it a
/// label, the time it started, the time from which that is no longer
/// known to be true and an opaque token (`show`), or nothing; the plugin
/// makes iOS hold exactly that as one Live Activity, which the app's
/// widget extension draws. iOS counts the time up by itself, so the
/// activity is not updated while it runs.
///
/// From iOS 16.2 the activity carries that last time as its stale date:
/// once it passes, with the app closed too, the extension shows neither
/// the label nor the time. iOS 16.1 has no stale date.
///
/// The activity is requested without a push token: only this app, on this
/// phone, can change or end it. Nothing is kept here between launches,
/// and until the app has called `show` once since launch nothing iOS
/// holds is touched.
///
/// iOS ends a Live Activity by itself after eight hours. The app hands
/// what it shows again each time it comes in front, and one that iOS
/// ended is then started again with the same start. One the member took
/// off the lock screen themselves is not started again for the same
/// token: that is remembered here, in memory only, until the app hands
/// another token or nothing.
///
/// Live Activities need iOS 16.1; on anything older, and on an iPad for
/// now (ADR 0054 §2), every call answers "unavailable" and shows nothing.
///
/// Untested until a device has it; see docs/plugins/device-plugins.md.
class NoticesPlugin: Plugin {
    private let lock = NSLock()
    private var events: [JsonObject] = []
    private var waiting: Invoke?
    private var observers: [NSObjectProtocol] = []

    override init() {
        super.init()
        observers.append(
            NotificationCenter.default.addObserver(
                forName: UIApplication.didBecomeActiveNotification, object: nil, queue: .main
            ) { [weak self] _ in
                if UIApplication.shared.isProtectedDataAvailable {
                    self?.emit(["kind": "active"])
                }
            })
    }

    deinit {
        observers.forEach { NotificationCenter.default.removeObserver($0) }
    }

    // MARK: - Events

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

    private func emit(_ event: JsonObject) {
        lock.lock()
        if let invoke = waiting {
            waiting = nil
            lock.unlock()
            invoke.resolve(event)
        } else {
            // One is enough for a reader that is not there yet: every
            // event says the same thing.
            if events.isEmpty {
                events.append(event)
            }
            lock.unlock()
        }
    }

    // MARK: - What the phone allows

    /// Whether iOS can show an activity and the member lets this app.
    @objc public func state(_ invoke: Invoke) {
        #if canImport(ActivityKit)
        if #available(iOS 16.1, *), UIDevice.current.userInterfaceIdiom == .phone {
            let enabled = ActivityAuthorizationInfo().areActivitiesEnabled
            invoke.resolve(["activities": enabled ? "ready" : "off_in_system"])
            return
        }
        #endif
        invoke.resolve(["activities": "unavailable"])
    }

    // MARK: - What is shown

    /// Makes iOS show exactly what is given, or nothing.
    @objc public func show(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(ShowArgs.self)
        #if canImport(ActivityKit)
        if #available(iOS 16.1, *), UIDevice.current.userInterfaceIdiom == .phone {
            let wanted = args.activity.map {
                ProgressActivityAttributes.ContentState(
                    label: $0.label,
                    since: Date(timeIntervalSince1970: TimeInterval($0.since)),
                    token: $0.token)
            }
            let stale = args.activity?.staleAt.map {
                Date(timeIntervalSince1970: TimeInterval($0))
            }
            Task { @MainActor in
                let showing = await NoticesPlugin.reconcile(wanted, stale: stale)
                invoke.resolve(["showing": showing])
            }
            return
        }
        #endif
        invoke.resolve(["showing": false])
    }

    #if canImport(ActivityKit)
    /// Whether an activity iOS holds already shows `wanted` and goes stale
    /// at `stale`.
    @available(iOS 16.1, *)
    private static func shows(
        _ activity: Activity<ProgressActivityAttributes>,
        _ wanted: ProgressActivityAttributes.ContentState, stale: Date?
    ) -> Bool {
        if #available(iOS 16.2, *) {
            return activity.content.state == wanted && activity.content.staleDate == stale
        }
        return activity.contentState == wanted
    }

    /// The token of the activity this launch last asked iOS for, and when
    /// it asked: what tells an activity the member removed from one iOS
    /// ended at its own limit. In memory only.
    @MainActor private static var asked: (token: String, at: Date)?
    /// The token whose activity the member removed: not started again
    /// until the app hands another token, or nothing.
    @MainActor private static var removed: String?
    /// Just short of the eight hours after which iOS ends an activity.
    private static let systemLimit: TimeInterval = 8 * 60 * 60 - 5 * 60

    /// Ends `activity` and takes it off the lock screen at once.
    @available(iOS 16.1, *)
    private static func end(_ activity: Activity<ProgressActivityAttributes>) async {
        if #available(iOS 16.2, *) {
            await activity.end(nil, dismissalPolicy: .immediate)
        } else {
            await activity.end(using: nil, dismissalPolicy: .immediate)
        }
    }

    /// Makes iOS hold exactly `wanted`: at most one activity, showing it.
    /// Answers whether iOS shows it now.
    @available(iOS 16.1, *)
    @MainActor
    private static func reconcile(
        _ wanted: ProgressActivityAttributes.ContentState?, stale: Date?
    ) async -> Bool {
        let all = Activity<ProgressActivityAttributes>.activities
        guard let wanted = wanted else {
            for activity in all {
                await end(activity)
            }
            asked = nil
            removed = nil
            say("nothing is shown")
            return false
        }
        if removed != wanted.token {
            removed = nil
        }
        // One that iOS still shows is kept; one it ended (its own limit,
        // or the member swiped it away) is taken off the lock screen.
        var kept: Activity<ProgressActivityAttributes>?
        for activity in all {
            let over =
                activity.activityState == .ended || activity.activityState == .dismissed
            if kept == nil && !over {
                kept = activity
            } else {
                await end(activity)
            }
        }
        if let kept = kept {
            if !shows(kept, wanted, stale: stale) {
                if #available(iOS 16.2, *) {
                    await kept.update(ActivityContent(state: wanted, staleDate: stale))
                } else {
                    await kept.update(using: wanted)
                }
                say("what is shown changed")
            }
            // The same activity, so the same eight hours: only the token
            // moves on. One this launch did not ask for is of unknown age.
            asked = (token: wanted.token, at: asked?.at ?? Date.distantPast)
            return true
        }
        // iOS shows none. If this launch asked for this very token less
        // than iOS's own limit ago, the member took it off the lock
        // screen: it stays off until something else is in progress.
        if let last = asked, last.token == wanted.token,
            Date().timeIntervalSince(last.at) < systemLimit
        {
            removed = wanted.token
        }
        if removed == wanted.token {
            say("left off the lock screen, as the member left it")
            return false
        }
        // iOS starts an activity only for an app in front, and only when
        // the member lets it. The app hands this again when it next comes
        // in front.
        guard ActivityAuthorizationInfo().areActivitiesEnabled,
            UIApplication.shared.applicationState == .active
        else {
            say("nothing could be shown now")
            return false
        }
        do {
            // No push token: nothing outside this phone can change it.
            if #available(iOS 16.2, *) {
                _ = try Activity<ProgressActivityAttributes>.request(
                    attributes: ProgressActivityAttributes(),
                    content: ActivityContent(state: wanted, staleDate: stale),
                    pushType: nil)
            } else {
                _ = try Activity<ProgressActivityAttributes>.request(
                    attributes: ProgressActivityAttributes(),
                    contentState: wanted,
                    pushType: nil)
            }
            asked = (token: wanted.token, at: Date())
            say("shown")
            return true
        } catch {
            say("the activity could not be started")
            return false
        }
    }
    #endif
}

@_cdecl("init_plugin_device_notices")
func initPlugin() -> Plugin {
    return NoticesPlugin()
}
