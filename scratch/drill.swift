import CoreLocation
import Foundation
import MapKit

// Can Apple Maps be walked from a town to its areas, streets and houses?
// Public places only. Never to merge.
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
    while Date() < end, !done() { RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.03)) }
}
func near(_ lat: Double, _ lon: Double, _ metres: Double) -> MKCoordinateRegion {
    MKCoordinateRegion(
        center: CLLocationCoordinate2D(latitude: lat, longitude: lon), latitudinalMeters: metres,
        longitudinalMeters: metres)
}
func suggest(_ text: String, _ region: MKCoordinateRegion, _ filter: MKAddressFilter? = nil) -> [String] {
    let completer = MKLocalSearchCompleter()
    let asker = Asker()
    completer.delegate = asker
    completer.resultTypes = .address
    completer.region = region
    completer.regionPriority = .required
    if let filter { completer.addressFilter = filter }
    completer.queryFragment = text
    wait(4) { asker.answer != nil }
    wait(0.5)
    return asker.answer ?? ["(no answer)"]
}
func parts(_ item: MKMapItem) -> String {
    let p = item.placemark
    return [p.subThoroughfare, p.thoroughfare, p.postalCode, p.subLocality, p.locality].map { $0 ?? "-" }
        .joined(separator: " | ")
}
func search(_ text: String, _ region: MKCoordinateRegion, _ filter: MKAddressFilter? = nil) -> [String] {
    let request = MKLocalSearch.Request()
    request.naturalLanguageQuery = text
    request.resultTypes = .address
    request.region = region
    request.regionPriority = .required
    if let filter { request.addressFilter = filter }
    var answer: [String]?
    MKLocalSearch(request: request).start { response, error in
        answer = (response?.mapItems ?? []).map(parts)
        if let error, response == nil { answer = ["error \((error as NSError).domain) \((error as NSError).code)"] }
    }
    wait(8) { answer != nil }
    wait(0.8)
    return answer ?? ["(no answer)"]
}
func show(_ name: String, _ found: [String], _ most: Int = 15) {
    print("  [\(name)] \(found.count): \(found.prefix(most).joined(separator: " ; "))")
}
struct Town { let name: String; let wide: MKCoordinateRegion; let area: String; let small: MKCoordinateRegion; let postcodes: [String]; let street: String; let centre: CLLocationCoordinate2D }
let towns = [
    Town(name: "Manchester", wide: near(53.48, -2.24, 40_000), area: "Heaton Moor, Stockport", small: near(53.4180, -2.1860, 2_000),
        postcodes: ["SK4", "SK4 4", "SK4 4HY"], street: "Heaton Moor Road", centre: .init(latitude: 53.4180, longitude: -2.1860)),
    Town(name: "Lisboa", wide: near(38.74, -9.15, 25_000), area: "Chiado, Lisboa", small: near(38.7107, -9.1410, 1_000),
        postcodes: ["1200", "1200-203"], street: "Rua Garrett", centre: .init(latitude: 38.7107, longitude: -9.1410)),
]
let started = Date()
for town in towns {
    print("\n##### \(town.name)")
    print("AREAS, asked with nothing or little typed")
    for (name, filter) in [("towns", MKAddressFilter(including: .locality)), ("areas", MKAddressFilter(including: .subLocality))] {
        for text in ["", " ", "a", "s", "h", town.name] { show("\(name) '\(text)'", suggest(text, town.wide, filter)) }
        for text in [town.name, "areas in \(town.name)"] { show("search \(name) '\(text)'", search(text, town.wide, filter)) }
    }
    print("STREETS of \(town.area)")
    var streets = Set<String>()
    var full = 0
    for letter in "abcdefghijklmnopqrstuvwxyz" {
        let found = suggest(String(letter), town.small)
        if found.count >= 15 { full += 1 }
        streets.formUnion(found)
        if "ahmr".contains(letter) { show("'\(letter)'", found) }
    }
    print("  26 letters: \(streets.count) different answers, \(full) letters gave 15 or more")
    show("all", streets.sorted(), 80)
    for text in ["streets", "road", "rua", town.area] { show("search '\(text)'", search(text, town.small)) }
    print("POSTCODE")
    for text in town.postcodes {
        show("suggest \(text)", suggest(text, town.wide))
        show("search \(text)", search(text, town.wide))
    }
    print("HOUSES of \(town.street)")
    show("street only", suggest(town.street, town.small))
    var houses = Set<String>()
    let first = town.name == "Manchester"
    for number in 1...30 {
        let found = suggest(first ? "\(number) \(town.street)" : "\(town.street) \(number)", town.small)
        let right = found.filter { $0.contains(town.street) && $0.split(whereSeparator: { !$0.isNumber }).first.map { Int($0) == number } == true }
        if !right.isEmpty { houses.insert("\(number)") }
        if number < 4 { show("number \(number)", found, 5) }
    }
    print("  of numbers 1 to 30, suggested: \(houses.compactMap { Int($0) }.sorted())")
    print("WHAT IS AT A POINT, 6 by 6 points 25 m apart")
    var at = Set<String>()
    var most = 0
    for row in 0..<6 {
        for column in 0..<6 {
            let point = CLLocation(
                latitude: town.centre.latitude + Double(row) * 0.000225,
                longitude: town.centre.longitude + Double(column) * 0.00035)
            var answer: [String]?
            if #available(macOS 26.0, *), let request = MKReverseGeocodingRequest(location: point) {
                request.getMapItems { items, error in
                    answer = (items ?? []).map(parts)
                    if let error, items == nil { answer = ["error \((error as NSError).domain) \((error as NSError).code)"] }
                }
            }
            wait(5) { answer != nil }
            most = max(most, answer?.count ?? 0)
            at.formUnion(answer ?? [])
            wait(0.4)
        }
    }
    print("  36 questions: at most \(most) address for each, \(at.count) different")
    show("all", at.sorted(), 40)
    print("  \(Int(Date().timeIntervalSince(started))) s so far")
}
