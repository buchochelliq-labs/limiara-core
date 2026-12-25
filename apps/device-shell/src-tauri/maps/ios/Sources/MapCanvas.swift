import MapKit
import UIKit
import WebKit

/// Says which step ran, never a label, a place or a number.
private func say(_ message: String) {
    NSLog("[device.maps] %@", message)
}

/// One pin on the map.
private final class PinAnnotation: NSObject, MKAnnotation {
    let pin: PinArgs
    let coordinate: CLLocationCoordinate2D

    init(_ pin: PinArgs) {
        self.pin = pin
        coordinate = CLLocationCoordinate2D(latitude: pin.latitude, longitude: pin.longitude)
        super.init()
    }
}

/// How a pin is drawn: a disc with a point at its foot, on a canvas at
/// least 44 points wide and high, so it is easy to tap.
private enum PinPicture {
    static let green = UIColor(red: 13 / 255, green: 79 / 255, blue: 58 / 255, alpha: 1)
    /// Dark enough for a white tick to read on it.
    static let grey = UIColor(red: 95 / 255, green: 114 / 255, blue: 106 / 255, alpha: 1)
    static let width: CGFloat = 52

    static func height(selected: Bool) -> CGFloat {
        return selected ? 62 : 52
    }

    static func image(_ pin: PinArgs, selected: Bool) -> UIImage {
        let size = CGSize(width: width, height: height(selected: selected))
        let diameter: CGFloat = selected ? 44 : 34
        let foot: CGFloat = 9
        let middle = CGPoint(x: size.width / 2, y: size.height - foot - diameter / 2)
        let disc = CGRect(
            x: middle.x - diameter / 2, y: middle.y - diameter / 2,
            width: diameter, height: diameter)
        let outlined = pin.look != "next" && pin.look != "finished" && pin.look != "stopped"
        let ink = pin.look == "finished" || pin.look == "stopped" ? grey : green
        return UIGraphicsImageRenderer(size: size).image { _ in
            let point = UIBezierPath()
            point.move(to: CGPoint(x: middle.x - 6, y: disc.maxY - 2))
            point.addLine(to: CGPoint(x: middle.x + 6, y: disc.maxY - 2))
            point.addLine(to: CGPoint(x: middle.x, y: size.height))
            point.close()
            ink.setFill()
            point.fill()

            let edge = UIBezierPath(ovalIn: disc)
            (outlined ? ink : UIColor.white).setFill()
            edge.fill()
            let inside = UIBezierPath(ovalIn: disc.insetBy(dx: 3, dy: 3))
            (outlined ? UIColor.white : ink).setFill()
            inside.fill()

            let mark = UIBezierPath()
            mark.lineWidth = 3
            mark.lineCapStyle = .round
            mark.lineJoinStyle = .round
            UIColor.white.setStroke()
            switch pin.look {
            case "finished":
                mark.move(to: CGPoint(x: middle.x - 6, y: middle.y))
                mark.addLine(to: CGPoint(x: middle.x - 2, y: middle.y + 5))
                mark.addLine(to: CGPoint(x: middle.x + 7, y: middle.y - 5))
                mark.stroke()
            case "stopped":
                mark.move(to: CGPoint(x: middle.x - 6, y: middle.y))
                mark.addLine(to: CGPoint(x: middle.x + 6, y: middle.y))
                mark.stroke()
            default:
                let text = NSAttributedString(
                    string: String(pin.number),
                    attributes: [
                        .font: UIFont.systemFont(ofSize: selected ? 19 : 16, weight: .bold),
                        .foregroundColor: outlined ? ink : UIColor.white,
                    ])
                let room = text.size()
                text.draw(
                    at: CGPoint(x: middle.x - room.width / 2, y: middle.y - room.height / 2))
            }
        }
    }
}

/// The map above the web view, in the rectangle the page leaves for it,
/// and nothing outside it. It holds only what it draws, and nothing of it
/// once cleared. The member's own position is MapKit's to show: it is never
/// asked for here, and the map does not move to it. The line of a way
/// begins where they are: it is held to be drawn, never read or handed on,
/// and goes with the map. Main thread only.
final class MapCanvas: NSObject {
    /// Told the map, the revision of its pins and the number of a tapped one.
    var tapped: ((Int, Int, Int) -> Void)?
    /// Told whether the picture of a map is missing.
    var picture: ((Int, Bool) -> Void)?

    private var surface: MKMapView?
    private var drawn: DrawingArgs?
    /// Whether the map already shows all its pins: it does so once, and
    /// then the member moves it.
    private var fitted = false
    /// The part of the world it showed then, and how wide that was drawn.
    private var fittedTo: (rect: MKMapRect, width: Double)?
    /// The way to one of its pins: a line, and a wider pale one under it
    /// so it reads on any street, in sunlight and on a dark map.
    private var way: (map: Int, to: CLLocationCoordinate2D, line: MKPolyline, edge: MKPolyline)?
    /// Whether the member may be shown on it, while it is on screen.
    private var showsPosition = false

