import { createContext, createRef, memo, useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, type ComponentType, type Context, type ReactNode } from 'react';

export type ModalDef = { props: object; result: unknown; data: unknown };
export type ModalDefs = Record<string, ModalDef>;
export type BaseConfig = { stackBehavior?: 'push' | 'replace'; onDismissed?: (value: unknown) => void };
export type ModalHandle = { present(): void; dismiss(): void };
export type ContainerProps<Config> = {
  handle: { current: ModalHandle | null }; config: Config;
  onOpened(): void; onDismiss(): void; children: ReactNode;
};
export type ModalContentProps<D extends ModalDef> = { data: D['data']; resolve(value: D['result']): void };
export type ModalEntry<D extends ModalDef, Config> = {
  component: ComponentType<D['props'] & ModalContentProps<D>>;
  config?: Partial<Config>; prefetch?: (props: D['props']) => D['data'];
};
export type ModalRequestInfo<Defs extends ModalDefs> = {
  id: number; kind: keyof Defs & string; props: object; shown: boolean; contentMounted: boolean; data: unknown;
};
export type RemovalReason = 'resolved' | 'closed' | 'dismissed' | 'refused' | 'unmount';
export type ProviderProps<Defs extends ModalDefs, Config extends BaseConfig> = {
  entries: { [K in keyof Defs]: ModalEntry<Defs[K], Config> };
  Container: ComponentType<ContainerProps<Config>>;
  Wrapper?: ComponentType<{ children: ReactNode }>;
  maxStack: number; limitName?: string; defer?: () => Promise<void>;
  onBeforeOpen?: () => void;
  onRemoved?: (request: ModalRequestInfo<Defs>, reason: RemovalReason) => void;
  children: ReactNode;
};
export type ModalSystem<Defs extends ModalDefs, Config extends BaseConfig> = {
  Provider: ComponentType<ProviderProps<Defs, Config>>;
  open<K extends keyof Defs & string>(kind: K, props: Defs[K]['props'], config?: Partial<Config>): Promise<Defs[K]['result'] | undefined>;
  openUntilClosed<K extends keyof Defs & string>(kind: K, props: Defs[K]['props'], config?: Partial<Config>): Promise<Defs[K]['result'] | undefined>;
  close(): void;
  closeWhere(match: (request: ModalRequestInfo<Defs>) => boolean): number;
  useOpened(): Promise<void>; useReady(): boolean;
  useVisibleKinds(): ReadonlySet<keyof Defs>;
  VisibilityContext: Context<ReadonlySet<keyof Defs>>;
};

function sameProps(a: object, b: object): boolean {
  const left = a as Record<string, unknown>, right = b as Record<string, unknown>;
  const keys = Object.keys(left);
  return keys.length === Object.keys(right).length && keys.every(key => left[key] === right[key]);
}
function nextCalmFrame(): Promise<void> {
  const runtime = globalThis as typeof globalThis & { requestAnimationFrame(callback: () => void): unknown };
  return new Promise(resolve => runtime.requestAnimationFrame(() => runtime.requestAnimationFrame(() => resolve())));
}
function signal() {
  let resolve = () => {};
  const promise = new Promise<void>(settle => { resolve = settle; });
  return { promise, resolve };
}
function Passthrough({ children }: { children: ReactNode }) { return <>{children}</>; }

