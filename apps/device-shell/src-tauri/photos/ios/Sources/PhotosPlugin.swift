import AVFoundation
import ImageIO
import PhotosUI
import Tauri
import UIKit

/// How many photos the member may choose, set by the shell.
class ChooseArgs: Decodable {
    let limit: Int
}

/// The phone's camera and photo picker for the shell (ADR 0055 §7).
///
/// - `available`: whether there is a camera and a picker here. An iPhone
///   only, for now. It asks the member nothing.
/// - `take`: the system's camera screen, for one photo. The camera's
///   permission is asked for the first time, and never otherwise.
/// - `choose`: the system's photo picker, which runs apart from the app and
///   needs no permission. `next` then hands over the chosen photos, one at a
///   time, and `finish` lets go of the rest.
///
/// Every photo is read by the system's own decoder, under limits taken from
/// its header first, and only a smaller copy, drawn again, is handed over.
/// The original is not kept and never added to the phone's library. The
/// picker hands it over as a file: that copy is protected, read once and
/// deleted, and the shell clears what an app that ended before that left.
/// The native half is thin: it names no
/// record, and the shell (`src/images.rs`) checks and rewrites the copy.
///
/// The deployment target is iOS 14, where the picker appeared; the package
/// is built for iOS 13 as the others are, so its uses are guarded.
class PhotosPlugin: Plugin, UIImagePickerControllerDelegate, UINavigationControllerDelegate,
    UIAdaptivePresentationControllerDelegate {
    /// The screen waiting for the member: one at a time.
    private var waiting: Answer?
    /// The photos chosen and not handed over yet.
    private var chosen: [NSItemProvider] = []
    /// Decoding, one photo at a time.
    private let work = DispatchQueue(label: "device-photos", qos: .userInitiated)

    @objc public func available(_ invoke: Invoke) {
        DispatchQueue.main.async {
            invoke.resolve([
                "camera": PhotosPlugin.hasCamera(),
                "library": PhotosPlugin.hasLibrary(),
            ])
        }
    }

    // MARK: - The camera

    @objc public func take(_ invoke: Invoke) {
        let answer = Answer(invoke)
        #if DEBUG && targetEnvironment(simulator)
            work.async {
                guard let photo = SamplePhoto.make() else {
                    answer.reject("the sample photo could not be made")
                    return
                }
                answer.give(Reduced.read(photo))
            }
        #else
            DispatchQueue.main.async {
                guard PhotosPlugin.hasCamera() else {
                    answer.give(["outcome": "unavailable"])
                    return
                }
                switch AVCaptureDevice.authorizationStatus(for: .video) {
                case .authorized:
                    self.showCamera(answer)
                case .notDetermined:
                    AVCaptureDevice.requestAccess(for: .video) { granted in
                        DispatchQueue.main.async {
                            if granted {
                                self.showCamera(answer)
                            } else {
                                answer.give(["outcome": "denied"])
                            }
                        }
                    }
                case .restricted:
                    // A rule on the phone, not the member's own choice.
                    answer.give(["outcome": "restricted"])
                default:
                    answer.give(["outcome": "denied"])
                }
            }
        #endif
    }

    private func showCamera(_ answer: Answer) {
        let camera = UIImagePickerController()
        camera.sourceType = .camera
        // Photos only: no video, and no Live Photo.
        camera.mediaTypes = ["public.image"]
        camera.cameraCaptureMode = .photo
        camera.allowsEditing = false
        camera.delegate = self
        show(camera, for: answer)
    }

    func imagePickerController(
        _ picker: UIImagePickerController,
        didFinishPickingMediaWithInfo info: [UIImagePickerController.InfoKey: Any]
    ) {
        picker.dismiss(animated: true)
        guard let answer = waiting else { return }
        waiting = nil
        guard let image = info[.originalImage] as? UIImage else {
            answer.give(["outcome": "not_an_image"])
            return
        }
        work.async { answer.give(Reduced.draw(image)) }
    }

    func imagePickerControllerDidCancel(_ picker: UIImagePickerController) {
        picker.dismiss(animated: true)
        cancelled()
    }

    // MARK: - The library

    @objc public func choose(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(ChooseArgs.self)
        let answer = Answer(invoke)
        DispatchQueue.main.async {
            guard PhotosPlugin.hasLibrary(), #available(iOS 14, *) else {
                answer.give(["outcome": "unavailable"])
                return
            }
            // Without a photo library: the app asks for no access, and sees
            // only what is chosen.
            var configuration = PHPickerConfiguration()
            configuration.filter = .images
            configuration.selectionLimit = max(1, args.limit)
            // As it is stored: the picker need not make a copy of its own.
            configuration.preferredAssetRepresentationMode = .current
            let picker = PHPickerViewController(configuration: configuration)
            picker.delegate = self
            self.chosen = []
            self.show(picker, for: answer)
        }
    }

    @objc public func next(_ invoke: Invoke) {
        let answer = Answer(invoke)
        DispatchQueue.main.async {
            guard !self.chosen.isEmpty else {
                answer.give(["outcome": "done"])
                return
            }
            let provider = self.chosen.removeFirst()
            guard let type = Reduced.types.first(where: { kind in
                provider.registeredTypeIdentifiers.contains(kind)
            }) else {
                answer.give(["outcome": "not_an_image"])
                return
            }
            // The file is the picker's copy of the original, its place and
            // all, and stays the app's to delete.
            let fetching = provider.loadFileRepresentation(forTypeIdentifier: type) { url, _ in
                guard let url = url else {
                    answer.give(["outcome": "not_fetched"])
                    return
                }
                #if DEBUG && targetEnvironment(simulator)
                    // For the check in CI that the shell looks there.
                    try? url.deletingLastPathComponent().path.write(
                        to: FileManager.default.temporaryDirectory
                            .appendingPathComponent("device-photos.log"),
                        atomically: true, encoding: .utf8)
                #endif
                let copy = PhotosPlugin.takeOver(url)
                let outcome = self.work.sync { Reduced.read(copy) }
                try? FileManager.default.removeItem(at: copy)
                answer.give(outcome)
            }
            // One that iCloud does not hand over holds the others up no
            // longer than this. It always answers, whatever the progress
            // says: a handler that never comes would keep the picker shut.
            // Only the first answer counts.
            DispatchQueue.main.asyncAfter(deadline: .now() + 60) {
                fetching.cancel()
                answer.give(["outcome": "not_fetched"])
            }
        }
    }

    /// Moves the picker's copy to this plugin's own folder, under complete
    /// protection. Where that fails, it is read where it is.
    private static func takeOver(_ copy: URL) -> URL {
        let files = FileManager.default
        // The shell clears this folder, by this name (`src/photos.rs`).
        let folder = files.temporaryDirectory.appendingPathComponent(
            "device-photos", isDirectory: true)
        let own = folder.appendingPathComponent(UUID().uuidString)
        let complete: [FileAttributeKey: Any] = [.protectionKey: FileProtectionType.complete]
        do {
            try files.createDirectory(
                at: folder, withIntermediateDirectories: true, attributes: complete)
            try files.moveItem(at: copy, to: own)
        } catch {
            return copy
        }
        try? files.setAttributes(complete, ofItemAtPath: own.path)
        return own
    }

    @objc public func finish(_ invoke: Invoke) {
        DispatchQueue.main.async {
            self.chosen = []
            invoke.resolve()
        }
    }

    // MARK: - Showing one screen at a time

    /// The last screen may still be sliding away: `tries` more looks, a tenth
    /// of a second apart, before giving up.
    private func show(_ screen: UIViewController, for answer: Answer, tries: Int = 30) {
        // A screen left waiting is answered first, as cancelled.
        cancelled()
        guard let presenter = PhotosPlugin.presenter() else {
            guard tries > 0 else {
                answer.reject("no view to present the camera or the photos from")
                return
            }
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.1) {
                self.show(screen, for: answer, tries: tries - 1)
            }
            return
        }
        waiting = answer
        // Full screen: a swipe down cannot leave it unanswered.
        screen.modalPresentationStyle = .fullScreen
        screen.presentationController?.delegate = self
        presenter.present(screen, animated: true)
    }

    func presentationControllerDidDismiss(_ presentationController: UIPresentationController) {
        cancelled()
    }

    private func cancelled() {
        waiting?.give(["outcome": "cancelled"])
        waiting = nil
    }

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

    private static func hasCamera() -> Bool {
        #if DEBUG && targetEnvironment(simulator)
            return true
        #else
            return UIDevice.current.userInterfaceIdiom == .phone
                && UIImagePickerController.isSourceTypeAvailable(.camera)
        #endif
    }

    private static func hasLibrary() -> Bool {
        guard #available(iOS 14, *) else { return false }
        return UIDevice.current.userInterfaceIdiom == .phone
    }
}

