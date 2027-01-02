import { formatRelative } from '@minicode/core';
import { machineSlotsSummary } from '@minicode/core/jobs';
import type { JobBatteryState, RemoteMachineJobsStatus } from '@minicode/protocol';
import { useJobsFeed } from '../../data/jobs';
import type { MachineKey } from '../../data/machines';
import { Group } from '../../ui/Group';
import { Row } from '../../ui/Row';

function batteryLabel(battery: JobBatteryState | undefined): string | undefined {
  if (!battery || battery.kind === 'none') return undefined;
  if (battery.kind === 'unknown') return 'Unknown';
  return battery.charging ? `${battery.percent}% charging` : `${battery.percent}%`;
}

function remoteMachineValue(machine: RemoteMachineJobsStatus, now: number): string {
  if (!machine.online) {
    return machine.lastContactAt != null
      ? `Offline · ${formatRelative(machine.lastContactAt, now)}`
      : 'Offline';
  }
  if (machine.slots == null) return 'Connected';
  const parts = [`${machine.running}/${machine.slots} slots`];
  if (machine.queued > 0) parts.push(`${machine.queued} queued`);
  if (machine.paused) parts.push('paused');
  return parts.join(' · ');
}

export function MachineCapacity({ machine, now }: { machine: MachineKey; now: number }) {
  const { active, error } = useJobsFeed(machine);
  if (!active && error) return null;
  const battery = active?.battery;
  return <Group>
    <Row icon="layers" title="Slots" value={active && machineSlotsSummary(active)} />
    {battery?.kind !== 'none' && <Row icon={battery?.kind === 'reading' && battery.charging ? 'batteryCharging' : 'battery'} title="Battery" value={batteryLabel(battery)} />}
    {active?.remoteMachines?.map(remote => <Row key={remote.environmentId} icon="laptop" title={remote.name} value={remoteMachineValue(remote, now)} />)}
  </Group>;
}
