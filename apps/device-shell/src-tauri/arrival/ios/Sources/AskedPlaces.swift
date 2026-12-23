import Foundation

/// A place asked about, as it is kept: whether the phone has left its
/// circle since, and the end of the circle's window in seconds since the
/// Unix epoch, which the circle's identifier already carries. Never a
/// position, and never when the phone was there.
struct Remembered: Codable, Equatable {
    var left: Bool
    var until: Int
}

/// What this half remembers of the places it asked about, and the rule it
/// follows with it. It is `AskedPlaces` in the app's Rust
/// (`platform-device`, `arrival`) written again here, method for method:
/// this half does not call the Rust, since it must answer an entry and
/// record a leave when iOS wakes the app behind a locked phone, before the
/// app has anything open. The rule is tested there against a table of
/// cases (`crates/platform-device/tests/asked_places.json`); nothing runs
/// that table against this file yet, so a change to one is made to both.
///
/// It touches no file and reads no clock: `Kept` in `ArrivalPlugin.swift`
/// keeps it, and the plugin passes the time.
struct AskedPlaces: Equatable {
    /// The most places remembered at once: iOS's circles twice over.
    static let most = 40
    /// The least time between two questions about one place, in seconds.
    static let askAgainAfter = 5 * 60

    private(set) var places: [String: Remembered]

    init() {
        places = [:]
    }

    /// The memory as it was kept. Bytes that are not one read as nothing
    /// remembered. A field this does not know is ignored here, where the
    /// Rust refuses the whole memory: neither writes one.
    init(stored: Data) {
        places = (try? JSONDecoder().decode([String: Remembered].self, from: stored)) ?? [:]
    }

    /// The memory as it is kept: `{"<token>":{"left":false,"until":0}}`.
    func stored() -> Data? {
        return try? JSONEncoder().encode(places)
    }

    var isEmpty: Bool {
        return places.isEmpty
    }

    /// Whether the place of `token` was asked about and the phone has not
    /// left it since: the phone was inside its circle when last known.
    func inside(_ token: String) -> Bool {
        return places[token].map { !$0.left } ?? false
    }

    /// The places asked about that the phone is not known to have left:
    /// iOS is asked which side of each of their circles the phone is on.
    var unsure: [String] {
        return places.filter { !$0.value.left }.map { $0.key }.sorted()
    }

    /// The phone entered a circle at `now`. Answers whether the member is
    /// asked, and remembers that they were: inside the circle's window,
    /// the first time, or once the phone has left and come back after the
    /// circle's start, and not within `askAgainAfter` of `lastAsked`, the
    /// last question about it since this launch.
    mutating func enters(
        token: String, notBefore: Int, notAfter: Int, starts: Int, now: Int, lastAsked: Int?
    ) -> Bool {
        guard notBefore <= now, now <= notAfter else { return false }
        expire(now: now)
        if let before = places[token] {
            let spaced = lastAsked.map { now - $0 >= AskedPlaces.askAgainAfter } ?? true
            guard spaced, before.left, now >= starts else { return false }
        }
        // The place whose window ends first goes.
        while places.count >= AskedPlaces.most, places[token] == nil,
            let first = places.min(by: { ($0.value.until, $0.key) < ($1.value.until, $1.key) })?
                .key
        {
            places.removeValue(forKey: first)
        }
        places[token] = Remembered(left: false, until: notAfter)
        return true
    }

    /// The question for `token` could not be put to the member after all:
    /// the place reads as never asked about.
    mutating func notAsked(_ token: String) {
        places.removeValue(forKey: token)
    }

    /// The phone left the circle `token`, or iOS answered that it is
    /// outside it. Answers whether anything changed: only a place asked
    /// about remembers it, and only once.
    mutating func leaves(_ token: String) -> Bool {
        guard var place = places[token], !place.left else { return false }
        place.left = true
        places[token] = place
        return true
    }

    /// The app said what is watched, as each token's window end: a place
    /// no longer watched is forgotten, and the others end with their
    /// circle's window as it is now.
    mutating func watched(_ windows: [String: Int]) {
        var kept: [String: Remembered] = [:]
        for (token, place) in places {
            if let until = windows[token] {
                kept[token] = Remembered(left: place.left, until: until)
            }
        }
        places = kept
    }

    /// Forgets the places whose window was over at `now`.
    mutating func expire(now: Int) {
        places = places.filter { $0.value.until >= now }
    }
}
