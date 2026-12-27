import CoreLocation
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
    private var asking: [(map: Int, invoke: Invoke)] = []
    /// Counts the times iOS was asked for permission, so a request's
    /// give-up timer ends only its own wait.
    private var askRound = 0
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
                invoke.resolve()
                return
            }
            if let page = self.page, self.surface().render(drawing, over: page) {
                self.applyPosition()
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
            let asked = self.locations ?? CLLocationManager()
            if self.locations == nil {
                self.locations = asked
                asked.delegate = self
            }
            self.asking.append((map: args.map, invoke: invoke))
            guard self.permission(asked) == .notAsked else {
                self.answered()
                return
            }
            self.askRound += 1
            let round = self.askRound
            asked.requestWhenInUseAuthorization()
            // If iOS never answers, the app still gets an answer. The
            // timer ends only the wait it was started for.
            DispatchQueue.main.asyncAfter(deadline: .now() + 120) { [weak self] in
                guard let self = self, self.askRound == round else { return }
                self.answered(givingUp: true)
            }
        }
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
        for wait in waits {
            if state == .allowed {
                positionOn = wait.map
                answer(wait.invoke, "shown")
            } else {
                answer(wait.invoke, state == .denied ? "denied" : "off")
            }
        }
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
