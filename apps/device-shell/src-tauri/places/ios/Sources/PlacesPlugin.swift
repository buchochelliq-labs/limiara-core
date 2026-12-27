import Foundation
import MapKit
import Tauri

class TextArgs: Decodable {
    let text: String
}

/// A broad region to suggest addresses in first, as the shell gives it.
struct RegionArgs: Decodable, Equatable {
    let latitude: Double
    let longitude: Double
    let latitudeSpan: Double
    let longitudeSpan: Double

    /// `nil` for numbers MapKit would refuse.
    var region: MKCoordinateRegion? {
        let center = CLLocationCoordinate2D(latitude: latitude, longitude: longitude)
        guard CLLocationCoordinate2DIsValid(center),
            latitudeSpan > 0, latitudeSpan <= 180, longitudeSpan > 0, longitudeSpan <= 360
        else { return nil }
        let span = MKCoordinateSpan(latitudeDelta: latitudeSpan, longitudeDelta: longitudeSpan)
        return MKCoordinateRegion(center: center, span: span)
    }
}

class SuggestArgs: Decodable {
    let text: String
    let region: RegionArgs?
}

/// How long a lookup may take before the shell is told it failed.
private let answerWithin: TimeInterval = 10

/// What the shell is told of a lookup besides its message, so that it can
/// wait instead of trying the next one: nothing was looked up, since there
/// is no connection or MapKit holds requests back, or the maps gave no
/// answer. Any other error has no code. `Trouble` in `lib.rs` reads them.
private let notSent = "not_sent"
private let noAnswer = "no_answer"

private func code(of error: Error) -> String? {
    var next: NSError? = error as NSError
    var depth = 0
    var server = false
    while let error = next, depth < 5 {
        if error.domain == NSURLErrorDomain {
            switch error.code {
            case NSURLErrorNotConnectedToInternet, NSURLErrorDataNotAllowed,
                NSURLErrorInternationalRoamingOff, NSURLErrorCannotFindHost,
                NSURLErrorCannotConnectToHost, NSURLErrorDNSLookupFailed:
                return notSent
            default:
                return noAnswer
            }
        }
        if let map = error as? MKError {
            if map.code == .loadingThrottled { return notSent }
            if map.code == .serverFailure { server = true }
        }
        next = error.userInfo[NSUnderlyingErrorKey] as? NSError
        depth += 1
    }
    return server ? noAnswer : nil
}

/// The most suggestions handed back for one fragment.
private let mostSuggestions = 15

/// The answer when nothing is found. Typed, so `resolve` takes it as a
/// JSON object rather than as an `Encodable` value.
private let nothing: JsonObject = [:]

/// MapKit's completer answers through its delegate, one fragment at a
/// time. A newer fragment replaces one still waiting, which then answers
/// with no suggestions.
private final class Completions: NSObject, MKLocalSearchCompleterDelegate {
    private let completer = MKLocalSearchCompleter()
    /// Where suggestions are looked for first. A completer keeps one region
    /// for its life: another needs new `Completions`.
    let near: RegionArgs?
    private var waiting: Invoke?
    private var round = 0

    init(near: RegionArgs?) {
        self.near = near
        super.init()
        completer.delegate = self
        completer.resultTypes = .address
        if let region = near?.region { completer.region = region }
    }

    /// Main thread only. Answers what still waits, before this is replaced.
    func close() {
        answer(with: [])
        completer.delegate = nil
        completer.cancel()
    }

    /// Main thread only.
    func suggest(_ text: String, _ invoke: Invoke) {
        answer(with: [])
        round += 1
        let mine = round
        waiting = invoke
        if completer.queryFragment == text && !completer.isSearching {
            // The completer does not search again for the same fragment.
            answer(with: completer.results)
            return
        }
        completer.queryFragment = text
        DispatchQueue.main.asyncAfter(deadline: .now() + answerWithin) { [weak self] in
            guard let self = self, self.round == mine, let invoke = self.waiting else { return }
            self.waiting = nil
            invoke.reject("Apple Maps did not answer in time", code: noAnswer)
        }
    }

