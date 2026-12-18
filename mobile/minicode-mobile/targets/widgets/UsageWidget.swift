import SwiftUI
import WidgetKit

/** How often the "resets in" text and a passed reset redraw: 15 minutes, 24 entries, six hours (widgets plan, Decisions). */
private let usageStep: TimeInterval = 15 * 60
private let usageEntries = 24

struct UsageEntry: TimelineEntry {
  let date: Date
  let snapshot: WidgetSnapshot?
  let machine: WidgetMachine?
  let login: WidgetLogin?
}

private func usageTimeline(_ make: (Date) -> UsageEntry, resets: [Double]) -> Timeline<UsageEntry> {
  let now = Date.now
  let end = now.addingTimeInterval(usageStep * Double(usageEntries))
  let steps = (0..<usageEntries).map { now.addingTimeInterval(usageStep * Double($0)) }
  let passing = resets.map(widgetDate).filter { $0 > now && $0 < end }
  return Timeline(entries: (steps + passing).sorted().map(make), policy: .atEnd)
}

struct UsageLoginProvider: AppIntentTimelineProvider {
  func placeholder(in context: Context) -> UsageEntry { UsageEntry(date: .now, snapshot: nil, machine: nil, login: nil) }
  func snapshot(for configuration: UsageLoginIntent, in context: Context) async -> UsageEntry { entry(configuration, at: .now) }
  func timeline(for configuration: UsageLoginIntent, in context: Context) async -> Timeline<UsageEntry> {
    let first = entry(configuration, at: .now)
    return usageTimeline({ entry(configuration, at: $0) }, resets: first.login?.windows.compactMap(\.resetsAt) ?? [])
  }

  private func entry(_ configuration: UsageLoginIntent, at date: Date) -> UsageEntry {
    let snapshot = readSnapshot()
    let pairs = (snapshot?.machines ?? []).flatMap { machine in machine.logins.map { (machine, $0) } }
    let picked = pairs.first { "\($0.0.id)/\($0.1.id)" == configuration.login?.id } ?? pairs.first
    return UsageEntry(date: date, snapshot: snapshot, machine: picked?.0, login: picked?.1)
  }
}

struct UsageMachineProvider: AppIntentTimelineProvider {
  func placeholder(in context: Context) -> UsageEntry { UsageEntry(date: .now, snapshot: nil, machine: nil, login: nil) }
  func snapshot(for configuration: UsageMachineIntent, in context: Context) async -> UsageEntry { entry(configuration, at: .now) }
  func timeline(for configuration: UsageMachineIntent, in context: Context) async -> Timeline<UsageEntry> {
    let first = entry(configuration, at: .now)
    return usageTimeline({ entry(configuration, at: $0) }, resets: first.machine?.logins.flatMap { $0.windows.compactMap(\.resetsAt) } ?? [])
  }

  private func entry(_ configuration: UsageMachineIntent, at date: Date) -> UsageEntry {
    let snapshot = readSnapshot()
    let machines = (snapshot?.machines ?? []).filter { !$0.logins.isEmpty }
    let picked = machines.first { $0.id == configuration.machine?.id } ?? machines.first
    return UsageEntry(date: date, snapshot: snapshot, machine: picked, login: nil)
  }
}

/** One login's limits as rings (mock 28, small). */
struct UsageLoginWidget: Widget {
  var body: some WidgetConfiguration {
    AppIntentConfiguration(kind: "usage-login", intent: UsageLoginIntent.self, provider: UsageLoginProvider()) { entry in
      UsageLoginView(entry: entry).containerBackground(Palette.background, for: .widget)
    }
    .configurationDisplayName("Login usage")
    .description("One login's limits as rings.")
    .supportedFamilies([.systemSmall])
  }
}

/** A machine's logins as rings (mock 28, medium and large). */
struct UsageMachineWidget: Widget {
  var body: some WidgetConfiguration {
    AppIntentConfiguration(kind: "usage-machine", intent: UsageMachineIntent.self, provider: UsageMachineProvider()) { entry in
      UsageMachineView(entry: entry).containerBackground(Palette.background, for: .widget)
    }
    .configurationDisplayName("Usage")
    .description("A machine's logins and their limits.")
    .supportedFamilies([.systemMedium, .systemLarge])
  }
}

