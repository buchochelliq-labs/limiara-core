import Foundation
import MetricKit
import os

/// The category the app's action signposts use. MetricKit reports their
/// processor time, writes, memory and duration in its daily payloads.
let actionLog = MXMetricManager.makeLogHandle(category: "actions")

/// The signpost name for each action the app marks. `os_signpost` takes a
/// `StaticString`, so the names are fixed here; they match
/// `platform_device::marks::Action::name`, and the shell's tests check that
/// every action has its case. An unknown name is not marked.
func signpostName(_ action: String) -> StaticString? {
    switch action {
    case "sync_catch_up": return "sync_catch_up"
    case "sync_wake": return "sync_wake"
    case "sync_renew": return "sync_renew"
    case "sync_push": return "sync_push"
    case "sync_definitions": return "sync_definitions"
    case "sync_pull_change": return "sync_pull_change"
    case "local_create": return "local_create"
    case "local_open": return "local_open"
    case "local_delete": return "local_delete"
    case "lock": return "lock"
    case "unlock": return "unlock"
    case "record_save": return "record_save"
    case "record_read": return "record_read"
    case "record_list": return "record_list"
    case "history": return "history"
    case "search": return "search"
    case "query": return "query"
    case "other_read": return "other_read"
    case "other_write": return "other_write"
    case "energy_share": return "energy_share"
    default: return nil
    }
}

/// Begins or ends the signpost for one of the app's actions, so MetricKit
/// reports what it cost. The Rust half calls it directly, on the action's
/// own thread, at the moment the action begins and ends: MetricKit measures
/// between the two calls, so they cannot wait in a queue. `os_signpost` is
/// cheap and safe from any thread. `name` is `length` bytes of UTF-8, read
/// during the call only; an unknown name is not marked. `id` tells
/// overlapping actions apart.
@_cdecl("device_system_signpost")
public func deviceSystemSignpost(_ name: UnsafePointer<UInt8>?, _ length: UInt, _ begin: Bool, _ id: UInt64) {
    // Every action name is short; anything longer is not one.
    guard let name = name, length > 0, length <= 64 else { return }
    let action = String(decoding: UnsafeBufferPointer(start: name, count: Int(length)), as: UTF8.self)
    guard let signpost = signpostName(action) else { return }
    mxSignpost(begin ? .begin : .end, log: actionLog, name: signpost, signpostID: OSSignpostID(id == 0 ? 1 : id))
}

/// Keeps the MetricKit reports iOS delivers, at most once a day, for 30
/// days in the app's own container, excluded from iCloud and computer
/// backups. Nothing here leaves the phone on its own: the member may
/// export them, or share each day's summary (never the payload) with
/// their workspace in the app.
///
/// A daily metrics file holds the summary the app shows and the payload as
/// iOS sent it, for export: measurements, the app's version and the
/// phone's model and iOS version, never a workspace, record or person.
/// Diagnostics (iOS 14 and later) are kept as counts only: their payloads
/// can carry exception messages and call stacks, which are not stored.
final class EnergyReports: NSObject, MXMetricManagerSubscriber {
    static let keepDays = 30
    /// More files than a month of reports, so a burst of simulated
    /// payloads in development cannot grow without bound.
    static let keepFiles = 200
    private let directory: URL?
    private let queue = DispatchQueue(label: "device.system.energy")

    override init() {
        let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
        directory = support?.appendingPathComponent("energy", isDirectory: true)
        super.init()
        if var directory = directory {
            try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            // Set on every launch: a restore can lose it.
            var values = URLResourceValues()
            values.isExcludedFromBackup = true
            try? directory.setResourceValues(values)
        }
        queue.async { [weak self] in self?.prune() }
        MXMetricManager.shared.add(self)
    }

    deinit {
        MXMetricManager.shared.remove(self)
    }

