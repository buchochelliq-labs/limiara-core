import UIKit
import WebKit

/// SCRATCH ONLY: never merged. Runs what the script asks for in the page.
enum ScratchProbe {
    static weak var view: WKWebView?
    static let folder = FileManager.default.temporaryDirectory
    static func start() {
        Timer.scheduledTimer(withTimeInterval: 0.4, repeats: true) { _ in tick() }
    }
    static func say(_ text: String) {
        try? text.write(to: folder.appendingPathComponent("scratch.out"), atomically: true, encoding: .utf8)
    }
    static func take(_ name: String) -> String? {
        let url = folder.appendingPathComponent(name)
        guard let text = try? String(contentsOf: url, encoding: .utf8) else { return nil }
        try? FileManager.default.removeItem(at: url)
        return text
    }
    static func find(_ view: UIView) -> WKWebView? {
        if let web = view as? WKWebView { return web }
        for child in view.subviews { if let web = find(child) { return web } }
        return nil
    }
    static func tick() {
        let windows = UIApplication.shared.connectedScenes
            .compactMap { $0 as? UIWindowScene }.flatMap { $0.windows }
        if view == nil { view = windows.compactMap { find($0) }.first }
        guard let web = view else { return }
        if let always = try? String(contentsOf: folder.appendingPathComponent("scratch-always.js"), encoding: .utf8) {
            web.evaluateJavaScript(always, completionHandler: nil)
        }
        if let js = take("scratch.js") {
            web.callAsyncJavaScript(js, arguments: [:], in: nil, in: .page) { result in
                switch result {
                case .success(let value): say("ok: \(value)")
                case .failure(let error): say("error: \((error as NSError).userInfo)")
                }
            }
        }
        guard let command = take("scratch.cmd")?.trimmingCharacters(in: .whitespacesAndNewlines) else { return }
        switch command {
        case "tree":
            let all = windows.map { window -> String in
                let text = window.perform(NSSelectorFromString("recursiveDescription"))?.takeUnretainedValue() as? String
                return "\(window) presented: \(String(describing: window.rootViewController?.presentedViewController))\n\(text ?? "")"
            }
            say(all.joined(separator: "\n\n"))
        case "snapshot":
            web.takeSnapshot(with: nil) { image, error in
                try? image?.pngData()?.write(to: folder.appendingPathComponent("scratch.png"))
                say("snapshot \(String(describing: error))")
            }
        case "windows":
            say(windows.map { "\(type(of: $0)) level \($0.windowLevel.rawValue) hidden \($0.isHidden) alpha \($0.alpha) opaque \($0.isOpaque) touch \($0.isUserInteractionEnabled) root \(String(describing: $0.rootViewController.map { type(of: $0) })) bg \(String(describing: $0.backgroundColor.map { $0.resolvedColor(with: UITraitCollection.current).cgColor.components ?? [] }))" }.joined(separator: "\n"))
        case "unpaint":
            let others = windows.filter { $0.rootViewController.flatMap { find($0.view) } == nil }
            others.forEach { $0.backgroundColor = nil }
            say("unpainted \(others.count)")
        case "typing":
            let field = UITextField(frame: CGRect(x: 20, y: 60, width: 200, height: 40))
            windows.first?.addSubview(field)
            let had = field.becomeFirstResponder()
            DispatchQueue.main.asyncAfter(deadline: .now() + 3) {
                field.resignFirstResponder()
                field.removeFromSuperview()
                say("typed \(had)")
            }
        case "opaque":
            web.isOpaque = true
            say("opaque")
        case "dismiss":
            windows.first?.rootViewController?.dismiss(animated: false)
            say("dismissed")
        default: say("unknown \(command)")
        }
    }
}
