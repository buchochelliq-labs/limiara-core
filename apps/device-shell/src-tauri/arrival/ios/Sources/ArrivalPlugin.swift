import CoreLocation
import Tauri
import UIKit
import UserNotifications
import WebKit

class CircleArgs: Decodable {
    let id: String
    let latitude: Double
    let longitude: Double
    let radius: Double
}

class QuestionArgs: Decodable {
    let text: String
    let accept: String
    let decline: String
}

class WatchArgs: Decodable {
    let circles: [CircleArgs]
    let questions: [QuestionArgs]
}

/// Every identifier this plugin gives iOS starts with this, so it only
/// ever touches its own regions, notifications and categories.
private let prefix = "device.arrival."
private let acceptAction = prefix + "accept"
private let declineAction = prefix + "decline"
/// Where the questions' words are kept for a launch behind a locked phone.
private let questionsKey = prefix + "questions"

/// Says which step ran, never an id, a place or a time.
private func say(_ message: String) {
    NSLog("[device.arrival] %@", message)
}

/// How much further than its radius the phone must be from a circle's
/// centre before it counts as having left it, while positions are compared
/// here: a position wandering at the edge is neither an entry nor a leave.
private let leaveMargin: CLLocationDistance = 50
/// The least time between two questions about one circle.
private let askAgainAfter: TimeInterval = 5 * 60

/// A circle's id, as the app wrote it:
/// `<token>.<not before>.<not after>.<question>.<starts>`.
private struct CircleId {
    let token: String
    let notBefore: TimeInterval
    let notAfter: TimeInterval
    let question: Int
    /// A circle already asked about is asked about again only on an entry
    /// after this, once the phone has left it.
    let starts: TimeInterval

    init?(_ identifier: String) {
        guard identifier.hasPrefix(prefix) else { return nil }
        let parts = identifier.dropFirst(prefix.count).split(separator: ".")
        guard parts.count == 5,
            let notBefore = TimeInterval(parts[1]),
            let notAfter = TimeInterval(parts[2]),
            let question = Int(parts[3]),
            let starts = TimeInterval(parts[4])
        else { return nil }
        self.token = String(parts[0])
        self.notBefore = notBefore
        self.notAfter = notAfter
        self.question = question
        self.starts = starts
    }

    var open: Bool {
        let now = Date().timeIntervalSince1970
        return notBefore <= now && now <= notAfter
    }
}

/// Circles the phone watches, and the question it asks on entering one
/// (ADR 0041 §13).
///
/// The plugin holds no rule about what a circle is for. The app hands it
/// circles and the words of a question (`watch`); iOS watches the circles
/// (region monitoring); on entering one inside its window the plugin tells
/// the app (`entered`) when the app is in front, or shows the question as a
/// local notification when it is not. The notification carries the
/// question's words and the circle's opaque token, nothing else. The
/// member's position is never read by the app: with "While Using" only,
/// the plugin compares positions with the circles itself while the app is
/// in front, and keeps none.
///
/// A circle asked about once, whatever the member answered, is not asked
/// about again until the phone has left it and come back after the start
/// its id carries. What was asked is remembered here in memory only, by
/// token: it is gone when iOS ends the app.
///
/// Untested until a device has it; see docs/plugins/device-plugins.md.
class ArrivalPlugin: Plugin, CLLocationManagerDelegate, UNUserNotificationCenterDelegate {
    private let lock = NSLock()
    private var events: [JsonObject] = []
    private var waiting: Invoke?

    // Everything below is read and written on the main thread only.
    /// Not `manager`: the plugin's base class has a property of that name.
    private var locations: CLLocationManager?
    private var circles: [CircleArgs] = []
    /// Whether the app has said what to watch since this launch. Until it
    /// has, `circles` is not a list but its absence, and what iOS holds is
    /// left as it is: iOS reports the authorization as soon as the manager
    /// has its delegate, long before the app knows what is open.
    private var known = false
    /// While positions are compared here ("While Using"): the tokens of
    /// the circles whose side the phone is known to be on, and of those it
    /// is inside. Never a position.
    private var seen: Set<String> = []
    private var inside: Set<String> = []
    private var comparing = false
    /// The circles asked about, by token: when, and whether the phone has
    /// left since. In memory only.
    private var asked: [String: (at: Date, left: Bool)] = [:]
    private var asking: [Invoke] = []
    /// Counts the times iOS was asked for the position permission, so a
    /// request's give-up timer ends only its own wait.
    private var askRound = 0
    private var observers: [NSObjectProtocol] = []
    /// A notification delegate set before this one: asked about everything
    /// that is not this plugin's.
    private weak var earlier: UNUserNotificationCenterDelegate?

