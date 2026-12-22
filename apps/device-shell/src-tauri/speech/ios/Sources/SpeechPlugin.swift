import AVFoundation
import Speech
import Tauri

class LanguageArgs: Decodable {
    let language: String
}

/// Speech recognised on the phone, and only there (ADR 0051 §2): every
/// request requires on-device recognition, so nothing the member says
/// leaves the phone. The recording is never written: each buffer from the
/// microphone goes to the recogniser and is dropped.
///
/// The native half is thin: it says whether a language can be recognised
/// on the device, listens once and hands back the text, with no business
/// logic and no messages of its own. The shell (`src/speech.rs`) allows
/// one listen at a time and cleans the transcript.
///
/// Capture ends when the shell asks it to stop (the member's Done), after
/// two seconds of silence once the member has spoken, after eight seconds
/// if they say nothing, or after one minute. The listen then answers once
/// the recogniser has its final text, or after a second and a half.
class SpeechPlugin: Plugin {
    /// Silence, once something was heard, that ends the listen.
    private static let silence: TimeInterval = 2
    /// How long to wait for the member to start speaking.
    private static let firstWords: TimeInterval = 8
    /// The longest listen.
    private static let longest: TimeInterval = 60

    /// How long to wait for the recogniser's final text once capture ends.
    private static let finalText: TimeInterval = 1.5

    private var invoke: Invoke?
    private var engine: AVAudioEngine?
    private var request: SFSpeechAudioBufferRecognitionRequest?
    private var task: SFSpeechRecognitionTask?
    private var quiet: Timer?
    private var limit: Timer?
    private var fallback: Timer?
    /// Capture has ended and the recogniser is finishing the last words.
    private var ending = false
    private var heard = ""

    /// Whether the language can be recognised on this device. Asks the
    /// member nothing.
    @objc public func available(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(LanguageArgs.self)
        let recognizer = SFSpeechRecognizer(locale: Locale(identifier: args.language))
        invoke.resolve(["available": recognizer?.supportsOnDeviceRecognition ?? false])
    }

    /// Listens once: asks for speech recognition and the microphone the
    /// first time, then answers `{"outcome": "heard", "transcript": …}`,
    /// `{"outcome": "denied"}` or `{"outcome": "unavailable"}`, and rejects
    /// when the recogniser fails before hearing anything.
    @objc public func listen(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(LanguageArgs.self)
        DispatchQueue.main.async {
            // A listen left under way is answered first, with what it heard.
            self.complete(failure: nil)
            guard let recognizer = SFSpeechRecognizer(locale: Locale(identifier: args.language)),
                  recognizer.supportsOnDeviceRecognition else {
                invoke.resolve(["outcome": "unavailable"])
                return
            }
            self.invoke = invoke
            SpeechPlugin.allowRecognition { recognition in
                guard recognition else { self.deny(); return }
                SpeechPlugin.allowMicrophone { microphone in
                    guard microphone else { self.deny(); return }
                    self.start(recognizer)
                }
            }
        }
    }

    /// Done: capture ends, and the listen under way answers once the
    /// recogniser has its final text.
    @objc public func stop(_ invoke: Invoke) {
        DispatchQueue.main.async {
            self.endCapture()
            invoke.resolve()
        }
    }

    private func deny() {
        let waiting = invoke
        invoke = nil
        waiting?.resolve(["outcome": "denied"])
    }