    func completerDidUpdateResults(_ completer: MKLocalSearchCompleter) {
        answer(with: completer.results)
    }

    func completer(_ completer: MKLocalSearchCompleter, didFailWithError error: Error) {
        guard let invoke = waiting else { return }
        waiting = nil
        invoke.reject(error.localizedDescription, code: code(of: error))
    }

    private func answer(with results: [MKLocalSearchCompletion]) {
        guard let invoke = waiting else { return }
        waiting = nil
        let suggestions: [[String: String]] = results.prefix(mostSuggestions).map {
            ["title": $0.title, "subtitle": $0.subtitle]
        }
        let answer: JsonObject = ["suggestions": suggestions]
        invoke.resolve(answer)
    }
}

/// Address suggestions and lookups from Apple Maps (ADR 0046 §4.2). It
/// hands back what MapKit answers, as plain parts, and nothing else: the
/// shell paces and caps lookups, checks every part and composes the
/// address. It sends only the text the shell passes, with the region it gives
/// for suggestions, and keeps nothing.
class PlacesPlugin: Plugin {
    private var completions: Completions?

    /// Suggestions that complete what the member typed, those in the region
    /// the shell gives first.
    @objc public func suggest(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(SuggestArgs.self)
        DispatchQueue.main.async {
            var completions = self.completions ?? Completions(near: args.region)
            if completions.near != args.region {
                completions.close()
                completions = Completions(near: args.region)
            }
            self.completions = completions
            completions.suggest(args.text, invoke)
        }
    }

    /// The address the text names, part by part, or none. It takes no region:
    /// with one, MapKit answers a house number that does not exist as if it
    /// did. The shell waits
    /// for it, so it is answered once, whatever MapKit does: a search that
    /// takes too long is cancelled.
    @objc public func find(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(TextArgs.self)
        DispatchQueue.main.async {
            let request = MKLocalSearch.Request()
            request.naturalLanguageQuery = args.text
            request.resultTypes = .address
            let search = MKLocalSearch(request: request)
            // Read and set on the main thread only, as MapKit answers there.
            var answered = false
            DispatchQueue.main.asyncAfter(deadline: .now() + answerWithin) {
                if answered { return }
                answered = true
                search.cancel()
                invoke.reject("Apple Maps did not answer in time", code: noAnswer)
            }
            search.start { response, error in
                if answered { return }
                answered = true
                if let error = error as? MKError, error.code == .placemarkNotFound {
                    invoke.resolve(nothing)
                    return
                }
                if let error = error {
                    invoke.reject(error.localizedDescription, code: code(of: error))
                    return
                }
                guard let item = response?.mapItems.first else {
                    invoke.resolve(nothing)
                    return
                }
                let answer: JsonObject = ["place": PlacesPlugin.parts(of: item)]
                invoke.resolve(answer)
            }
        }
    }

    /// The placemark's parts. Apple deprecates the placemark in favour of
    /// `MKAddress` from iOS 26, which does not yet separate the postcode or
    /// the street number; this reads the placemark while it is there.
    private static func parts(of item: MKMapItem) -> JsonObject {
        let placemark = item.placemark
        var parts: JsonObject = [
            "latitude": placemark.coordinate.latitude,
            "longitude": placemark.coordinate.longitude,
            "business": item.pointOfInterestCategory != nil,
        ]
        if let street = placemark.thoroughfare { parts["street"] = street }
        if let number = placemark.subThoroughfare { parts["number"] = number }
        if let postcode = placemark.postalCode { parts["postcode"] = postcode }
        if let locality = placemark.locality { parts["locality"] = locality }
        if let region = placemark.administrativeArea { parts["region"] = region }
        if let country = placemark.isoCountryCode { parts["country"] = country }
        return parts
    }
}

@_cdecl("init_plugin_device_places")
func initPlugin() -> Plugin {
    return PlacesPlugin()
}
