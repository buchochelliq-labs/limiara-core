import ActivityKit
import SwiftUI
import WidgetKit

// The app's widget extension (ADR 0054 §2). It draws the one Live Activity
// the app starts: a label, the time since it started and, while it is known,
// about when the member arrives, on the lock screen and in the Dynamic Island. It holds no rule, reads nothing but
// what the activity carries, shares no storage with the app, and its only
// link to the app is the tap, which opens the app with a URL that names
// nothing.
//
// The attributes type is ProgressActivityAttributes.swift, shared with the
// app's notices plugin and copied beside this file when the Xcode target
// is made (scripts/ios-activity-extension.sh). The target needs iOS 16.1,
// and an older iOS never loads the extension; the only newer API is the
// stale flag (iOS 16.2), behind `#available`.
//
// Once the activity is stale (the time the app gave has passed without
// the app saying it is still true), an arrival it carries has passed: the
// label and the time since are shown without it. One stale without an
// arrival shows neither the label nor the time: only the app's own name,
// read from this bundle.
//
// Untested until a device has it; see docs/plugins/device-plugins.md.

/// What a tap opens the app with: the same URL the app waits for
/// (`TAP_URL` in apps/device-shell/src-tauri/src/activity.rs). No record,
/// no workspace.
private let tapURL = URL(string: "device-activity://open")

/// The app's name, as this bundle's Info.plist has it: all that is shown
/// once the activity is stale.
private let appName = Bundle.main.object(forInfoDictionaryKey: "CFBundleDisplayName") as? String ?? ""

private func pastStaleDate(_ context: ActivityViewContext<ProgressActivityAttributes>) -> Bool {
    if #available(iOS 16.2, *) {
        return context.isStale
    }
    return false
}

/// Whether what the activity carries is no longer known to be true. With an
/// arrival, only that is over.
private func isStale(_ context: ActivityViewContext<ProgressActivityAttributes>) -> Bool {
    context.state.arrival == nil && pastStaleDate(context)
}

/// About when the member arrives, until that has passed: by the stale date,
/// and by the clock whenever this is drawn.
private func comingArrival(
    _ context: ActivityViewContext<ProgressActivityAttributes>
) -> ProgressActivityAttributes.Arrival? {
    guard !pastStaleDate(context), let arrival = context.state.arrival, arrival.at > Date() else {
        return nil
    }
    return arrival
}

/// The arrival's words with the time in them, as the phone's clock is set.
private func words(_ arrival: ProgressActivityAttributes.Arrival) -> Text {
    guard let place = arrival.text.range(of: "{time}") else {
        return Text(arrival.at, style: .time)
    }
    return Text(arrival.text[..<place.lowerBound]) + Text(arrival.at, style: .time)
        + Text(arrival.text[place.upperBound...])
}

/// All that is known, for VoiceOver where only a symbol is shown.
private func spoken(_ context: ActivityViewContext<ProgressActivityAttributes>) -> Text {
    if isStale(context) {
        return Text(appName)
    }
    guard let arrival = comingArrival(context) else {
        return Text(context.state.label)
    }
    return Text(context.state.label) + Text(verbatim: ". ") + words(arrival)
}

/// Not the timer's symbol beside an arrival: its time is one of the clock.
private func symbol(_ context: ActivityViewContext<ProgressActivityAttributes>) -> String {
    comingArrival(context) == nil ? "timer" : "mappin.and.ellipse"
}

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
    let stale: Bool
    let arrival: ProgressActivityAttributes.Arrival?

    var body: some View {
        HStack(alignment: .center, spacing: 12) {
            if stale {
                Text(appName)
                    .font(.headline)
                    .lineLimit(1)
                Spacer(minLength: 8)
            } else {
                Image(systemName: "timer")
                    .font(.title2)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(state.label)
                        .font(.headline)
                        .lineLimit(2)
                    if let arrival = arrival {
                        words(arrival)
                            .font(.subheadline)
                            .lineLimit(2)
                    }
                }
                Spacer(minLength: 8)
                Elapsed(since: state.since)
                    .font(.title2)
                    .multilineTextAlignment(.trailing)
                    .frame(maxWidth: 110, alignment: .trailing)
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 14)
    }
}

struct ProgressActivityWidget: Widget {
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: ProgressActivityAttributes.self) { context in
            LockScreenView(
                state: context.state, stale: isStale(context), arrival: comingArrival(context))
                .widgetURL(tapURL)
        } dynamicIsland: { context in
            DynamicIsland {
                DynamicIslandExpandedRegion(.leading) {
                    Image(systemName: "timer")
                        .font(.title2)
                        .accessibilityHidden(true)
                }
                DynamicIslandExpandedRegion(.trailing) {
                    if !isStale(context) {
                        Elapsed(since: context.state.since)
                            .font(.title2)
                            .multilineTextAlignment(.trailing)
                            .frame(maxWidth: 96, alignment: .trailing)
                    }
                }
                DynamicIslandExpandedRegion(.bottom) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(isStale(context) ? appName : context.state.label)
                            .font(.headline)
                            .lineLimit(2)
                        if let arrival = comingArrival(context) {
                            words(arrival)
                                .font(.subheadline)
                                .lineLimit(2)
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            } compactLeading: {
                Image(systemName: symbol(context))
                    .accessibilityLabel(spoken(context))
            } compactTrailing: {
                if let arrival = comingArrival(context) {
                    Text(arrival.at, style: .time)
                        .monospacedDigit()
                        .lineLimit(1)
                        .minimumScaleFactor(0.7)
                        .multilineTextAlignment(.trailing)
                        .frame(maxWidth: 64, alignment: .trailing)
                        .accessibilityHidden(true)
                } else if !isStale(context) {
                    Elapsed(since: context.state.since)
                        .multilineTextAlignment(.trailing)
                        .frame(maxWidth: 56, alignment: .trailing)
                }
            } minimal: {
                Image(systemName: symbol(context))
                    .accessibilityLabel(spoken(context))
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
