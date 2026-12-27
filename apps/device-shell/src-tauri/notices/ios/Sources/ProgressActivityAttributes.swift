// Compiled twice: into the app, by this plugin's package, and into the
// app's widget extension (apps/device-shell/src-tauri/activity-extension),
// which is added to the Xcode project by scripts/ios-activity-extension.sh.
// ActivityKit matches the two by this type's name and by how its content
// state is encoded, so this file is the only place either is written.

#if canImport(ActivityKit)
import ActivityKit
import Foundation

/// What the phone shows as in progress (ADR 0054 §2): a label, the time it
/// started, about when the member arrives while that is known, and an opaque
/// token. Nothing else is ever given to iOS: no name, no place, no id of a
/// record or a workspace.
///
/// The arrival is optional, so an activity an older version of the app
/// started can still be read.
@available(iOS 16.1, *)
public struct ProgressActivityAttributes: ActivityAttributes {
    /// About when the member arrives.
    public struct Arrival: Codable, Hashable {
        /// The words, already in the member's language, with `{time}` where
        /// the time goes.
        public var text: String
        public var at: Date

        public init(text: String, at: Date) {
            self.text = text
            self.at = at
        }
    }

    public struct ContentState: Codable, Hashable {
        /// The words, already in the member's language.
        public var label: String
        /// When it started: iOS counts the time up from it.
        public var since: Date
        /// Not shown any more once it has passed: the activity is stale then.
        public var arrival: Arrival?
        /// An opaque token, new for each thing shown.
        public var token: String

        public init(label: String, since: Date, arrival: Arrival?, token: String) {
            self.label = label
            self.since = since
            self.arrival = arrival
            self.token = token
        }
    }

    public init() {}
}
#endif
