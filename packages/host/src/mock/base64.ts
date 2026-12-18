const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
export function encodeBase64(bytes: readonly number[] | Uint8Array): string {
  let text = "";
  for (let i = 0; i < bytes.length; i += 3) {
    const bits = (bytes[i] << 16) | ((bytes[i + 1] ?? 0) << 8) | (bytes[i + 2] ?? 0);
    text += alphabet[(bits >>> 18) & 63] + alphabet[(bits >>> 12) & 63] + (i + 1 < bytes.length ? alphabet[(bits >>> 6) & 63] : "=") + (i + 2 < bytes.length ? alphabet[bits & 63] : "=");
  }
  return text;
}
export function decodeBase64(text: string): number[] {
  const bytes: number[] = [];
  let bits = 0, count = 0;
  for (const char of text.replace(/=+$/, "").replace(/-/g, "+").replace(/_/g, "/")) {
    const value = alphabet.indexOf(char);
    if (value < 0) throw new Error("Invalid base64");
    bits = (bits << 6) | value; count += 6;
    if (count >= 8) { count -= 8; bytes.push((bits >>> count) & 255); }
  }
  return bytes;
}
/** The daemon's session cursor version (backend `sync.rs` `CURSOR_VERSION`); a cursor of another one reads as no base. */
const CURSOR_VERSION = 2;
export function sessionCursor(id: string, revision: number): string {
  const text = JSON.stringify([CURSOR_VERSION, id, revision]).replace(/[^\x00-\x7f]/g, (char) => `\\u${char.charCodeAt(0).toString(16).padStart(4, "0")}`);
  return encodeBase64(Array.from(text, (char) => char.charCodeAt(0))).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}
export function cursorRevision(cursor: string | undefined, id: string): number | undefined {
  if (!cursor) return undefined;
  try {
    const value: unknown = JSON.parse(String.fromCharCode(...decodeBase64(cursor)));
    return Array.isArray(value) && value.length === 3 && value[0] === CURSOR_VERSION && value[1] === id && Number.isSafeInteger(value[2]) && value[2] >= 0 ? value[2] : undefined;
  } catch { return undefined; }
}
