import UIKit
import XCTest

/// Light and dark, chosen in Settings, leave the app drawn (ADR 0047 §7).
/// The page alone cannot tell: it can be there, and be read by VoiceOver,
/// under a window that hides it. So these tests look at the screen.
final class AppearanceUITests: XCTestCase {
    private let app = XCUIApplication(bundleIdentifier: "app.limiara.shell")

    override func setUp() {
        super.setUp()
        continueAfterFailure = false
    }

    func testChangingTheAppearanceLeavesTheAppDrawn() {
        app.launch()
        // Once a keyboard has shown, iOS keeps a clear window over the app:
        // the one that hid everything when it was painted. The keyboard itself
        // is not asserted, since none shows while the Mac's own is connected.
        // The test then relies on that window all the same: being driven by a
        // UI test was seen to bring it without any typing.
        let address = app.textFields.firstMatch
        need(address, "Workspace address")
        press(address)
        pause(2)
        let menu = named("Open navigation")
        tap("Explore a demonstration workspace", until: menu)
        mustBeDrawn("the workspace", dark: nil)
        tap("Open navigation", until: named("Settings"))
        // By how it starts: a link in Settings reads its description too.
        tap("Settings", until: starting("Appearance"))
        scroll(to: starting("Appearance"), "Appearance")
        press(starting("Appearance"))
        need(named("Dark"), "Dark")
        for (mode, dark) in [("Dark", true), ("Light", false), ("Dark", true)] {
            scroll(to: named(mode), mode)
            press(named(mode))
            mustBeDrawn("Settings, after choosing \(mode)", dark: dark)
            keepPicture("after choosing \(mode)")
        }
        // The window behind the page changes a little after the page does.
        pause(3)
        mustBeDrawn("Settings, a while after the last change", dark: true)
    }

    // MARK: - What the screen shows

    /// Waits until the app is in front and something is drawn, on a dark or a
    /// light ground if asked.
    private func mustBeDrawn(_ what: String, dark: Bool?) {
        for _ in 0..<60 {
            if app.state == .runningForeground, let ground = Self.groundIsDark(XCUIScreen.main.screenshot().image),
                dark == nil || ground == dark
            { return }
            pause(0.5)
        }
        if app.state != .runningForeground { fail("\(what): the app is no longer in front") }
        fail("\(what): the screen is blank or not in its colours")
    }

    /// Whether the colour most of the screen has, below the status bar, is a
    /// dark one; nil when fewer than one pixel in a hundred is unlike it:
    /// nothing is drawn.
    private static func groundIsDark(_ picture: UIImage) -> Bool? {
        let (width, height) = (100, 200)
        guard let image = picture.cgImage,
            let canvas = CGContext(
                data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4,
                space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        else { return nil }
        canvas.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
        guard let data = canvas.data else { return nil }
        let pixels = data.bindMemory(to: UInt8.self, capacity: width * height * 4)
        var counts: [Int: Int] = [:]
        for row in height / 10 ..< height * 9 / 10 {
            for column in 0 ..< width {
                let at = (row * width + column) * 4
                let shade = (Int(pixels[at]) >> 4) << 8 | (Int(pixels[at + 1]) >> 4) << 4 | Int(pixels[at + 2]) >> 4
                counts[shade, default: 0] += 1
            }
        }
        let all = counts.values.reduce(0, +)
        guard let most = counts.max(by: { $0.value < $1.value }), all - most.value > all / 100 else { return nil }
        let light = (most.key >> 8) + (most.key >> 4 & 15) + (most.key & 15)
        return light < 22
    }

    // MARK: - Finding and tapping, by the names VoiceOver reads

    private func named(_ name: String) -> XCUIElement {
        app.descendants(matching: .any).matching(NSPredicate(format: "label == %@", name)).firstMatch
    }

    private func starting(_ name: String) -> XCUIElement {
        app.links.matching(NSPredicate(format: "label BEGINSWITH %@", name)).firstMatch
    }

    private func need(_ found: XCUIElement, _ name: String) {
        if !found.waitForExistence(timeout: 90) { fail("nothing is read as \"\(name)\"") }
    }

    /// Taps until `result` is there, since a slow simulator can lose a tap.
    private func tap(_ name: String, until result: XCUIElement) {
        let found = named(name)
        need(found, name)
        for _ in 0..<3 {
            if found.exists, found.isHittable { press(found) }
            if result.waitForExistence(timeout: 40) { return }
        }
        fail("\"\(name)\" was tapped, and what it leads to did not come")
    }

    /// Drags the page until `found` is in the middle of the screen, clear of
    /// the bars at its top and bottom.
    private func scroll(to found: XCUIElement, _ name: String) {
        need(found, name)
        let window = app.frame
        for _ in 0..<12 {
            let missing = window.midY - found.frame.midY
            if abs(missing) < window.height / 4 { return }
            let distance = min(max(missing, -window.height / 3), window.height / 3)
            at(window.midX, window.midY - distance / 2)
                .press(forDuration: 0.05, thenDragTo: at(window.midX, window.midY + distance / 2))
            pause(1)
        }
    }

    /// Where it is seen: `tap()` scrolls by itself when in doubt.
    private func press(_ found: XCUIElement) {
        at(found.frame.midX, found.frame.midY).tap()
    }

    private func at(_ x: CGFloat, _ y: CGFloat) -> XCUICoordinate {
        app.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: x, dy: y))
    }

    private func pause(_ seconds: TimeInterval) {
        RunLoop.current.run(until: Date(timeIntervalSinceNow: seconds))
    }

    private func keepPicture(_ name: String) {
        let picture = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        picture.name = name
        picture.lifetime = .keepAlways
        add(picture)
    }

    private func fail(_ why: String) {
        keepPicture("failed: \(why)")
        XCTFail("\(why)\n\(app.debugDescription)")
    }
}
