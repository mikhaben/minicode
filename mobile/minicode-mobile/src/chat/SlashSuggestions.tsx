import { useEffect, useState } from 'react';
import { ScrollView, StyleSheet, type StyleProp, type ViewStyle } from 'react-native';
import { rankSkills, replaceSlashToken, slashTokenAt, type Skill } from '@minicode/core';
import { useClientCommands } from '../app/ClientContext';
import { availableCommands, commandsCatalog, type CommandsSheetProps } from '../sheets/AttachSheets';
import { space } from '../theme/type';
import { FrostedPill } from '../ui/FrostedPill';

/**
 * Pills in the strip, a policy choice: about three fit across a phone and the strip scrolls for
 * the rest; past a dozen, typing another letter finds a command sooner than scrolling does.
 */
const SUGGESTIONS = 12;

/** The `/word` at the start of `text` under the cursor, which the strip completes; none elsewhere. */
export function leadingSlash(text: string, selection?: { start: number; end: number }) {
  const token = slashTokenAt(text, selection?.end ?? text.length);
  return token?.start === 0 ? token : null;
}

/**
 * The commands and skills matching a `/word` typed at the start of the draft, as the desktop's
 * slash autocomplete offers them: frosted pills floating above the field where Clear floats, which
 * scroll sideways. A tap puts the pick in the word's place and the cursor after it, as + › Skills
 * inserts one. The list is the page's preloaded catalog (`preloadCommands`).
 */
export function SlashSuggestions({ draftKey, text, selection, catalog, style }: {
  draftKey: string; text: string; selection?: { start: number; end: number }; catalog: CommandsSheetProps; style?: StyleProp<ViewStyle>;
}) {
  const client = useClientCommands();
  const token = leadingSlash(text, selection);
  const [skills, setSkills] = useState<readonly Skill[]>();
  const active = !!token;
  const source = JSON.stringify(catalog);
  useEffect(() => {
    if (!active) return;
    let live = true;
    commandsCatalog(JSON.parse(source) as CommandsSheetProps).then(read => { if (live) setSkills(read); }, () => {});
    return () => { live = false; };
  }, [active, source]);
  const matches = token && skills ? rankSkills(availableCommands(catalog, skills), token.query, SUGGESTIONS) : [];
  if (!token || !matches.length) return null;
  const pick = (skill: Skill) => {
    const next = replaceSlashToken(text, token, skill.invocation);
    const cursor = token.start + skill.invocation.length + 2;
    client.edit(draftKey, next);
    client.setSelection(draftKey, { start: cursor, end: cursor });
  };
  return <ScrollView testID="slash-suggestions" horizontal keyboardShouldPersistTaps="always" showsHorizontalScrollIndicator={false}
    style={[styles.strip, style]} contentContainerStyle={styles.row}>
    {matches.map(skill => <FrostedPill key={`${skill.kind}:${skill.invocation}`} label={`/${skill.invocation}`} accessibilityLabel={`/${skill.invocation}`} onPress={() => pick(skill)} />)}
  </ScrollView>;
}
const styles = StyleSheet.create({
  // Clear's place above the field; the pills' shadows reach past the strip's edges.
  strip: { position: 'absolute', left: 0, right: 0, bottom: '100%', marginBottom: space.sm, overflow: 'visible' },
  row: { gap: space.sm },
});
