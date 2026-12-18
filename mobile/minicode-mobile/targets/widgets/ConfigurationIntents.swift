import AppIntents
import WidgetKit

/** A login on one machine, as the small Usage widget's Edit offers it: "Main · MacBook Pro". */
struct LoginEntity: AppEntity {
  static let typeDisplayRepresentation: TypeDisplayRepresentation = "Login"
  static let defaultQuery = LoginQuery()

  let id: String
  let name: String
  let machineName: String

  var displayRepresentation: DisplayRepresentation { DisplayRepresentation(title: "\(name) · \(machineName)") }

  static func all() -> [LoginEntity] {
    (readSnapshot()?.machines ?? []).flatMap { machine in
      machine.logins.map { LoginEntity(id: "\(machine.id)/\($0.id)", name: $0.name, machineName: machine.name) }
    }
  }
}

struct LoginQuery: EntityQuery {
  func entities(for identifiers: [LoginEntity.ID]) async throws -> [LoginEntity] { LoginEntity.all().filter { identifiers.contains($0.id) } }
  func suggestedEntities() async throws -> [LoginEntity] { LoginEntity.all() }
  func defaultResult() async -> LoginEntity? { LoginEntity.all().first }
}

/** A machine with logins, as the medium and large Usage widgets' Edit offers it. */
struct MachineEntity: AppEntity {
  static let typeDisplayRepresentation: TypeDisplayRepresentation = "Machine"
  static let defaultQuery = MachineQuery()

  let id: String
  let name: String

  var displayRepresentation: DisplayRepresentation { DisplayRepresentation(title: "\(name)") }

  static func all() -> [MachineEntity] {
    (readSnapshot()?.machines ?? []).filter { !$0.logins.isEmpty }.map { MachineEntity(id: $0.id, name: $0.name) }
  }
}

struct MachineQuery: EntityQuery {
  func entities(for identifiers: [MachineEntity.ID]) async throws -> [MachineEntity] { MachineEntity.all().filter { identifiers.contains($0.id) } }
  func suggestedEntities() async throws -> [MachineEntity] { MachineEntity.all() }
  func defaultResult() async -> MachineEntity? { MachineEntity.all().first }
}

struct UsageLoginIntent: WidgetConfigurationIntent {
  static let title: LocalizedStringResource = "Login usage"
  @Parameter(title: "Login") var login: LoginEntity?
}

struct UsageMachineIntent: WidgetConfigurationIntent {
  static let title: LocalizedStringResource = "Machine usage"
  @Parameter(title: "Machine") var machine: MachineEntity?
}
