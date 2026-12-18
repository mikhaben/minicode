import { describe, expect, it } from "vitest";
import { qrPath } from "./pairingQr";

describe("pairing QR", () => {
  it("draws each dark module inside a 4-module quiet zone, row by row", () => {
    // A transposed read or a missing quiet zone moves these squares.
    expect(qrPath({ size: 2, modules: "1001" })).toEqual({
      side: 10,
      d: "M4 4h1v1h-1zM5 5h1v1h-1z",
    });
    expect(qrPath({ size: 2, modules: "0100" })?.d).toBe("M5 4h1v1h-1z");
  });

  it("draws nothing from modules that don't fill the square", () => {
    expect(qrPath({ size: 3, modules: "1010" })).toBeNull();
  });
});
