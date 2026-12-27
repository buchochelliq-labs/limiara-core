import CoreLocation
import MapKit
import Tauri
import UIKit
import WebKit

struct PinArgs: Decodable, Equatable {
    let number: Int
    let label: String
    let look: String
    let latitude: Double
    let longitude: Double
    let beside: Int
}

struct FrameArgs: Decodable {
    let x: Double
    let y: Double
    let width: Double
    let height: Double
}

struct DrawingArgs: Decodable {
    let map: Int
    let revision: Int
    let pins: [PinArgs]
    let frame: FrameArgs
    let covered: Bool
    let selected: Int?
}

class DrawArgs: Decodable {
    let drawing: DrawingArgs?
}

class PositionArgs: Decodable {
    let map: Int
    let shown: Bool
}

class RouteArgs: Decodable {
    let map: Int
    let latitude: Double
    let longitude: Double
}

/// The one request for a way there is at a time.
private struct RouteWait {
    let round: Int
    let args: RouteArgs
    let invoke: Invoke
    /// Set once the maps were asked; before, the place is not drawn yet.
    var directions: MKDirections?

    var to: CLLocationCoordinate2D {
        return CLLocationCoordinate2D(latitude: args.latitude, longitude: args.longitude)
    }
}

/// The shell's way to the map (`MapCanvas`), and to iOS's own question
/// before the member sees where they are on it. The answer to the shell
/// is whether they are shown, never where.
class MapsPlugin: Plugin, CLLocationManagerDelegate {
    private let lock = NSLock()
    private var events: [JsonObject] = []
    private var waiting: Invoke?

    // Everything below is read and written on the main thread only.
    private weak var page: WKWebView?
    private var canvas: MapCanvas?
    /// The map the member asked to see themselves on. It outlasts a moment
    /// in which that map is not drawn.
    private var positionOn: Int?
    /// Not `manager`: the plugin's base class has a property of that name.
    /// Made at the first tap, so nothing asks iOS for a position before.
    private var locations: CLLocationManager?
    /// Who waits for what iOS allows.
    private var asking: [(Permission) -> Void] = []
    /// Counts the times iOS was asked for permission, so a request's
    /// give-up timer ends only its own wait.
    private var askRound = 0
    /// The way being asked for, and a count of them, so a timer or an
    /// answer that comes late ends only its own.
    private var way: RouteWait?
    private var wayRound = 0
    private var observers: [NSObjectProtocol] = []

    override init() {
        super.init()
        let center = NotificationCenter.default
        observers.append(
            center.addObserver(
                forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: .main
            ) { [weak self] _ in
                // Nobody looks at the map: iOS stops finding the phone.
                self?.canvas?.showPosition(false)
                if self?.way?.directions != nil {
                    self?.endRoute("later")
                }
                self?.emit(["kind": "active", "active": false])
            })
        observers.append(
            center.addObserver(
                forName: UIApplication.didBecomeActiveNotification, object: nil, queue: .main
            ) { [weak self] _ in
                self?.applyPosition()
                self?.emit(["kind": "active", "active": true])
            })
    }

    deinit {
        observers.forEach { NotificationCenter.default.removeObserver($0) }
    }

    @objc public override func load(webview: WKWebView) {
        DispatchQueue.main.async { [weak self] in
            self?.page = webview
            // Should the app already be in front, iOS does not say so again.
            if UIApplication.shared.applicationState == .active {
                self?.emit(["kind": "active", "active": true])
            }
        }
    }

    // MARK: - Events