    override init() {
        super.init()
        let center = UNUserNotificationCenter.current()
        earlier = center.delegate
        center.delegate = self
        DispatchQueue.main.async { [weak self] in
            guard let self = self else { return }
            let manager = CLLocationManager()
            manager.delegate = self
            self.locations = manager
            self.prune()
        }
        observers.append(
            NotificationCenter.default.addObserver(
                forName: UIApplication.didBecomeActiveNotification, object: nil, queue: .main
            ) { [weak self] _ in
                guard let self = self else { return }
                if UIApplication.shared.isProtectedDataAvailable {
                    self.emit(["kind": "active"])
                }
                self.compareWhileInFront()
            })
        observers.append(
            NotificationCenter.default.addObserver(
                forName: UIApplication.willResignActiveNotification, object: nil, queue: .main
            ) { [weak self] _ in
                self?.stopComparing()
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
            // A few are kept for a reader that is not there yet.
            if events.count >= 16 {
                events.removeFirst()
            }
            events.append(event)
            lock.unlock()
        }
    }

    // MARK: - What is watched

    /// Makes iOS hold exactly the circles given, and keeps the questions'
    /// words. An empty list removes every circle, the words and any
    /// question still shown.
    @objc public func watch(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(WatchArgs.self)
        DispatchQueue.main.async { [weak self] in
            guard let self = self else {
                invoke.reject("the plugin is gone")
                return
            }
            let tokens = Set(args.circles.compactMap { CircleId(prefix + $0.id)?.token })
            self.circles = args.circles
            self.known = true
            self.register()
            self.keep(args.questions)
            self.clearQuestions(keeping: tokens)
            // What is no longer watched is forgotten; the rest is kept, so
            // a changed list does not ask twice about one place.
            self.seen.formIntersection(tokens)
            self.inside.formIntersection(tokens)
            self.asked = self.asked.filter { tokens.contains($0.key) }
            self.compareWhileInFront()
            say(args.circles.isEmpty ? "nothing is watched" : "the watch list changed")
            invoke.resolve()
        }
    }

    /// Reconciles iOS's monitored regions with `circles`. Before the app
    /// has said what to watch there is nothing to reconcile with.
    private func register() {
        guard known, let manager = locations else { return }
        var wanted: [String: CircleArgs] = [:]
        for circle in circles {
            wanted[prefix + circle.id] = circle
        }
        for region in manager.monitoredRegions where region.identifier.hasPrefix(prefix) {
            if let held = region as? CLCircularRegion, let want = wanted[region.identifier],
                held.center.latitude == want.latitude, held.center.longitude == want.longitude,
                held.radius == min(want.radius, manager.maximumRegionMonitoringDistance)
            {
                wanted.removeValue(forKey: region.identifier)
            } else {
                manager.stopMonitoring(for: region)
            }
        }
        guard CLLocationManager.isMonitoringAvailable(for: CLCircularRegion.self),
            location(manager) == "always"
        else { return }
        for (identifier, want) in wanted {
            let centre = CLLocationCoordinate2D(latitude: want.latitude, longitude: want.longitude)
            guard CLLocationCoordinate2DIsValid(centre), want.radius > 0 else { continue }
            let region = CLCircularRegion(
                center: centre,
                radius: min(want.radius, manager.maximumRegionMonitoringDistance),
                identifier: identifier)
            region.notifyOnEntry = true
            // Leaving is what lets a place be asked about again.
            region.notifyOnExit = true
            manager.startMonitoring(for: region)
        }
    }

    /// Stops watching the circles whose window is over. It needs no list
    /// from the app, so it runs at every launch, in the background too:
    /// a centre does not stay with iOS past the next time the app runs.
    private func prune() {
        guard let manager = locations else { return }
        let now = Date().timeIntervalSince1970
        for region in manager.monitoredRegions where region.identifier.hasPrefix(prefix) {
            if let circle = CircleId(region.identifier), circle.notAfter >= now {
                continue
            }
            manager.stopMonitoring(for: region)
        }
    }

    /// Keeps the questions' words and registers their answers with iOS.
    private func keep(_ questions: [QuestionArgs]) {
        let defaults = UserDefaults.standard
        let center = UNUserNotificationCenter.current()
        if circles.isEmpty || questions.isEmpty {
            defaults.removeObject(forKey: questionsKey)
        } else {
            defaults.set(
                questions.map { ["text": $0.text, "accept": $0.accept, "decline": $0.decline] },
                forKey: questionsKey)
        }
        let ours: [UNNotificationCategory] =
            circles.isEmpty
            ? []
            : questions.enumerated().map { index, question in
                UNNotificationCategory(
                    identifier: prefix + "question.\(index)",
                    actions: [
                        // The first answer opens the app, and iOS asks for
                        // the unlock before it delivers it.
                        UNNotificationAction(
                            identifier: acceptAction, title: question.accept,
                            options: [.foreground, .authenticationRequired]),
                        UNNotificationAction(
                            identifier: declineAction, title: question.decline, options: []),
                    ],
                    intentIdentifiers: [], options: [])
            }
        center.getNotificationCategories { held in
            let others = held.filter { !$0.identifier.hasPrefix(prefix) }
            center.setNotificationCategories(Set(others).union(ours))
        }
    }

    /// Removes this plugin's questions from the notification centre, but
    /// for the circles still watched.
    private func clearQuestions(keeping tokens: Set<String>) {
        let center = UNUserNotificationCenter.current()
        center.getDeliveredNotifications { delivered in
            let gone = delivered.map { $0.request.identifier }.filter { identifier in
                identifier.hasPrefix(prefix)
                    && !tokens.contains(String(identifier.dropFirst(prefix.count)))
            }
            center.removeDeliveredNotifications(withIdentifiers: gone)
        }
    }

    // MARK: - Entering a circle

    func locationManager(_ manager: CLLocationManager, didEnterRegion region: CLRegion) {
        entered(region.identifier)
    }

    func locationManager(_ manager: CLLocationManager, didExitRegion region: CLRegion) {
        left(region.identifier)
    }

    func locationManager(
        _ manager: CLLocationManager, monitoringDidFailFor region: CLRegion?, withError error: Error
    ) {
        say("a circle could not be watched")
    }

    func locationManager(_ manager: CLLocationManager, didFailWithError error: Error) {
        say("the position could not be compared")
    }

    /// The phone entered the circle `identifier`. Outside the circle's
    /// window nothing happens, nor for a circle already asked about that
    /// the phone has not left and come back to after its start. With the
    /// app on screen the app asks; in the background the question is shown
    /// as a notification.
    private func entered(_ identifier: String) {
        guard let circle = CircleId(identifier), circle.open else { return }
        DispatchQueue.main.async { [weak self] in
            guard let self = self, self.mayAsk(circle) else { return }
            self.asked[circle.token] = (at: Date(), left: false)
            // `.inactive` is still on screen (a system sheet over the app,
            // or on its way to the front): the app asks then too.
            if UIApplication.shared.applicationState == .background {
                self.ask(circle)
            } else {
                self.emit(["kind": "entered", "token": circle.token])
            }
        }
    }

    /// Whether the member may be asked about `circle` now: the first time,
    /// or once they have left and come back after its start, and not
    /// within a few minutes of the last question.
    private func mayAsk(_ circle: CircleId) -> Bool {
        guard let before = asked[circle.token] else { return true }
        let now = Date()
        return before.left && now.timeIntervalSince1970 >= circle.starts
            && now.timeIntervalSince(before.at) >= askAgainAfter
    }

    /// The phone left the circle `identifier`. Only a token is told to the
    /// app, which remembers it for a place it asked about.
    private func left(_ identifier: String) {
        guard let circle = CircleId(identifier) else { return }
        DispatchQueue.main.async { [weak self] in
            guard let self = self else { return }
            if let before = self.asked[circle.token] {
                self.asked[circle.token] = (at: before.at, left: true)
            }
            self.emit(["kind": "left", "token": circle.token])
        }
    }

    /// Shows the question for `circle`: its words, and nothing else.
    private func ask(_ circle: CircleId) {
        guard
            let stored = UserDefaults.standard.array(forKey: questionsKey) as? [[String: String]],
            stored.indices.contains(circle.question),
            let text = stored[circle.question]["text"]
        else { return }
        let content = UNMutableNotificationContent()
        content.body = text
        content.sound = .default
        content.categoryIdentifier = prefix + "question.\(circle.question)"
        if #available(iOS 15.0, *) {
            // Without the Time Sensitive entitlement iOS shows it as an
            // ordinary notification.
            content.interruptionLevel = .timeSensitive
        }
        // One question a circle: a second entry replaces the first.
        let request = UNNotificationRequest(
            identifier: prefix + circle.token, content: content, trigger: nil)
        UNUserNotificationCenter.current().add(request) { error in
            say(error == nil ? "asked" : "the question could not be shown")
        }
    }

