import CoreLocation
import Foundation
import MapKit

// Does a hint as wide as a country help, and are made-up numbers offered?
// Public streets only. Never to merge.
final class Asker: NSObject, MKLocalSearchCompleterDelegate {
    var answer: [String]?
    func completerDidUpdateResults(_ completer: MKLocalSearchCompleter) {
        answer = completer.results.map { "\($0.title) | \($0.subtitle)" }
    }
    func completer(_ completer: MKLocalSearchCompleter, didFailWithError error: Error) {
        answer = ["error \((error as NSError).domain) \((error as NSError).code)"]
    }
}
func wait(_ seconds: Double, until done: () -> Bool = { false }) {
    let end = Date(timeIntervalSinceNow: seconds)
    while Date() < end, !done() { RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05)) }
}
func box(_ lat: Double, _ lon: Double, _ dLat: Double, _ dLon: Double) -> MKCoordinateRegion {
    MKCoordinateRegion(
        center: CLLocationCoordinate2D(latitude: lat, longitude: lon),
        span: MKCoordinateSpan(latitudeDelta: dLat, longitudeDelta: dLon))
}
let hints: [(String, MKCoordinateRegion?, Bool)] = [
    ("no hint", nil, false),
    ("Portugal", box(39.6, -8.0, 5.4, 3.6), false),
    ("Portugal only", box(39.6, -8.0, 5.4, 3.6), true),
    ("50 km round Ericeira", box(38.96, -9.41, 0.45, 0.58), false),
]
let typed = [
    "Rua Garrett", "Rua Garrett 7", "Rua Garrett 73", "Rua Garrett 999", "Rua Garrett 73 Lisboa",
    "Av. da Liberdade 210 Lisboa", "Rua Direita 10 Óbidos", "Rua Dr. Eduardo Burnay 2", "Ericeira", "1200-203",
]
for text in typed {
    print("\n### \(text)")
    for (name, region, only) in hints {
        let completer = MKLocalSearchCompleter()
        let asker = Asker()
        completer.delegate = asker
        completer.resultTypes = .address
        if let region { completer.region = region }
        if only { completer.regionPriority = .required }
        completer.queryFragment = text
        wait(8) { asker.answer != nil }
        let found = asker.answer ?? ["(no answer)"]
        print("  [\(name)] \(found.count)")
        for line in found.prefix(8) { print("      \(line)") }
        wait(1.3)
    }
}
print("\nLOOKUPS")
for text in ["Rua Garrett 73, Lisboa, Portugal", "Rua Garrett 999, Lisboa, Portugal", "Rua Garrett, Lisboa, Portugal"] {
    let request = MKLocalSearch.Request()
    request.naturalLanguageQuery = text
    request.resultTypes = .address
    var answer: [String]?
    MKLocalSearch(request: request).start { response, error in
        answer = (response?.mapItems ?? []).map {
            let p = $0.placemark
            return [p.thoroughfare, p.subThoroughfare, p.postalCode, p.locality].map { $0 ?? "-" }.joined(separator: " | ")
        }
    }
    wait(12) { answer != nil }
    print("  \(text) => \(answer ?? ["(no answer)"])")
    wait(1.3)
}
