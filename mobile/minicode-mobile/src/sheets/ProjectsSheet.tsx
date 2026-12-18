import { useState } from 'react';
import { StyleSheet, View } from 'react-native';
import { displayName, environmentStatusKind, MACHINE_STATUS_WORD, projectTitle, type Environment } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import type { HostProject } from '@minicode/protocol';
import { useFeedIndexes } from '../data/homeFeed';
import { useSavedMachines } from '../data/machineList';
import { useListingMachines, useMachines, type MachineKey } from '../data/machines';
import { usePrefs } from '../data/prefs';
import { homeRowStatus, useIndexValue, useSessionIndex, type HomeItem, type HomeRow, type SessionIndex } from '../data/sessionIndex';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { GroupLabel } from '../ui/GroupLabel';
import { projectLead } from '../ui/ProjectMark';
import { MachineIcon } from '../ui/MachineIcon';
import { HeaderButton } from '../ui/PageHeader';
import { Seg } from '../ui/Seg';
import { SheetHeader } from './SheetHeader';
import { SheetRow } from './SheetRow';
import { SheetCount, SheetTile } from './sheetParts';
import type { SheetContentProps } from './sheetContext';


/**
 * The project and machine picker (mockup `projectsSheet`, app.js:507-523). `home` lists every
 * machine's projects with their session counts: with two or more machines, tabs pick All or one
 * machine, All heads each machine's projects with its name, and an unreachable machine is a quiet
 * heading with its state and no projects. "+" in the header adds a project to the tab's machine.
 * In `archived` mode the counts are of archived sessions; `new` (the New session title) has no
 * All projects row and disables the machines in `offline`. The other modes take their projects
 * from the caller: `autos` (the Automations list) and `notes` (the Notes list) count per project,
 * `auto` (an automation's project) has no All projects row, and `note` (a note's scope) has All
 * projects, meaning the machine. `machines` off hides the machine rows: a saved note or
 * automation stays on its machine. Picking only a machine is `MachinePickSheet`.
 */
export type ProjectsSheetProps = {
  mode: 'home' | 'archived' | 'new' | 'autos' | 'auto' | 'notes' | 'note'; machineKey: MachineKey; selected?: string; machines: boolean;
  /** Home's machine filter; absent, Home shows every machine. */
  scope?: MachineKey;
  /** Machines that cannot be picked now: offline or unreachable. */
  offline?: readonly MachineKey[];
  /** The caller-listed modes' projects, and in `autos` and `notes` mode each project's count. */
  projects?: readonly HostProject[]; counts?: Readonly<Record<string, number>>;
  /** The All projects count where it is not the sum of `counts`: a note for the whole machine counts under every project. */
  total?: number;
};
/** `feed` is Home's pick: every machine, one machine, or one project on its machine. `browse` adds a project, to `machine` when the sheet knows it. */
export type ProjectsChoice = { kind: 'project'; projectId?: string } | { kind: 'feed'; machine?: MachineKey; projectId?: string } | { kind: 'browse'; machine?: MachineKey } | { kind: 'machine'; machine: MachineKey };

const NONE: ReadonlySet<string> = new Set();

export function ProjectsSheet(props: SheetContentProps<'projects'>) {
  if (props.mode === 'home') return <FeedProjects {...props} />;
  return props.mode === 'archived' || props.mode === 'new' ? <SessionProjects {...props} /> : <ListedProjects {...props} />;
}

type Counts = ReadonlyMap<string, { total: number; needs: number }>;
function countRows(rows: readonly HomeRow[]): Counts {
  const counts = new Map<string, { total: number; needs: number }>();
  for (const row of rows) {
    const { session } = row;
    const count = counts.get(session.projectId) ?? { total: 0, needs: 0 };
    const status = homeRowStatus(row);
    counts.set(session.projectId, { total: count.total + 1, needs: count.needs + (status === 'needs' || status === 'failed' ? 1 : 0) });
  }
  return counts;
}
const sum = (counts: readonly Counts[]) => {
  let total = 0, needs = 0;
  for (const map of counts) for (const count of map.values()) { total += count.total; needs += count.needs; }
  return { total, needs };
};