@available(iOS 14, *)
extension PhotosPlugin: PHPickerViewControllerDelegate {
    func picker(_ picker: PHPickerViewController, didFinishPicking results: [PHPickerResult]) {
        picker.dismiss(animated: true)
        guard let answer = waiting else { return }
        waiting = nil
        guard !results.isEmpty else {
            answer.give(["outcome": "cancelled"])
            return
        }
        chosen = results.map { $0.itemProvider }
        answer.give(["outcome": "chosen", "count": results.count])
    }
}

/// An answer given once, whoever comes first.
private final class Answer {
    private let lock = NSLock()
    private var invoke: Invoke?

    init(_ invoke: Invoke) {
        self.invoke = invoke
    }

    func give(_ outcome: JsonObject) {
        once()?.resolve(outcome)
    }

    func reject(_ message: String) {
        once()?.reject(message)
    }

    private func once() -> Invoke? {
        lock.lock()
        defer { lock.unlock() }
        let unanswered = invoke
        invoke = nil
        return unanswered
    }
}

/// The smaller copy of a photo (ADR 0055 §6): 2048 pixels on the long edge
/// and never larger than it was, turned the right way up, in sRGB, as JPEG.
private enum Reduced {
    /// The kinds that are read, the first a photo offers being used. The
    /// system reads others too (a PDF, a camera's raw file): not here.
    static let types = [
        "public.heic", "public.heif", "public.jpeg", "public.png", "org.webmproject.webp",
    ]