    /// The map drawn now.
    var map: Int? {
        return drawn?.map
    }

    /// Shows the member's own position on the map, or stops. While the map
    /// is hidden iOS is not asked for it.
    func showPosition(_ shows: Bool) {
        showsPosition = shows
        applyPosition()
    }

    private func applyPosition() {
        guard let map = surface else { return }
        let shows = showsPosition && !map.isHidden
        if map.showsUserLocation != shows {
            map.showsUserLocation = shows
        }
    }

    /// Draws the way `line` to the place `to` of the map `map`, and shows
    /// all of it; false when that map or place is no longer drawn.
    func showWay(_ line: MKPolyline, to: CLLocationCoordinate2D, on wanted: Int) -> Bool {
        guard let map = surface, let drawing = drawn, shows(to, on: wanted) else { return false }
        removeWay()
        let edge = MKPolyline(points: line.points(), count: line.pointCount)
        way = (map: wanted, to: to, line: line, edge: edge)
        map.addOverlays([edge, line], level: .aboveRoads)
        fit(map, drawing.pins)
        fittedTo = (map.visibleMapRect, Double(map.bounds.width))
        return true
    }

    /// Whether the map `wanted` is drawn now, with a pin at `to`.
    func shows(_ to: CLLocationCoordinate2D, on wanted: Int) -> Bool {
        guard surface != nil, let drawing = drawn else { return false }
        return drawing.map == wanted && MapCanvas.leads(to, drawing.pins)
    }

    private static func leads(_ to: CLLocationCoordinate2D, _ pins: [PinArgs]) -> Bool {
        return pins.contains { $0.latitude == to.latitude && $0.longitude == to.longitude }
    }

    private func removeWay() {
        guard let old = way else { return }
        way = nil
        surface?.removeOverlays([old.line, old.edge])
    }

    func clear() {
        removeWay()
        drawn = nil
        fitted = false
        fittedTo = nil
        showsPosition = false
        guard let map = surface else { return }
        surface = nil
        map.delegate = nil
        map.showsUserLocation = false
        map.removeAnnotations(map.annotations)
        map.removeFromSuperview()
        say("cleared")
    }

    private func makeSurface() -> MKMapView {
        let map = MKMapView(frame: .zero)
        map.isRotateEnabled = false
        map.isPitchEnabled = false
        map.delegate = self
        return map
    }

    /// Draws exactly `drawing` over `page`; false when it is not on screen.
    func render(_ drawing: DrawingArgs, over page: WKWebView) -> Bool {
        guard let parent = page.superview else { return false }
        let map = surface ?? makeSurface()
        surface = map
        if map.superview !== parent {
            parent.insertSubview(map, aboveSubview: page)
        }
        let before = drawn
        drawn = drawing
        if before?.map != drawing.map {
            fitted = false
            fittedTo = nil
            showsPosition = false
        }
        // A way to a place that is no longer drawn leads nowhere.
        if let old = way, old.map != drawing.map || !MapCanvas.leads(old.to, drawing.pins) {
            removeWay()
        }
        // An address looked up since the map was drawn: its pin is brought
        // into view, unless the member already moved the map.
        if fitted, let map = surface, isUntouched(map),
            drawing.pins.contains(where: { pin in
                !(before?.pins.contains { $0.number == pin.number } ?? false)
            })
        {
            fitted = false
        }

        // The page measures from its own top left, which iOS may have
        // moved in from the web view's.
        let inset = page.scrollView.adjustedContentInset
        let asked = CGRect(
            x: page.frame.minX + inset.left + CGFloat(drawing.frame.x),
            y: page.frame.minY + inset.top + CGFloat(drawing.frame.y),
            width: CGFloat(drawing.frame.width),
            height: CGFloat(drawing.frame.height))
        // Never outside the page, whatever it asks for.
        let within = asked.intersection(page.frame)
        let empty = within.isNull || within.width < 1 || within.height < 1
        map.frame = empty ? .zero : within
        map.isHidden = drawing.covered || empty
        applyPosition()

        if before?.map != drawing.map || before?.pins != drawing.pins {
            map.removeAnnotations(map.annotations.filter { $0 is PinAnnotation })
            map.addAnnotations(drawing.pins.map { PinAnnotation($0) })
        } else if before?.selected != drawing.selected {
            for annotation in map.annotations {
                guard let pin = annotation as? PinAnnotation,
                    let view = map.view(for: pin)
                else { continue }
                dress(view, as: pin)
            }
        }
        if !fitted && !empty {
            fitted = true
            fit(map, drawing.pins)
            fittedTo = (map.visibleMapRect, Double(map.bounds.width))
        }
        if let selected = drawing.selected, before?.selected != selected {
            reveal(selected, on: map, among: drawing.pins)
        }
        return true
    }

