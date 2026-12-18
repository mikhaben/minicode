import { useEffect, type ReactNode } from 'react';
import { Keyboard } from 'react-native';
import { GorhomModalsWrapper } from '@minicode/modals/gorhom';
import { onMachineConnections } from '../app/hostRuntime';
import { savedMachines } from '../data/machineList';
import { listsRows } from '../data/machines';
import { toast } from '../ui/Toast';
import { SheetContainer } from './SheetContainer';
import { SHEETS } from './registry';
import { sheets } from './sheetContext';
import { cancelCatalogRead } from './useCatalogRead';

function machineOf(props: object): string | undefined {
  const named = props as { machine?: unknown; machineKey?: unknown };
  return typeof named.machine === 'string' ? named.machine : typeof named.machineKey === 'string' ? named.machineKey : undefined;
}

export function SheetsProvider({ children }: { children: ReactNode }) {
  useEffect(() => onMachineConnections(() => {
    sheets.closeWhere(request => {
      const machine = machineOf(request.props);
      if (machine === undefined || listsRows(machine)) return false;
      toast({ text: `Closed: ${savedMachines().find(item => item.environmentId === machine)?.name ?? machine} is offline` });
      return true;
    });
  }), []);
  return <sheets.Provider entries={SHEETS} Container={SheetContainer} Wrapper={GorhomModalsWrapper}
    maxStack={2} limitName="sheet_stack" onBeforeOpen={Keyboard.dismiss}
    onRemoved={(info, reason) => { if (!info.contentMounted || reason === 'unmount') cancelCatalogRead(info.data); }}>
    {children}
  </sheets.Provider>;
}