    private func start(_ recognizer: SFSpeechRecognizer) {
        guard invoke != nil else { return }
        let session = AVAudioSession.sharedInstance()
        let request = SFSpeechAudioBufferRecognitionRequest()
        request.requiresOnDeviceRecognition = true
        request.shouldReportPartialResults = true
        if #available(iOS 16, *) {
            request.addsPunctuation = true
        }
        let engine = AVAudioEngine()
        do {
            try session.setCategory(.record, mode: .measurement, options: .duckOthers)
            try session.setActive(true, options: .notifyOthersOnDeactivation)
            let input = engine.inputNode
            input.installTap(onBus: 0, bufferSize: 1024, format: input.outputFormat(forBus: 0)) { buffer, _ in
                request.append(buffer)
            }
            engine.prepare()
            try engine.start()
        } catch {
            engine.inputNode.removeTap(onBus: 0)
            try? session.setActive(false, options: .notifyOthersOnDeactivation)
            let waiting = invoke
            invoke = nil
            waiting?.reject(error.localizedDescription)
            return
        }
        self.engine = engine
        self.request = request
        heard = ""
        ending = false
        task = recognizer.recognitionTask(with: request) { [weak self] result, error in
            DispatchQueue.main.async {
                guard let self = self, self.request === request else { return }
                if let result = result {
                    self.heard = result.bestTranscription.formattedString
                    if result.isFinal {
                        self.complete(failure: nil)
                        return
                    }
                    if !self.ending { self.wait(SpeechPlugin.silence) }
                }
                if let error = error {
                    // Once capture has ended, an error is how the recogniser
                    // says it heard nothing more; while capturing, it failed.
                    self.complete(failure: self.ending ? nil : error)
                }
            }
        }
        wait(SpeechPlugin.firstWords)
        limit = Timer.scheduledTimer(withTimeInterval: SpeechPlugin.longest, repeats: false) { [weak self] _ in
            self?.endCapture()
        }
    }

    /// Ends capture after `seconds` with nothing new heard.
    private func wait(_ seconds: TimeInterval) {
        quiet?.invalidate()
        quiet = Timer.scheduledTimer(withTimeInterval: seconds, repeats: false) { [weak self] _ in
            self?.endCapture()
        }
    }

    /// Stops the microphone and lets the recording go, then gives the
    /// recogniser a moment to finish the last words before answering.
    private func endCapture() {
        guard request != nil, !ending else { return }
        ending = true
        quiet?.invalidate()
        limit?.invalidate()
        quiet = nil
        limit = nil
        if let engine = engine {
            engine.stop()
            engine.inputNode.removeTap(onBus: 0)
        }
        engine = nil
        request?.endAudio()
        fallback = Timer.scheduledTimer(withTimeInterval: SpeechPlugin.finalText, repeats: false) { [weak self] _ in
            self?.complete(failure: nil)
        }
    }

    /// Ends the listen and answers: what was heard, or a rejection when the
    /// recogniser failed before hearing anything.
    private func complete(failure: Error?) {
        quiet?.invalidate()
        limit?.invalidate()
        fallback?.invalidate()
        quiet = nil
        limit = nil
        fallback = nil
        if let engine = engine {
            engine.stop()
            engine.inputNode.removeTap(onBus: 0)
        }
        engine = nil
        request?.endAudio()
        task?.cancel()
        request = nil
        task = nil
        ending = false
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
        let waiting = invoke
        invoke = nil
        let transcript = heard
        heard = ""
        if let failure = failure, transcript.isEmpty {
            waiting?.reject(failure.localizedDescription)
        } else {
            waiting?.resolve(["outcome": "heard", "transcript": transcript])
        }
    }

    /// Speech recognition: asked once, with `NSSpeechRecognitionUsageDescription`.
    private static func allowRecognition(_ answer: @escaping (Bool) -> Void) {
        switch SFSpeechRecognizer.authorizationStatus() {
        case .authorized:
            answer(true)
        case .notDetermined:
            SFSpeechRecognizer.requestAuthorization { status in
                DispatchQueue.main.async { answer(status == .authorized) }
            }
        default:
            answer(false)
        }
    }

    /// The microphone: asked once, with `NSMicrophoneUsageDescription`.
    private static func allowMicrophone(_ answer: @escaping (Bool) -> Void) {
        let reply: (Bool) -> Void = { granted in
            DispatchQueue.main.async { answer(granted) }
        }
        if #available(iOS 17, *) {
            AVAudioApplication.requestRecordPermission(completionHandler: reply)
        } else {
            AVAudioSession.sharedInstance().requestRecordPermission(reply)
        }
    }
}

@_cdecl("init_plugin_device_speech")
func initPlugin() -> Plugin {
    return SpeechPlugin()
}