    /// Room around the pins, so none is drawn half outside.
    private func margins(_ map: MKMapView) -> UIEdgeInsets {
        guard map.bounds.width > 160, map.bounds.height > 160 else { return .zero }
        return UIEdgeInsets(top: 68, left: 36, bottom: 28, right: 36)
    }

    private func fit(_ map: MKMapView, _ pins: [PinArgs]) {
        var all = MKMapRect.null
        for pin in pins {
            let place = CLLocationCoordinate2D(latitude: pin.latitude, longitude: pin.longitude)
            // A few streets around each, so one pin alone is not shown from
            // too near.
            let reach = 300 * MKMapPointsPerMeterAtLatitude(pin.latitude)
            let middle = MKMapPoint(place)
            all = all.union(
                MKMapRect(
                    x: middle.x - reach, y: middle.y - reach,
                    width: reach * 2, height: reach * 2))
        }
        if let way = way {
            all = all.union(way.line.boundingMapRect)
        }
        guard !all.isNull else { return }
        map.setVisibleMapRect(all, edgePadding: margins(map), animated: false)
    }

    /// Whether the map still shows about what it was last fitted to: the
    /// same middle and the same scale, whatever its height is since.
    private func isUntouched(_ map: MKMapView) -> Bool {
        guard let fit = fittedTo, fit.width > 0, fit.rect.size.width > 0, map.bounds.width > 0
        else { return false }
        let now = map.visibleMapRect
        let scale =
            (now.size.width / Double(map.bounds.width)) / (fit.rect.size.width / fit.width)
        let slack = fit.rect.size.width / 10
        return abs(scale - 1) < 0.1 && abs(now.midX - fit.rect.midX) < slack
            && abs(now.midY - fit.rect.midY) < slack
    }

    /// Moves the map only when the pin chosen in the list is not on it.
    private func reveal(_ number: Int, on map: MKMapView, among pins: [PinArgs]) {
        guard let pin = pins.first(where: { $0.number == number }) else { return }
        let place = CLLocationCoordinate2D(latitude: pin.latitude, longitude: pin.longitude)
        if !map.visibleMapRect.contains(MKMapPoint(place)) {
            map.setCenter(place, animated: !UIAccessibility.isReduceMotionEnabled)
        }
    }

    private func dress(_ view: MKAnnotationView, as annotation: PinAnnotation) {
        let pin = annotation.pin
        let selected = drawn?.selected == pin.number
        view.image = PinPicture.image(pin, selected: selected)
        // The point of the pin is the place; one of several at a place
        // stands beside the others.
        view.centerOffset = CGPoint(
            x: CGFloat(pin.beside) * 36, y: -PinPicture.height(selected: selected) / 2)
        view.canShowCallout = false
        view.displayPriority = .required
        view.isAccessibilityElement = true
        view.accessibilityLabel = pin.label
        view.accessibilityTraits = selected ? [.button, .selected] : .button
        if #available(iOS 14.0, *) {
            view.zPriority = selected || pin.look == "next" ? .max : .defaultUnselected
        }
    }
}

/// What MapKit asks and tells. Apart from the class, so the class takes no
/// isolation from the protocol and the plugin can call it as it is.
extension MapCanvas: MKMapViewDelegate {
    func mapView(_ mapView: MKMapView, viewFor annotation: MKAnnotation) -> MKAnnotationView? {
        // The member's own position is drawn by MapKit.
        guard let pin = annotation as? PinAnnotation else { return nil }
        let view =
            mapView.dequeueReusableAnnotationView(withIdentifier: "pin")
            ?? MKAnnotationView(annotation: pin, reuseIdentifier: "pin")
        view.annotation = pin
        dress(view, as: pin)
        return view
    }

    func mapView(_ mapView: MKMapView, rendererFor overlay: MKOverlay) -> MKOverlayRenderer {
        guard let line = overlay as? MKPolyline else { return MKOverlayRenderer(overlay: overlay) }
        let drawing = MKPolylineRenderer(polyline: line)
        let under = line === way?.edge
        drawing.strokeColor = under ? .white : PinPicture.green
        drawing.lineWidth = under ? 10 : 6
        drawing.lineCap = .round
        drawing.lineJoin = .round
        return drawing
    }

    func mapView(_ mapView: MKMapView, didSelect view: MKAnnotationView) {
        guard let annotation = view.annotation as? PinAnnotation else { return }
        // The page says which is chosen; the same pin can be tapped again.
        mapView.deselectAnnotation(annotation, animated: false)
        guard mapView === surface, let drawing = drawn else { return }
        tapped?(drawing.map, drawing.revision, annotation.pin.number)
    }

    func mapViewDidFailLoadingMap(_ mapView: MKMapView, withError error: Error) {
        report(mapView, missing: true)
    }

    func mapViewDidFinishLoadingMap(_ mapView: MKMapView) {
        report(mapView, missing: false)
    }

    private func report(_ mapView: MKMapView, missing: Bool) {
        guard mapView === surface, let map = drawn?.map else { return }
        picture?(map, missing)
    }
}
