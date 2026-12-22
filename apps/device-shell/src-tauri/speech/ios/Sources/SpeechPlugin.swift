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
/// Listening ends when the shell asks it to stop (the member's Done),
/// after two seconds of silence once the member has spoken, after eight
/// seconds if they say nothing, or after one minute.
class SpeechPlugin: Plugin {
    /// Silence, once something was heard, that ends the listen.
    private static let silence: TimeInterval = 2
    /// How long to wait for the member to start speaking.
    private static let firstWords: TimeInterval = 8
    /// The longest listen.
    private static let longest: TimeInterval = 60

    private var invoke: Invoke?
    private var engine: AVAudioEngine?
    private var request: SFSpeechAudioBufferRecognitionRequest?
    private var task: SFSpeechRecognitionTask?
    private var quiet: Timer?
    private var limit: Timer?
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
    /// `{"outcome": "denied"}` or `{"outcome": "unavailable"}`.
    @objc public func listen(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(LanguageArgs.self)
        DispatchQueue.main.async {
            // A listen left under way is answered first, with what it heard.
            self.finish()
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

    /// Stops the listen under way, which answers what it heard.
    @objc public func stop(_ invoke: Invoke) {
        DispatchQueue.main.async {
            self.finish()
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
        task = recognizer.recognitionTask(with: request) { [weak self] result, error in
            DispatchQueue.main.async {
                guard let self = self, self.request === request else { return }
                if let result = result {
                    self.heard = result.bestTranscription.formattedString
                    self.wait(SpeechPlugin.silence)
                    if result.isFinal { self.finish() }
                } else if error != nil {
                    self.finish()
                }
            }
        }
        wait(SpeechPlugin.firstWords)
        limit = Timer.scheduledTimer(withTimeInterval: SpeechPlugin.longest, repeats: false) { [weak self] _ in
            self?.finish()
        }
    }

    /// Ends the listen after `seconds` with nothing new heard.
    private func wait(_ seconds: TimeInterval) {
        quiet?.invalidate()
        quiet = Timer.scheduledTimer(withTimeInterval: seconds, repeats: false) { [weak self] _ in
            self?.finish()
        }
    }

    /// Stops listening, lets the recording go and answers what was heard.
    private func finish() {
        quiet?.invalidate()
        limit?.invalidate()
        quiet = nil
        limit = nil
        if let engine = engine {
            engine.stop()
            engine.inputNode.removeTap(onBus: 0)
        }
        request?.endAudio()
        task?.cancel()
        engine = nil
        request = nil
        task = nil
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
        let waiting = invoke
        invoke = nil
        let transcript = heard
        heard = ""
        waiting?.resolve(["outcome": "heard", "transcript": transcript])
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
