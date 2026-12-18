/**
 * React commits and component renders under a `<Profiler onRender={counter.onRender}>`, counted by
 * walking the committed fiber tree after each commit (t3code's render counter, ea97e8ba31
 * `render-counter.ts`). A fiber that rendered in this commit carries PerformedWork (1); a subtree
 * that bailed out keeps `child === alternate.child` and is not descended, since its fibers keep
 * flags from older commits. `attach` takes any host element of the rendered tree, from which the
 * walk finds the root; the test renderer has no DevTools hook to hand it over.
 */
type Fiber = {
  tag: number; type: unknown; flags: number; alternate: Fiber | null; child: Fiber | null; sibling: Fiber | null; return: Fiber | null; stateNode: unknown;
};
/** FunctionComponent, ClassComponent, ForwardRef, MemoComponent, SimpleMemoComponent. */
const COMPONENT_TAGS = new Set([0, 1, 11, 14, 15]);
const HOST_ROOT = 3;
const PERFORMED_WORK = 1;

function nameOf(fiber: Fiber): string {
  const type = fiber.type as { displayName?: string; name?: string; type?: { displayName?: string; name?: string }; render?: { displayName?: string; name?: string } } | null;
  if (!type || typeof type !== 'object' && typeof type !== 'function') return 'Anonymous';
  const inner = type.type ?? type.render ?? type;
  return type.displayName || inner.displayName || inner.name || 'Anonymous';
}

export type RenderReport = { commits: number; renders: number; components: Record<string, number> };

export function renderCounter() {
  let root: { current: Fiber } | undefined;
  let commits = 0;
  let counts = new Map<string, number>();
  const visit = (fiber: Fiber | null) => {
    for (let node = fiber; node; node = node.sibling) {
      const rendered = COMPONENT_TAGS.has(node.tag) && (node.flags & PERFORMED_WORK) === PERFORMED_WORK;
      if (rendered) { const name = nameOf(node); counts.set(name, (counts.get(name) ?? 0) + 1); }
      const skipped = node.alternate !== null && node.child === node.alternate.child && !rendered;
      if (node.child && !skipped) visit(node.child);
    }
  };
  return {
    /** Finds the root from a host element; call once after the first render. */
    attach(element: object) {
      let fiber = (element as { unstable_fiber?: Fiber | null }).unstable_fiber ?? null;
      while (fiber && fiber.tag !== HOST_ROOT) fiber = fiber.return;
      if (!fiber) throw new Error('renderCounter: no root above the element');
      root = fiber.stateNode as { current: Fiber };
    },
    onRender() {
      if (!root) return;
      commits++;
      visit(root.current.child);
    },
    reset() { commits = 0; counts = new Map(); },
    read(): RenderReport {
      const components = Object.fromEntries([...counts].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0])));
      return { commits, renders: [...counts.values()].reduce((sum, count) => sum + count, 0), components };
    },
  };
}