/** A window as it reads at `date`: one whose reset passed has started over at zero. */
private func used(_ window: WidgetWindow, at date: Date) -> Int {
  if let resetsAt = window.resetsAt, widgetDate(resetsAt) <= date { return 0 }
  return window.used
}

private func percent(_ used: Int) -> String { used >= 100 ? "Full" : "\(used)%" }

private func resetsIn(_ window: WidgetWindow, at date: Date) -> String? {
  guard let resetsAt = window.resetsAt, widgetDate(resetsAt) > date else { return nil }
  let minutes = Int(widgetDate(resetsAt).timeIntervalSince(date) / 60)
  let days = minutes / 1440, hours = (minutes % 1440) / 60
  return "resets in " + (days > 0 ? "\(days)d \(hours)h" : hours > 0 ? "\(hours)h \(minutes % 60)m" : "\(minutes % 60)m")
}

/** Concentric rings, session outside, then weekly, then the model's; each turns amber at 70 % and red at 90 %. */
struct UsageRings: View {
  let windows: [WidgetWindow]
  let date: Date
  let stale: Bool
  let size: CGFloat
  let stroke: CGFloat
  let gap: CGFloat

  var body: some View {
    ZStack {
      ForEach(Array(windows.prefix(3).enumerated()), id: \.element.short) { index, window in
        let diameter = size - stroke - CGFloat(index) * 2 * (stroke + gap)
        let value = used(window, at: date)
        let color = Palette.usage(value, stale: stale)
        let calm = !stale && value < 70
        Circle().stroke(Palette.track, lineWidth: stroke).frame(width: diameter, height: diameter)
        Circle()
          .trim(from: 0, to: max(0.001, Double(min(100, value)) / 100))
          .stroke(color.opacity(calm ? [1, 0.75, 0.55][index] : 1), style: StrokeStyle(lineWidth: stroke, lineCap: .round))
          .rotationEffect(.degrees(-90))
          .frame(width: diameter, height: diameter)
      }
    }
    .frame(width: size, height: size)
    .accessibilityElement(children: .ignore)
    .accessibilityLabel(windows.map { "\($0.label) \(percent(used($0, at: date)))" }.joined(separator: ", "))
  }
}

/** A value white below 70 %, its usage color at and above, grey while stale. */
private func valueColor(_ value: Int, stale: Bool) -> Color { stale || value >= 70 ? Palette.usage(value, stale: stale) : Palette.text }

struct LoginRow: View {
  let login: WidgetLogin
  let stale: Bool
  let avatar: CGFloat

  var body: some View {
    HStack(spacing: 8) {
      LoginAvatar(login: login, size: avatar, stale: stale)
      Text(login.name).font(.system(size: 15, weight: .semibold)).foregroundStyle(Palette.text).lineLimit(1)
      Spacer(minLength: 4)
      if let plan = login.plan { PlanBadge(plan: plan) }
    }
  }
}

struct UsageLoginView: View {
  let entry: UsageEntry

  var body: some View {
    if let snapshot = entry.snapshot, snapshot.paired, let machine = entry.machine, let login = entry.login {
      VStack(alignment: .leading, spacing: 0) {
        if let note = login.note {
          UsageNote(text: note)
        } else {
          HStack {
            UsageRings(windows: login.windows, date: entry.date, stale: machine.offline, size: 84, stroke: 9, gap: 3)
            Spacer(minLength: 0)
            VStack(alignment: .leading, spacing: 3) {
              ForEach(login.windows.prefix(3), id: \.short) { window in
                let value = used(window, at: entry.date)
                HStack(alignment: .firstTextBaseline, spacing: 4) {
                  Text(window.short).font(.system(size: 13, weight: .semibold)).foregroundStyle(Palette.grey).frame(minWidth: 9, alignment: .leading)
                  Text(percent(value)).font(.rounded(17)).foregroundStyle(valueColor(value, stale: machine.offline))
                }
              }
            }
            .fixedSize()
          }
        }
        Spacer(minLength: 0)
        LoginRow(login: login, stale: machine.offline, avatar: 22)
      }
      .widgetURL(accountsURL(machine.id))
    } else {
      PairView(family: .systemSmall, title: entry.snapshot == nil ? "Open Minicode" : "No machine paired")
    }
  }
}