export function createModals<Defs extends ModalDefs, Config extends BaseConfig = BaseConfig>(): ModalSystem<Defs, Config> {
  type Kind = keyof Defs & string;
  type Request = ModalRequestInfo<Defs> & {
    config: Config; handle: { current: ModalHandle | null }; opened: ReturnType<typeof signal>;
    component: ComponentType<ModalContentProps<ModalDef>>;
    resolve(value: unknown): void; result: unknown; settled: boolean; reason?: RemovalReason;
  };
  type Api = { open(kind: Kind, props: object, config?: Partial<Config>): Promise<unknown>; close(): void; closeWhere(match: (request: ModalRequestInfo<Defs>) => boolean): number };
  let api: Api | undefined;
  let nextId = 0;
  const VisibilityContext = createContext<ReadonlySet<keyof Defs>>(new Set());
  const OpenedContext = createContext<Promise<void>>(Promise.resolve());

  function Content({ request, resolve }: { request: Request; resolve(value: unknown): void }) {
    useLayoutEffect(() => { request.contentMounted = true; }, [request]);
    const Component = request.component;
    return <OpenedContext.Provider value={request.opened.promise}><Component {...request.props} data={request.data} resolve={resolve} /></OpenedContext.Provider>;
  }
  const RequestHost = memo(function RequestHost({ request, Container, complete, onResolve }: {
    request: Request; Container: ComponentType<ContainerProps<Config>>;
    complete(request: Request): void; onResolve(request: Request, value: unknown): void;
  }) {
    useEffect(() => {
      if (request.settled) complete(request);
      else request.handle.current?.present();
    }, [complete, request]);
    const dismissed = useCallback(() => complete(request), [complete, request]);
    const resolve = useCallback((value: unknown) => onResolve(request, value), [onResolve, request]);
    return <Container handle={request.handle} config={request.config} onOpened={request.opened.resolve} onDismiss={dismissed}>
      <Content request={request} resolve={resolve} />
    </Container>;
  });

  function Provider({ entries, Container, Wrapper = Passthrough, maxStack, limitName = 'modal_stack', defer = nextCalmFrame, onBeforeOpen, onRemoved, children }: ProviderProps<Defs, Config>) {
    const [shown, setShown] = useState<readonly Request[]>([]);
    const requests = useRef<Request[]>([]);
    const mounted = useRef(true);
    const removed = useRef(onRemoved);
    removed.current = onRemoved;
    const visibleKinds = useMemo(() => new Set(shown.map(request => request.kind)), [shown]);
    const apply = useCallback((update: (list: Request[]) => Request[]) => {
      requests.current = update(requests.current);
      if (mounted.current) setShown(requests.current.filter(request => request.shown));
    }, []);
    const settle = useCallback((request: Request, value: unknown) => {
      if (request.settled) return;
      request.settled = true;
      request.result = value;
      request.resolve(value);
    }, []);
    const complete = useCallback((request: Request) => {
      if (!requests.current.includes(request)) return;
      settle(request, undefined);
      apply(list => list.filter(item => item !== request));
      removed.current?.(request, request.reason ?? 'dismissed');
      request.config.onDismissed?.(request.result);
    }, [apply, settle]);
    const dismiss = useCallback((request: Request, reason: RemovalReason, value?: unknown) => {
      if (!requests.current.includes(request) || request.settled) return;
      request.reason = reason;
      settle(request, value);
      if (request.shown && request.handle.current) request.handle.current.dismiss();
      else complete(request);
    }, [complete, settle]);
    const onResolve = useCallback((request: Request, value: unknown) => dismiss(request, 'resolved', value), [dismiss]);
    const close = useCallback(() => {
      const top = requests.current[requests.current.length - 1];
      if (top) dismiss(top, 'closed');
    }, [dismiss]);
    const closeWhere = useCallback((match: (request: ModalRequestInfo<Defs>) => boolean) => {
      const matches = requests.current.filter(request => !request.settled && match(request));
      for (const request of matches) dismiss(request, 'closed');
      return matches.length;
    }, [dismiss]);
    const open = useCallback((kind: Kind, props: object, config?: Partial<Config>) => new Promise<unknown>((resolve, reject) => {
      if (!mounted.current || requests.current.some(request => request.kind === kind && sameProps(request.props, props))) {
        resolve(undefined);
        config?.onDismissed?.(undefined);
        return;
      }
      const entry = entries[kind];
      const merged = { ...entry.config, ...config } as Config;
      const stacked = merged.stackBehavior === 'push' ? requests.current.length + 1 : 1;
      if (stacked > maxStack) { reject(new Error(`${limitName}=${maxStack}, asked for ${stacked}`)); merged.onDismissed?.(undefined); return; }
      let data: unknown;
      try { data = entry.prefetch?.(props); }
      catch (error) { reject(error); merged.onDismissed?.(undefined); return; }
      if (data && typeof (data as Promise<unknown>).catch === 'function') (data as Promise<unknown>).catch(() => {});
      const request: Request = {
        id: ++nextId, kind, props, config: merged, data, handle: createRef(), opened: signal(),
        component: entry.component as ComponentType<ModalContentProps<ModalDef>>,
        resolve, result: undefined, settled: false, shown: false, contentMounted: false,
      };
      apply(list => [...list, request]);
      onBeforeOpen?.();
      void defer().then(() => {
        if (!requests.current.includes(request)) return;
        request.shown = true;
        apply(list => [...list]);
      });
    }), [apply, defer, entries, limitName, maxStack, onBeforeOpen]);
    useEffect(() => {
      const bound = { open, close, closeWhere };
      api = bound;
      return () => { if (api === bound) api = undefined; };
    }, [open, close, closeWhere]);
    useEffect(() => {
      mounted.current = true;
      return () => {
        mounted.current = false;
        for (const request of [...requests.current]) { request.reason = 'unmount'; complete(request); }
      };
    }, [complete]);
    return <Wrapper><VisibilityContext.Provider value={visibleKinds}>
      {children}
      {shown.map(request => <RequestHost key={request.id} request={request} Container={Container} complete={complete} onResolve={onResolve} />)}
    </VisibilityContext.Provider></Wrapper>;
  }
  const open: ModalSystem<Defs, Config>['open'] = (kind, props, config) => {
    if (!api) return Promise.reject(new Error('modal provider is not mounted'));
    return api.open(kind, props, config) as ReturnType<ModalSystem<Defs, Config>['open']>;
  };
  const openUntilClosed: ModalSystem<Defs, Config>['openUntilClosed'] = (kind, props, config) => new Promise(resolve => {
    open(kind, props, { ...config, onDismissed: value => { config?.onDismissed?.(value); resolve(value as Defs[typeof kind]['result'] | undefined); } } as Partial<Config>).catch(() => resolve(undefined));
  });
  function useOpened() { return useContext(OpenedContext); }
  function useReady() {
    const opened = useOpened();
    const [ready, setReady] = useState(false);
    useEffect(() => {
      let live = true;
      void opened.then(() => { if (live) setReady(true); });
      return () => { live = false; };
    }, [opened]);
    return ready;
  }
  return { Provider, open, openUntilClosed, close: () => api?.close(), closeWhere: match => api?.closeWhere(match) ?? 0,
    useOpened, useReady, useVisibleKinds: () => useContext(VisibilityContext), VisibilityContext };
}
