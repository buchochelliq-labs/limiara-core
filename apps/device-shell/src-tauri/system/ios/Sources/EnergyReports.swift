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
    default: return nil
    }
}

/// Keeps the MetricKit reports iOS delivers, at most once a day, for 30
/// days in the app's own container. Each file holds a summary the app
/// shows and the payload as iOS sent it, for export. Nothing here leaves
/// the phone; sharing them is the member's choice, elsewhere.
///
/// The reports hold measurements and the app's version only: no workspace,
/// record or person. Diagnostic payloads (iOS 14 and later) can hold call
/// stacks of the app's own code.
final class EnergyReports: NSObject, MXMetricManagerSubscriber {
    static let keepDays = 30
    private let directory: URL?
    private let queue = DispatchQueue(label: "device.system.energy")

    override init() {
        let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
        directory = support?.appendingPathComponent("energy", isDirectory: true)
        super.init()
        if let directory = directory {
            try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        }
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
            (summary: Self.summary(payload), raw: payload.jsonRepresentation(), begin: payload.timeStampBegin)
        }
        queue.async { [weak self] in
            stored.forEach { self?.store(kind: "diagnostics", summary: $0.summary, raw: $0.raw, begin: $0.begin) }
            self?.prune()
        }
    }

    /// The summaries kept, newest first.
    func summaries() -> [[String: Any]] {
        queue.sync {
            files().compactMap { url -> [String: Any]? in
                guard let data = try? Data(contentsOf: url),
                    let file = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                    let summary = file["summary"] as? [String: Any]
                else { return nil }
                return summary
            }
            .sorted { ($0["begin"] as? String ?? "") > ($1["begin"] as? String ?? "") }
        }
    }

    private func files() -> [URL] {
        guard let directory = directory else { return [] }
        let names = (try? FileManager.default.contentsOfDirectory(
            at: directory, includingPropertiesForKeys: [.creationDateKey])) ?? []
        return names.filter { $0.pathExtension == "json" }
    }

    private func store(kind: String, summary: [String: Any], raw: Data, begin: Date) {
        guard let directory = directory else { return }
        let rawObject: Any = (try? JSONSerialization.jsonObject(with: raw)) ?? [String: Any]()
        let file: [String: Any] = ["summary": summary, "raw": rawObject]
        guard JSONSerialization.isValidJSONObject(file),
            let data = try? JSONSerialization.data(withJSONObject: file)
        else { return }
        let name = "\(kind)-\(Int(begin.timeIntervalSince1970))-\(UUID().uuidString).json"
        try? data.write(to: directory.appendingPathComponent(name), options: .atomic)
    }

    private func prune() {
        let cutoff = Date().addingTimeInterval(-Double(Self.keepDays) * 86_400)
        for url in files() {
            let created = (try? url.resourceValues(forKeys: [.creationDateKey]))?.creationDate
            if let created = created, created < cutoff {
                try? FileManager.default.removeItem(at: url)
            }
        }
    }

    private static let iso = ISO8601DateFormatter()

    private static func seconds(_ value: Measurement<UnitDuration>?) -> Double {
        value?.converted(to: .seconds).value ?? 0
    }

    private static func bytes(_ value: Measurement<UnitInformationStorage>?) -> Double {
        value?.converted(to: .bytes).value ?? 0
    }

    /// The mean of a duration histogram, from its buckets' midpoints.
    private static func averageSeconds(_ histogram: MXHistogram<UnitDuration>?) -> Double {
        guard let histogram = histogram, histogram.totalBucketCount > 0 else { return 0 }
        var total = 0.0
        for case let bucket as MXHistogramBucket<UnitDuration> in histogram.bucketEnumerator {
            let middle = (seconds(bucket.bucketStart) + seconds(bucket.bucketEnd)) / 2
            total += middle * Double(bucket.bucketCount)
        }
        return total / Double(histogram.totalBucketCount)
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
                "average_seconds": averageSeconds(interval?.histogrammedSignpostDuration),
            ])
        }
        let network = payload.networkTransferMetrics
        return [
            "kind": "metrics",
            "begin": iso.string(from: payload.timeStampBegin),
            "end": iso.string(from: payload.timeStampEnd),
            "app_version": payload.latestApplicationVersion,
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
