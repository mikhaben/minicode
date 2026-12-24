import type { HostDataSource } from "@minicode/host";

/**
 * Reads a blob page by page. With `onPage`, each page's base64 goes to it as it arrives and
 * `chunks` stays empty, so a large blob can stream to a file without being held in memory.
 */
export async function readBlob(
  host: Pick<HostDataSource, "call">,
  params: {
    id: string;
    env?: string;
    signal?: AbortSignal;
    size?: number;
    accept?: (mimeType: string) => boolean;
    onPage?: (chunk: string, offset: number, size: number) => void;
  },
): Promise<{ name: string; mimeType: string; size: number; chunks: string[] }> {
  let offset = 0;
  let size = params.size;
  let mimeType: string | undefined;
  let name = "";
  const chunks: string[] = [];
  for (;;) {
    const page = await host.call("blobs.read", { id: params.id, offset }, { env: params.env, signal: params.signal });
    const padding = page.data.endsWith("==") ? 2 : page.data.endsWith("=") ? 1 : 0;
    const bytes = page.data.length / 4 * 3 - padding;
    if ((size !== undefined && size !== page.size) ||
      (mimeType !== undefined && mimeType !== page.mimeType) ||
      !Number.isSafeInteger(page.size) || page.size < 0 || !Number.isSafeInteger(page.offset) ||
      !(page.offset <= page.size && (page.offset > offset || (offset === 0 && page.size === 0 && page.offset === 0))) ||
      page.data.length % 4 !== 0 ||
      !/^[A-Za-z0-9+/]*={0,2}$/.test(page.data) ||
      bytes !== page.offset - offset || (page.offset < page.size && bytes % 3 !== 0))
      throw new Error(`Blob ${params.id} has an invalid page at offset ${offset}`);
    if (params.accept && !params.accept(page.mimeType))
      throw new Error(`Blob ${params.id} has an unsupported type ${page.mimeType} at offset ${offset}`);
    if (mimeType === undefined) name = page.name;
    size = page.size;
    mimeType = page.mimeType;
    if (bytes > 0) {
      if (params.onPage) params.onPage(page.data, offset, page.size);
      else chunks.push(page.data);
    }
    offset = page.offset;
    if (offset === size) return { name, mimeType, size, chunks };
  }
}
