import { Pressable, StyleSheet, Text } from 'react-native';
import { effortChoice, effortSetting, pickedAgent, rowModel } from '@minicode/minibot';
import { liveModals } from '../modals/modals';
import { Icon } from '../ui/Icon';
import { type } from '../theme/type';
import { colors, themed } from '../theme/tokens';
import type { useSessionAgent } from './sessionAgent';

/**
 * The model chip in the row under the composer: it names the chat's model and opens the model sheet, which opens on
 * Favorites when the model is one, the phone's form of the desktop chip's favorites menu.
 */
export function ModelChip({ environmentId, agent, disabled = false }: { environmentId: string; agent: ReturnType<typeof useSessionAgent>; disabled?: boolean }) {
  const { agents, row, busy, apply } = agent;
  if (!agents || !row) return null;
  const name = rowModel(agents, row)?.name ?? row.model;
  async function choose() {
    if (!agents || !row) return;
    const picked = await liveModals.openUntilClosed('model-picker', { environmentId, projectId: row.projectId, title: 'Model', selected: row, boundHarness: row.harness });
    if (picked && (picked.harness !== row.harness || picked.id !== row.model)) void apply(pickedAgent(agents, row, picked));
  }
  const off = disabled || busy;
  return <Pressable accessibilityRole="button" accessibilityLabel={`Model: ${name}`} accessibilityState={{ disabled: off }} disabled={off} hitSlop={4} onPress={() => { void choose(); }} style={[styles.chip, off && styles.off]}>
    <Text numberOfLines={1} style={styles.name}>{name}</Text><Icon name="chevron-down" size={14} color={colors.ink3} />
  </Pressable>;
}
/** The effort chip beside it, on a model that offers effort; a pick applies from the next turn, as in Settings › Engine. */
export function EffortChip({ agent, disabled = false }: { agent: ReturnType<typeof useSessionAgent>; disabled?: boolean }) {
  const { agents, row, busy, apply } = agent;
  const model = agents && row && rowModel(agents, row), effort = model && effortSetting(model);
  if (!effort || !row) return null;
  const settings = row.modelSettings ?? {}, { value, shown, labels, valueOf } = effortChoice(effort, settings);
  async function choose() {
    const picked = await liveModals.openUntilClosed('choice', { title: effort!.label, options: labels, selected: shown });
    const next = picked === undefined ? undefined : valueOf(picked);
    if (next !== undefined && next !== value) void apply({ harness: row!.harness, model: row!.model, modelSettings: { ...settings, [effort!.id]: next } });
  }
  const off = disabled || busy;
  return <Pressable accessibilityRole="button" accessibilityLabel={`Effort: ${shown}`} accessibilityState={{ disabled: off }} disabled={off} hitSlop={4} onPress={() => { void choose(); }} style={[styles.chip, off && styles.off]}>
    <Text numberOfLines={1} style={styles.name}>{shown}</Text><Icon name="chevron-down" size={14} color={colors.ink3} />
  </Pressable>;
}
const styles = themed(() => StyleSheet.create({
  chip: { flexDirection: 'row', alignItems: 'center', gap: 4, maxWidth: 180, height: 36, paddingHorizontal: 10, borderRadius: 999 },
  off: { opacity: 0.4 },
  name: { ...type.meta, flexShrink: 1, fontSize: 14, color: colors.ink2 },
}));
