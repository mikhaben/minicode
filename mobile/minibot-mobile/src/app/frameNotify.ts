export function frameNotify(frame: (run: () => void) => number = requestAnimationFrame, cancelFrame: (handle: number) => void = cancelAnimationFrame) {
  const pending = new Set<() => void>();
  let handle: number | undefined;
  const flush = () => { handle = undefined; const runs = [...pending]; pending.clear(); for (const run of runs) run(); };
  return {
    notify(run: () => void) { pending.add(run); handle ??= frame(flush); return () => { pending.delete(run); }; },
    dispose() { if (handle !== undefined) cancelFrame(handle); handle = undefined; pending.clear(); },
  };
}
