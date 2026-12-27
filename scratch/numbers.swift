import CoreLocation
import Foundation
import MapKit

// After a street is picked: which numbers does Apple Maps suggest while one
// is typed, with the search kept near that street? Public streets only.
// Never to merge.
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
let streets: [(String, String, Double, Double)] = [
    ("Rua Garrett", "Lisboa", 38.7107, -9.1410),
    ("Avenida da Liberdade", "Lisboa", 38.7200, -9.1460),
    ("Rua da Direita", "Óbidos", 39.3620, -9.1570),
    ("Baker Street", "London", 51.5200, -0.1566),
]
for (street, town, lat, lon) in streets {
    let near = MKCoordinateRegion(
        center: CLLocationCoordinate2D(latitude: lat, longitude: lon), latitudinalMeters: 1500,
        longitudinalMeters: 1500)
    print("\n### \(street), \(town)")
    for number in ["", "1", "2", "7", "12", "73", "999"] {
        for (name, text) in [
            ("number last", "\(street) \(number)"), ("with town", "\(street) \(number), \(town)"),
            ("number first", "\(number) \(street)"),
        ] {
            if number.isEmpty && name == "number first" { continue }
            for only in [false, true] {
                let completer = MKLocalSearchCompleter()
                let asker = Asker()
                completer.delegate = asker
                completer.resultTypes = .address
                completer.region = near
                if only { completer.regionPriority = .required }
                completer.queryFragment = text
                wait(8) { asker.answer != nil }
                let found = asker.answer ?? ["(no answer)"]
                print("  [\(text)]\(only ? " near only" : "") \(found.count): \(found.prefix(5).joined(separator: " ; "))")
                wait(1.1)
            }
        }
    }
    for number in ["1", "2", "73", "999"] {
        let request = MKLocalSearch.Request()
        request.naturalLanguageQuery = "\(street) \(number), \(town)"
        request.resultTypes = .address
        request.region = near
        var answer: [String]?
        MKLocalSearch(request: request).start { response, _ in
            answer = (response?.mapItems ?? []).map {
                let p = $0.placemark
                return [p.thoroughfare, p.subThoroughfare, p.postalCode, p.locality].map { $0 ?? "-" }
                    .joined(separator: " | ")
            }
        }
        wait(12) { answer != nil }
        print("  lookup \(number) => \(answer ?? ["(no answer)"])")
        wait(1.1)
    }
}
