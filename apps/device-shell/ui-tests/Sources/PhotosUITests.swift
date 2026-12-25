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
        tap("Open Photo check")
        // Made without an app of its own, so in "All features" only: the
        // menu offers that one, and its home lists every object.
        tap("Open navigation", scrolls: false)
        tap(starting("All features", in: app.buttons), "All features", scrolls: false)
        tap(starting("Samples", in: app.links), "Samples")
        tap(starting("First sample", in: app.links), "First sample")

        // The library, which asks for no permission: the picker is there at once.
        see("Photo 1 of 1")
        tap("Choose photos")
        chooseFirstPhoto()
        see("Photo 1 of 2", timeout: 90)
        see("Photo 2 of 2")
        keepPicture("photos")

        tap("Photo 2 of 2")
        see("Remove photo 2 of 2")
        tap("Previous photo", scrolls: false)
        see("Remove photo 1 of 2")
        see("Next photo")
        see("Caption")
        keepPicture("one photo")
        tap("Done", scrolls: false)

        tap("Get signature")
        let empty = see("Signature area, empty")
        empty.coordinate(withNormalizedOffset: CGVector(dx: 0.2, dy: 0.4))
            .press(forDuration: 0.1, thenDragTo: empty.coordinate(withNormalizedOffset: CGVector(dx: 0.8, dy: 0.6)))
        see("Signature area, signed")
        // Nothing here may scroll by a drag, which would draw on the area.
        let name = named("Name of the person signing", in: app.textFields)
        tap(name, "Name of the person signing", scrolls: false)
        name.typeText("Ana Lima")
        XCTAssertEqual(name.value as? String, "Ana Lima", "the name was not written as typed")
        putKeyboardAway()
        keepPicture("signing")
        tap("Save signature", scrolls: false)
        let signed = starting("Signature of Ana Lima, signed ", in: app.descendants(matching: .any))
        need(signed, "Signature of Ana Lima, signed …", 60)
        see("Replace the signature of Ana Lima")
        see("Remove the signature of Ana Lima")
        keepPicture("signed")
    }

    /// The system's picker, which is another process shown over the app.
    private func chooseFirstPhoto() {
        let photos = app.images.matching(NSPredicate(format: "label BEGINSWITH %@", "Photo,"))
        need(photos.firstMatch, "Photo, … in the photo picker", 60)
        settle(photos.firstMatch)
        let shown = photos.allElementsBoundByIndex.first { $0.isHittable } ?? photos.firstMatch
        press(shown)
        // Named "Add"; a system that calls it "Done" will do as well.
        let add = app.buttons["Add"].firstMatch
        let done = app.buttons["Done"].firstMatch
        let chosen = !add.waitForExistence(timeout: 20) && done.exists ? done : add
        tap(chosen, "Add", scrolls: false)
    }

    /// By its Return key, which in this field does nothing else. There is
    /// no keyboard on the screen when the Mac's own is connected.
    private func putKeyboardAway() {
        let keyboard = app.keyboards.firstMatch
        guard keyboard.waitForExistence(timeout: 3) else { return }
        // What a new simulator tells about its keyboard, over the keys.
        let introduction = app.buttons["Continue"].firstMatch
        if introduction.exists { press(introduction) }
        let key = keyboard.buttons.matching(NSPredicate(format: "label MATCHES[c] %@", "return|go|done")).firstMatch
        if key.waitForExistence(timeout: 3) { press(key) } else { app.typeText("\n") }
        for _ in 0..<20 where keyboard.exists { pause(0.25) }
        if keyboard.exists { fail("the keyboard stayed over the buttons") }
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

    @discardableResult
    private func see(_ name: String, timeout: TimeInterval = 40) -> XCUIElement {
        let found = named(name, in: app.descendants(matching: .any))
        need(found, name, timeout)
        return found
    }

    private func need(_ found: XCUIElement, _ name: String, _ timeout: TimeInterval) {
        if !found.waitForExistence(timeout: timeout) { fail("nothing is read as \"\(name)\"") }
    }

    private func tap(_ name: String, scrolls: Bool = true) {
        tap(named(name, in: app.descendants(matching: .any)), name, scrolls: scrolls)
    }

    /// Taps the middle of `found`. On a page (`scrolls`) it is first brought
    /// between the bars, which lie over the page: what is under one still
    /// counts as hittable, and the bar would get the tap.
    private func tap(_ found: XCUIElement, _ name: String, scrolls: Bool = true) {
        need(found, name, 40)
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
        keepPicture("failed")
        XCTFail("\(why)\n\(app.debugDescription)")
    }

    private func keepPicture(_ name: String) {
        let picture = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        picture.name = name
        picture.lifetime = .keepAlways
        add(picture)
    }
}