    func didReceive(_ payloads: [MXMetricPayload]) {
        let stored = payloads.map { payload in
            (summary: Self.summary(payload), raw: payload.jsonRepresentation(), begin: payload.timeStampBegin)
        }
        queue.async { [weak self] in
            stored.forEach { self?.store(kind: "metrics", summary: $0.summary, raw: $0.raw, begin: $0.begin) }
            self?.prune()
        }
    }

    @available(iOS 14.0, *)
    func didReceive(_ payloads: [MXDiagnosticPayload]) {
        let stored = payloads.map { payload in
            (summary: Self.summary(payload), begin: payload.timeStampBegin)
        }
        queue.async { [weak self] in
            stored.forEach { self?.store(kind: "diagnostics", summary: $0.summary, raw: nil, begin: $0.begin) }
            self?.prune()
        }
    }

    /// The summaries kept, newest first.
    func summaries() -> [[String: Any]] {
        queue.sync { () -> [[String: Any]] in
            prune()
            return files().compactMap { url -> [String: Any]? in
                guard let data = try? Data(contentsOf: url),
                    let file = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                    let summary = file["summary"] as? [String: Any]
                else { return nil }
                return summary
            }
            .sorted { ($0["begin"] as? String ?? "") > ($1["begin"] as? String ?? "") }
        }
    }

    /// Writes every report kept, summary and MetricKit's own payload, to
    /// `url` as one JSON file, and answers how many it holds; nil when
    /// the file could not be written. On `queue`, so a payload arriving
    /// meanwhile waits rather than half appearing.
    func export(to url: URL) -> Int? {
        queue.sync { () -> Int? in
            prune()
            let reports = files().compactMap { url -> [String: Any]? in
                guard let data = try? Data(contentsOf: url),
                    let file = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                    let summary = file["summary"] as? [String: Any]
                else { return nil }
                // Only what this version reviewed: a key a later version
                // adds to the stored file does not reach the export on its own.
                var report: [String: Any] = ["summary": summary]
                if let raw = file["raw"] { report["raw"] = Self.trimmed(raw) }
                return report
            }
            .sorted {
                (($0["summary"] as? [String: Any])?["begin"] as? String ?? "")
                    > (($1["summary"] as? [String: Any])?["begin"] as? String ?? "")
            }
            let export: [String: Any] = [
                "format": 1,
                "exported_at": Self.iso.string(from: Date()),
                "keep_days": Self.keepDays,
                "reports": reports,
            ]
            guard JSONSerialization.isValidJSONObject(export),
                let data = try? JSONSerialization.data(withJSONObject: export, options: [.sortedKeys])
            else { return nil }
            do {
                try data.write(to: url, options: [.atomic, .completeFileProtection])
            } catch {
                return nil
            }
            return reports.count
        }
    }

    private func files() -> [URL] {
        guard let directory = directory else { return [] }
        let names = (try? FileManager.default.contentsOfDirectory(
            at: directory, includingPropertiesForKeys: [.creationDateKey])) ?? []
        return names.filter { $0.pathExtension == "json" }
    }

    /// iOS's payload without the metadata that says more about the member
    /// than about the app's battery use: their region format and the
    /// process's id.
    static func trimmed(_ raw: Any) -> Any {
        guard var payload = raw as? [String: Any] else { return raw }
        if var meta = payload["metaData"] as? [String: Any] {
            meta.removeValue(forKey: "regionFormat")
            meta.removeValue(forKey: "pid")
            payload["metaData"] = meta
        }
        return payload
    }

    private func store(kind: String, summary: [String: Any], raw: Data?, begin: Date) {
        guard let directory = directory else { return }
        var file: [String: Any] = ["summary": summary]
        if let raw = raw, let object = try? JSONSerialization.jsonObject(with: raw) {
            file["raw"] = Self.trimmed(object)
        }
        guard JSONSerialization.isValidJSONObject(file),
            let data = try? JSONSerialization.data(withJSONObject: file)
        else { return }
        let seconds = Int(exactly: begin.timeIntervalSince1970.rounded(.down)) ?? 0
        let name = "\(kind)-\(seconds)-\(UUID().uuidString).json"
        try? data.write(to: directory.appendingPathComponent(name), options: .atomic)
    }

