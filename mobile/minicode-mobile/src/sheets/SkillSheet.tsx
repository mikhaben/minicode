import { useCallback, useMemo } from 'react';
import { StyleSheet, View } from 'react-native';
import { BottomSheetScrollView } from '@gorhom/bottom-sheet';
import { host } from '@minicode/host';
import { skillDocument, unreadHeaderMarkdown, type FileSkill, type SkillDocument } from '@minicode/core';
import type { FileText } from '@minicode/protocol';
import { retained } from '../app/types';
import { Markdown } from '../chat/Markdown';
import type { MachineKey } from '../data/machines';
import { Badge } from '../ui/Badge';
import { ErrorState } from '../ui/ErrorState';
import { LoadingState } from '../ui/LoadingState';
import { StateView } from '../ui/StateView';
import { SheetHeader } from './SheetHeader';
import { useSheetReady, type SheetContentProps } from './sheetContext';
import { useCatalogRead } from './useCatalogRead';


export type SkillSheetProps = { machine: MachineKey; skill: FileSkill };

/**
 * The skill's one file on its machine, its `SKILL.md` (the daemon's `skill.path`), through
 * `files.readText` (8 MiB `max_text_file_bytes`), requested at tap time.
 */
export const readSkill = ({ machine, skill }: SkillSheetProps, signal?: AbortSignal): Promise<FileText> =>
  host.call('files.readText', { path: skill.path }, { env: machine, ...(signal ? { signal } : {}) });

/**
 * One skill, read-only: its name in the sheet's header, then its SKILL.md in the skills' standard
 * layout, through the app's Markdown, which mounts once the sheet has opened. A failed read shows as
 * an error state, or above the text a retry kept (D53).
 */
export function SkillSheet({ machine, skill, data }: SheetContentProps<'skill'>) {
  const ready = useSheetReady();
  const load = useCallback((signal: AbortSignal) => readSkill({ machine, skill }, signal), [machine, skill]);
  const { state, retry } = useCatalogRead(machine, data, load);
  const text = retained(state)?.content;
  const parts = useMemo(() => text === undefined ? undefined : skillDocument(text), [text]);
  return <View style={styles.sheet}>
    <SheetHeader title={skill.name} />
    <BottomSheetScrollView showsVerticalScrollIndicator={false} contentContainerStyle={styles.content}>
      {state.kind === 'error' && (parts === undefined ? <ErrorState inline context="skills" error={state.message} onRetry={retry} /> : <StateView message={state.message} onRetry={retry} />)}
      {state.kind === 'error' && parts === undefined ? null : !ready || parts === undefined ? <LoadingState inline label="Loading skill" /> : <SkillText parts={parts} />}
    </BottomSheetScrollView>
  </View>;
}
/**
 * The frontmatter's description as text and its other keys as tags, then the body. A block this
 * can't read shows as written, in a code block.
 */
function SkillText({ parts: { header, body } }: { parts: SkillDocument }) {
  if (header && 'source' in header) return <Markdown text={unreadHeaderMarkdown(header.source, body)} />;
  return <>
    {header?.description ? <Markdown text={header.description} /> : null}
    {header?.tags.length ? <View style={styles.tags}>{header.tags.map((tag, index) => <Badge key={index} label={tag} />)}</View> : null}
    <Markdown text={body} />
  </>;
}

const styles = StyleSheet.create({
  sheet: { flex: 1 },
  content: { paddingHorizontal: 4, gap: 16, paddingBottom: 16 },
  tags: { flexDirection: 'row', flexWrap: 'wrap', gap: 6 },
});
