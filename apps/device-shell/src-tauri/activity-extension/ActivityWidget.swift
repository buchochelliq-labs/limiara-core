import ActivityKit
import SwiftUI
import WidgetKit

// The app's widget extension (ADR 0054 §2). It draws the one Live Activity
// the app starts: a label and the time since it started, on the lock
// screen and in the Dynamic Island. It holds no rule, reads nothing but
// what the activity carries, shares no storage with the app, and its only
// link to the app is the tap, which opens the app with a URL that names
// nothing.
//
// The attributes type is ProgressActivityAttributes.swift, shared with the
// app's notices plugin and copied beside this file when the Xcode target
// is made (scripts/ios-activity-extension.sh). The target needs iOS 16.1,
// so nothing here is guarded by availability; an older iOS never loads
// the extension.
//
// Untested until a device has it; see docs/plugins/device-plugins.md.

/// What a tap opens the app with: the same URL the app waits for
/// (`TAP_URL` in apps/device-shell/src-tauri/src/activity.rs). No record,
/// no workspace.
private let tapURL = URL(string: "device-activity://open")

/// The time since `since`, counted by iOS.
private struct Elapsed: View {
    let since: Date

    var body: some View {
        Text(since, style: .timer)
            .monospacedDigit()
    }
}

/// The lock screen, and the banner on a phone without a Dynamic Island.
private struct LockScreenView: View {
    let state: ProgressActivityAttributes.ContentState

    var body: some View {
        HStack(alignment: .center, spacing: 12) {
            Image(systemName: "timer")
                .font(.title2)
                .accessibilityHidden(true)
            Text(state.label)
                .font(.headline)
                .lineLimit(2)
            Spacer(minLength: 8)
            Elapsed(since: state.since)
                .font(.title2)
                .multilineTextAlignment(.trailing)
                .frame(maxWidth: 110, alignment: .trailing)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 14)
    }
}

struct ProgressActivityWidget: Widget {
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: ProgressActivityAttributes.self) { context in
            LockScreenView(state: context.state)
                .widgetURL(tapURL)
        } dynamicIsland: { context in
            DynamicIsland {
                DynamicIslandExpandedRegion(.leading) {
                    Image(systemName: "timer")
                        .font(.title2)
                        .accessibilityHidden(true)
                }
                DynamicIslandExpandedRegion(.trailing) {
                    Elapsed(since: context.state.since)
                        .font(.title2)
                        .multilineTextAlignment(.trailing)
                        .frame(maxWidth: 96, alignment: .trailing)
                }
                DynamicIslandExpandedRegion(.bottom) {
                    Text(context.state.label)
                        .font(.headline)
                        .lineLimit(2)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
            } compactLeading: {
                Image(systemName: "timer")
                    .accessibilityLabel(Text(context.state.label))
            } compactTrailing: {
                Elapsed(since: context.state.since)
                    .multilineTextAlignment(.trailing)
                    .frame(maxWidth: 56, alignment: .trailing)
            } minimal: {
                Image(systemName: "timer")
                    .accessibilityLabel(Text(context.state.label))
            }
            .widgetURL(tapURL)
        }
    }
}

@main
struct ActivityExtensionBundle: WidgetBundle {
    var body: some Widget {
        ProgressActivityWidget()
    }
}
