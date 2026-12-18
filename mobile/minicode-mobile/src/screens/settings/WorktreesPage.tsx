import { useCallback, useState, useSyncExternalStore } from 'react';
import { StyleSheet, Text } from 'react-native';
import {
  backendSettingLoaded, subscribeBackendSetting, worktreeDays, worktreeLocalWarning,
  WORKTREE_INACTIVE_DAYS_DEFAULT, WORKTREE_NAMING_CHOICES, WORKTREE_LOCAL_CHOICES, WORKTREE_SETTLED_DAYS_DEFAULT, type SettingKey,
} from '@minicode/core';
import type { WorktreeKeepWhen } from '@minicode/protocol';
import type { ThemeTokens } from '@minicode/theme';
import { useConnection, type MachineKey } from '../../data/machines';
import { useBackendSetting } from '../../data/settings';
import { font, space } from '../../theme/type';
import { useStyles } from '../../theme/ThemeProvider';
import { Button } from '../../ui/Button';
import { useConnectionBanner } from '../../ui/ConnectionBanner';
import { ControlRow } from '../../ui/ControlRow';
import { EmptyState } from '../../ui/EmptyState';
import { Group } from '../../ui/Group';
import { openSheet } from '../../sheets/sheetContext';
import { useMachinePicker } from '../../ui/MachinePickerLabel';
import { Row } from '../../ui/Row';
import { Switch } from '../../ui/Switch';
import { SettingsPage } from './SettingsPage';

export function WorktreesPage() {
  const { machine, header } = useMachinePicker('Worktrees');
  return <SettingsPage title="Worktrees" header={header}>
    {machine === undefined ? <EmptyState title="No machine paired" /> : <MachineWorktrees key={machine} machine={machine} />}
  </SettingsPage>;
}

function MachineWorktrees({ machine }: { machine: MachineKey }) {
  const [mode, saveMode] = useBackendSetting('worktrees.branchNamingMode', machine);
  const [local, saveLocal] = useBackendSetting('worktrees.keepLocalChanges', machine);
  const loaded = useSyncExternalStore(
    useCallback((listener: () => void) => subscribeBackendSetting('worktrees.branchNamingMode', listener, machine), [machine]),
    () => backendSettingLoaded('worktrees.branchNamingMode', machine),
  );
  const online = useConnection(machine)?.status.kind === 'open';
  const disabled = !loaded || !online;
  useConnectionBanner([machine]);
  const chooseMode = async () => {
    const value = await openSheet('worktree-choice', { title: 'Worktree branch naming', choices: WORKTREE_NAMING_CHOICES, selected: mode });
    const choice = WORKTREE_NAMING_CHOICES.find(choice => choice.value === value);
    if (choice) saveMode(choice.value);
  };
  const chooseLocal = async () => {
    const value = await openSheet('worktree-choice', { title: 'Keep worktrees with local changes', choices: WORKTREE_LOCAL_CHOICES, selected: local });
    const choice = WORKTREE_LOCAL_CHOICES.find(choice => choice.value === value);
    if (choice) saveLocal(choice.value);
  };
  return <>
    {!loaded && <EmptyState inline title={online ? 'Loading settings' : 'Connect to read settings'} />}
    <Group label="Normal" first>
      <Row title="Worktree branch naming" value={WORKTREE_NAMING_CHOICES.find(choice => choice.value === mode)?.label ?? 'Unknown'} chevron disabled={disabled} onPress={() => { void chooseMode(); }} />
      {mode === 'static' && <TextSetting machine={machine} setting="worktrees.branchPrefix" label="Branch prefix" disabled={disabled} />}
      {mode === 'custom' && <TextSetting machine={machine} setting="worktrees.branchInstructions" label="Branch naming instructions" disabled={disabled} />}
      <Flag machine={machine} setting="worktrees.deleteWithSession" label="Delete worktrees with deleted sessions" disabled={disabled} />
      <Flag machine={machine} setting="worktrees.deleteMerged" label="Delete merged worktrees" disabled={disabled} />
      <Days machine={machine} settled={false} disabled={disabled} />
    </Group>
    <Group label="Advanced">
        <Days machine={machine} settled disabled={disabled} />
        <Flag machine={machine} setting="worktrees.deleteUnchanged" label="Delete unchanged worktrees" disabled={disabled} />
        <Row title="Keep worktrees with local changes" value={WORKTREE_LOCAL_CHOICES.find(choice => choice.value === local)?.label ?? 'Unknown'} chevron disabled={disabled} onPress={() => { void chooseLocal(); }} />
        <Safety mode={local} />
        <Flag machine={machine} setting="worktrees.keepUnpushed" label="Keep worktrees with unpushed commits" disabled={disabled} />
    </Group>
    <Safety />
  </>;
}

