import Tauri
import UIKit
import WebKit

#if canImport(ActivityKit)
import ActivityKit
#endif

class ShownArgs: Decodable {
    let label: String
    let since: Int64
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
/// label, the time it started and an opaque token (`show`), or nothing;
/// the plugin makes iOS hold exactly that as one Live Activity, which the
/// app's widget extension draws. iOS counts the time up by itself, so the
/// activity is not updated while it runs.
///
/// The activity is requested without a push token: only this app, on this
/// phone, can change or end it. Nothing is kept here between launches,
/// and until the app has called `show` once since launch nothing iOS
/// holds is touched.
///
/// iOS ends a Live Activity by itself after eight hours. The app hands
/// what it shows again each time it comes in front, and one that iOS
/// ended is then started again with the same start.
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
            Task { @MainActor in
                let showing = await NoticesPlugin.reconcile(wanted)
                invoke.resolve(["showing": showing])
            }
            return
        }
        #endif
        invoke.resolve(["showing": false])
    }

    #if canImport(ActivityKit)
    /// What an activity iOS holds shows.
    @available(iOS 16.1, *)
    private static func held(_ activity: Activity<ProgressActivityAttributes>)
        -> ProgressActivityAttributes.ContentState
    {
        if #available(iOS 16.2, *) {
            return activity.content.state
        }
        return activity.contentState
    }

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
    private static func reconcile(_ wanted: ProgressActivityAttributes.ContentState?) async
        -> Bool
    {
        let all = Activity<ProgressActivityAttributes>.activities
        guard let wanted = wanted else {
            for activity in all {
                await end(activity)
            }
            say("nothing is shown")
            return false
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
            if held(kept) != wanted {
                if #available(iOS 16.2, *) {
                    await kept.update(ActivityContent(state: wanted, staleDate: nil))
                } else {
                    await kept.update(using: wanted)
                }
                say("what is shown changed")
            }
            return true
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
                    content: ActivityContent(state: wanted, staleDate: nil),
                    pushType: nil)
            } else {
                _ = try Activity<ProgressActivityAttributes>.request(
                    attributes: ProgressActivityAttributes(),
                    contentState: wanted,
                    pushType: nil)
            }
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