    /// Answers with the next event, now or when one arrives.
    @objc public func next(_ invoke: Invoke) {
        lock.lock()
        if events.isEmpty {
            let before = waiting
            waiting = invoke
            lock.unlock()
            before?.reject("another reader took over")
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

    // MARK: - What is drawn

    @objc public func state(_ invoke: Invoke) {
        DispatchQueue.main.async {
            let answer: JsonObject = [
                "available": UIDevice.current.userInterfaceIdiom == .phone
            ]
            invoke.resolve(answer)
        }
    }

    /// Draws exactly what is given, or nothing.
    @objc public func draw(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(DrawArgs.self)
        DispatchQueue.main.async { [weak self] in
            guard let self = self else {
                invoke.reject("the plugin is gone")
                return
            }
            guard let drawing = args.drawing,
                UIDevice.current.userInterfaceIdiom == .phone
            else {
                self.canvas?.clear()
                self.endRoute("later")
                invoke.resolve()
                return
            }
            if let page = self.page, self.surface().render(drawing, over: page) {
                self.applyPosition()
                if self.way != nil && !self.startRoute() {
                    self.endRoute("later")
                }
                invoke.resolve()
            } else {
                // Asked for again, once the page is on screen.
                self.canvas?.clear()
                invoke.reject("there is no page to draw over")
            }
        }
    }

    private func surface() -> MapCanvas {
        if let canvas = canvas { return canvas }
        let made = MapCanvas()
        made.tapped = { [weak self] map, revision, number in
            self?.emit(["kind": "tapped", "map": map, "revision": revision, "number": number])
        }
        made.picture = { [weak self] map, missing in
            self?.emit(["kind": "picture", "map": map, "missing": missing])
        }
        canvas = made
        return made
    }

    // MARK: - The member's own position

    private enum Permission {
        case notAsked
        case allowed
        case denied
    }

    private func permission(_ asked: CLLocationManager) -> Permission {
        let status: CLAuthorizationStatus
        if #available(iOS 14.0, *) {
            status = asked.authorizationStatus
        } else {
            status = CLLocationManager.authorizationStatus()
        }
        switch status {
        case .notDetermined: return .notAsked
        case .authorizedAlways, .authorizedWhenInUse: return .allowed
        default: return .denied
        }
    }

    /// Shows the member on the map only while they asked for it on this
    /// one, the phone allows it and the app is open.
    private func applyPosition() {
        var shows = false
        if let wanted = positionOn, wanted == canvas?.map, let asked = locations {
            shows =
                permission(asked) == .allowed
                && UIApplication.shared.applicationState != .background
        }
        canvas?.showPosition(shows)
    }

    /// Shows the member where they are on the map, or hides it. The first
    /// time iOS asks them, while the app is in use only.
    @objc public func position(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(PositionArgs.self)
        DispatchQueue.main.async { [weak self] in
            guard let self = self else {
                invoke.reject("the plugin is gone")
                return
            }
            guard args.shown else {
                self.positionOn = nil
                self.applyPosition()
                self.answer(invoke, "off")
                return
            }
            // The shell asks for a map its page has open. That map may not
            // be drawn at this moment: the member is on it once it is.
            self.askPermission { [weak self] state in
                if state == .allowed {
                    self?.positionOn = args.map
                    self?.answer(invoke, "shown")
                } else {
                    self?.answer(invoke, state == .denied ? "denied" : "off")
                }
            }
        }
    }

    /// Says what iOS allows, once the member answered it.
    private func askPermission(_ done: @escaping (Permission) -> Void) {
        let asked = locationManager()
        asking.append(done)
        guard permission(asked) == .notAsked else {
            answered()
            return
        }
        askRound += 1
        let round = askRound
        asked.requestWhenInUseAuthorization()
        // If iOS never answers, the app still gets an answer. The timer
        // ends only the wait it was started for.
        DispatchQueue.main.asyncAfter(deadline: .now() + 120) { [weak self] in
            guard let self = self, self.askRound == round else { return }
            self.answered(givingUp: true)
        }
    }

    private func locationManager() -> CLLocationManager {
        if let made = locations { return made }
        let made = CLLocationManager()
        locations = made
        made.delegate = self
        return made
    }

    private func answer(_ invoke: Invoke, _ position: String) {
        let answer: JsonObject = ["position": position]
        invoke.resolve(answer)
    }

    /// The member answered iOS's question, or had before.
    private func answered(givingUp: Bool = false) {
        guard let asked = locations, !asking.isEmpty else { return }
        let state = permission(asked)
        if state == .notAsked && !givingUp {
            return
        }
        let waits = asking
        asking = []
        askRound += 1
        waits.forEach { $0(state) }
        applyPosition()
    }

    private func authorizationChanged() {
        answered()
        if let on = positionOn, let asked = locations, permission(asked) != .allowed {
            // Taken away in Settings, or it was for once only.
            positionOn = nil
            let why = permission(asked) == .denied ? "denied" : "off"
            emit(["kind": "position", "map": on, "position": why])
        }
        applyPosition()
    }

    // MARK: - The way to a pin

    /// Whether the phone may find itself for a way: why not, or nothing. The
    /// first time iOS asks the member, while the app is in use only.
    @objc public func locatable(_ invoke: Invoke) {
        DispatchQueue.main.async { [weak self] in
            guard let self = self else {
                invoke.reject("the plugin is gone")
                return
            }
            self.askPermission { [weak self] _ in
                var answer: JsonObject = [:]
                if let whyNot = self?.whyNot() {
                    answer["why_not"] = whyNot
                }
                invoke.resolve(answer)
            }
        }
    }

    /// Why the phone may not find itself now; nil when it may.
    private func whyNot() -> String? {
        let asked = locationManager()
        switch permission(asked) {
        case .notAsked: return "off"
        case .denied: return "denied"
        case .allowed: break
        }
        if #available(iOS 14.0, *), asked.accuracyAuthorization == .reducedAccuracy {
            return "imprecise"
        }
        return nil
    }

