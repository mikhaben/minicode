import SwiftUI
import WidgetKit

enum Palette {
  static let background = Color(hex: "#171717")
  static let text = Color(hex: "#ebebeb")
  static let grey = Color(hex: "#ebebeb").opacity(0.5)
  static let track = Color(hex: "#ebebeb").opacity(0.09)
  static let fill = Color(hex: "#ebebeb").opacity(0.1)
  static let stroke = Color(hex: "#ebebeb").opacity(0.08)
  static let red = Color(hex: "#f87171")
  static let green = Color(hex: "#34d399")
  static let amber = Color(hex: "#fbbf24")
  static let stale = Color(hex: "#ebebeb").opacity(0.4)
  static let ink = Color(hex: "#111111")

  static func status(_ status: WidgetStatus, working: Color) -> Color {
    switch status {
    case .needs: return amber
    case .failed: return red
    case .finished: return green
    case .working: return working
    }
  }

  static func usage(_ used: Int, stale: Bool) -> Color {
    if stale { return Palette.stale }
    return used >= 90 ? red : used >= 70 ? amber : green
  }
}

extension Color {
  init(hex: String) {
    let digits = hex.hasPrefix("#") ? String(hex.dropFirst()) : hex
    let value = UInt32(digits, radix: 16) ?? 0x8E8E93
    self.init(red: Double((value >> 16) & 0xFF) / 255, green: Double((value >> 8) & 0xFF) / 255, blue: Double(value & 0xFF) / 255)
  }
}

extension Font {
  static func rounded(_ size: CGFloat, _ weight: Font.Weight = .semibold) -> Font { .system(size: size, weight: weight, design: .rounded) }
}

let statusWord: [WidgetStatus: String] = [.needs: "Needs you", .failed: "Failed", .finished: "Finished", .working: "Working"]

func widgetDate(_ milliseconds: Double) -> Date { Date(timeIntervalSince1970: milliseconds / 1000) }

func sessionURL(_ session: WidgetSession) -> URL? { URL(string: "minicode://session/\(session.machine)/\(session.id)") }
func accountsURL(_ machine: String) -> URL? { URL(string: "minicode://accounts/\(machine)") }
let pairURL = URL(string: "minicode://pair")

func readSnapshot() -> WidgetSnapshot? { WidgetSnapshot.read(from: UserDefaults(suiteName: widgetAppGroup)) }

/** The top row naming the machines that are offline: "MacBook Pro offline", or several names joined. */
/** The machines the widget cannot reach, by name, or one line for all of them (mock 27, Offline › Top row). */
struct OfflineRow: View {
  let names: [String]
  let all: Bool

  var body: some View {
    Text(all ? "All machines offline" : "\(names.joined(separator: ", ")) offline")
      .font(.system(size: 12.5, weight: .semibold))
      .foregroundStyle(Palette.grey)
      .lineLimit(1)
      .frame(maxWidth: .infinity, alignment: .leading)
  }
}

/** No machine paired (or the app never wrote yet): the app icon and the step that fixes it. */
struct PairView: View {
  let family: WidgetFamily
  let title: String

  var body: some View {
    let text = VStack(alignment: family == .systemLarge ? .center : .leading, spacing: family == .systemLarge ? 5 : 3) {
      Text(title).font(.system(size: family == .systemLarge ? 18 : 15, weight: .semibold)).foregroundStyle(Palette.text)
      Text("Scan a pairing code from Minicode on your computer or server.")
        .font(.system(size: family == .systemLarge ? 13.5 : 12, weight: .medium))
        .foregroundStyle(Palette.grey)
        .multilineTextAlignment(family == .systemLarge ? .center : .leading)
    }
    Group {
      switch family {
      case .systemMedium:
        HStack(spacing: 16) { icon(56); text; Spacer(minLength: 0) }
      case .systemLarge:
        VStack(spacing: 18) { icon(72); text.frame(maxWidth: 250) }
      default:
        VStack(alignment: .leading) { icon(40); Spacer(minLength: 0); text }
          .frame(maxWidth: .infinity, alignment: .leading)
      }
    }
    .widgetURL(pairURL)
  }

  private func icon(_ size: CGFloat) -> some View {
    Image("minicodeIcon").resizable().frame(width: size, height: size).clipShape(RoundedRectangle(cornerRadius: size * 0.23, style: .continuous))
  }
}

/** A login's letter square with its provider's mark on a disc at the bottom-right, grey while its machine is offline. */
struct LoginAvatar: View {
  let login: WidgetLogin
  let size: CGFloat
  let stale: Bool

  var body: some View {
    Text(login.letter)
      .font(.system(size: size * 0.46, weight: .semibold))
      .foregroundStyle(Palette.text)
      .frame(width: size, height: size)
      .background(Palette.fill, in: RoundedRectangle(cornerRadius: size * 0.28, style: .continuous))
      .overlay(alignment: .bottomTrailing) {
        Image(providerImage(login.provider))
          .resizable()
          .padding(1.5)
          .frame(width: size * 0.5, height: size * 0.5)
          .background(Palette.background, in: Circle())
          .grayscale(stale ? 1 : 0)
          .opacity(stale ? 0.55 : 1)
          .offset(x: 3, y: 3)
      }
      .accessibilityHidden(true)
  }

  private func providerImage(_ provider: String) -> String {
    switch provider {
    case "codex": return "providerCodex"
    case "opencode": return "providerOpencode"
    default: return "providerClaude"
    }
  }
}

struct PlanBadge: View {
  let plan: String

  var body: some View {
    Text(plan)
      .font(.system(size: 10.5, weight: .semibold))
      .foregroundStyle(Palette.grey)
      .padding(.horizontal, 6)
      .frame(height: 17)
      .background(Palette.fill, in: RoundedRectangle(cornerRadius: 5, style: .continuous))
      .fixedSize()
  }
}
