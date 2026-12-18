import SwiftUI

/** A project's 8×8 pixel mascot, its talk frame while it works, as the app draws it (core mascots.ts): one cell per pixel. */
struct MascotView: View {
  let mascot: WidgetMascot?
  let working: Bool
  let size: CGFloat

  var body: some View {
    let rows = (mascot.map { working ? $0.talk : $0.rest } ?? []).map(Array.init)
    let color = mascot.map { Color(hex: $0.color) } ?? .clear
    VStack(spacing: 0) {
      ForEach(0..<8, id: \.self) { y in
        HStack(spacing: 0) {
          ForEach(0..<8, id: \.self) { x in
            Rectangle().fill(y < rows.count && x < rows[y].count && rows[y][x] == "#" ? color : .clear)
          }
        }
      }
    }
    .frame(width: size, height: size)
    .accessibilityHidden(true)
  }
}
