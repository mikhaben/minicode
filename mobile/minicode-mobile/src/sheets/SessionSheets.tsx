import { useEffect, useState } from 'react';
import { StyleSheet, View, type KeyboardTypeOptions } from 'react-native';
import { BottomSheetTextInput } from '@gorhom/bottom-sheet';
import { STOP_AND_ARCHIVE, automationsPauseLine, formatDayTime, reminderPresets as coreReminderPresets, type ClockFormat } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import { useClock } from '@minicode/ui-native';
import { font, radius, size } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Button } from '../ui/Button';
import { SheetHeader } from './SheetHeader';
import { SheetRow } from './SheetRow';
import { ConfirmContent } from './ConfirmSheet';
import { SheetTile } from './sheetParts';
import type { SheetContentProps } from './sheetContext';


export type SessionMenuAction = 'pin' | 'unpin' | 'fork' | 'rename' | 'copy-session-id' | 'remind' | 'archive' | 'unarchive' | 'delete' | 'fallback';
/** `reminderAt` is the reminder's due time (D20). */
export type SessionMenuProps = { sessionId: string; title: string; pinned: boolean; archived: boolean; fork?: 'ready' | 'disabled'; reminderAt?: number | Promise<number | undefined>; fallbackValue?: string };

/**
 * The session menu (mockup `menu`, app.js:656): Pin, Rename, Copy session ID (the Minicode and the
 * harness id on one line, as the desktop copies it), Remind me, Archive, Delete.
 */
export function SessionMenuSheet({ title, pinned, archived, fork, reminderAt, fallbackValue, resolve }: SheetContentProps<'session-menu'>) {
  const theme = useTheme();
  const clock = useClock();
  const [now] = useState(Date.now);
  const [loadedReminder, setLoadedReminder] = useState<number>();
  useEffect(() => {
    if (typeof reminderAt !== 'object') return;
    let active = true;
    void reminderAt.then(dueAt => { if (active) setLoadedReminder(dueAt); });
    return () => { active = false; };
  }, [reminderAt]);
  const dueAt = typeof reminderAt === 'object' ? loadedReminder : reminderAt;
  const remind = async () => { await reminderAt; resolve('remind'); };
  return <View>
    <SheetHeader title={title} />
    {!archived && <SheetRow role="button" title={pinned ? 'Unpin' : 'Pin'} lead={<SheetTile icon={pinned ? 'pinOff' : 'pin'} />} onPress={() => resolve(pinned ? 'unpin' : 'pin')} />}
    {fork && <SheetRow role="button" title="Fork chat" lead={<SheetTile icon="branch" />} disabled={fork === 'disabled'} onPress={() => resolve('fork')} />}
    <SheetRow role="button" title="Rename" lead={<SheetTile icon="pencil" />} onPress={() => resolve('rename')} />
    <SheetRow role="button" title="Copy session ID" lead={<SheetTile icon="copy" />} onPress={() => resolve('copy-session-id')} />
    {!archived && <SheetRow role="button" title="Remind me" subtitle={dueAt === undefined ? undefined : formatDayTime(dueAt, now, clock)} lead={<SheetTile icon="bell" />} onPress={() => { void remind(); }} />}
    {fallbackValue && <SheetRow role="button" title="Fallback model" subtitle={fallbackValue} onPress={() => resolve('fallback')} />}
    <SheetRow role="button" title={archived ? 'Unarchive' : 'Archive'} lead={<SheetTile icon="archive" />} onPress={() => resolve(archived ? 'unarchive' : 'archive')} />
    <SheetRow role="button" danger title="Delete" lead={<SheetTile icon="trash" color={theme.failed} />} onPress={() => resolve('delete')} />
  </View>;
}

export type SessionFallbackChoice = 'machine' | 'model' | 'off';

export function SessionFallbackSheet({ selected, resolve }: SheetContentProps<'session-fallback'>) {
  return <View>
    <SheetHeader title="Fallback model" />
    <SheetRow title="Use machine defaults" on={selected === 'machine'} onPress={() => resolve('machine')} />
    <SheetRow title="Choose model" on={selected === 'model'} onPress={() => resolve('model')} />
    <SheetRow title="Off" on={selected === 'off'} onPress={() => resolve('off')} />
  </View>;
}

