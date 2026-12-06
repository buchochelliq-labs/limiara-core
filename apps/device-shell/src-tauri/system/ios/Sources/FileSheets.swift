import Tauri
import UIKit
import UniformTypeIdentifiers

/// The system's export sheet and file picker, for a local workspace's
/// manual exports and restore (ADR 0024, "Export to Files and backup to a
/// folder"). They only move files: the Rust half decides what is written,
/// and what a picked file is.
final class FileSheets: NSObject, UIDocumentPickerDelegate {
    /// The pick waiting for the member: one at a time.
    private var picking: Invoke?

    /// The view controller on top, to present from. None while it is
    /// appearing or going away: UIKit would drop a presentation then, and
    /// the call would never be answered.
    private static func presenter() -> UIViewController? {
        let windows = UIApplication.shared.connectedScenes
            .compactMap { $0 as? UIWindowScene }
            .flatMap { $0.windows }
        var top = (windows.first { $0.isKeyWindow } ?? windows.first)?.rootViewController
        while let presented = top?.presentedViewController {
            top = presented
        }
        guard let ready = top, !ready.isBeingDismissed, !ready.isBeingPresented else {
            return nil
        }
        return ready
    }

    /// Offers the file at `path` through the export sheet ("Save to
    /// Files", AirDrop and the like), and answers once it is closed:
    /// `shared`, `cancelled` or `unavailable`.
    func share(_ invoke: Invoke, path: String) {
        let url = URL(fileURLWithPath: path)
        DispatchQueue.main.async {
            guard FileManager.default.fileExists(atPath: path),
                let presenter = Self.presenter()
            else {
                invoke.resolve([
                    "outcome": "unavailable", "message": "the export sheet could not be shown",
                ])
                return
            }
            let sheet = UIActivityViewController(activityItems: [url], applicationActivities: nil)
            var answered = false
            sheet.completionWithItemsHandler = { _, completed, _, error in
                // Answered once: the shell deletes the file after.
                if answered { return }
                answered = true
                if completed {
                    invoke.resolve(["outcome": "shared"])
                } else if error != nil {
                    // The system's text can name paths: a fixed message.
                    invoke.resolve([
                        "outcome": "unavailable", "message": "the file could not be saved or sent",
                    ])
                } else {
                    invoke.resolve(["outcome": "cancelled"])
                }
            }
            if let popover = sheet.popoverPresentationController {
                // On an iPad the sheet is a popover, anchored mid-screen.
                popover.sourceView = presenter.view
                popover.sourceRect = CGRect(
                    x: presenter.view.bounds.midX, y: presenter.view.bounds.midY, width: 0,
                    height: 0)
                popover.permittedArrowDirections = []
            }
            presenter.present(sheet, animated: true)
        }
    }

    /// Asks the member to pick one file. The picker hands over a copy in
    /// the app's container (`picked` with its path), which the app
    /// deletes once done; the member's own file is only read.
    func pick(_ invoke: Invoke) {
        DispatchQueue.main.async {
            // A pick left waiting is answered first, as cancelled.
            self.picking?.resolve(["outcome": "cancelled"])
            self.picking = nil
            guard let presenter = Self.presenter() else {
                invoke.resolve([
                    "outcome": "unavailable", "message": "the file picker could not be shown",
                ])
                return
            }
            let picker: UIDocumentPickerViewController
            if #available(iOS 14.0, *) {
                picker = UIDocumentPickerViewController(
                    forOpeningContentTypes: [UTType.data], asCopy: true)
            } else {
                picker = UIDocumentPickerViewController(
                    documentTypes: ["public.data"], in: .import)
            }
            picker.allowsMultipleSelection = false
            picker.delegate = self
            self.picking = invoke
            presenter.present(picker, animated: true)
        }
    }

    func documentPicker(
        _ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]
    ) {
        guard let invoke = picking else { return }
        picking = nil
        if let url = urls.first {
            invoke.resolve(["outcome": "picked", "path": url.path])
        } else {
            invoke.resolve(["outcome": "cancelled"])
        }
    }

    func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) {
        picking?.resolve(["outcome": "cancelled"])
        picking = nil
    }
}
