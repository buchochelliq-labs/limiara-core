import UIKit
import XCTest

/// Photos and a signature on a record, found by the names VoiceOver reads
/// (ADR 0055 §7). The local workspace "Photo check", with one photo in it,
/// was made by the debug build before this runs (`src/probe.rs`).
final class PhotosUITests: XCTestCase {
    private let app = XCUIApplication(bundleIdentifier: "app.limiara.shell")

    override func setUp() {
        super.setUp()
        continueAfterFailure = false
    }

    func testPhotosAndSignature() {
        app.launch()
        let menu = named("Open navigation", in: app.buttons)
        let all = starting("All features", in: app.buttons)
        let samples = starting("Samples", in: app.links)
        let sample = starting("First sample", in: app.links)
        mustBeDrawn("the app's first screen")
        tap("Open Photo check", until: menu.exists)
        mustBeDrawn("the workspace")
        // Made without an app of its own, so in "All features" only: the
        // menu offers that one, and its home lists every object.
        tap(menu, "Open navigation", scrolls: false, until: all.exists)
        tap(all, "All features", scrolls: false, until: samples.exists)
        tap(samples, "Samples", until: sample.exists)
        tap(sample, "First sample", until: thing("Photo 1 of 1").exists)

        // The library, which asks for no permission: the picker is there at once.
        mustBeDrawn("the record")
        tap("Choose photos", until: libraryPhotos.firstMatch.exists)
        mustBeDrawn("the photo picker")
        chooseOnePhoto()
        let count = photosOnRecord(moreThan: 1)
        see("Photo \(count) of \(count)")
        keepPicture("photos")

        tap("Photo \(count) of \(count)", until: thing("Remove photo \(count) of \(count)").exists)
        tap("Previous photo", scrolls: false, until: thing("Remove photo \(count - 1) of \(count)").exists)
        see("Next photo")
        see("Caption")
        keepPicture("one photo")
        let empty = thing("Signature area, empty")
        tap("Done", scrolls: false, until: !thing("Caption").exists)
        tap("Get signature", until: empty.exists)
        sign(empty)
        writeName("Ana Lima")
        keepPicture("signing")
        let signed = starting("Signature of Ana Lima, signed ", in: app.descendants(matching: .any))
        tap("Save signature", scrolls: false, until: signed.exists)
        see("Replace the signature of Ana Lima")
        see("Remove the signature of Ana Lima")
        keepPicture("signed")
    }

    // MARK: - The system's picker, which is another process shown over the app

    private var libraryPhotos: XCUIElementQuery {
        app.images.matching(NSPredicate(format: "label BEGINSWITH %@", "Photo,"))
    }

    /// Named "Add" by some systems and "Done" by others.
    private var confirming: XCUIElement {
        let add = app.buttons["Add"].firstMatch
        return add.exists ? add : app.buttons["Done"].firstMatch
    }

    private func canConfirm() -> Bool {
        let button = confirming
        return button.exists && button.isEnabled
    }

    /// The picker can show its photos before it takes a tap, and nothing
    /// tells: only its button does, once a photo is chosen. So each try is
    /// looked at, and the next one is another photo in another way.
    private func chooseOnePhoto() {
        if !becomes(slow, { self.confirming.exists }) { fail("the photo picker has no button to confirm with") }
        var chosen = false
        for attempt in 0..<8 where !chosen {
            // It explains itself over the photos, and they move as it goes.
            let explained = app.buttons["Close"].firstMatch
            if attempt > 0, explained.exists {
                press(explained)
                _ = becomes(5) { !explained.exists }
            }
            let every = libraryPhotos.allElementsBoundByIndex
            let free = every.filter { $0.isHittable }
            let photos = free.isEmpty ? every : free
            if photos.isEmpty { pause(1); continue }
            let photo = photos[attempt % photos.count]
            settle(photo)
            // Chosen meanwhile by a tap before: one more would be too many.
            if !canConfirm() {
                if attempt % 2 == 1, photo.isHittable { photo.tap() } else { press(photo) }
            }
            chosen = becomes(5) { self.canConfirm() }
        }
        if !chosen { fail("no tap chose a photo in the photo picker") }
        keepPicture("photo chosen")
        for _ in 0..<3 where libraryPhotos.firstMatch.exists {
            if canConfirm() { press(confirming) }
            if becomes(20, { !self.libraryPhotos.firstMatch.exists }) { return }
        }
        if libraryPhotos.firstMatch.exists { fail("the photo picker stayed after its button was pressed") }
    }

