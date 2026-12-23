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

/// A circle's id, as the app wrote it:
/// `<token>.<not before>.<not after>.<question>.<starts>`.
private struct CircleId {
    let token: String
    /// Whole seconds since the Unix epoch, as the app wrote them.
    let notBefore: Int
    let notAfter: Int
    let question: Int
    /// A circle already asked about is asked about again only on an entry
    /// after this, once the phone has left it.
    let starts: Int

    init?(_ identifier: String) {
        guard identifier.hasPrefix(prefix) else { return nil }
        let parts = identifier.dropFirst(prefix.count).split(separator: ".")
        guard parts.count == 5,
            let notBefore = Int(parts[1]),
            let notAfter = Int(parts[2]),
            let question = Int(parts[3]),
            let starts = Int(parts[4])
        else { return nil }
        self.token = String(parts[0])
        self.notBefore = notBefore
        self.notAfter = notAfter
        self.question = question
        self.starts = starts
    }

    var open: Bool {
        let now = Int(Date().timeIntervalSince1970)
        return notBefore <= now && now <= notAfter
    }
}

/// Where the places asked about (`AskedPlaces`) are kept, so they outlast
/// the app: iOS ends it and starts it again in the background for each
/// entry and each leave. A file in a folder of the app's own, readable
/// behind a locked phone once the phone has been unlocked since it was
/// switched on, as the questions' words are. The folder is marked to be
/// left out of the phone's backups before anything is written in it.
///
/// What is written holds no time. The file system keeps times of its own
/// for the file and its folder: after each change the ones that can be
/// set (created, modified) are set to one fixed date. The time of the last
/// change to the file's and the folder's own record cannot be set by an
/// app, so it says when the phone last entered or left one of the watched
/// places, to someone who can read the app's files. That is accepted, and
/// lasts no longer than the window (ADR 0041 §13).
///
/// Everything here runs on the main thread.
private enum Kept {
    private static let fixed = Date(timeIntervalSinceReferenceDate: 0)

