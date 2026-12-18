import { parsePairingLink } from '@minicode/host/pairing';

type Permission = { granted: boolean; canAskAgain: boolean };
type ScanState = { camera: boolean; refused: boolean; error?: string };

export function createPairingScanner(options: {
  requestPermission(): Promise<unknown>;
  resolve(link: string): void;
  errorText(error: unknown): string;
  changed?(): void;
}) {
  let state: ScanState = { camera: false, refused: false };
  let asked = false, closed = false;
  const listeners = new Set<() => void>();
  function publish(next: ScanState) {
    if (closed || (next.camera === state.camera && next.refused === state.refused && next.error === state.error)) return;
    state = next; options.changed?.();
    for (const listener of listeners) listener();
  }
  return {
    getSnapshot: () => state,
    subscribe(listener: () => void) { listeners.add(listener); return () => { listeners.delete(listener); }; },
    update(permission: Permission | null, ready: boolean) {
      if (closed) return;
      publish({ ...state, camera: ready && permission?.granted === true, refused: !!permission && !permission.granted && !permission.canAskAgain });
      if (!permission || permission.granted || !permission.canAskAgain || asked) return;
      asked = true;
      void options.requestPermission().catch(() => publish({ ...state, error: 'Could not request camera permission' }));
    },
    scan(data: string) {
      if (closed || !state.camera) return;
      try { parsePairingLink(data); } catch (error) { publish({ ...state, error: options.errorText(error) }); return; }
      publish({ ...state, camera: false, error: undefined });
      closed = true; options.resolve(data.trim());
    },
    cancel() { state = { ...state, camera: false }; closed = true; listeners.clear(); },
  };
}