/** Home's picker over every paired machine's index (root D27, I-D3). */
function FeedProjects({ machineKey, scope, selected, resolve }: SheetContentProps<'projects'>) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const environments = useMachines();
  const saved = useSavedMachines();
  const homeView = usePrefs().prefs.homeView;
  const indexes = useFeedIndexes(saved.filter(machine => machine.state === 'paired').map(machine => machine.environmentId));
  const many = saved.length >= 2;
  const [tab, setTab] = useState<MachineKey | 'all'>(many ? scope ?? 'all' : machineKey);
  const listing = useListingMachines(saved.map(entry => entry.environmentId));
  const reachable = (machine: MachineKey) => listing.includes(machine);
  const shown = indexes.filter(index => reachable(index.machineKey));
  const counts = new Map(shown.map(index => [index.machineKey, countRows(index.getRowItems(false))]));
  // All projects counts what choosing it lists, which Priority narrows to each agent's top row.
  const listed = new Map(shown.map(index => [index.machineKey, homeView === 'priority' ? countRows(index.getFlatRows()) : counts.get(index.machineKey)!]));
  const name = (machine: MachineKey) => { const found = environments.find(item => item.environmentId === machine); return found ? displayName(found) : machine; };
  const all = (machine?: MachineKey) => {
    const count = sum(machine === undefined ? [...listed.values()] : [listed.get(machine) ?? new Map()]);
    return <SheetRow title="All projects" lead={<SheetTile icon="folder" />} tail={<SheetCount count={count.total} needs={count.needs} />}
      on={selected === undefined && scope === machine} onPress={() => resolve({ kind: 'feed', ...(machine === undefined ? {} : { machine }) })} />;
  };
  const projects = (index: SessionIndex) => index.getListedProjects().filter(project => !project.archived).map(project => {
    const count = counts.get(index.machineKey)?.get(project.id);
    return <SheetRow key={`${index.machineKey}\n${project.id}`} title={projectTitle(project)} lead={projectLead(project, index.machineKey, 18)}
      tail={<SheetCount count={count?.total} needs={count?.needs} />} on={selected === project.id && scope === index.machineKey}
      onPress={() => resolve({ kind: 'feed', machine: index.machineKey, projectId: project.id })} />;
  });
  const machine = tab === 'all' ? undefined : tab;
  const index = machine === undefined ? undefined : indexes.find(item => item.machineKey === machine);
  return <View>
    <SheetHeader title="Projects" trailing={<HeaderButton icon="plus" label="Add a project" onPress={() => resolve({ kind: 'browse', ...(machine === undefined ? {} : { machine }) })} />} />
    {many && <View style={styles.tabs}><Seg scroll value={tab} onChange={setTab} options={[
      { value: 'all', label: 'All' },
      ...saved.map(entry => ({ value: entry.environmentId, label: name(entry.environmentId), icon: <MachineIcon machineKey={entry.environmentId} size={16} color={theme.textTertiary} />, disabled: !reachable(entry.environmentId) })),
    ]} /></View>}
    {all(many ? machine : undefined)}
    {machine === undefined
      ? saved.map(entry => {
        const ok = reachable(entry.environmentId);
        const found = indexes.find(item => item.machineKey === entry.environmentId);
        return <View key={entry.environmentId}>
          <View style={!ok && styles.quiet}>
            <GroupLabel value={ok ? name(entry.environmentId) : `${name(entry.environmentId)} · ${stateText(environments, entry.environmentId)}`} icon={{ machine: entry.environmentId }}
              {...(ok ? {} : { accessibilityLabel: `${name(entry.environmentId)}, ${stateText(environments, entry.environmentId)}` })} />
          </View>
          {ok && found && projects(found)}
        </View>;
      })
      : index && projects(index)}
  </View>;
}
/** An unreachable machine's state as its heading names it. */
function stateText(environments: readonly Environment[], machine: MachineKey): string {
  const state = environments.find(item => item.environmentId === machine)?.state;
  return MACHINE_STATUS_WORD[state ? environmentStatusKind(state) : 'disconnected'];
}