    private static func folder() -> URL? {
        return FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)
            .first?.appendingPathComponent("device.arrival", isDirectory: true)
    }

    private static func file() -> URL? {
        return folder()?.appendingPathComponent("asked.json")
    }

    /// The folder, there and left out of backups: checked each time, and
    /// nothing is written when it cannot be.
    private static func ready() -> URL? {
        guard var home = folder() else { return nil }
        do {
            try FileManager.default.createDirectory(
                at: home, withIntermediateDirectories: true, attributes: nil)
            let values = try home.resourceValues(forKeys: [.isExcludedFromBackupKey])
            if values.isExcludedFromBackup != true {
                var excluded = URLResourceValues()
                excluded.isExcludedFromBackup = true
                try home.setResourceValues(excluded)
            }
            return home
        } catch {
            return nil
        }
    }

    /// Sets the times an app can set, so they say nothing.
    private static func still(_ urls: [URL?]) {
        for case let url? in urls {
            do {
                try FileManager.default.setAttributes(
                    [.creationDate: fixed, .modificationDate: fixed], ofItemAtPath: url.path)
            } catch {
                say("a file's times could not be set")
            }
        }
    }

    /// What is kept: nothing when there is no file or it is not one of
    /// these; `nil` when the file is there and cannot be read now, behind
    /// a phone not unlocked since it was switched on. It is then left
    /// alone, not written over. A file that cannot be read on an unlocked
    /// phone never will be: it is removed, so the phone asks again.
    static func read() -> AskedPlaces? {
        guard let url = file() else { return nil }
        guard FileManager.default.fileExists(atPath: url.path) else { return AskedPlaces() }
        guard let data = try? Data(contentsOf: url) else {
            if UIApplication.shared.isProtectedDataAvailable && remove() {
                say("what was asked could not be read, and was forgotten")
                return AskedPlaces()
            }
            return nil
        }
        return AskedPlaces(stored: data)
    }

    /// Keeps exactly `places`; with none, no file is left.
    static func write(_ places: AskedPlaces) -> Bool {
        guard !places.isEmpty else { return remove() }
        guard let home = ready(), let data = places.stored() else { return false }
        let url = home.appendingPathComponent("asked.json")
        do {
            try data.write(
                to: url, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
        } catch {
            return false
        }
        still([url, home])
        return true
    }

    /// Removes the file, readable or not.
    static func remove() -> Bool {
        guard let url = file() else { return false }
        guard FileManager.default.fileExists(atPath: url.path) else { return true }
        guard (try? FileManager.default.removeItem(at: url)) != nil else { return false }
        still([folder()])
        return true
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
/// its id carries. What was asked is kept by this plugin (`AskedPlaces`
/// in `Kept`), by token, across a restart of the app: this half owns it,
/// since it is the one that answers when iOS reports an entry or a leave
/// behind a locked phone. It is made to hold only what is watched each
/// time the app says what that is, so an empty list forgets everything,
/// and a launch forgets only the places whose window is over. iOS does
/// not always report a leave, so at each launch and each list it is asked
/// which side of the circles asked about the phone is on.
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
    /// When each circle was last asked about, by token, for the spacing
    /// of two questions. In memory only: a time kept beside a token would
    /// say when the phone was at a place. What was asked is in `Kept`.
    private var askedAt: [String: Int] = [:]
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
            self.recheck()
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
            let remembered = self.rememberOnly(args.circles)
            self.askedAt = self.askedAt.filter { tokens.contains($0.key) }
            self.recheck()
            self.compareWhileInFront()
            say(args.circles.isEmpty ? "nothing is watched" : "the watch list changed")
            // The circles are as the list says, but what was asked is not:
            // the app is told, and hands the list again.
            guard remembered else {
                say("what was asked could not be made to follow the list")
                invoke.reject("what was asked could not be forgotten")
                return
            }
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

    /// Makes what was asked hold only the circles watched, each with its
    /// window as it is now. An empty list removes the file itself, whether
    /// or not it can be read. Answers whether it did.
    private func rememberOnly(_ circles: [CircleArgs]) -> Bool {
        var windows: [String: Int] = [:]
        for circle in circles {
            if let id = CircleId(prefix + circle.id) {
                windows[id.token] = id.notAfter
            }
        }
        guard !windows.isEmpty else { return Kept.remove() }
        guard var places = Kept.read() else { return false }
        let before = places
        places.watched(windows)
        return places == before || Kept.write(places)
    }

    /// Asks iOS which side of its circle the phone is on, for each place
    /// asked about that it is not known to have left: iOS does not always
    /// report a leave, and without one the place would not be asked about
    /// again before its window ends. The answer arrives in
    /// `didDetermineState`.
    private func recheck() {
        guard let manager = locations, let places = Kept.read() else { return }
        let unsure = Set(places.unsure)
        guard !unsure.isEmpty else { return }
        for region in manager.monitoredRegions where region.identifier.hasPrefix(prefix) {
            if let circle = CircleId(region.identifier), unsure.contains(circle.token) {
                manager.requestState(for: region)
            }
        }
    }

    /// Stops watching the circles whose window is over, and forgets the
    /// places asked about whose window is over. It needs no list from the
    /// app, so it runs at every launch, in the background too: a centre
    /// does not stay with iOS past the next time the app runs. Nothing
    /// else is forgotten here: until the app has said what is watched,
    /// what was asked stays as it is.
    private func prune() {
        let now = Int(Date().timeIntervalSince1970)
        if var places = Kept.read() {
            let before = places
            places.expire(now: now)
            if places != before && !Kept.write(places) {
                say("what was asked could not be kept")
            }
        }
        guard let manager = locations else { return }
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

    /// iOS says which side of a circle the phone is on: when asked
    /// (`recheck`), and at each crossing too, beside the entry or the
    /// leave. Outside is a leave, kept once; the app is told only when it
    /// was news.
    func locationManager(
        _ manager: CLLocationManager, didDetermineState state: CLRegionState, for region: CLRegion
    ) {
        guard state == .outside, let circle = CircleId(region.identifier) else { return }
        if keepLeft(circle.token) {
            emit(["kind": "left", "token": circle.token])
        }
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
            guard let self = self else { return }
            // `.inactive` is still on screen (a system sheet over the app,
            // or on its way to the front): the app asks then too.
            if UIApplication.shared.applicationState == .background {
                // Without its words there is no question to show, and the
                // place is not marked as asked about.
                guard let text = self.words(circle), self.asks(circle) else { return }
                self.ask(circle, text)
            } else {
                guard self.asks(circle) else { return }
                self.emit(["kind": "entered", "token": circle.token])
            }
        }
    }

    /// Whether the member is asked about `circle` now, keeping that they
    /// were: the first time, or once they have left and come back after
    /// its start, and not within a few minutes of the last question since
    /// this launch. When what is kept is there and cannot be read (the
    /// phone has not been unlocked since it was switched on) nobody is
    /// asked and nothing is written over it. When nothing is kept yet and
    /// it cannot be written, the member is asked all the same.
    private func asks(_ circle: CircleId) -> Bool {
        let now = Int(Date().timeIntervalSince1970)
        guard var places = Kept.read() else { return false }
        let before = places
        let asked = places.enters(
            token: circle.token, notBefore: circle.notBefore, notAfter: circle.notAfter,
            starts: circle.starts, now: now, lastAsked: askedAt[circle.token])
        if places != before && !Kept.write(places) {
            // The next entry may then ask once more.
            say("what was asked could not be kept")
        }
        if asked {
            askedAt[circle.token] = now
        }
        return asked
    }

    /// The question for `token` could not be shown after all: the place
    /// is not left marked as asked about.
    private func notAsked(_ token: String) {
        askedAt.removeValue(forKey: token)
        guard var places = Kept.read() else { return }
        let before = places
        places.notAsked(token)
        if places != before && !Kept.write(places) {
            say("what was asked could not be kept")
        }
    }

    /// The phone left the circle `identifier`. That is kept first, here
    /// and now, before anything else can fail: iOS may have started the
    /// app only to say this, and may end it again at once. Only a token is
    /// then told to the app. Called on the main thread, as everything that
    /// touches what is kept.
    private func left(_ identifier: String) {
        guard let circle = CircleId(identifier) else { return }
        keepLeft(circle.token)
        emit(["kind": "left", "token": circle.token])
    }

    /// Keeps that the phone left the circle `token`. Answers whether that
    /// was news: only for a place asked about, and only once.
    @discardableResult
    private func keepLeft(_ token: String) -> Bool {
        guard var places = Kept.read(), places.leaves(token) else { return false }
        if !Kept.write(places) {
            say("a leave could not be kept")
        }
        return true
    }

    /// The words of the question for `circle`, when they can be read.
    private func words(_ circle: CircleId) -> String? {
        guard
            let stored = UserDefaults.standard.array(forKey: questionsKey) as? [[String: String]],
            stored.indices.contains(circle.question)
        else { return nil }
        return stored[circle.question]["text"]
    }

    /// Shows the question for `circle`: its words, and nothing else.
    private func ask(_ circle: CircleId, _ text: String) {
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
        UNUserNotificationCenter.current().add(request) { [weak self] error in
            say(error == nil ? "asked" : "the question could not be shown")
            if error != nil {
                DispatchQueue.main.async {
                    self?.notAsked(circle.token)
                }
            }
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
        // Read only for a circle not seen since this launch.
        var kept: AskedPlaces?
        for circle in circles {
            let identifier = prefix + circle.id
            guard let token = CircleId(identifier)?.token else { continue }
            let centre = CLLocation(latitude: circle.latitude, longitude: circle.longitude)
            let distance = position.distance(from: centre)
            let first = !seen.contains(token)
            if first && kept == nil {
                kept = Kept.read() ?? AskedPlaces()
            }
            // A place asked about that the phone has not left since: the
            // phone was inside its circle when it was last known, before
            // this launch too.
            let wasInside = first ? (kept?.inside(token) ?? false) : inside.contains(token)
            // Entering needs the circle itself; leaving needs to be clearly
            // outside it, by more than the position's own uncertainty.
            let margin = max(leaveMargin, position.horizontalAccuracy)
            let isInside = wasInside ? distance <= circle.radius + margin : distance <= circle.radius
            if first {
                // The first position only says where the phone already is,
                // but for a place asked about that it has since left.
                seen.insert(token)
                if isInside {
                    inside.insert(token)
                } else if wasInside {
                    left(identifier)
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
