import { useEffect, useState } from 'react';
import { StyleSheet, View } from 'react-native';
import { mergeCatalog, skillGroups, skillHarnesses, type FileSkill, type Skill } from '@minicode/core';
import { reasonText } from '../../app/failure';
import { machineSubscribe } from '../../app/hostRuntime';
import type { MachineKey } from '../../data/machines';
import { readSnapshot, writeSnapshot } from '../../data/machineSnapshots';
import { openSheet } from '../../sheets/sheetContext';
import { Badge } from '../../ui/Badge';
import { EmptyState } from '../../ui/EmptyState';
import { ErrorState } from '../../ui/ErrorState';
import { Group } from '../../ui/Group';
import { LoadingState } from '../../ui/LoadingState';
import { useConnectionBanner } from '../../ui/ConnectionBanner';
import { Unreachable, useUnreachable } from '../../ui/MachineGate';
import { useMachinePicker } from '../../ui/MachinePickerLabel';
import { Row } from '../../ui/Row';
import { StateView } from '../../ui/StateView';
import { SettingsPage } from './SettingsPage';


/**
 * Settings › Skills (mockup `skillsPage`, app.js:474-479): the picked machine's global skills, the
 * ones it reports with `user` scope, each with a badge per CLI that loads it; a row opens the skill
 * to read. The page title names the one group, so the list has no group label.
 */
export function SkillsPage() {
  const { machine, header } = useMachinePicker('Skills');
  if (machine === undefined) return <SettingsPage title="Skills"><EmptyState icon="sparkles" title="No machine paired" text="Add a machine to see its skills." /></SettingsPage>;
  return <SettingsPage title="Skills" header={header}><MachineSkills key={machine} machine={machine} /></SettingsPage>;
}

/** An ended topic keeps the skills it last listed beside the error (D53). */
type Listed = { kind: 'loading' } | { kind: 'ready'; skills: readonly Skill[] } | { kind: 'error'; message: string; previous?: readonly Skill[] };
const listedSkills = (listed: Listed) => listed.kind === 'ready' ? listed.skills : listed.kind === 'error' ? listed.previous : undefined;
/**
 * The machine's skills: its last list in this run at once, then the machine's own; Retry opens the
 * topic again. While the machine cannot answer, that list stays under its banner, or the page says
 * why when it has none.
 */
function MachineSkills({ machine }: { machine: MachineKey }) {
  const unreachable = useUnreachable(machine);
  const [listed, setListed] = useState<Listed>(() => {
    const skills = readSnapshot('skills', machine);
    return skills ? { kind: 'ready', skills } : { kind: 'loading' };
  });
  const [round, setRound] = useState(0);
  useEffect(() => {
    const receive = (list: { skills: Parameters<typeof mergeCatalog>[0]; truncated: boolean }) => {
      const skills = mergeCatalog(list.skills, list.truncated);
      writeSnapshot('skills', machine, skills);
      setListed({ kind: 'ready', skills });
    };
    const subscription = machineSubscribe('skills', {}, { snapshot: receive, event: receive, end: reason => {
      if (reason === 'environment_offline') return;
      setListed(current => ({ kind: 'error', message: `Skills unavailable: ${reasonText(reason)}`, previous: listedSkills(current) }));
    } }, machine);
    return () => subscription.close();
  }, [machine, round]);
  const retry = () => setRound(value => value + 1);
  const skills = listedSkills(listed);
  useConnectionBanner(skills ? [machine] : []);
  if (!skills && unreachable) return <Unreachable machineKey={machine} machineName={unreachable.name} state={unreachable.state} />;
  if (listed.kind === 'loading') return <LoadingState label="Loading skills" />;
  if (listed.kind === 'error' && !skills) return <ErrorState context="skills" error={listed.message} onRetry={retry} />;
  // The skills listed before the topic ended stay, with the error above them (D53).
  const stale = listed.kind === 'error' ? <StateView message={listed.message} onRetry={retry} /> : null;
  const global = skillGroups(skills ?? []).find(group => group.scope === 'user')?.skills ?? [];
  if (global.length === 0) return <>{stale}<EmptyState icon="sparkles" title="No global skills" /></>;
  return <>{stale}<Group first>
    {global.map(skill => <SkillRow key={skill.path} machine={machine} skill={skill} />)}
  </Group></>;
}

/** A skill's name and description, then a badge per CLI that loads it. */
function SkillRow({ machine, skill }: { machine: MachineKey; skill: FileSkill }) {
  const harnesses = skillHarnesses(skill);
  return <Row title={skill.name} {...(skill.description ? { subtitle: skill.description } : {})} chevron
    accessibilityLabel={[skill.name, ...harnesses].join(', ')}
    footer={harnesses.length ? <View style={styles.badges}>{harnesses.map(harness => <Badge key={harness} label={harness} />)}</View> : undefined}
    onPress={() => { void openSheet('skill', { machine, skill }); }} />;
}

const styles = StyleSheet.create({
  badges: { flexDirection: 'row', flexWrap: 'wrap', gap: 6, marginTop: 4 },
});
