import Foundation

@MainActor
private var notch: NotchWindowController?

@MainActor
@_cdecl("mcw_present")
public func present(
    _ json: UnsafePointer<CChar>, _ send: @escaping @convention(c) (UnsafePointer<CChar>) -> Void
) -> Int32 {
    let input: NotchInput
    do {
        input = try NotchInput.decode(String(cString: json))
    } catch {
        FileHandle.standardError.write(Data("minicode-widget notch: cannot read the notch input: \(error)\n".utf8))
        return 1
    }
    let forward: (String) -> Void = { message in message.withCString { send($0) } }
    let controller = notch ?? NotchWindowController(send: forward)
    controller.send = forward
    notch = controller
    controller.apply(input)
    controller.show()
    return 0
}

@MainActor
@_cdecl("mcw_close")
public func closeNotch() {
    notch?.close()
    notch = nil
}