    /// How many photos the record has, once that is more than `before`: a tap
    /// the picker took late may have chosen a second one.
    private func photosOnRecord(moreThan before: Int) -> Int {
        let first = starting("Photo 1 of ", in: app.descendants(matching: .any))
        var count = 0
        let added = becomes(slow) {
            let last = first.exists ? first.label.split(separator: " ").last : nil
            count = last.flatMap { Int($0.filter { $0.isNumber }) } ?? 0
            return count > before
        }
        if !added { fail("the chosen photo is not on the record") }
        return count
    }

    // MARK: - The space to sign, where a drag to scroll would draw

    private func sign(_ empty: XCUIElement) {
        let signed = thing("Signature area, signed")
        for _ in 0..<3 where !signed.exists {
            if empty.exists {
                settle(empty)
                empty.coordinate(withNormalizedOffset: CGVector(dx: 0.2, dy: 0.4)).press(
                    forDuration: 0.1,
                    thenDragTo: empty.coordinate(withNormalizedOffset: CGVector(dx: 0.8, dy: 0.6)))
            }
            if signed.waitForExistence(timeout: 20) { return }
        }
        need(signed, "Signature area, signed", 1)
    }

    private func writeName(_ written: String) {
        let name = named("Name of the person signing", in: app.textFields)
        // No keyboard shows when the Mac's own is connected: then the second
        // tap was one for nothing, and the text says whether it was heard.
        for _ in 0..<2 where !app.keyboards.firstMatch.exists {
            tap(name, "Name of the person signing", scrolls: false)
            _ = app.keyboards.firstMatch.waitForExistence(timeout: 10)
        }
        name.typeText(written)
        if !becomes(20, { name.value as? String == written }) { fail("the name was not written as typed") }
        putKeyboardAway()
    }

    /// By its Return key, which in this field does nothing else.
    private func putKeyboardAway() {
        let keyboard = app.keyboards.firstMatch
        for _ in 0..<3 where keyboard.exists {
            // What a new simulator tells about its keyboard, over the keys.
            let introduction = app.buttons["Continue"].firstMatch
            if introduction.exists {
                press(introduction)
                _ = becomes(5) { !introduction.exists }
            }
            let key = keyboard.buttons.matching(NSPredicate(format: "label MATCHES[c] %@", "return|go|done")).firstMatch
            if key.exists { press(key) } else { app.typeText("\n") }
            if becomes(10, { !keyboard.exists }) { return }
        }
        if keyboard.exists { fail("the keyboard stayed over the buttons") }
    }

    // MARK: - Finding, waiting and tapping

    /// How long a slow simulator may take for what is certain to come.
    private let slow: TimeInterval = 90

    /// Whether `ready` holds within that time. It looks three times at
    /// least, since one look alone can take seconds.
    private func becomes(_ seconds: TimeInterval, _ ready: () -> Bool) -> Bool {
        let until = Date(timeIntervalSinceNow: seconds)
        var looks = 0
        while looks < 3 || Date() < until {
            if ready() { return true }
            looks += 1
            pause(0.3)
        }
        return false
    }

    /// A screen can be read by VoiceOver's names and still be drawn blank,
    /// and then iOS gives the picker no taps. So what is read is looked at as
    /// well, once a screen has come.
    private func mustBeDrawn(_ what: String) {
        if !becomes(30, { Self.isDrawn(XCUIScreen.main.screenshot().image) }) {
            fail("\(what) is there and drawn blank")
        }
    }

