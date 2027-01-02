export const PAGE_BYTES = Math.floor(512 * 1024 / 3) * 3;
export const PAGES_IN_FLIGHT = 4;

export async function readPagesAhead<P extends { offset: number; size: number }>(
  read: (offset: number, signal: AbortSignal) => Promise<P>,
  take: (page: P, offset: number) => void,
  { size, signal }: { size?: number; signal?: AbortSignal } = {},
): Promise<P> {
  const ahead: { offset: number; page: Promise<P> }[] = [];
  const pages = new AbortController();
  const stop = () => pages.abort();
  let step = PAGE_BYTES;
  let end = size;
  let offset = 0;
  let asked = 0;
  const ask = (at: number) => {
    const page = read(at, pages.signal);
    page.catch(() => {});
    ahead.push({ offset: at, page });
    asked = at;
  };
  if (signal?.aborted) stop();
  signal?.addEventListener("abort", stop, { once: true });
  try {
    for (;;) {
      if (!ahead.length) ask(offset);
      while (end !== undefined && ahead.length < PAGES_IN_FLIGHT && asked + step < end) ask(asked + step);
      const page = await ahead.shift()!.page;
      take(page, offset);
      if (page.offset === page.size) return page;
      step = page.offset - offset;
      end = page.size;
      offset = page.offset;
      if (ahead.length && ahead[0]!.offset !== offset) ahead.length = 0;
    }
  } finally {
    signal?.removeEventListener("abort", stop);
    stop();
  }
}