/** This iPhone's machines to move the list or note to; one that can't answer is listed but not pickable (root D19). */
function MachineRows({ machineKey, offline = [], resolve }: Pick<SheetContentProps<'projects'>, 'machineKey' | 'offline' | 'resolve'>) {
  const machines = useMachines();
  const listing = useListingMachines(machines.map(machine => machine.environmentId));
  return <>
    <GroupLabel value="Machine" />
    {machines.map(machine => <SheetRow key={machine.environmentId} title={displayName(machine)} lead={<MachineIcon machineKey={machine.environmentId} size={20} />}
      on={machine.environmentId === machineKey} disabled={offline.includes(machine.environmentId) || !listing.includes(machine.environmentId)}
      onPress={() => resolve({ kind: 'machine', machine: machine.environmentId })} />)}
  </>;
}

/** The caller-listed modes, automations and notes: never the session index, which belongs to Home's machine (D42). */
function ListedProjects({ mode, machineKey, selected, machines, projects = [], counts = {}, total, resolve }: SheetContentProps<'projects'>) {
  const counted = mode === 'autos' || mode === 'notes';
  const all = total ?? Object.values(counts).reduce((sum, count) => sum + count, 0);
  return <View>
    <SheetHeader title="Projects" />
    {mode !== 'auto' && <SheetRow title="All projects" lead={<SheetTile icon="folder" />} tail={counted ? <SheetCount count={all} /> : undefined} on={selected === undefined}
      onPress={() => resolve({ kind: 'project' })} />}
    {projects.map(project => <SheetRow key={project.id} title={projectTitle(project)} lead={projectLead(project, machineKey, 18)}
      tail={counted ? <SheetCount count={counts[project.id]} /> : undefined} on={selected === project.id}
      onPress={() => resolve({ kind: 'project', projectId: project.id })} />)}
    {machines && <MachineRows machineKey={machineKey} resolve={resolve} />}
  </View>;
}

function SessionProjects({ mode, machineKey, selected, machines, offline, resolve }: SheetContentProps<'projects'>) {
  const index = useSessionIndex(machineKey);
  const counts = new Map<string, { total: number; needs: number }>();
  const items = useIndexValue(index, current => mode === 'archived' ? current.selectArchivedItems('') : current.selectHomeItems('projects', NONE, ''));
  const listed = useIndexValue(index, current => current.getListedProjects());
  const projects = mode === 'archived' ? listed : listed.filter(project => !project.archived);
  // All projects counts every row, those of folders the user never added included, which have no header.
  const all = items.filter(item => item.kind === 'row').length;
  for (const item of items as readonly HomeItem[]) if (item.kind === 'header' && item.projectId) counts.set(item.projectId, item.counts);
  return <View>
    <SheetHeader title="Projects" trailing={mode === 'new' ? <HeaderButton icon="plus" label="Add a project" onPress={() => resolve({ kind: 'browse' })} /> : undefined} />
    {mode !== 'new' && <SheetRow title="All projects" lead={<SheetTile icon="folder" />} tail={<SheetCount count={all} />} on={selected === undefined}
      onPress={() => resolve({ kind: 'project' })} />}
    {projects.map(project => <SheetRow key={project.id} title={projectTitle(project)} lead={projectLead(project, machineKey, 18)}
      tail={mode === 'new' ? undefined : <SheetCount count={counts.get(project.id)?.total} needs={counts.get(project.id)?.needs} />} on={selected === project.id}
      onPress={() => resolve({ kind: 'project', projectId: project.id })} />)}
    {machines && <MachineRows machineKey={machineKey} {...(offline ? { offline } : {})} resolve={resolve} />}
  </View>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  tabs: { marginBottom: 10 },
  // Mockup `.slab`'s `.quiet`: a machine's heading while it cannot be reached.
  quiet: { opacity: 0.55 },
});
