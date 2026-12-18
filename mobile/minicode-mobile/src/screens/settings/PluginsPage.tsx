import { useEffect, useRef, useState } from 'react';
import { View } from 'react-native';
import { writeBackendSetting } from '@minicode/core';
import { host } from '@minicode/host';
import type { PluginInfo, PluginsListResult } from '@minicode/protocol';
import { errorMessage } from '../../app/types';
import { useConnection, type MachineKey } from '../../data/machines';
import { useBackendSetting } from '../../data/settings';
import { useConnectionBanner } from '../../ui/ConnectionBanner';
import { ControlRow } from '../../ui/ControlRow';
import { EmptyState } from '../../ui/EmptyState';
import { Group } from '../../ui/Group';
import { LoadingState } from '../../ui/LoadingState';
import { Unreachable, useUnreachable } from '../../ui/MachineGate';
import { useMachinePicker } from '../../ui/MachinePickerLabel';
import { StateView } from '../../ui/StateView';
import { Switch } from '../../ui/Switch';
import { SettingsPage } from './SettingsPage';
import { useTheme } from '../../theme/ThemeProvider';


export function PluginsPage() {
  const { machine, header } = useMachinePicker('Plugins');
  if (machine === undefined) return <SettingsPage title="Plugins"><EmptyState icon="plug" title="No machine paired" /></SettingsPage>;
  return <SettingsPage title="Plugins" header={header}><MachinePlugins key={machine} machine={machine} /></SettingsPage>;
}

function MachinePlugins({ machine }: { machine: MachineKey }) {
  const theme = useTheme();
  const [enabled] = useBackendSetting('plugins.enabled', machine);
  const online = useConnection(machine)?.status.kind === 'open';
  const unreachable = useUnreachable(machine);
  const [listed, setListed] = useState<PluginsListResult>();
  const [error, setError] = useState<string>();
  const [round, setRound] = useState(0);
  const [saving, setSaving] = useState(false);
  const inFlight = useRef(false);
  const mounted = useRef(false);
  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);
  useEffect(() => {
    if (!online) return;
    const controller = new AbortController();
    void host.call('plugins.list', {}, { env: machine, signal: controller.signal }).then(
      value => { if (!controller.signal.aborted) { setListed(value); setError(undefined); } },
      failure => { if (!controller.signal.aborted) setError(errorMessage(failure)); },
    );
    return () => controller.abort();
  }, [machine, online, round]);
  const retry = () => setRound(value => value + 1);
  async function toggle(plugin: PluginInfo, on: boolean) {
    if (!online || plugin.problem || inFlight.current) return;
    inFlight.current = true;
    setSaving(true);
    setError(undefined);
    const remaining = enabled.filter(entry => entry.id !== plugin.id);
    try {
      await writeBackendSetting({ key: 'plugins.enabled', value: on ? [...remaining, { id: plugin.id, digest: plugin.digest }] : remaining }, machine);
      if (mounted.current) retry();
    } catch (failure) {
      if (mounted.current) setError(errorMessage(failure));
    } finally {
      inFlight.current = false;
      if (mounted.current) setSaving(false);
    }
  }
  useConnectionBanner(listed ? [machine] : []);
  if (!listed && unreachable) return <Unreachable machineKey={machine} machineName={unreachable.name} state={unreachable.state} />;
  if (!listed && error) return <StateView message={error} onRetry={retry} />;
  if (!listed) return <LoadingState label="Loading plugins" />;
  return <>
    {error && <StateView message={error} onRetry={retry} />}
    {listed.plugins.length === 0 ? <EmptyState icon="package" title="No plugins" /> : <Group first>
      {listed.plugins.map(plugin => {
        const name = plugin.name || plugin.id;
        const warning = plugin.problem || (plugin.changed ? 'Changed since it was turned on' : undefined) || plugin.lastError?.message;
        const on = !plugin.problem && !plugin.changed && enabled.some(entry => entry.id === plugin.id && entry.digest === plugin.digest);
        return <View key={plugin.id} testID={`plugin-${plugin.id}`}>
          <ControlRow title={name} subtitle={warning || plugin.description || undefined} subtitleColor={warning ? theme.needs : undefined} subtitleLines={1}>
            <Switch label={name} value={on} disabled={!online || saving || !!plugin.problem} onChange={value => { void toggle(plugin, value); }} />
          </ControlRow>
        </View>;
      })}
    </Group>}
    {listed.truncated && <StateView message="This folder holds more plugins than the list shows." />}
  </>;
}
