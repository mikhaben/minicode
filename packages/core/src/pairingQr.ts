import type { PairingQr } from "@minicode/protocol";

/** The light margin a QR reader needs around the symbol: 4 modules (ISO/IEC 18004). */
export const QR_QUIET_ZONE = 4;

/**
 * The dark modules of `auth.pairing.create`'s `qr` as one SVG path, shifted by the quiet zone, and the side of
 * the square that holds them; `null` when `modules` doesn't hold `size × size` of them.
 */
export function qrPath(qr: PairingQr): { side: number; d: string } | null {
  const { size, modules } = qr;
  if (!Number.isInteger(size) || size <= 0 || modules.length !== size * size)
    return null;
  let d = "";
  for (let index = 0; index < modules.length; index++) {
    if (modules[index] !== "1") continue;
    const x = (index % size) + QR_QUIET_ZONE;
    const y = Math.floor(index / size) + QR_QUIET_ZONE;
    d += `M${x} ${y}h1v1h-1z`;
  }
  return { side: size + 2 * QR_QUIET_ZONE, d };
}
