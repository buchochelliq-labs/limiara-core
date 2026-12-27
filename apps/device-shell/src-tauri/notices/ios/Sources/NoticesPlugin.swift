import Tauri
import UIKit
import UserNotifications
import WebKit

#if canImport(ActivityKit)
import ActivityKit
#endif

class ArrivalArgs: Decodable {
    let text: String
    let at: Int64
}

class ShownArgs: Decodable {
    let label: String
    let since: Int64
    let arrival: ArrivalArgs?
    let staleAt: Int64?
    let token: String
}

class ShowArgs: Decodable {
    let activity: ShownArgs?
}

class NoticeArgs: Decodable {
    let id: String
    let text: String
    let at: Int64
}

class SetNoticesArgs: Decodable {
    let notices: [NoticeArgs]
    let keep: [String]
}

/// What every notice's identifier starts with. Another plugin's
/// notifications start with something else, and are never read, changed or
/// removed here.
private let noticePrefix = "device.notices."

/// Whether every one of several calls iOS answers in its own time worked.
private final class Tally {
    private let lock = NSLock()
    private var failed = false

    func fail() {
        lock.lock()
        failed = true
        lock.unlock()
    }

    var whole: Bool {
        lock.lock()
        defer { lock.unlock() }
        return !failed
    }
}

/// Says which step ran, never a label, a time or a token.
private func say(_ message: String) {
    NSLog("[device.notices] %@", message)
}

/// What the phone shows on its lock screen for the app (ADR 0054).
///
/// The plugin holds no rule about what is in progress. The app hands it a
/// label, the time it started, about when the member arrives if known, the
/// time from which that is no longer known to be true and an opaque token (`show`), or nothing; the plugin
/// makes iOS hold exactly that as one Live Activity, which the app's
/// widget extension draws. iOS counts the time up by itself, so the
/// activity is not updated while it runs.
///
/// From iOS 16.2 the activity carries that last time as its stale date:
/// once it passes, with the app closed too, the extension takes the arrival
/// away, or, when there is none, the label and the time. iOS 16.1 has no
/// stale date, so it is given no arrival: nothing would take it away.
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
/// The plugin also holds the app's notices: local notifications iOS shows
/// at a time of their own, with the app closed too. The app hands it the
/// whole list each time (`setNotices`): a text, a time and an opaque id
/// each. Whatever else this plugin wrote is cleared, pending or shown. A
/// notice carries its text and its id, and nothing more: no title, no
/// badge, no buttons. Tapping one opens the app and tells it the id.
///
/// Untested until a device has it; see docs/plugins/device-plugins.md.
class NoticesPlugin: Plugin, UNUserNotificationCenterDelegate {
    private let lock = NSLock()
    private var events: [JsonObject] = []
    private var waiting: Invoke?
    private var observers: [NSObjectProtocol] = []
    /// A notification delegate set before this one: asked about everything
    /// that is not this plugin's.
    private weak var earlier: UNUserNotificationCenterDelegate?

