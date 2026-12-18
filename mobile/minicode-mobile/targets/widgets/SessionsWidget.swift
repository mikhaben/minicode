import SwiftUI
import WidgetKit

struct SessionsEntry: TimelineEntry {
  let date: Date
  let snapshot: WidgetSnapshot?
}

/** One entry a minute for an hour, so "12m ago" stays current; then WidgetKit asks again, 24 reloads a day. */
private let sessionsEntries = 60

struct SessionsProvider: TimelineProvider {
  func placeholder(in context: Context) -> SessionsEntry { SessionsEntry(date: .now, snapshot: nil) }
  func getSnapshot(in context: Context, completion: @escaping (SessionsEntry) -> Void) { completion(SessionsEntry(date: .now, snapshot: readSnapshot())) }
  func getTimeline(in context: Context, completion: @escaping (Timeline<SessionsEntry>) -> Void) {
    let snapshot = readSnapshot()
    let now = Date.now
    let entries = (0..<sessionsEntries).map { SessionsEntry(date: now.addingTimeInterval(Double($0) * 60), snapshot: snapshot) }
    completion(Timeline(entries: entries, policy: .atEnd))
  }
}

/** What needs you across every paired machine (mock 27): status blocks in the app's order, the session to act on, and the list. */
struct SessionsWidget: Widget {
  var body: some WidgetConfiguration {
    StaticConfiguration(kind: "sessions", provider: SessionsProvider()) { entry in
      SessionsView(snapshot: entry.snapshot, now: entry.date).containerBackground(Palette.background, for: .widget)
    }
    .configurationDisplayName("Sessions")
    .description("What needs you across your machines.")
    .supportedFamilies([.systemSmall, .systemMedium, .systemLarge])
  }
}

struct SessionsView: View {
  @Environment(\.widgetFamily) private var family
  let snapshot: WidgetSnapshot?
  let now: Date

  var body: some View {
    if let snapshot, snapshot.paired {
      content(snapshot)
    } else {
      PairView(family: family, title: snapshot == nil ? "Open Minicode" : "No machine paired")
    }
  }

  @ViewBuilder
  private func content(_ snapshot: WidgetSnapshot) -> some View {
    let working = Color(hex: snapshot.working)
    let offline = snapshot.machines.filter(\.offline).map(\.name)
    let allOffline = offline.count == snapshot.machines.count
    let sessions = snapshot.sortedSessions()
    VStack(alignment: .leading, spacing: 8) {
      if !offline.isEmpty { OfflineRow(names: offline, all: allOffline) }
      if snapshot.counts.total == 0 {
        CaughtUp(family: family)
      } else {
        Group {
          switch family {
          case .systemMedium: medium(snapshot, sessions, working)
          case .systemLarge: large(snapshot, sessions, working)
          default: small(snapshot, sessions, working)
          }
        }
        .saturation(allOffline ? 0 : 1)
        .brightness(allOffline ? -0.1 : 0)
      }
    }
    .widgetURL(sessions.first.flatMap(sessionURL))
  }

  @ViewBuilder
  private func small(_ snapshot: WidgetSnapshot, _ sessions: [WidgetSession], _ working: Color) -> some View {
    if let first = sessions.first, first.status == .needs || first.status == .failed {
      HStack(alignment: .firstTextBaseline, spacing: 6) {
        Circle().fill(Palette.status(first.status, working: working)).frame(width: 7, height: 7)
        Text(first.title).font(.system(size: 14, weight: .semibold)).foregroundStyle(Palette.text).lineLimit(2)
      }
    }
    StatusBlocks(counts: snapshot.counts, working: working)
  }

  private func medium(_ snapshot: WidgetSnapshot, _ sessions: [WidgetSession], _ working: Color) -> some View {
    HStack(spacing: 16) {
      StatusBlocks(counts: snapshot.counts, working: working).frame(width: 148)
      if let first = sessions.first {
        VStack(alignment: .leading, spacing: 6) {
          StatusPill(session: first, working: working, now: now)
          Text(first.title).font(.system(size: 16, weight: .semibold)).foregroundStyle(Palette.text).lineLimit(2)
          if let detail = first.detail {
            Text(detail)
              .font(first.status == .needs ? .system(size: 11.5, design: .monospaced) : .system(size: 12.5))
              .foregroundStyle(Palette.grey)
              .lineLimit(1)
          }
          Spacer(minLength: 0)
          if let project = first.project {
            HStack(spacing: 6) {
              MascotView(mascot: first.mascot, working: false, size: 14)
              Text(project).lineLimit(1)
            }
            .font(.system(size: 12, weight: .semibold))
            .foregroundStyle(Palette.grey)
          }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
      }
    }
  }

  private func large(_ snapshot: WidgetSnapshot, _ sessions: [WidgetSession], _ working: Color) -> some View {
    VStack(alignment: .leading, spacing: 12) {
      StatusBlocks(counts: snapshot.counts, working: working).frame(height: 140)
      VStack(spacing: 0) {
        ForEach(sessions.prefix(6), id: \.id) { session in
          Link(destination: sessionURL(session) ?? URL(string: "minicode://")!) {
            SessionRow(session: session, working: working, now: now)
          }
        }
      }
      Spacer(minLength: 0)
    }
  }
}

/** Overlapping blocks as tall as their status's count, in the app's order: needs you, failed, finished, working. */
struct StatusBlocks: View {
  let counts: WidgetCounts
  let working: Color