    static let edge = 2048
    static let previewEdge = 320
    /// Looked at before anything is decoded.
    static let fileBytes = 100 * 1024 * 1024
    static let filePixels = 100_000_000
    static let copyBytes = 2 * 1024 * 1024
    static let previewBytes = 64 * 1024

    static func read(_ file: URL) -> JsonObject {
        guard let bytes = (try? file.resourceValues(forKeys: [.fileSizeKey]))?.fileSize else {
            return ["outcome": "not_fetched"]
        }
        guard bytes <= fileBytes else { return ["outcome": "too_large"] }
        // Not kept decoded: only the smaller image is ever made.
        let options = [kCGImageSourceShouldCache: false] as CFDictionary
        guard let source = CGImageSourceCreateWithURL(file as CFURL, options) else {
            return ["outcome": "not_an_image"]
        }
        return reduce(source)
    }

    static func read(_ data: Data) -> JsonObject {
        guard data.count <= fileBytes else { return ["outcome": "too_large"] }
        guard let source = CGImageSourceCreateWithData(data as CFData, nil) else {
            return ["outcome": "not_an_image"]
        }
        return reduce(source)
    }

    /// Makes the smaller image directly, so a large one is never held whole.
    private static func reduce(_ source: CGImageSource) -> JsonObject {
        // What the file is, whatever it was called.
        guard let type = CGImageSourceGetType(source) as String?, types.contains(type),
            let header = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
            let width = header[kCGImagePropertyPixelWidth] as? Int,
            let height = header[kCGImagePropertyPixelHeight] as? Int,
            width > 0, height > 0
        else {
            return ["outcome": "not_an_image"]
        }
        guard width <= filePixels, height <= filePixels, width * height <= filePixels else {
            return ["outcome": "too_large"]
        }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: min(edge, max(width, height)),
            kCGImageSourceShouldCacheImmediately: true,
        ]
        guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary)
        else {
            return ["outcome": "not_an_image"]
        }
        return draw(UIImage(cgImage: image))
    }

    /// Draws the picture alone on a new canvas, which takes none of its
    /// metadata along, and encodes it.
    static func draw(_ image: UIImage) -> JsonObject {
        let wide = image.size.width * image.scale
        let high = image.size.height * image.scale
        guard wide >= 1, high >= 1 else { return ["outcome": "not_an_image"] }
        guard wide * high <= CGFloat(filePixels) else { return ["outcome": "too_large"] }
        return autoreleasepool { () -> JsonObject in
            let copy = scaled(image, wide, high, to: edge)
            guard let jpeg = encoded(copy, [0.8, 0.6], within: copyBytes) else {
                return ["outcome": "too_large"]
            }
            let small = scaled(copy, copy.size.width, copy.size.height, to: previewEdge)
            guard let preview = encoded(small, [0.7, 0.5, 0.3], within: previewBytes) else {
                return ["outcome": "too_large"]
            }
            return [
                "outcome": "photo",
                "jpeg": jpeg.base64EncodedString(),
                "preview": preview.base64EncodedString(),
                "width": Int(copy.size.width),
                "height": Int(copy.size.height),
            ]
        }
    }

    private static func scaled(
        _ image: UIImage, _ wide: CGFloat, _ high: CGFloat, to edge: Int
    ) -> UIImage {
        let scale = min(1, CGFloat(edge) / max(wide, high))
        let size = CGSize(
            width: max(1, (wide * scale).rounded(.down)),
            height: max(1, (high * scale).rounded(.down))
        )
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        format.opaque = true
        // sRGB, whatever the photo was in.
        format.preferredRange = .standard
        return UIGraphicsImageRenderer(size: size, format: format).image { canvas in
            // What was see-through is white.
            UIColor.white.setFill()
            canvas.fill(CGRect(origin: .zero, size: size))
            image.draw(in: CGRect(origin: .zero, size: size))
        }
    }

    private static func encoded(
        _ image: UIImage, _ qualities: [CGFloat], within bytes: Int
    ) -> Data? {
        for quality in qualities {
            if let jpeg = image.jpegData(compressionQuality: quality), jpeg.count <= bytes {
                return jpeg
            }
        }
        return nil
    }
}

