import Foundation

enum CardTrigger: String, Decodable, Sendable {
    case hover
    case click
}

enum CardLayout: String, Decodable, Sendable {
    case linear
    case simple
    case dotMatrix
    case spotlight
}

enum UsageLevel: String, Decodable, Hashable, Sendable {
    case safe
    case warn
    case critical
}

enum RingProvider: String, Decodable, Hashable, Sendable {
    case claude
    case codex
    case opencode
    case antigravity

    var svg: String {
        switch self {
        case .claude: BrandSVG.claude
        case .codex: BrandSVG.codex
        case .opencode: BrandSVG.opencode
        case .antigravity: BrandSVG.antigravity
        }
    }
}

struct NotchInput: Decodable, Equatable, Sendable {
    let side: NotchEdge
    let display: String?
    let size: Double
    let cardTrigger: CardTrigger
    let layout: CardLayout
    let showInFullScreen: Bool
    let rings: [NotchRing]

    static func decode(_ json: String) throws -> NotchInput {
        try JSONDecoder().decode(NotchInput.self, from: Data(json.utf8))
    }
}

struct NotchRing: Decodable, Hashable, Identifiable, Sendable {
    let key: String
    let provider: RingProvider
    let fraction: Double?
    let level: UsageLevel
    let spent: Bool
    let stale: Bool
    let headline: String
    let letter: String?
    let active: Bool
    let name: String
    let initial: String
    let email: String?
    let plan: String?
    let state: String?
    let empty: String?
    let meters: [NotchMeter]
    let resets: [NotchLimitReset]

    var id: String { key }
}

struct NotchMeter: Decodable, Hashable, Identifiable, Sendable {
    let id: String
    let label: String
    let used: Double
    let percent: String
    let level: UsageLevel
    let caption: String?
    let passed: Bool
    let reset: NotchResetLine?

    var fraction: CGFloat { passed ? 0 : CGFloat(min(1, max(0, used / 100))) }
}

struct NotchResetLine: Decodable, Hashable, Sendable {
    let lead: String
    let countdown: String?
    let stamp: String
}

struct NotchLimitReset: Decodable, Hashable, Identifiable, Sendable {
    let id: String
    let title: String
    let value: String
    let stamp: String?
}

enum NotchMessage {
    static let settings = "settings"
    static let quit = "quit"

    static func order(_ keys: [String]) -> String {
        let data = (try? JSONEncoder().encode(keys)) ?? Data("[]".utf8)
        return String(decoding: data, as: UTF8.self)
    }
}