  var body: some View {
    let groups = WidgetStatus.allCases.map { ($0, counts[$0]) }.filter { $0.1 > 0 }
    let most = groups.map(\.1).max() ?? 1
    GeometryReader { proxy in
      HStack(alignment: .bottom, spacing: -13) {
        ForEach(Array(groups.enumerated()), id: \.element.0) { index, group in
          Text("\(group.1)")
            .font(.rounded(24, .bold))
            .foregroundStyle(Palette.ink)
            .padding(.top, 9)
            .padding(.leading, index == 0 ? 10 : 20)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            .frame(height: proxy.size.height * (0.42 + 0.58 * Double(group.1) / Double(most)))
            .background(Palette.status(group.0, working: working), in: RoundedRectangle(cornerRadius: 16, style: .continuous))
            .background(Palette.background, in: RoundedRectangle(cornerRadius: 19, style: .continuous).inset(by: -3))
            .zIndex(Double(groups.count - index))
        }
      }
      .frame(maxHeight: .infinity, alignment: .bottom)
    }
    .accessibilityElement(children: .ignore)
    .accessibilityLabel(groups.map { "\($0.1) \(statusWord[$0.0]!.lowercased())" }.joined(separator: ", "))
  }
}

struct StatusPill: View {
  let session: WidgetSession
  let working: Color
  let now: Date

  private var counting: Bool { session.status == .needs || session.status == .working }

  /**
   * A timer takes every point offered, so the pill gives it the width its digits need one entry (a
   * minute) ahead. Measured in 12 pt semibold monospaced digits (`NSFont.monospacedDigitSystemFont`):
   * m:ss 27.6, mm:ss 35.4, h:mm:ss 47.3, hh:mm:ss 55.1, each rounded up plus 2 pt.
   */
  private func pillTimerWidth(since start: Date) -> CGFloat {
    let seconds = now.addingTimeInterval(60).timeIntervalSince(start)
    if seconds < 600 { return 30 }
    if seconds < 3600 { return 38 }
    if seconds < 36000 { return 50 }
    return 58
  }

  var body: some View {
    let tone = Palette.status(session.status, working: working)
    HStack(spacing: 6) {
      Circle().fill(tone).frame(width: 7, height: 7)
      Text(statusWord[session.status]!)
      Text("·")
      SessionTime(session: session, now: now).frame(width: counting ? pillTimerWidth(since: widgetDate(session.updatedAt)) : nil, alignment: .leading)
    }
    .font(.system(size: 12, weight: .semibold))
    .foregroundStyle(tone)
    .lineLimit(1)
    .fixedSize()
    .padding(.horizontal, 9)
    .frame(height: 22)
    .background(tone.opacity(0.16), in: Capsule())
  }
}

/** A counting timer while it waits or works; how long ago it finished or failed, as of the entry's minute (mock 27: "12m ago"). */
struct SessionTime: View {
  let session: WidgetSession
  let now: Date

  var body: some View {
    let date = widgetDate(session.updatedAt)
    switch session.status {
    case .needs, .working: Text(date, style: .timer).monospacedDigit()
    case .finished, .failed: Text(ago(date))
    }
  }

  private func ago(_ date: Date) -> String {
    let minutes = max(0, Int(now.timeIntervalSince(date) / 60))
    if minutes < 1 { return "now" }
    if minutes < 60 { return "\(minutes)m ago" }
    if minutes < 1440 { return "\(minutes / 60)h ago" }
    return "\(minutes / 1440)d ago"
  }
}

/**
 * The widest a large row's time may grow. A timer takes every point it is offered, so
 * at its ideal size it is infinitely wide and the widget fails to lay out; 80 pt holds "12:34:56" at 12.5 pt.
 */
private let rowTimeWidth: CGFloat = 80

struct SessionRow: View {
  let session: WidgetSession
  let working: Color
  let now: Date

  var body: some View {
    HStack(spacing: 9) {
      MascotView(mascot: session.mascot, working: session.status == .working, size: 18)
      Text(session.title).font(.system(size: 13.5, weight: .semibold)).foregroundStyle(Palette.text).lineLimit(1)
      Spacer(minLength: 6)
      HStack(spacing: 6) {
        Circle().fill(Palette.status(session.status, working: working)).frame(width: 7, height: 7)
        SessionTime(session: session, now: now).lineLimit(1).multilineTextAlignment(.trailing).frame(maxWidth: rowTimeWidth, alignment: .trailing)
      }
      .font(.system(size: 12.5, weight: .semibold))
      .foregroundStyle(session.status == .finished ? Palette.grey : Palette.status(session.status, working: working))
      .layoutPriority(1)
    }
    .frame(height: 30)
  }
}

/** Nothing needs you, failed, finished unseen or works: the app icon and a quiet line instead of empty blocks. */
struct CaughtUp: View {
  let family: WidgetFamily

  var body: some View {
    VStack(spacing: 8) {
      Image("minicodeIcon").resizable().frame(width: 40, height: 40).clipShape(RoundedRectangle(cornerRadius: 9, style: .continuous))
      Text("All caught up").font(.system(size: 13, weight: .semibold)).foregroundStyle(Palette.grey)
    }
    .frame(maxWidth: .infinity, maxHeight: .infinity)
  }
}
