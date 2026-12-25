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
        // On the tab bar, or behind More when that is full.
        if !link("Samples").waitForExistence(timeout: 30) { tap("More") }
        follow("Samples")
        follow("First sample")

        // The library, which asks for no permission: the picker is there at once.
        see("Photo 1 of 1")
        tap("Choose photos")
        let first = app.images.matching(NSPredicate(format: "label BEGINSWITH %@", "Photo,")).firstMatch
        XCTAssertTrue(first.waitForExistence(timeout: 60), "the photo picker showed no photo")
        first.tap()
        tap("Add")
        see("Photo 1 of 2", timeout: 90)
        see("Photo 2 of 2")
        keepPicture("photos")

        tap("Photo 2 of 2")
        see("Remove photo 2 of 2")
        tap("Previous photo")
        see("Remove photo 1 of 2")
        see("Next photo")
        see("Caption")
        keepPicture("one photo")
        tap("Done")

        tap("Get signature")
        let empty = see("Signature area, empty")
        empty.coordinate(withNormalizedOffset: CGVector(dx: 0.2, dy: 0.4))
            .press(forDuration: 0.1, thenDragTo: empty.coordinate(withNormalizedOffset: CGVector(dx: 0.8, dy: 0.6)))
        see("Signature area, signed")
        let name = app.textFields["Name of the person signing"].firstMatch
        XCTAssertTrue(name.waitForExistence(timeout: 20), "there is nowhere to write a name")
        name.tap()
        name.typeText("Ana Lima\n")
        keepPicture("signing")
        // Return only put the keyboard away.
        tap("Save signature")
        let signed = app.descendants(matching: .any)
            .matching(NSPredicate(format: "label BEGINSWITH %@", "Signature of Ana Lima, signed ")).firstMatch
        XCTAssertTrue(signed.waitForExistence(timeout: 60), "the signature is not on the record")
        see("Replace the signature of Ana Lima")
        see("Remove the signature of Ana Lima")
        keepPicture("signed")
    }

    private func element(_ name: String) -> XCUIElement {
        app.descendants(matching: .any).matching(NSPredicate(format: "label == %@", name)).firstMatch
    }

    /// A link by how its name starts: one in a list reads its row as well.
    private func link(_ name: String) -> XCUIElement {
        app.links.matching(NSPredicate(format: "label BEGINSWITH %@", name)).firstMatch
    }

    private func follow(_ name: String) {
        let found = link(name)
        if !found.waitForExistence(timeout: 40) {
            keepPicture("without \(name)")
            XCTFail("no link is read as \"\(name)\"\n\(app.debugDescription)")
        }
        found.tap()
    }

    @discardableResult
    private func see(_ name: String, timeout: TimeInterval = 40) -> XCUIElement {
        let found = element(name)
        if !found.waitForExistence(timeout: timeout) {
            keepPicture("without \(name)")
            XCTFail("nothing is read as \"\(name)\"\n\(app.debugDescription)")
        }
        return found
    }

    private func tap(_ name: String) {
        let found = see(name)
        // Below the fold: bring it up first.
        for _ in 0..<6 where !found.isHittable { app.swipeUp() }
        found.tap()
    }

    private func keepPicture(_ name: String) {
        let picture = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        picture.name = name
        picture.lifetime = .keepAlways
        add(picture)
    }
}
