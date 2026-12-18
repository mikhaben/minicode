import Foundation

let widgetAppGroup = "group.com.mikeben.minicode"
let widgetSnapshotKey = "snapshot"
let widgetSessionLimit = 12

enum WidgetStatus: String, Codable, CaseIterable {
  case needs, failed, finished, working

  var group: Int {
    switch self {
    case .needs, .failed: return 0
    case .finished: return 1
    case .working: return 2
    }
  }
}

struct WidgetMascot: Codable, Equatable {
  var color: String
  var rest: [String]
  var talk: [String]
}

struct WidgetSession: Codable, Equatable {
  var machine: String
  var id: String
  var title: String
  var status: WidgetStatus
  var detail: String?
  var project: String?
  var mascot: WidgetMascot?
  var updatedAt: Double
}

struct WidgetWindow: Codable, Equatable {
  var short: String
  var label: String
  var used: Int
  var resetsAt: Double?
}

struct WidgetLogin: Codable, Equatable {
  var id: String
  var provider: String
  var name: String
  var letter: String
  var plan: String?
  var windows: [WidgetWindow]
  var note: String?
}

struct WidgetMachine: Codable, Equatable {
  var id: String
  var name: String
  var offline: Bool
  var logins: [WidgetLogin]
}

struct WidgetCounts: Codable, Equatable {
  var needs: Int
  var failed: Int
  var finished: Int
  var working: Int

  subscript(status: WidgetStatus) -> Int {
    get {
      switch status {
      case .needs: return needs
      case .failed: return failed
      case .finished: return finished
      case .working: return working
      }
    }
    set {
      switch status {
      case .needs: needs = newValue
      case .failed: failed = newValue
      case .finished: finished = newValue
      case .working: working = newValue
      }
    }
  }

  var total: Int { needs + failed + finished + working }
}

struct PushPatch {
  var machine: String
  var session: String
  var title: String
  var status: WidgetStatus
}

extension PushPatch {
  /**
   * The status change an alert push names, or nil when it names none. Expo nests the message's `data`
   * under `body` (expo-notifications NotificationRecords.swift); the daemon sends `needs`, `failed` or `finished`.
   */
  init?(userInfo: [AnyHashable: Any], title: String) {
    guard let data = userInfo["body"] as? [String: Any],
          let machine = data["environmentId"] as? String,
          let session = data["sessionId"] as? String,
          let word = data["status"] as? String,
          let status = WidgetStatus(rawValue: word), status != .working else { return nil }
    self.init(machine: machine, session: session, title: title, status: status)
  }
}

struct WidgetSnapshot: Codable, Equatable {
  var v: Int
  var writtenAt: Double
  var working: String
  var paired: Bool
  var counts: WidgetCounts
  var sessions: [WidgetSession]
  var machines: [WidgetMachine]

  static func decode(_ json: String) -> WidgetSnapshot? {
    guard let data = json.data(using: .utf8),
          let snapshot = try? JSONDecoder().decode(WidgetSnapshot.self, from: data),
          snapshot.v == 1 else { return nil }
    return snapshot
  }

  static func read(from defaults: UserDefaults?) -> WidgetSnapshot? {
    guard let json = defaults?.string(forKey: widgetSnapshotKey) else { return nil }
    return decode(json)
  }

  func encoded() -> String? {
    guard let data = try? JSONEncoder().encode(self) else { return nil }
    return String(data: data, encoding: .utf8)
  }

  static func appOrder(_ a: WidgetSession, _ b: WidgetSession) -> Bool {
    if a.status.group != b.status.group { return a.status.group < b.status.group }
    if (a.status == .needs) != (b.status == .needs) { return a.status == .needs }
    if a.updatedAt != b.updatedAt { return a.updatedAt > b.updatedAt }
    return a.id < b.id
  }

  func sortedSessions() -> [WidgetSession] { sessions.sorted(by: WidgetSnapshot.appOrder) }

  mutating func apply(push: PushPatch, now: Double) {
    if let index = sessions.firstIndex(where: { $0.machine == push.machine && $0.id == push.session }) {
      counts[sessions[index].status] = max(0, counts[sessions[index].status] - 1)
      sessions[index].status = push.status
      sessions[index].updatedAt = now
      if push.status != .needs && push.status != .failed { sessions[index].detail = nil }
    } else {
      sessions.append(WidgetSession(machine: push.machine, id: push.session, title: push.title, status: push.status, updatedAt: now))
    }
    counts[push.status] += 1
    sessions = Array(sortedSessions().prefix(widgetSessionLimit))
  }
}
