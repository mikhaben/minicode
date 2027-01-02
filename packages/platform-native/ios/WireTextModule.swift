import ExpoModulesCore

public final class WireTextModule: Module {
  public func definition() -> ModuleDefinition {
    Name("WireText")

    Function("inflateBase64") { (frame: String) -> String? in
      Data(base64Encoded: frame).flatMap(DeflateText.inflate)
    }
  }
}