struct UsageMachineView: View {
  @Environment(\.widgetFamily) private var family
  let entry: UsageEntry

  var body: some View {
    if let snapshot = entry.snapshot, snapshot.paired, let machine = entry.machine {
      let shown = machine.logins.count > 3 ? Array(machine.logins.prefix(2)) : machine.logins
      let more = machine.logins.count - shown.count
      Group {
        if family == .systemLarge { large(machine, shown, more) } else { medium(machine, shown, more) }
      }
      .widgetURL(accountsURL(machine.id))
    } else {
      PairView(family: family, title: entry.snapshot == nil ? "Open Minicode" : "No machine paired")
    }
  }

  private func medium(_ machine: WidgetMachine, _ shown: [WidgetLogin], _ more: Int) -> some View {
    HStack(spacing: 0) {
      ForEach(shown, id: \.id) { login in
        VStack(spacing: 8) {
          if let note = login.note {
            UsageNote(text: note)
          } else {
            UsageRings(windows: login.windows, date: entry.date, stale: machine.offline, size: 80, stroke: 8, gap: 2.5)
          }
          HStack(spacing: 7) {
            LoginAvatar(login: login, size: 20, stale: machine.offline)
            Text(login.name).font(.system(size: 16, weight: .semibold)).foregroundStyle(Palette.text).lineLimit(1)
          }
          HStack(spacing: 8) {
            ForEach(login.windows.prefix(3), id: \.short) { window in
              let value = used(window, at: entry.date)
              HStack(alignment: .firstTextBaseline, spacing: 2) {
                Text(window.short).foregroundStyle(Palette.grey)
                Text(value >= 100 ? "full" : "\(value)").fontWeight(.semibold).foregroundStyle(valueColor(value, stale: machine.offline))
              }
            }
          }
          .font(.system(size: 13.5))
        }
        .frame(maxWidth: .infinity)
      }
      if more > 0 { MoreLogins(count: more).frame(maxWidth: .infinity) }
    }
  }

  private func large(_ machine: WidgetMachine, _ shown: [WidgetLogin], _ more: Int) -> some View {
    VStack(spacing: 0) {
      ForEach(Array(shown.enumerated()), id: \.element.id) { index, login in
        if index > 0 { Rectangle().fill(Palette.stroke).frame(height: 1) }
        HStack(spacing: 16) {
          if login.note == nil { UsageRings(windows: login.windows, date: entry.date, stale: machine.offline, size: 84, stroke: 8, gap: 2.5) }
          VStack(alignment: .leading, spacing: 9) {
            LoginRow(login: login, stale: machine.offline, avatar: 22)
            if let note = login.note { UsageNote(text: note) }
            VStack(alignment: .leading, spacing: 3) {
              ForEach(login.windows.prefix(3), id: \.short) { window in
                let value = used(window, at: entry.date)
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                  Text(window.label).font(.system(size: 13)).foregroundStyle(Palette.grey).frame(width: 58, alignment: .leading).lineLimit(1)
                  Text(percent(value)).font(.system(size: 14, weight: .semibold)).foregroundStyle(valueColor(value, stale: machine.offline)).frame(width: 42, alignment: .leading)
                  if let reset = resetsIn(window, at: entry.date) { Text(reset).font(.system(size: 12.5)).foregroundStyle(Palette.grey).lineLimit(1) }
                }
              }
            }
          }
        }
        .frame(maxHeight: .infinity)
      }
      if more > 0 {
        Rectangle().fill(Palette.stroke).frame(height: 1)
        MoreLogins(count: more).frame(maxHeight: .infinity)
      }
    }
  }
}

struct UsageNote: View {
  let text: String

  var body: some View {
    Text(text).font(.system(size: 13)).foregroundStyle(Palette.red).lineLimit(4).fixedSize(horizontal: false, vertical: true)
  }
}

/** The logins past what fits, so a cut list never reads as complete. */
struct MoreLogins: View {
  let count: Int

  var body: some View {
    Text("+\(count)").font(.rounded(17)).foregroundStyle(Palette.grey).accessibilityLabel("\(count) more logins")
  }
}
