import { createContext, useContext, useSyncExternalStore } from "react";
import type { ReactNode, JSX } from "react";
import type { MinibotSource, Action } from "./source";
import type { MinibotState } from "./state";
const SourceContext = createContext<MinibotSource | null>(null);
export function MinibotProvider({
  source,
  children,
}: {
  source: MinibotSource;
  children: ReactNode;
}): JSX.Element {
  return (
    <SourceContext.Provider value={source}>{children}</SourceContext.Provider>
  );
}
function useSource(): MinibotSource {
  const source = useContext(SourceContext);
  if (!source) throw new Error("MinibotProvider is required");
  return source;
}
export function useMinibot<T>(select: (s: MinibotState) => T): T {
  const source = useSource();
  return useSyncExternalStore(
    source.subscribe,
    () => select(source.getState()),
    () => select(source.getState()),
  );
}
export function useDispatch(): (action: Action) => void {
  return useSource().dispatch;
}
