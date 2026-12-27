import CoreLocation
import Foundation
import MapKit

// How many addresses Apple Maps gives for one street. Public streets only.
// Never to merge.
final class Asker: NSObject, MKLocalSearchCompleterDelegate {
    var answer: [MKLocalSearchCompletion]?
    var fault: String?
    func completerDidUpdateResults(_ completer: MKLocalSearchCompleter) { answer = completer.results }
    func completer(_ completer: MKLocalSearchCompleter, didFailWithError error: Error) {
        fault = "error \((error as NSError).domain) \((error as NSError).code)"
    }
}
func wait(_ seconds: Double, until done: () -> Bool = { false }) {
    let end = Date(timeIntervalSinceNow: seconds)
    while Date() < end, !done() { RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05)) }
}
func say(_ item: MKMapItem) -> String {
    let p = item.placemark
    return [p.thoroughfare, p.subThoroughfare, p.postalCode, p.subLocality, p.locality, p.isoCountryCode]
        .map { $0 ?? "-" }.joined(separator: " | ")
}
func search(_ request: MKLocalSearch.Request, _ name: String) -> [MKMapItem] {
    var items: [MKMapItem]?
    var fault: String?
    MKLocalSearch(request: request).start { response, error in
        items = response?.mapItems ?? []
        if let error { fault = "error \((error as NSError).domain) \((error as NSError).code)" }
    }
    wait(12) { items != nil }
    let found = items ?? []
    print("  [\(name)] \(found.count) found \(fault ?? "")")
    for item in found.prefix(30) { print("      \(say(item))") }
    wait(1.3)
    return found
}
let streets = [
    "Rua Garrett, Lisboa", "Rua Garrett", "Rua Garrett 7", "Rua Direita", "Rua da República, Ericeira",
    "1200-203 Lisboa", "Baker Street, London", "Baker Street 22",
]
for text in streets {
    print("\n### \(text)")
    let completer = MKLocalSearchCompleter()
    let asker = Asker()
    completer.delegate = asker
    completer.resultTypes = .address
    completer.queryFragment = text
    wait(8) { asker.answer != nil || asker.fault != nil }
    let results = asker.answer ?? []
    print("  [suggestions] \(results.count) \(asker.fault ?? "")")
    for r in results { print("      \(r.title) | \(r.subtitle)") }
    wait(1.3)
    let plain = MKLocalSearch.Request()
    plain.naturalLanguageQuery = text
    plain.resultTypes = .address
    let found = search(plain, "search")
    if let first = results.first {
        let picked = MKLocalSearch.Request(completion: first)
        picked.resultTypes = .address
        _ = search(picked, "search from the first suggestion")
    }
    if let place = found.first {
        let near = MKLocalSearch.Request()
        near.naturalLanguageQuery = text
        near.resultTypes = .address
        near.region = MKCoordinateRegion(
            center: place.placemark.coordinate, latitudinalMeters: 500, longitudinalMeters: 500)
        if #available(macOS 15.0, *) { near.regionPriority = .required }
        _ = search(near, "search kept to 500 m around it")
    }
}