type FlagKey = Extract<SettingKey, 'worktrees.deleteWithSession' | 'worktrees.deleteMerged' | 'worktrees.deleteUnchanged' | 'worktrees.keepUnpushed'>;
function Flag({ machine, setting, label, disabled }: { machine: MachineKey; setting: FlagKey; label: string; disabled: boolean }) {
  const [value, save] = useBackendSetting(setting, machine);
  return <ControlRow title={label}><Switch label={label} value={value} disabled={disabled} onChange={save} /></ControlRow>;
}

function TextSetting({ machine, setting, label, disabled }: { machine: MachineKey; setting: 'worktrees.branchPrefix' | 'worktrees.branchInstructions'; label: string; disabled: boolean }) {
  const [value, save] = useBackendSetting(setting, machine);
  return <Row title={label} value={value} chevron disabled={disabled} onPress={() => { void openSheet('rename', { title: value, heading: label, label, clearable: true, multiline: setting === 'worktrees.branchInstructions' }).then(next => { if (next !== undefined && next !== value) save(next); }); }} />;
}

function Days({ machine, settled, disabled }: { machine: MachineKey; settled: boolean; disabled: boolean }) {
  const [value, save] = useBackendSetting(settled ? 'worktrees.settledDays' : 'worktrees.inactiveDays', machine);
  const [error, setError] = useState<string>();
  const styles = useStyles(makeStyles);
  const label = settled ? 'Delete settled worktrees' : 'Delete inactive worktrees';
  return <>
    <ControlRow title={label} subtitle={settled ? '0 days removes at the next cleanup.' : undefined}>
      {value !== null && <DaysInput key={value} label={label} value={value} settled={settled} disabled={disabled} save={save} setError={setError} />}
      <Switch label={label} value={value !== null} disabled={disabled} onChange={on => { setError(undefined); save(on ? (settled ? WORKTREE_SETTLED_DAYS_DEFAULT : WORKTREE_INACTIVE_DAYS_DEFAULT) : null); }} />
    </ControlRow>
    {error && <Text accessibilityRole="alert" style={styles.error}>{error}</Text>}
  </>;
}

function DaysInput({ label, value, settled, disabled, save, setError }: { label: string; value: number; settled: boolean; disabled: boolean; save: (days: number) => void; setError: (error: string | undefined) => void }) {
  const edit = async () => {
    const text = await openSheet('rename', { title: String(value), heading: `${label}, days`, label: `${label}, days`, keyboardType: 'number-pad' });
    if (text === undefined) return;
    const next = worktreeDays(text, settled);
    if ('error' in next || next.value === null) setError('error' in next ? next.error : `Enter ${settled ? 0 : 1}–3650 days; asked for ${text}.`);
    else { setError(undefined); if (next.value !== value) save(next.value); }
  };
  return <Button small label={`${value} days`} disabled={disabled} onPress={() => { void edit(); }} />;
}

function Safety({ mode }: { mode?: WorktreeKeepWhen }) {
  const styles = useStyles(makeStyles);
  return <Text style={styles.note}>{mode ? worktreeLocalWarning(mode) : 'Branches and session history are kept. Cleanup can delete ignored files, including .env.'}</Text>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  note: { color: theme.textTertiary, fontSize: font.meta, paddingVertical: space.md, paddingHorizontal: 14 },
  error: { color: theme.failed, fontSize: font.meta, padding: space.md },
});
