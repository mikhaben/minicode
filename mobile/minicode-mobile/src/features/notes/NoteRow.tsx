import { memo } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { formatRelative, notePreview } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import type { HostProject, Note } from '@minicode/protocol';
import { font, radius, size } from '../../theme/type';
import { useStyles, useTheme } from '../../theme/ThemeProvider';
import { Icon } from '../../ui/Icon';
import { ProjectMark } from '../../ui/ProjectMark';
import { Clocked } from '../automations/AutomationRow';
import type { MachineKey } from '../../data/machines';


/** A note row's top and bottom padding; the notes list starts this much above the page's content line. */
export const NOTE_ROW_PADDING = 9;

/**
 * One note in the list (mockup `.r1`, app.js:511): its title, the first line of its body, then
 * (across projects) where it lives, and when it changed.
 */
export const NoteRow = memo(function NoteRow({ note, project, machine, showScope, onOpen }: {
  note: Note; project?: HostProject; machine: MachineKey; showScope: boolean; onOpen: (id: string) => void;
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const title = note.title || 'Untitled';
  const preview = notePreview(note.body, note.title);
  const projectScoped = note.scope?.kind === 'project';
  return <Pressable accessibilityRole="button" accessibilityLabel={title} onPress={() => onOpen(note.id)} style={({ pressed }) => [styles.row, pressed && styles.pressed]}>
    <Text numberOfLines={1} style={styles.title}>{title}</Text>
    {preview ? <Text numberOfLines={1} style={styles.preview}>{preview}</Text> : null}
    <View style={styles.line}>
      {showScope && (projectScoped && project
        ? <><ProjectMark project={{ cwd: project.cwd, machine }} size={size.metaMascot} /><Text numberOfLines={1} style={styles.meta}>{project.name}</Text></>
        : <><Icon name="folder" size={font.meta} color={theme.textTertiary} /><Text numberOfLines={1} style={styles.meta}>{projectScoped ? 'Unknown project' : 'All projects'}</Text></>)}
      <View style={styles.grow} />
      <Clocked format={now => formatRelative(note.updatedAt, now)} style={styles.meta} />
    </View>
  </Pressable>;
});

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  row: { paddingVertical: NOTE_ROW_PADDING, paddingHorizontal: 12, borderRadius: radius.md },
  pressed: { backgroundColor: theme.fillControl },
  title: { color: theme.text, fontSize: font.rowTitle, fontWeight: '600', letterSpacing: -0.1 },
  preview: { marginTop: 4, color: theme.textTertiary, fontSize: font.bodySmall },
  line: { flexDirection: 'row', alignItems: 'center', gap: 6, marginTop: 5, minWidth: 0 },
  meta: { flexShrink: 1, color: theme.textTertiary, fontSize: font.meta },
  grow: { flex: 1 },
});
