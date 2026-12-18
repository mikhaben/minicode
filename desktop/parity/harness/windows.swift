import CoreGraphics
import Foundation

let started = DispatchTime.now().uptimeNanoseconds
func stage(_ name: String) {
  let ms = Double(DispatchTime.now().uptimeNanoseconds - started) / 1_000_000
  FileHandle.standardError.write(Data("window-probe \(name) \(ms) ms\n".utf8))
}

stage("main")

func rect(_ bounds: CGRect) -> [String: Double] {
  ["X": bounds.origin.x, "Y": bounds.origin.y, "Width": bounds.size.width, "Height": bounds.size.height]
}

var count: UInt32 = 0
CGGetActiveDisplayList(0, nil, &count)
var ids = [CGDirectDisplayID](repeating: 0, count: Int(count))
CGGetActiveDisplayList(count, &ids, &count)
let displays = ids.prefix(Int(count)).map { rect(CGDisplayBounds($0)) }
stage("displays")
let options: CGWindowListOption = [.optionOnScreenOnly, .excludeDesktopElements]
let listed = CGWindowListCopyWindowInfo(options, kCGNullWindowID) as? [[String: Any]] ?? []
stage("windows")
let windows: [[String: Any]] = listed.map { window in
  [
    "pid": window[kCGWindowOwnerPID as String] as? Int ?? -1,
    "owner": window[kCGWindowOwnerName as String] as? String ?? "",
    "layer": window[kCGWindowLayer as String] as? Int ?? 0,
    "bounds": window[kCGWindowBounds as String] as? [String: Double] ?? [:],
  ]
}
let data = try JSONSerialization.data(withJSONObject: ["displays": displays, "windows": windows])
FileHandle.standardOutput.write(data)
stage("written")