    /// When a file's period began, from its name (`kind-seconds-uuid`):
    /// unlike its creation date, a restore does not reset it.
    private static func began(_ url: URL) -> Date? {
        let parts = url.deletingPathExtension().lastPathComponent.split(separator: "-")
        guard parts.count > 2, let seconds = Double(parts[1]) else { return nil }
        return Date(timeIntervalSince1970: seconds)
    }

    /// Removes files older than `keepDays`, or not named as this class
    /// names them, and the oldest beyond `keepFiles`. On `queue`.
    private func prune() {
        let cutoff = Date().addingTimeInterval(-Double(Self.keepDays) * 86_400)
        var kept: [(URL, Date)] = []
        for url in files() {
            guard let began = Self.began(url), began >= cutoff else {
                try? FileManager.default.removeItem(at: url)
                continue
            }
            kept.append((url, began))
        }
        if kept.count > Self.keepFiles {
            kept.sort { $0.1 > $1.1 }
            kept[Self.keepFiles...].forEach { try? FileManager.default.removeItem(at: $0.0) }
        }
    }

    private static let iso = ISO8601DateFormatter()

    /// The calendar day a period began on, in the phone's own calendar and
    /// its time zone now, as `yyyy-MM-dd`: the day a shared summary is
    /// filed under. A formatter per use, in the auto-updating zone, so a
    /// change of time zone while the app runs is never missed.
    private static func day(of date: Date) -> String {
        let formatter = DateFormatter()
        formatter.calendar = Calendar(identifier: .gregorian)
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.timeZone = TimeZone.autoupdatingCurrent
        formatter.dateFormat = "yyyy-MM-dd"
        return formatter.string(from: date)
    }

    /// The phone's model identifier, such as `iPhone16,1` (the kernel's
    /// `hw.machine`), never the name its owner gave it. The simulator
    /// reports the Mac's processor there, so it names the phone it
    /// simulates instead. iOS 2 and later.
    static let model: String = {
        #if targetEnvironment(simulator)
            if let simulated = ProcessInfo.processInfo.environment["SIMULATOR_MODEL_IDENTIFIER"] {
                return simulated
            }
        #endif
        var info = utsname()
        guard uname(&info) == 0 else { return "" }
        return withUnsafeBytes(of: &info.machine) { bytes in
            String(decoding: bytes.prefix(while: { $0 != 0 }), as: UTF8.self)
        }
    }()

    /// The iOS version, such as `18.2.1` (`operatingSystemVersion`, iOS 8
    /// and later).
    static let osVersion: String = {
        let version = ProcessInfo.processInfo.operatingSystemVersion
        return version.patchVersion == 0
            ? "\(version.majorVersion).\(version.minorVersion)"
            : "\(version.majorVersion).\(version.minorVersion).\(version.patchVersion)"
    }()

    /// The version number in what MetricKit says of the system, such as
    /// `18.2` from `iPhone OS 18.2 (22C152)`, written like `osVersion`, so
    /// one version is never counted as two. Nil when there is none.
    static func versionNumber(_ text: String) -> String? {
        for word in text.split(separator: " ") {
            let parts = word.split(separator: ".", omittingEmptySubsequences: false)
            guard parts.count >= 2,
                  parts.allSatisfy({ !$0.isEmpty && $0.allSatisfy(\.isASCII) && $0.allSatisfy(\.isNumber) })
            else { continue }
            let kept = parts.count == 3 && parts[2] == "0" ? parts.prefix(2) : parts.prefix(3)
            return kept.joined(separator: ".")
        }
        return nil
    }

