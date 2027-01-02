export const PAGE_BYTES = Math.floor(512 * 1024 / 3) * 3;
export const PAGES_IN_FLIGHT = 4;

export async function readPagesAhead<P extends { offset: number; size: number }>(
  read: (offset: number) => Promise<P>,
  take: (page: P, offset: number) => void,
  size?: number,
): Promise<P> {
  const ahead: { offset: number; page: Promise<P> }[] = [];
  let step = PAGE_BYTES;
  let end = size;
  let offset = 0;
  let asked = 0;
  const ask = (at: number) => {
    const page = read(at);
    page.catch(() => {});
    ahead.push({ offset: at, page });
    asked = at;
  };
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
}
