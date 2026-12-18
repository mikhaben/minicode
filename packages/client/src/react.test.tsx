// @vitest-environment happy-dom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { useStoreSelector } from "./react";

it("keeps equal array selections stable and reads replaced selectors and sources without an event", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  function source(value: number) {
    const listeners = new Set<() => void>();
    return { getSnapshot: () => value, subscribe(fn: () => void) { listeners.add(fn); return () => { listeners.delete(fn); }; }, put(next: number) { value = next; for (const listener of listeners) listener(); } };
  }
  const a = source(1), b = source(4);
  let rendered: number[] = [], renders = 0;
  function View({ store, select }: { store: typeof a; select: (value: number) => number[] }) {
    rendered = useStoreSelector(store, select, (a, b) => a[0] === b[0]);
    renders++;
    return createElement("span", null, rendered[0]);
  }
  const container = document.createElement("div"), root = createRoot(container);
  const parity = (value: number) => [value % 2];
  try {
    await act(async () => root.render(<View store={a} select={parity} />));
    const known = rendered, count = renders;
    await act(async () => a.put(3));
    expect(rendered).toBe(known);
    expect(renders).toBe(count);
    await act(async () => root.render(<View store={a} select={value => [value * 2]} />));
    expect(container.textContent).toBe("6");
    await act(async () => root.render(<View store={b} select={parity} />));
    expect(container.textContent).toBe("0");
    await act(async () => a.put(5));
    expect(container.textContent).toBe("0");
  } finally { await act(async () => root.unmount()); }
});
