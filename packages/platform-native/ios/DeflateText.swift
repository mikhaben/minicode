import Foundation
import zlib

enum DeflateText {
  static let kind: UInt8 = 3
  static let headerBytes = 5
  static let maximumTextBytes = 4 * 1024 * 1024

  static func inflate(_ frame: Data) -> String? {
    guard frame.count > headerBytes, frame.first == kind else { return nil }
    return frame.withUnsafeBytes { (bytes: UnsafeRawBufferPointer) -> String? in
      let declared = Int(UInt32(bigEndian: bytes.loadUnaligned(fromByteOffset: 1, as: UInt32.self)))
      guard declared <= maximumTextBytes else { return nil }
      return text(UnsafeRawBufferPointer(rebasing: bytes[headerBytes...]), declared: declared)
    }
  }

  private static func text(_ deflated: UnsafeRawBufferPointer, declared: Int) -> String? {
    guard let input = deflated.bindMemory(to: Bytef.self).baseAddress else { return nil }
    return withUnsafeTemporaryAllocation(of: UInt8.self, capacity: declared + 1) { output -> String? in
      var stream = z_stream()
      guard inflateInit2_(&stream, -MAX_WBITS, ZLIB_VERSION, Int32(MemoryLayout<z_stream>.size)) == Z_OK else { return nil }
      defer { inflateEnd(&stream) }
      stream.next_in = UnsafeMutablePointer(mutating: input)
      stream.avail_in = uInt(deflated.count)
      stream.next_out = output.baseAddress
      stream.avail_out = uInt(declared + 1)
      guard zlib.inflate(&stream, Z_FINISH) == Z_STREAM_END, Int(stream.total_out) == declared else { return nil }
      return String(decoding: UnsafeBufferPointer(rebasing: output[..<declared]), as: UTF8.self)
    }
  }
}
