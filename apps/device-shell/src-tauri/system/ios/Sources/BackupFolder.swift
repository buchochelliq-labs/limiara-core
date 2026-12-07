import Foundation
import Tauri
import UIKit
import UniformTypeIdentifiers

class FolderWriteArgs: Decodable {
    let bookmark: String
    let path: String
    let name: String
}

class FolderDeleteArgs: Decodable {
    let bookmark: String
    let names: [String]
}

/// The folder a local workspace's automatic backups go to (ADR 0024,
/// "Automatic backups"). The member chooses it in the system's folder
/// picker; the app keeps only the bookmark this answers, and hands it
/// back for each write. This half only moves files: the Rust half decides
/// what is written, under which name, and what is deleted.
///
/// Answers never carry the system's error text, which can name paths: a
/// write or delete answers `gone`, `refused` or `failed` with a fixed
/// message.
final class BackupFolder: NSObject, UIDocumentPickerDelegate {
    /// The choice waiting for the member: one at a time.
    private var choosing: Invoke?
    /// Writes and deletes, one at a time and never on the main thread:
    /// file coordination can wait on a file provider.
    private let queue = DispatchQueue(label: "device.system.backup-folder")

    // MARK: Choosing

    /// Asks the member to choose a folder, and answers `chosen` with a
    /// bookmark to it (base64) and its name, `cancelled`, or
    /// `unavailable`.
    func choose(_ invoke: Invoke) {
        DispatchQueue.main.async {
            // One picker at a time: a second would sit on top of the first,
            // and a folder picked in the first would answer the second.
            if self.choosing != nil {
                invoke.resolve([
                    "outcome": "unavailable", "message": "the folder picker is already open",
                ])
                return
            }
            guard let presenter = FileSheets.presenter() else {
                invoke.resolve([
                    "outcome": "unavailable", "message": "the folder picker could not be shown",
                ])
                return
            }
            let picker: UIDocumentPickerViewController
            if #available(iOS 14.0, *) {
                picker = UIDocumentPickerViewController(forOpeningContentTypes: [UTType.folder])
            } else {
                picker = UIDocumentPickerViewController(documentTypes: ["public.folder"], in: .open)
            }
            picker.allowsMultipleSelection = false
            picker.delegate = self
            self.choosing = invoke
            presenter.present(picker, animated: true)
        }
    }

    func documentPicker(
        _ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]
    ) {
        guard let invoke = choosing else { return }
        choosing = nil
        guard let folder = urls.first else {
            invoke.resolve(["outcome": "cancelled"])
            return
        }
        // The picker grants access to the folder for now; the bookmark
        // keeps it across launches.
        let accessing = folder.startAccessingSecurityScopedResource()
        defer {
            if accessing { folder.stopAccessingSecurityScopedResource() }
        }
        guard let bookmark = Self.bookmark(folder) else {
            invoke.resolve([
                "outcome": "unavailable", "message": "the app could not keep access to that folder",
            ])
            return
        }
        invoke.resolve([
            "outcome": "chosen", "bookmark": bookmark.base64EncodedString(),
            "name": folder.lastPathComponent,
        ])
    }

    func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) {
        choosing?.resolve(["outcome": "cancelled"])
        choosing = nil
    }

    // MARK: Writing and deleting

    /// Copies the file at `path` into the folder as `<name>.partial`, then
    /// renames it to `name`, each step under file coordination, so a
    /// provider never uploads half a backup. Answers `written` with the
    /// folder's file names, and a refreshed bookmark when the old one was
    /// stale.
    func write(_ invoke: Invoke, _ args: FolderWriteArgs) {
        queue.async {
            invoke.resolve(Self.writing(args))
        }
    }

    /// Deletes the files `names` from the folder, each under file
    /// coordination. One already gone is not an error.
    func delete(_ invoke: Invoke, _ args: FolderDeleteArgs) {
        queue.async {
            invoke.resolve(Self.deleting(args))
        }
    }

    private static func writing(_ args: FolderWriteArgs) -> JsonObject {
        guard plain(args.name) else { return failed("not a file name") }
        let source = URL(fileURLWithPath: args.path)
        // Checked first: a missing source must not read as a missing folder,
        // which would turn backups off.
        guard FileManager.default.isReadableFile(atPath: source.path) else {
            return failed("the backup to copy is missing")
        }
        guard let resolved = resolve(args.bookmark) else { return ["outcome": "gone"] }
        let (folder, stale) = resolved
        guard folder.startAccessingSecurityScopedResource() else { return ["outcome": "gone"] }
        defer { folder.stopAccessingSecurityScopedResource() }

        let partial = folder.appendingPathComponent(args.name + ".partial")
        let final = folder.appendingPathComponent(args.name)
        let coordinator = NSFileCoordinator(filePresenter: nil)
        var coordinating: NSError?
        var failure: Error?
        coordinator.coordinate(writingItemAt: partial, options: .forReplacing, error: &coordinating)
        { url in
            do {
                if FileManager.default.fileExists(atPath: url.path) {
                    try FileManager.default.removeItem(at: url)
                }
                try FileManager.default.copyItem(at: source, to: url)
            } catch {
                failure = error
            }
        }
        if let error = failure ?? coordinating {
            removePartial(partial, coordinator)
            return problem(error)
        }
        coordinator.coordinate(
            writingItemAt: partial, options: .forMoving, writingItemAt: final,
            options: .forReplacing, error: &coordinating
        ) { from, to in
            do {
                if FileManager.default.fileExists(atPath: to.path) {
                    try FileManager.default.removeItem(at: to)
                }
                try FileManager.default.moveItem(at: from, to: to)
            } catch {
                failure = error
            }
        }
        if let error = failure ?? coordinating {
            removePartial(partial, coordinator)
            return problem(error)
        }
        var names: [String] = []
        coordinator.coordinate(
            readingItemAt: folder, options: .immediatelyAvailableMetadataOnly,
            error: &coordinating
        ) { url in
            do {
                names = try FileManager.default.contentsOfDirectory(atPath: url.path)
                    .map(Self.logicalName)
            } catch {
                failure = error
            }
        }
        if let error = failure ?? coordinating { return problem(error) }
        var answer: JsonObject = ["outcome": "written", "names": names]
        if stale, let refreshed = bookmark(folder) {
            answer["refreshed"] = refreshed.base64EncodedString()
        }
        return answer
    }

    private static func deleting(_ args: FolderDeleteArgs) -> JsonObject {
        guard let folder = resolve(args.bookmark)?.0 else { return ["outcome": "gone"] }
        guard folder.startAccessingSecurityScopedResource() else { return ["outcome": "gone"] }
        defer { folder.stopAccessingSecurityScopedResource() }
        let coordinator = NSFileCoordinator(filePresenter: nil)
        for name in args.names where plain(name) {
            // A backup iCloud has not downloaded is on disk as its
            // placeholder, `.<name>.icloud`: deleting it deletes the backup.
            for item in [name, "." + name + ".icloud"] {
                var coordinating: NSError?
                var failure: Error?
                coordinator.coordinate(
                    writingItemAt: folder.appendingPathComponent(item), options: .forDeleting,
                    error: &coordinating
                ) { url in
                    do {
                        try FileManager.default.removeItem(at: url)
                    } catch {
                        failure = error
                    }
                }
                if let error = failure ?? coordinating, !missing(error) {
                    return problem(error)
                }
            }
        }
        return ["outcome": "deleted"]
    }

    private static func removePartial(_ partial: URL, _ coordinator: NSFileCoordinator) {
        var ignored: NSError?
        coordinator.coordinate(writingItemAt: partial, options: .forDeleting, error: &ignored) {
            url in
            try? FileManager.default.removeItem(at: url)
        }
    }

    // MARK: Helpers

    /// A bookmark to `folder`, which the app can resolve after a restart.
    private static func bookmark(_ folder: URL) -> Data? {
        try? folder.bookmarkData(
            options: .minimalBookmark, includingResourceValuesForKeys: nil, relativeTo: nil)
    }

    /// The folder a bookmark names, and whether the bookmark is stale; nil
    /// when it no longer resolves.
    private static func resolve(_ bookmark: String) -> (URL, Bool)? {
        guard let data = Data(base64Encoded: bookmark), !data.isEmpty else { return nil }
        var stale = false
        guard
            let folder = try? URL(
                resolvingBookmarkData: data, options: [], relativeTo: nil,
                bookmarkDataIsStale: &stale)
        else {
            return nil
        }
        return (folder, stale)
    }

    /// The name a folder entry stands for: iCloud keeps a file it has not
    /// downloaded as `.<name>.icloud`, which stands for `<name>`.
    private static func logicalName(_ entry: String) -> String {
        guard entry.hasPrefix("."), entry.hasSuffix(".icloud") else { return entry }
        let inner = String(entry.dropFirst().dropLast(".icloud".count))
        return plain(inner) ? inner : entry
    }

    /// A plain file name: no separators, not hidden, no control characters.
    private static func plain(_ name: String) -> Bool {
        !name.isEmpty && !name.hasPrefix(".") && !name.contains("/") && !name.contains("\\")
            && !name.unicodeScalars.contains { CharacterSet.controlCharacters.contains($0) }
    }

    private static func missing(_ error: Error) -> Bool {
        let error = error as NSError
        return (error.domain == NSCocoaErrorDomain
            && (error.code == NSFileNoSuchFileError || error.code == NSFileReadNoSuchFileError))
            || (error.domain == NSPOSIXErrorDomain && error.code == Int(ENOENT))
    }

    private static func failed(_ message: String) -> JsonObject {
        ["outcome": "failed", "message": message]
    }

    /// The system's error as an outcome, without its text.
    private static func problem(_ error: Error) -> JsonObject {
        if missing(error) { return ["outcome": "gone"] }
        let error = error as NSError
        if error.domain == NSCocoaErrorDomain {
            switch error.code {
            case NSFileReadNoPermissionError, NSFileWriteNoPermissionError,
                NSFileWriteVolumeReadOnlyError:
                return ["outcome": "refused"]
            case NSFileWriteOutOfSpaceError:
                return failed("the folder's storage is full")
            default:
                break
            }
        }
        if error.domain == NSPOSIXErrorDomain {
            switch error.code {
            case Int(EACCES), Int(EPERM), Int(EROFS): return ["outcome": "refused"]
            case Int(ENOSPC): return failed("the folder's storage is full")
            default: break
            }
        }
        return failed("the folder could not be written")
    }
}
