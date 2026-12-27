// Compiled twice: into the app, by this plugin's package, and into the
// app's widget extension (apps/device-shell/src-tauri/activity-extension),
// which is added to the Xcode project by scripts/ios-activity-extension.sh.
// ActivityKit matches the two by this type's name and by how its content
// state is encoded, so this file is the only place either is written.

#if canImport(ActivityKit)
import ActivityKit
import Foundation

/// What the phone shows as in progress (ADR 0054 §2): a label, the time it
/// started, and an opaque token. Nothing else is ever given to iOS: no
/// name, no place, no id of a record or a workspace.
///
/// A second time (ADR 0054, "What comes next") would go in the content
/// state as an optional `Date`, so an activity an older version of the app
/// started can still be read.
@available(iOS 16.1, *)
public struct ProgressActivityAttributes: ActivityAttributes {
    public struct ContentState: Codable, Hashable {
        /// The words, already in the member's language.
        public var label: String
        /// When it started: iOS counts the time up from it.
        public var since: Date
        /// An opaque token, new for each thing shown.
        public var token: String

        public init(label: String, since: Date, token: String) {
            self.label = label
            self.since = since
            self.token = token
        }
    }

    public init() {}
}
#endif