    /// JSON cannot hold infinities or NaN: they read as 0.
    private static func finite(_ value: Double) -> Double {
        value.isFinite ? value : 0
    }

    private static func seconds(_ value: Measurement<UnitDuration>?) -> Double {
        finite(value?.converted(to: .seconds).value ?? 0)
    }

    private static func bytes(_ value: Measurement<UnitInformationStorage>?) -> Double {
        finite(value?.converted(to: .bytes).value ?? 0)
    }

    /// A duration histogram's buckets as they are: where each begins and
    /// ends, in seconds, and how many samples it holds. The Rust half
    /// averages them (`device_system::ActionReport`).
    private static func durations(_ histogram: MXHistogram<UnitDuration>?) -> [[String: Any]] {
        guard let histogram = histogram else { return [] }
        var buckets: [[String: Any]] = []
        for case let bucket as MXHistogramBucket<UnitDuration> in histogram.bucketEnumerator {
            buckets.append([
                "start_seconds": seconds(bucket.bucketStart),
                "end_seconds": seconds(bucket.bucketEnd),
                "count": max(bucket.bucketCount, 0),
            ])
        }
        return buckets
    }

    static func summary(_ payload: MXMetricPayload) -> [String: Any] {
        var actions: [[String: Any]] = []
        for metric in payload.signpostMetrics ?? [] where metric.signpostCategory == "actions" {
            let interval = metric.signpostIntervalData
            actions.append([
                "name": metric.signpostName,
                "count": metric.totalCount,
                "cpu_seconds": seconds(interval?.cumulativeCPUTime),
                "written_bytes": bytes(interval?.cumulativeLogicalWrites),
                "average_memory_bytes": bytes(interval?.averageMemory?.averageMeasurement),
                "durations": durations(interval?.histogrammedSignpostDuration),
            ])
        }
        let network = payload.networkTransferMetrics
        // The phone and iOS the period was measured on (`MXMetaData`, iOS
        // 13), or this phone's now when iOS did not say.
        let meta = payload.metaData
        return [
            "kind": "metrics",
            "begin": iso.string(from: payload.timeStampBegin),
            "end": iso.string(from: payload.timeStampEnd),
            "day": day(of: payload.timeStampBegin),
            "app_version": payload.latestApplicationVersion,
            "os_version": meta.flatMap { versionNumber($0.osVersion) } ?? osVersion,
            "model": meta?.deviceType ?? model,
            "cpu_seconds": seconds(payload.cpuMetrics?.cumulativeCPUTime),
            "gpu_seconds": seconds(payload.gpuMetrics?.cumulativeGPUTime),
            "foreground_seconds": seconds(payload.applicationTimeMetrics?.cumulativeForegroundTime),
            "background_seconds": seconds(payload.applicationTimeMetrics?.cumulativeBackgroundTime),
            "written_bytes": bytes(payload.diskIOMetrics?.cumulativeLogicalWrites),
            "wifi_up_bytes": bytes(network?.cumulativeWifiUpload),
            "wifi_down_bytes": bytes(network?.cumulativeWifiDownload),
            "cellular_up_bytes": bytes(network?.cumulativeCellularUpload),
            "cellular_down_bytes": bytes(network?.cumulativeCellularDownload),
            "actions": actions,
        ]
    }

    @available(iOS 14.0, *)
    static func summary(_ payload: MXDiagnosticPayload) -> [String: Any] {
        [
            "kind": "diagnostics",
            "begin": iso.string(from: payload.timeStampBegin),
            "end": iso.string(from: payload.timeStampEnd),
            "cpu_exceptions": payload.cpuExceptionDiagnostics?.count ?? 0,
            "disk_write_exceptions": payload.diskWriteExceptionDiagnostics?.count ?? 0,
            "hangs": payload.hangDiagnostics?.count ?? 0,
            "crashes": payload.crashDiagnostics?.count ?? 0,
        ]
    }
}
