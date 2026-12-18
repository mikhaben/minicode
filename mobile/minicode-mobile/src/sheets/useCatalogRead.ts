import { useCallback, useEffect, useRef, useState } from 'react';
import { failureText } from '../app/failure';
import { retained, type LoadState } from '../app/types';
import { useConnection, type MachineKey } from '../data/machines';

export function cancelCatalogRead(data: unknown) {
  if (data && typeof data === 'object' && 'cancel' in data && typeof data.cancel === 'function') data.cancel();
}

/** A tap-time catalog of `machine`, retained across explicit retry and that machine's connection-open refreshes (D29, D53). */
export function useCatalogRead<T>(machine: MachineKey, data: Promise<T> & { cancel?: () => void }, load: (signal: AbortSignal) => Promise<T>) {
  const online = useConnection(machine)?.status.kind === 'open';
  const wasOnline = useRef(online);
  const [round, setRound] = useState(0);
  const retry = useCallback(() => setRound(value => value + 1), []);
  const [state, setState] = useState<LoadState<T>>({ kind: 'loading' });
  useEffect(() => {
    const abort = new AbortController();
    const request = round === 0 ? data : load(abort.signal);
    request.then(
      value => { if (!abort.signal.aborted) setState({ kind: 'ready', data: value }); },
      error => { if (!abort.signal.aborted) setState(current => ({ kind: 'error', message: failureText(error), previous: retained(current) } as LoadState<T>)); },
    );
    return () => { abort.abort(); if (round === 0) cancelCatalogRead(data); };
  }, [data, load, round]);
  useEffect(() => {
    if (online && !wasOnline.current) retry();
    wasOnline.current = online;
  }, [online, retry]);
  return { state, retry };
}