    // MARK: - The member's answer

    func userNotificationCenter(
        _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping () -> Void
    ) {
        let identifier = response.notification.request.identifier
        guard identifier.hasPrefix(prefix) else {
            let handled: Void? = earlier?.userNotificationCenter?(
                center, didReceive: response, withCompletionHandler: completionHandler)
            if handled == nil {
                completionHandler()
            }
            return
        }
        let token = String(identifier.dropFirst(prefix.count))
        let action = response.actionIdentifier
        center.removeDeliveredNotifications(withIdentifiers: [identifier])
        DispatchQueue.main.async { [weak self] in
            // Nothing is told to the app while the phone is locked.
            if UIApplication.shared.isProtectedDataAvailable {
                if action == acceptAction {
                    self?.emit(["kind": "accepted", "token": token])
                } else if action == UNNotificationDefaultActionIdentifier {
                    // Opened without an answer: the app asks.
                    self?.emit(["kind": "entered", "token": token])
                }
            }
            // Declining and dismissing tell the app nothing.
            completionHandler()
        }
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification,
        withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) ->
            Void
    ) {
        guard notification.request.identifier.hasPrefix(prefix) else {
            let handled: Void? = earlier?.userNotificationCenter?(
                center, willPresent: notification, withCompletionHandler: completionHandler)
            if handled == nil {
                completionHandler([])
            }
            return
        }
        // With the app in front the app asks instead.
        completionHandler([])
    }

    // MARK: - "While Using": comparing positions while the app is in front

    /// With "While Using" iOS watches no region for the app, so while the
    /// app is in front the plugin compares each position with the circles.
    /// A position is used for that comparison only: it is not kept, logged
    /// or handed to the app.
    private func compareWhileInFront() {
        guard let manager = locations else { return }
        let wanted =
            !circles.isEmpty && location(manager) == "when_in_use"
            && UIApplication.shared.applicationState == .active
        if wanted && !comparing {
            comparing = true
            manager.desiredAccuracy = kCLLocationAccuracyHundredMeters
            manager.distanceFilter = 20
            manager.startUpdatingLocation()
        } else if !wanted {
            stopComparing()
        }
    }

    private func stopComparing() {
        guard comparing else { return }
        comparing = false
        // Which circles the phone was inside is kept: back in front, an
        // entry or a leave since then is told once.
        locations?.stopUpdatingLocation()
    }

    func locationManager(_ manager: CLLocationManager, didUpdateLocations locations: [CLLocation]) {
        guard comparing, let position = locations.last, position.horizontalAccuracy >= 0 else {
            return
        }
        for circle in circles {
            let identifier = prefix + circle.id
            guard let token = CircleId(identifier)?.token else { continue }
            let centre = CLLocation(latitude: circle.latitude, longitude: circle.longitude)
            let distance = position.distance(from: centre)
            let wasInside = inside.contains(token)
            // Entering needs the circle itself; leaving needs to be clearly
            // outside it, by more than the position's own uncertainty.
            let margin = max(leaveMargin, position.horizontalAccuracy)
            let isInside = wasInside ? distance <= circle.radius + margin : distance <= circle.radius
            if !seen.contains(token) {
                // The first position only says where the phone already is.
                seen.insert(token)
                if isInside {
                    inside.insert(token)
                }
            } else if isInside && !wasInside {
                inside.insert(token)
                entered(identifier)
            } else if !isInside && wasInside {
                inside.remove(token)
                left(identifier)
            }
        }
    }

    // MARK: - Permissions

    private func location(_ manager: CLLocationManager) -> String {
        let status: CLAuthorizationStatus
        if #available(iOS 14.0, *) {
            status = manager.authorizationStatus
        } else {
            status = CLLocationManager.authorizationStatus()
        }
        switch status {
        case .notDetermined: return "not_determined"
        case .authorizedAlways: return "always"
        case .authorizedWhenInUse: return "when_in_use"
        default: return "denied"
        }
    }

    private func answer(_ invoke: Invoke) {
        let location = locations.map { self.location($0) } ?? "denied"
        UNUserNotificationCenter.current().getNotificationSettings { settings in
            var allowed = settings.authorizationStatus == .authorized
                || settings.authorizationStatus == .provisional
            if #available(iOS 14.0, *) {
                allowed = allowed || settings.authorizationStatus == .ephemeral
            }
            invoke.resolve(["location": location, "notifications": allowed])
        }
    }

    /// What the member allowed, without asking.
    @objc public func permission(_ invoke: Invoke) {
        DispatchQueue.main.async { [weak self] in
            guard let self = self else {
                invoke.reject("the plugin is gone")
                return
            }
            self.answer(invoke)
        }
    }

    /// Asks for what the prompt needs: the position while the app is open,
    /// then with the app closed too, then showing the question. iOS shows
    /// each of its own questions once.
    @objc public func request(_ invoke: Invoke) {
        DispatchQueue.main.async { [weak self] in
            guard let self = self, let manager = self.locations else {
                invoke.reject("the plugin is gone")
                return
            }
            if self.location(manager) == "not_determined" {
                self.asking.append(invoke)
                self.askRound += 1
                let round = self.askRound
                manager.requestWhenInUseAuthorization()
                // If iOS never answers, the app still gets an answer. The
                // timer ends only the wait it was started for.
                DispatchQueue.main.asyncAfter(deadline: .now() + 120) { [weak self] in
                    guard let self = self, self.askRound == round else { return }
                    self.answered(givingUp: true)
                }
            } else {
                self.asking.append(invoke)
                self.answered()
            }
        }
    }

    /// The member answered iOS's first question, or had before.
    private func answered(givingUp: Bool = false) {
        guard let manager = locations, !asking.isEmpty else { return }
        let state = location(manager)
        if state == "not_determined" && !givingUp {
            return
        }
        let invokes = asking
        asking = []
        // A give-up timer still running belongs to a wait that is over.
        askRound += 1
        guard state == "when_in_use" || state == "always" else {
            invokes.forEach { self.answer($0) }
            return
        }
        if state == "when_in_use" {
            // iOS decides when it shows this one; its answer arrives as a
            // change of authorization.
            manager.requestAlwaysAuthorization()
        }
        UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) {
            _, _ in
            DispatchQueue.main.async { [weak self] in
                invokes.forEach { self?.answer($0) }
            }
        }
    }

    private func authorizationChanged() {
        answered()
        // What could not be watched before may be now, and the reverse.
        // iOS also calls this when the manager gets its delegate, at every
        // launch: `register` does nothing until the app has said what to
        // watch, so the circles iOS holds survive a launch.
        prune()
        register()
        compareWhileInFront()
    }

    @available(iOS 14.0, *)
    func locationManagerDidChangeAuthorization(_ manager: CLLocationManager) {
        authorizationChanged()
    }

    func locationManager(
        _ manager: CLLocationManager, didChangeAuthorization status: CLAuthorizationStatus
    ) {
        authorizationChanged()
    }
}

@_cdecl("init_plugin_device_arrival")
func initPlugin() -> Plugin {
    return ArrivalPlugin()
}