/** `placeholder` shows while the field is empty; `clearable` lets Save send an empty name, which clears it. */
export type RenameProps = { title: string; heading?: string; label?: string; placeholder?: string; clearable?: boolean; multiline?: boolean; keyboardType?: KeyboardTypeOptions };
/** Rename (mockup app.js:665): a session's title without its harness prefix, or `label` names another field; Save sends the new one. */
export function RenameSheet({ title, heading = 'Rename', label = 'Session title', placeholder, clearable = false, multiline = false, keyboardType, resolve }: SheetContentProps<'rename'>) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const [value, setValue] = useState(title);
  const trimmed = value.trim();
  return <View>
    <SheetHeader title={heading} />
    <BottomSheetTextInput selectionColor={theme.accent} accessibilityLabel={label} {...(placeholder ? { placeholder } : {})} value={value} onChangeText={setValue} autoFocus selectTextOnFocus returnKeyType="done"
      multiline={multiline} keyboardType={keyboardType} submitBehavior={multiline ? 'newline' : 'blurAndSubmit'} onSubmitEditing={() => { if (!multiline && (trimmed || clearable)) resolve(trimmed); }} placeholderTextColor={theme.textTertiary} style={[styles.input, multiline ? { height: 120, textAlignVertical: 'top', paddingTop: 12 } : undefined]} />
    <Button label="Save" variant="primary" disabled={!trimmed && !clearable} onPress={() => resolve(trimmed)} />
  </View>;
}

export type DeleteSessionProps = { title: string; machine: string; branch?: string; automations?: string[] };
/** Delete confirmation (mockup app.js:666). */
export function DeleteSessionSheet({ title, machine, branch, automations, resolve }: SheetContentProps<'delete-confirm'>) {
  const pauses = automationsPauseLine(automations ?? [], false);
  return <ConfirmContent title="Delete session?" action="Delete" onConfirm={() => resolve(true)} onCancel={() => resolve(false)}
    text={`“${title}” is removed from ${machine}.${branch ? ` The branch ${branch} and its files stay.` : ''}${pauses ? ` ${pauses}` : ''}`} />;
}

export type ArchiveSessionProps = { automations: string[] };
export function ArchiveSessionSheet({ automations, resolve }: SheetContentProps<'archive-confirm'>) {
  return <ConfirmContent title="Archive session?" action="Archive" onConfirm={() => resolve(true)} onCancel={() => resolve(false)}
    text={automationsPauseLine(automations, true)} />;
}

/** The extra question before a machine stops work to archive it (backend D371). */
export function StopArchiveSheet({ resolve }: SheetContentProps<'stop-archive'>) {
  return <ConfirmContent title={STOP_AND_ARCHIVE.title} action={STOP_AND_ARCHIVE.yes} onConfirm={() => resolve(true)} onCancel={() => resolve(false)} text={STOP_AND_ARCHIVE.body} />;
}

/** The shared reminder descriptions, timed from the sheet's captured date. */
export function reminderPresets(clock: ClockFormat, now = new Date()): { id: string; label: string; dueAt: number | null }[] {
  return coreReminderPresets(now, clock);
}

export type RemindProps = { reminderAt?: number };
export type RemindChoice = { dueAt: number; label: string } | 'clear';
/** Remind me (mockup app.js:623 with D69's presets); Clear reminder when one is set. */
export function RemindSheet({ reminderAt, resolve }: SheetContentProps<'remind'>) {
  const clock = useClock();
  const [now] = useState(() => new Date());
  const presets = reminderPresets(clock, now);
  return <View>
    <SheetHeader title="Remind me" />
    {presets.map(preset => <SheetRow key={preset.id} role="button" title={preset.label} lead={<SheetTile icon="clock" />} disabled={preset.dueAt === null}
      onPress={() => { if (preset.dueAt !== null) resolve({ dueAt: preset.dueAt, label: preset.label }); }} />)}
    {reminderAt !== undefined && <SheetRow role="button" title="Clear reminder" subtitle={formatDayTime(reminderAt, now.getTime(), clock)} lead={<SheetTile icon="cancel" />} onPress={() => resolve('clear')} />}
  </View>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  input: { height: size.sheetRow, marginTop: 2, marginBottom: 12, paddingHorizontal: 14, borderRadius: radius.md, borderWidth: 1, borderColor: theme.strokeStrong, backgroundColor: theme.fillSubtle, color: theme.text, fontSize: font.body },
});
