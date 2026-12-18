import { host } from "@minicode/host";
import { documentKey, type VersionedDoc } from "./storage/versioned";

const reportedInvalid = new Set<string>();
function parseDocument<T>(doc: VersionedDoc<T>, value: unknown): T | undefined {
  if (value == null) return undefined;
  let reason: string;
  try {
    const parsed = doc.parse(value);
    if (parsed !== undefined) return parsed;
    reason = `value rejected by version ${doc.version} parser`;
  } catch (error) {
    reason = error instanceof Error ? error.message : String(error);
  }
  const diagnostic = `${documentKey(doc)}: ${reason}`;
  if (!reportedInvalid.has(diagnostic)) {
    reportedInvalid.add(diagnostic);
    console.error(`Invalid client document ${diagnostic}`);
  }
  return undefined;
}

export async function readVersionedClientDocument<T>(doc: VersionedDoc<T>): Promise<T | undefined> {
  return parseDocument(doc, (await host.call("client.document.get", { key: documentKey(doc) })).value);
}

export function watchVersionedClientDocument<T>(doc: VersionedDoc<T>, onValue: (value: T | undefined) => void): () => void {
  return watchClientDocument<unknown>(documentKey(doc), value => onValue(parseDocument(doc, value)));
}

/**
 * Follows a client document on the connected daemon: its current value, then every change.
 * A document never written arrives as undefined. The value is the stored JSON as is, so
 * callers check its shape. Returns the function that stops watching.
 */
export function watchClientDocument<T>(
  key: string,
  onValue: (value: T | undefined) => void,
  opts: { env?: string } = {},
): () => void {
  const receive = (document: { value?: unknown }) => onValue(document.value == null ? undefined : document.value as T);
  const subscription = host.subscribe("client.document", { key }, { snapshot: receive, event: receive }, opts.env ? { env: opts.env } : undefined);
  return () => subscription.close();
}

/** Sets one entry of an object document, or removes it with `null`. */
export async function updateClientDocumentEntry(key: string, entry: string, value: unknown, opts: { env?: string } = {}): Promise<void> {
  await host.call("client.document.update", { key, entry, value }, { env: opts.env });
}

export async function setClientDocument(key: string, value: unknown, opts: { env?: string } = {}): Promise<void> {
  await host.call("client.document.set", { key, value }, { env: opts.env });
}
