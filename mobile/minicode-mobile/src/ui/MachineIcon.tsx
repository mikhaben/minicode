import { memo } from 'react';
import { defaultMachineIcon, MACHINE_ICONS, type MachineIconName } from '@minicode/core';
import { useMachines, type MachineKey } from '../data/machines';
import { Icon } from './Icon';


/** A machine's saved icon when this client knows it, else the paired-machine default. */
export function machineIconName(icon: string | undefined): MachineIconName {
  return (MACHINE_ICONS as readonly string[]).includes(icon ?? '') ? icon as MachineIconName : defaultMachineIcon('paired');
}

/** The icon a machine gives itself (saved while it is offline), else the paired-machine default. */
export function useMachineIcon(machineKey: MachineKey): MachineIconName {
  return machineIconName(useMachines().find(machine => machine.environmentId === machineKey)?.icon);
}

export const MachineIcon = memo(function MachineIcon({ machineKey, size = 18, color }: { machineKey: MachineKey; size?: number; color?: string }) {
  return <Icon name={useMachineIcon(machineKey)} size={size} color={color} />;
});
