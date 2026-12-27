import CoreLocation
import Foundation
import MapKit

// Compares Apple Maps suggestions and lookups with and without an address
// filter. Public places only. Never to merge.
typealias Setup = (String, MKLocalSearchCompleter.ResultType, MKAddressFilter?, MKCoordinateRegion?)

let lisbon = MKCoordinateRegion(
    center: CLLocationCoordinate2D(latitude: 38.72, longitude: -9.14), latitudinalMeters: 60_000,
    longitudinalMeters: 60_000)
let areas: MKAddressFilter.Options = [.country, .administrativeArea, .subAdministrativeArea, .locality, .subLocality]

final class Asker: NSObject, MKLocalSearchCompleterDelegate {
    var answer: String?
    func completerDidUpdateResults(_ completer: MKLocalSearchCompleter) {
        answer = completer.results.prefix(8).map { "\($0.title) | \($0.subtitle)" }.joined(separator: "\n      ")
        if answer == "" { answer = "(nothing)" }
    }
    func completer(_ completer: MKLocalSearchCompleter, didFailWithError error: Error) {
        answer = "error \((error as NSError).domain) \((error as NSError).code)"
    }
}

func wait(_ seconds: Double, until done: () -> Bool = { false }) {
    let end = Date(timeIntervalSinceNow: seconds)
    while Date() < end, !done() { RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05)) }
}

let setups: [Setup] = [
    ("A as today: address", .address, nil, nil),
    ("B address, filter including all", .address, .includingAll, nil),
    ("C address, filter excluding all", .address, .excludingAll, nil),
    ("D address, excluding areas", .address, MKAddressFilter(excluding: areas), nil),
    ("E address, including postcode only", .address, MKAddressFilter(including: .postalCode), nil),
    ("F as today, Lisbon hint", .address, nil, lisbon),
    ("G excluding areas, Lisbon hint", .address, MKAddressFilter(excluding: areas), lisbon),
]
let typed = [
    "Rua Garrett 4", "Av. da Liberdade 21", "Rua Direita Óbidos", "Rua da República Ericeira",
    "1200-203", "Lisb", "Ericeira", "10 Downing",
]
print("SUGGESTIONS")
for text in typed {
    print("\n### \(text)")
    for (name, kinds, filter, region) in setups {
        let completer = MKLocalSearchCompleter()
        let asker = Asker()
        completer.delegate = asker
        completer.resultTypes = kinds
        completer.addressFilter = filter
        if let region { completer.region = region }
        completer.queryFragment = text
        wait(8) { asker.answer != nil }
        print("  [\(name)]\n      \(asker.answer ?? "(no answer)")")
        wait(1.3)
    }
}

let whole = [
    "Rua Garrett 73, 1200-203 Lisboa, PT", "Av. da Liberdade 210, 1250-147 Lisboa, PT",
    "Rua Direita 10, 2510-060 Óbidos, PT", "Rua da República, Ericeira, PT", "2655-250 Ericeira, PT",
]
print("\n\nLOOKUPS")
for text in whole {
    print("\n### \(text)")
    for (name, _, filter, region) in setups where ["A", "C", "D"].contains(name.prefix(1)) {
        let request = MKLocalSearch.Request()
        request.naturalLanguageQuery = text
        request.resultTypes = .address
        request.addressFilter = filter
        if let region { request.region = region }
        var answer: String?
        MKLocalSearch(request: request).start { response, error in
            if let error { answer = "error \((error as NSError).domain) \((error as NSError).code)"; return }
            answer = (response?.mapItems ?? []).prefix(3).map {
                let p = $0.placemark
                return [p.thoroughfare, p.subThoroughfare, p.postalCode, p.subLocality, p.locality,
                    p.subAdministrativeArea, p.administrativeArea, p.isoCountryCode]
                    .map { $0 ?? "-" }.joined(separator: " | ")
            }.joined(separator: "\n      ")
        }
        wait(10) { answer != nil }
        print("  [\(name)]\n      \(answer ?? "(no answer)")")
        wait(1.3)
    }
}