#if DEBUG && targetEnvironment(simulator)
    /// A simulator has no camera. Its debug builds take this instead: a photo
    /// of the size a phone makes, lying on its side, with a place, a camera
    /// and a comment, so the check in CI sees all of them gone.
    private enum SamplePhoto {
        static func make() -> Data? {
            let size = CGSize(width: 4032, height: 3024)
            let format = UIGraphicsImageRendererFormat()
            format.scale = 1
            format.opaque = true
            let picture = UIGraphicsImageRenderer(size: size, format: format).image { canvas in
                UIColor.systemTeal.setFill()
                canvas.fill(CGRect(origin: .zero, size: size))
                UIColor.systemOrange.setFill()
                canvas.fill(CGRect(x: 0, y: 0, width: size.width / 2, height: size.height / 2))
            }
            let data = NSMutableData()
            guard let image = picture.cgImage,
                let file = CGImageDestinationCreateWithData(
                    data, "public.jpeg" as CFString, 1, nil)
            else {
                return nil
            }
            let metadata: [CFString: Any] = [
                kCGImagePropertyOrientation: 6,
                kCGImagePropertyGPSDictionary: [
                    kCGImagePropertyGPSLatitude: 38.7,
                    kCGImagePropertyGPSLatitudeRef: "N",
                    kCGImagePropertyGPSLongitude: 9.1,
                    kCGImagePropertyGPSLongitudeRef: "W",
                ] as [CFString: Any],
                kCGImagePropertyTIFFDictionary:
                    [kCGImagePropertyTIFFMake: "SecretCamera"] as [CFString: Any],
                kCGImagePropertyExifDictionary:
                    [kCGImagePropertyExifUserComment: "secret"] as [CFString: Any],
            ]
            CGImageDestinationAddImage(file, image, metadata as CFDictionary)
            return CGImageDestinationFinalize(file) ? data as Data : nil
        }
    }
#endif

@_cdecl("init_plugin_device_photos")
func initPlugin() -> Plugin {
    return PhotosPlugin()
}