    /// Draws the way by car from where the phone is to a place, once, while
    /// the map shows that place; it waits for the next drawing when it does
    /// not yet. The answer is how long and how far, or why there is none.
    @objc public func route(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(RouteArgs.self)
        DispatchQueue.main.async { [weak self] in
            guard let self = self else {
                invoke.reject("the plugin is gone")
                return
            }
            self.endRoute("later")
            self.wayRound += 1
            let round = self.wayRound
            self.way = RouteWait(round: round, args: args, invoke: invoke, directions: nil)
            _ = self.startRoute()
            DispatchQueue.main.asyncAfter(deadline: .now() + 20) { [weak self] in
                guard let self = self, let wait = self.way, wait.round == round else { return }
                self.endRoute(wait.directions == nil ? "later" : "failed")
            }
        }
    }

    /// Gives up the way being worked out, if any: the member took back
    /// their yes, so nothing more is sent for it.
    @objc public func endWay(_ invoke: Invoke) {
        DispatchQueue.main.async { [weak self] in
            self?.endRoute("later")
            invoke.resolve()
        }
    }

    /// Asks Apple's maps, with the permission given. MapKit itself finds
    /// where the phone is: the source holds no place. False when the map
    /// does not show the place: nothing is sent.
    private func startRoute() -> Bool {
        guard var wait = way, wait.directions == nil else { return true }
        guard let canvas = canvas, canvas.shows(wait.to, on: wait.args.map) else { return false }
        if let why = whyNot() {
            endRoute(why)
            return true
        }
        guard UIApplication.shared.applicationState != .background else {
            endRoute("later")
            return true
        }
        let request = MKDirections.Request()
        request.source = MKMapItem.forCurrentLocation()
        request.destination = MKMapItem(placemark: MKPlacemark(coordinate: wait.to))
        request.transportType = .automobile
        request.requestsAlternateRoutes = false
        let directions = MKDirections(request: request)
        wait.directions = directions
        way = wait
        let round = wait.round
        directions.calculate { [weak self] response, error in
            DispatchQueue.main.async {
                self?.routeAnswered(round, response?.routes.first, error)
            }
        }
        return true
    }

    private func routeAnswered(_ round: Int, _ route: MKRoute?, _ error: Error?) {
        guard let wait = way, wait.round == round else { return }
        guard let route = route else {
            let code = (error as? MKError)?.code
            let none = code == .directionsNotFound || code == .placemarkNotFound
            endRoute(none ? "not_found" : "failed")
            return
        }
        let seconds = route.expectedTravelTime.rounded()
        let metres = route.distance.rounded()
        let most = Double(Int32.max)
        guard seconds.isFinite, metres.isFinite, (0..<most).contains(seconds),
            (0..<most).contains(metres)
        else {
            endRoute("failed")
            return
        }
        guard let canvas = canvas,
            canvas.showWay(route.polyline, to: wait.to, on: wait.args.map)
        else {
            endRoute("later")
            return
        }
        // The way starts where the member is: the map shows them too.
        positionOn = wait.args.map
        applyPosition()
        way = nil
        let answer: JsonObject = [
            "outcome": "found", "seconds": Int(seconds), "metres": Int(metres),
        ]
        wait.invoke.resolve(answer)
    }

    /// Ends the request there is, if any, and says why there is no way.
    private func endRoute(_ outcome: String) {
        guard let wait = way else { return }
        way = nil
        wait.directions?.cancel()
        let answer: JsonObject = ["outcome": outcome]
        wait.invoke.resolve(answer)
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

@_cdecl("init_plugin_device_maps")
func initPlugin() -> Plugin {
    return MapsPlugin()
}