    override init() {
        super.init()
        let center = UNUserNotificationCenter.current()
        earlier = center.delegate
        center.delegate = self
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
            // One of each kind is enough for a reader that is not there
            // yet: coming in front twice says the same thing, and only the
            // last notice tapped is opened.
            let kind = event["kind"] as? String
            events.removeAll { ($0["kind"] as? String) == kind }
            events.append(event)
            lock.unlock()
        }
    }

    // MARK: - Notices

    /// Whether the member lets the app notify them, without asking.
    @objc public func noticesState(_ invoke: Invoke) {
        answerAllowed(invoke)
    }

    /// Has iOS ask the member, if it never did. Once they answered, iOS
    /// asks nothing and answers the same.
    @objc public func askNotices(_ invoke: Invoke) {
        DispatchQueue.main.async { [weak self] in
            guard UIDevice.current.userInterfaceIdiom == .phone else {
                invoke.resolve(["notices": "unavailable"])
                return
            }
            UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) {
                _, _ in
                guard let self = self else {
                    invoke.reject("the plugin is gone")
                    return
                }
                self.answerAllowed(invoke)
            }
        }
    }

    private func answerAllowed(_ invoke: Invoke) {
        DispatchQueue.main.async {
            guard UIDevice.current.userInterfaceIdiom == .phone else {
                invoke.resolve(["notices": "unavailable"])
                return
            }
            UNUserNotificationCenter.current().getNotificationSettings { settings in
                switch settings.authorizationStatus {
                case .notDetermined: invoke.resolve(["notices": "not_asked"])
                case .denied: invoke.resolve(["notices": "off_in_system"])
                default: invoke.resolve(["notices": "ready"])
                }
            }
        }
    }

    /// Makes iOS hold exactly the notices given, and answers once it does.
    /// What must go goes first, even when a new one cannot be added.
    /// Rejects when something could not be made so: the app then hands the
    /// list again. The app makes one call at a time.
    @objc public func setNotices(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(SetNoticesArgs.self)
        let center = UNUserNotificationCenter.current()
        let wanted = Set((args.notices.map { $0.id } + args.keep).map { noticePrefix + $0 })
        NoticesPlugin.clear(center, keeping: wanted) { cleared, pending in
            center.getNotificationSettings { settings in
                let status = settings.authorizationStatus
                // Without the member's leave nothing can be shown. The app
                // hands the list again when it next comes in front.
                if status == .notDetermined || status == .denied {
                    NoticesPlugin.settle(invoke, cleared: cleared, added: true)
                    return
                }
                NoticesPlugin.add(center, args.notices, pending: pending) { added in
                    NoticesPlugin.settle(invoke, cleared: cleared, added: added)
                }
            }
        }
    }

    private static func settle(_ invoke: Invoke, cleared: Bool, added: Bool) {
        guard cleared else {
            say("a notice could not be cleared")
            invoke.reject("a notice could not be cleared")
            return
        }
        guard added else {
            say("a notice could not be written")
            invoke.reject("a notice could not be written")
            return
        }
        say("the notices are as the app said")
        invoke.resolve()
    }

    /// This plugin's notifications that iOS holds: the ones still to show,
    /// and the identifiers of all, shown ones too. Pending ones are read
    /// first, so one shown between the two reads is found by the second.
    private static func held(
        _ center: UNUserNotificationCenter,
        _ done: @escaping (_ pending: [UNNotificationRequest], _ all: Set<String>) -> Void
    ) {
        center.getPendingNotificationRequests { requests in
            let pending = requests.filter { $0.identifier.hasPrefix(noticePrefix) }
            center.getDeliveredNotifications { delivered in
                let shown = delivered.map { $0.request.identifier }
                    .filter { $0.hasPrefix(noticePrefix) }
                done(pending, Set(pending.map { $0.identifier } + shown))
            }
        }
    }

    /// Clears every notice not in `wanted`, pending or shown, then looks
    /// again. Answers whether none is left, and what is still to show.
    private static func clear(
        _ center: UNUserNotificationCenter, keeping wanted: Set<String>,
        _ done: @escaping (_ cleared: Bool, _ pending: [UNNotificationRequest]) -> Void
    ) {
        held(center) { pending, all in
            let gone = Array(all.subtracting(wanted))
            guard !gone.isEmpty else {
                done(true, pending)
                return
            }
            // Pending first: one shown meanwhile is then removed as shown.
            center.removePendingNotificationRequests(withIdentifiers: gone)
            center.removeDeliveredNotifications(withIdentifiers: gone)
            NoticesPlugin.held(center) { left, all in
                done(all.isSubset(of: wanted), left)
            }
        }
    }

    /// Adds the notices iOS does not hold already with the same words. One
    /// whose time has passed meanwhile is not written: it would be untrue.
    private static func add(
        _ center: UNUserNotificationCenter, _ notices: [NoticeArgs],
        pending: [UNNotificationRequest], _ done: @escaping (Bool) -> Void
    ) {
        var words: [String: String] = [:]
        for request in pending {
            words[request.identifier] = request.content.body
        }
        let now = Int64(Date().timeIntervalSince1970)
        let missing = notices.filter { $0.at > now && words[noticePrefix + $0.id] != $0.text }
        let group = DispatchGroup()
        let tally = Tally()
        for notice in missing {
            guard let time = NoticesPlugin.moment(at: notice.at) else {
                tally.fail()
                continue
            }
            let content = UNMutableNotificationContent()
            content.body = notice.text
            content.sound = .default
            if #available(iOS 15.0, *) {
                // Without the Time Sensitive entitlement iOS shows it as
                // an ordinary notification.
                content.interruptionLevel = .timeSensitive
            }
            group.enter()
            // The same identifier replaces the one iOS holds.
            center.add(
                UNNotificationRequest(
                    identifier: noticePrefix + notice.id, content: content, trigger: time)
            ) { error in
                if error != nil {
                    tally.fail()
                }
                group.leave()
            }
        }
        group.notify(queue: .main) {
            done(tally.whole)
        }
    }

    /// A moment in time, not a clock reading: the date is spelt out in UTC,
    /// so neither summer time nor another time zone moves it, and a clock
    /// that is corrected moves it with the clock.
    private static func moment(at seconds: Int64) -> UNNotificationTrigger? {
        guard let utc = TimeZone(secondsFromGMT: 0) else { return nil }
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = utc
        var date = calendar.dateComponents(
            [.year, .month, .day, .hour, .minute, .second],
            from: Date(timeIntervalSince1970: TimeInterval(seconds)))
        date.calendar = calendar
        date.timeZone = utc
        return UNCalendarNotificationTrigger(dateMatching: date, repeats: false)
    }

    /// The member tapped a notification, or put it away.
    func userNotificationCenter(
        _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping () -> Void
    ) {
        let identifier = response.notification.request.identifier
        guard identifier.hasPrefix(noticePrefix) else {
            let handled: Void? = earlier?.userNotificationCenter?(
                center, didReceive: response, withCompletionHandler: completionHandler)
            if handled == nil {
                completionHandler()
            }
            return
        }
        if response.actionIdentifier == UNNotificationDefaultActionIdentifier {
            say("a notice was tapped")
            emit(["kind": "tapped", "id": String(identifier.dropFirst(noticePrefix.count))])
        }
        completionHandler()
    }

    /// A notice whose time comes with the app in front is shown all the
    /// same: the app says nothing of it itself.
    func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification,
        withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) ->
            Void
    ) {
        guard notification.request.identifier.hasPrefix(noticePrefix) else {
            let handled: Void? = earlier?.userNotificationCenter?(
                center, willPresent: notification, withCompletionHandler: completionHandler)
            if handled == nil {
                completionHandler([])
            }
            return
        }
        if #available(iOS 14.0, *) {
            completionHandler([.banner, .list, .sound])
        } else {
            completionHandler([.alert, .sound])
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
                    arrival: NoticesPlugin.arrival($0.arrival),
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
    /// The arrival, on an iOS that takes it away once it has passed.
    @available(iOS 16.1, *)
    private static func arrival(_ args: ArrivalArgs?) -> ProgressActivityAttributes.Arrival? {
        guard #available(iOS 16.2, *), let args = args else { return nil }
        return ProgressActivityAttributes.Arrival(
            text: args.text, at: Date(timeIntervalSince1970: TimeInterval(args.at)))
    }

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
