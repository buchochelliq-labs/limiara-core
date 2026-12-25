import Tauri
import UIKit
import WebKit

/// The colours the native parts draw with, in one mode.
class ChromeColours: Decodable {
    let canvas: String
    let primary: String
}

/// The member's appearance as the shell checked it (ADR 0047 §7): a mode
/// and four `#rrggbb` colours, nothing else.
class AppearanceArgs: Decodable {
    let mode: String
    let light: ChromeColours
    let dark: ChromeColours
}

/// The app's windows follow the member's theme: the light or dark style
/// (the status bar, the keyboard and system sheets), the background behind
/// the page, so nothing flashes white before it paints, and the accent of
/// system sheets. The page draws everything else.
enum NativeChrome {
    /// A colour from `#rrggbb`; anything else is nil. The Rust half
    /// checked it already: this is a second look, not the only one.
    static func colour(_ hex: String) -> UIColor? {
        guard hex.count == 7, hex.first == "#",
            hex.dropFirst().allSatisfy(\.isHexDigit),
            let value = UInt32(hex.dropFirst(), radix: 16)
        else { return nil }
        return UIColor(
            red: CGFloat((value >> 16) & 0xff) / 255,
            green: CGFloat((value >> 8) & 0xff) / 255,
            blue: CGFloat(value & 0xff) / 255,
            alpha: 1)
    }

    /// One colour by day and another at night, as the window's style says.
    static func dynamic(light: UIColor, dark: UIColor) -> UIColor {
        UIColor { traits in traits.userInterfaceStyle == .dark ? dark : light }
    }

    static func style(_ mode: String) -> UIUserInterfaceStyle? {
        switch mode {
        case "system": return .unspecified
        case "light": return .light
        case "dark": return .dark
        default: return nil
        }
    }

    /// Applies `args`: the style and the accent to every window, so that the
    /// keyboard and the edit menu, which iOS draws in its own, follow too, and
    /// the canvas only to the window that holds the page. Main thread only.
    /// Returns nil, or the code of what kept it from the page.
    static func apply(_ args: AppearanceArgs) -> String? {
        guard let style = style(args.mode),
            let lightCanvas = colour(args.light.canvas),
            let darkCanvas = colour(args.dark.canvas),
            let lightPrimary = colour(args.light.primary),
            let darkPrimary = colour(args.dark.primary)
        else { return "appearance_invalid" }
        let canvas = dynamic(light: lightCanvas, dark: darkCanvas)
        let primary = dynamic(light: lightPrimary, dark: darkPrimary)
        let windows = UIApplication.shared.connectedScenes
            .compactMap { $0 as? UIWindowScene }
            .flatMap { $0.windows }
        var held = false
        for window in windows {
            window.overrideUserInterfaceStyle = style
            window.tintColor = primary
            // Never the canvas on a window of iOS's own: once a keyboard has
            // shown, a clear one stays over the whole app
            // (UITextEffectsWindow), and painted it hides everything until
            // the app is closed. The root view is asked, not the window:
            // while a full-screen sheet is up, the page is in no window.
            guard let root = window.rootViewController?.viewIfLoaded else { continue }
            let pages = webViews(in: root)
            if pages.isEmpty { continue }
            held = true
            window.backgroundColor = canvas
            for webView in pages {
                // Transparent until the page paints, so the window's canvas
                // shows instead of white.
                webView.isOpaque = false
                webView.backgroundColor = canvas
                webView.scrollView.backgroundColor = canvas
            }
        }
        return held ? nil : "no_window"
    }

    private static func webViews(in view: UIView) -> [WKWebView] {
        if let webView = view as? WKWebView { return [webView] }
        return view.subviews.flatMap { webViews(in: $0) }
    }
}