    /// Whether anything is drawn below the status bar: one pixel in a hundred
    /// is unlike the colour most of them have.
    private static func isDrawn(_ picture: UIImage) -> Bool {
        let (width, height) = (100, 200)
        guard let image = picture.cgImage,
            let canvas = CGContext(
                data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4,
                space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        else { return false }
        canvas.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
        guard let data = canvas.data else { return false }
        let pixels = data.bindMemory(to: UInt8.self, capacity: width * height * 4)
        // The rows start at the top; the status bar and the home indicator
        // are the system's, drawn whatever the app does.
        var counts: [Int: Int] = [:]
        for row in height / 10 ..< height * 9 / 10 {
            for column in 0 ..< width {
                let at = (row * width + column) * 4
                let shade = (Int(pixels[at]) >> 4) << 8 | (Int(pixels[at + 1]) >> 4) << 4 | Int(pixels[at + 2]) >> 4
                counts[shade, default: 0] += 1
            }
        }
        let all = counts.values.reduce(0, +)
        return all - (counts.values.max() ?? 0) > all / 100
    }

    /// A name as it is heard: the marks that keep a value's direction to
    /// itself (U+2066 to U+2069) are read by nobody, so they may be anywhere.
    private func pattern(_ name: String) -> String {
        let marks = "[\u{2066}-\u{2069}]*"
        return marks + name.map { NSRegularExpression.escapedPattern(for: String($0)) + marks }.joined()
    }

    private func named(_ name: String, in query: XCUIElementQuery) -> XCUIElement {
        query.matching(NSPredicate(format: "label MATCHES %@", pattern(name))).firstMatch
    }

    /// By how its name starts: a row's link or button reads its details too.
    private func starting(_ name: String, in query: XCUIElementQuery) -> XCUIElement {
        query.matching(NSPredicate(format: "label MATCHES %@", "(?s)" + pattern(name) + ".*")).firstMatch
    }

    private func thing(_ name: String) -> XCUIElement {
        named(name, in: app.descendants(matching: .any))
    }

    private func see(_ name: String) {
        need(thing(name), name, slow)
    }

    private func need(_ found: XCUIElement, _ name: String, _ timeout: TimeInterval) {
        if !found.waitForExistence(timeout: timeout) { fail("nothing is read as \"\(name)\"") }
    }

    private func tap(_ name: String, scrolls: Bool = true, until done: @autoclosure () -> Bool) {
        tap(thing(name), name, scrolls: scrolls, until: done())
    }

    /// Taps until `done` holds: a slow simulator can lose a tap. Again only
    /// while `found` can still be tapped, so that nothing gets one meant for
    /// what was there before.
    private func tap(
        _ found: XCUIElement, _ name: String, scrolls: Bool = true, until done: @autoclosure () -> Bool
    ) {
        tap(found, name, scrolls: scrolls)
        for _ in 0..<2 {
            if becomes(slow / 2, { done() }) { return }
            if found.exists, found.isEnabled, found.isHittable { tap(found, name, scrolls: scrolls) }
        }
        if !becomes(slow, { done() }) { fail("\"\(name)\" was tapped, and what it leads to did not come") }
    }

    /// Taps the middle of `found`. On a page (`scrolls`) it is first brought
    /// between the bars, which lie over the page: what is under one still
    /// counts as hittable, and the bar would get the tap.
    private func tap(_ found: XCUIElement, _ name: String, scrolls: Bool = true) {
        need(found, name, slow)
        if !becomes(slow, { found.isEnabled }) { fail("\"\(name)\" cannot be pressed") }
        settle(found)
        if scrolls {
            for _ in 0..<12 where !free().contains(found.frame.midY) { bring(found) }
            if !free().contains(found.frame.midY) { fail("\"\(name)\" stayed behind a bar or off the screen") }
        }
        press(found)
    }

    /// From under the header to above the tab bar, where the page has them.
    private func free() -> ClosedRange<CGFloat> {
        let window = app.frame
        let menu = named("Open navigation", in: app.buttons)
        let tab = named("Today", in: app.links)
        let top = menu.exists ? max(menu.frame.maxY, window.minY) : window.minY
        let bottom = tab.exists ? min(tab.frame.minY, window.maxY) : window.maxY
        // The header reaches a little below its button.
        return top + 20 ... max(top + 20, bottom - 20)
    }

    /// Drags the page by what is missing, a third of the screen at most.
    private func bring(_ found: XCUIElement) {
        let area = free()
        let middle = (area.lowerBound + area.upperBound) / 2
        let most = app.frame.height / 3
        let distance = min(max(middle - found.frame.midY, -most), most)
        let from = at(app.frame.midX, middle - distance / 2)
        from.press(forDuration: 0.05, thenDragTo: at(app.frame.midX, middle + distance / 2))
        settle(found)
    }

    /// Waits until it stands still: a page that scrolls, a screen that opens.
    private func settle(_ found: XCUIElement) {
        var last = found.frame
        for _ in 0..<20 {
            pause(0.3)
            let now = found.frame
            if now == last { return }
            last = now
        }
    }

    /// A tap where it is seen, as `tap()` scrolls by itself when in doubt.
    private func press(_ found: XCUIElement) {
        at(found.frame.midX, found.frame.midY).tap()
    }

    private func at(_ x: CGFloat, _ y: CGFloat) -> XCUICoordinate {
        app.coordinate(withNormalizedOffset: .zero)
            .withOffset(CGVector(dx: x - app.frame.minX, dy: y - app.frame.minY))
    }

    private func pause(_ seconds: TimeInterval) {
        RunLoop.current.run(until: Date(timeIntervalSinceNow: seconds))
    }

    private func fail(_ why: String) {
        keepPicture("failed: \(why)")
        XCTFail("\(why)\n\(app.debugDescription)")
    }

    private func keepPicture(_ name: String) {
        let picture = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        picture.name = name
        picture.lifetime = .keepAlways
        add(picture)
    }
}
