import { createContext, useContext, useEffect, useState, useSyncExternalStore, type ReactNode } from 'react';
import { host } from '@minicode/host';
import { ClientCommands } from '../data/commands';
import { machineCaches, nativeClient } from '../data/clientRuntime';

const ClientContext = createContext<ClientCommands | undefined>(undefined);
export function ClientProvider({ children }: { children: ReactNode }) {
  const [commands] = useState(() => new ClientCommands(nativeClient.commands, machineCaches.drafts, nativeClient.queuedSends));
  useEffect(() => host.onOutbox(commands.updateOutbox), [commands]);
  useEffect(() => () => commands.dispose(), [commands]);
  return <ClientContext.Provider value={commands}>{children}</ClientContext.Provider>;
}
export function useClientCommands() {
  const client = useContext(ClientContext);
  if (!client) throw new Error('ClientProvider is missing');
  return client;
}
export function useClient() {
  const client = useClientCommands();
  const snapshot = useSyncExternalStore(client.subscribe, client.getSnapshot);
  return { client, snapshot };
}
