import { parsePairingLink } from "./link";

export const NO_CLIPBOARD_LINK = "The clipboard has no pairing link";
export const NO_SCANNED_LINK = "This QR code has no pairing link";

/** An error under the pairing field; a `transient` one hides itself after a while. */
export type FieldError = { text: string; transient?: boolean };

const message = (error: unknown) => error instanceof Error ? error.message : String(error);
/** `parsePairingLink` refuses text that is not a pairing link at all with `invalid_link`; other reasons name what to fix. */
const notALink = (error: unknown) => (error as { reason?: unknown } | null)?.reason === "invalid_link";

/** Whether `input` holds a pairing link: Continue's enablement. */
export function isPairingLink(input: string): boolean {
  try { parsePairingLink(input); return true; } catch { return false; }
}

/**
 * `input` as a pairing link Continue may confirm, or why not. Connect (`machine`) takes only a link
 * for the saved machine: a code sent to another host would displace this phone there before the
 * other-machine refusal could fire.
 */
export function checkPairingLink(input: string, machine?: { name: string; baseUrl: string }): { link: string; baseUrl: string } | { error: string } {
  const link = input.trim();
  let baseUrl: string;
  try { baseUrl = parsePairingLink(link).baseUrl; } catch (error) { return { error: message(error) }; }
  if (machine && baseUrl.toLowerCase() !== machine.baseUrl.replace(/\/+$/, "").toLowerCase()) return { error: `This pairing link is for another machine, not ${machine.name}` };
  return { link, baseUrl };
}

/** What Paste does with the clipboard's `text`: fill the field with its link, or show why it can't. */
export function clipboardLink(text: string): { link: string } | { error: FieldError } {
  const link = text.trim();
  try { parsePairingLink(link); return { link }; } catch (error) {
    return { error: !link || notALink(error) ? { text: NO_CLIPBOARD_LINK, transient: true } : { text: message(error) } };
  }
}

/** Why a scanned code is not one to pair with. */
export function scanError(error: unknown): string {
  return notALink(error) ? NO_SCANNED_LINK : message(error);
}
