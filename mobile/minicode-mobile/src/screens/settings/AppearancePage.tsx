import { useCallback, type ReactNode } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { useFocusEffect } from '@react-navigation/native';
import { ACCENT_PRESETS, hslToRgb, type ThemeTokens } from '@minicode/theme';
import { BackgroundArt } from '../../chat/ChatBackground';
import { useAppearanceEditor } from '../../data/appearance';
import { BACKGROUND_STRENGTH, chooseBackgroundPhoto } from '../../data/chatBackground';
import { useMachineProjects } from '../../data/machineProjects';
import { useInitialMachine, type MachineKey } from '../../data/machines';
import { usePrefs, type ChatBackground as ChatBackgroundPref } from '../../data/prefs';
import { savePrefs } from '../../data/savePrefs';
import { fontFamily, font, radius } from '../../theme/type';
import { AppearanceTheme, useStyles, useTheme } from '../../theme/ThemeProvider';
import { TextButton } from '../../ui/TextButton';
import { Group } from '../../ui/Group';
import { Icon } from '../../ui/Icon';
import { PickerGrid, SwatchColor } from '../../ui/PickerGrid';
import { Slider } from '../../ui/Slider';
import { openSheet } from '../../sheets/sheetContext';
import { ORB_FAMILIES, ORB_FAMILY_LABEL } from '../../orb/family';
import { Orb } from '../../orb/Orb';
import { SettingsPage } from './SettingsPage';


const ACCENT_OPTIONS = ACCENT_PRESETS.map(({ color }) => ({ value: color, label: `Accent ${color ?? 'default'}` }));
function trackColor(hue: number, saturation: number, lightness: number): string {
  const { r, g, b } = hslToRgb(hue, saturation, lightness);
  return `#${[r, g, b].map(channel => channel.toString(16).padStart(2, '0')).join('')}`;
}
const HUE_TRACK = [0, 60, 120, 180, 240, 300, 360].map(hue => trackColor(hue, 70, 55));
const ORB_PREVIEW = 34;
const BACKGROUNDS: readonly { kind: ChatBackgroundPref['kind']; label: string }[] = [{ kind: 'none', label: 'None' }, { kind: 'mascots', label: 'Mascots' }, { kind: 'photo', label: 'Photo' }];

function Range({ label, output, children }: { label: string; output: string; children: ReactNode }) {
  const styles = useStyles(makeStyles);
  return <View style={styles.range}>
    <View style={styles.rangeHead}><Text style={styles.rangeLabel}>{label}</Text><Text style={styles.output}>{output}</Text></View>
    {children}
  </View>;
}

/** The preview's project: the default machine's first, in its own colors. */
function useSample(machine: MachineKey) {
  const sample = useMachineProjects(machine)[0];
  return { cwd: sample?.cwd ?? '/minicode', machine };
}
function SampleArt({ machine, background, tile }: { machine: MachineKey; background: { kind: 'mascots' | 'photo'; strength: number; photo?: string }; tile?: number }) {
  return <BackgroundArt background={background} project={useSample(machine)} {...(tile === undefined ? {} : { tile })} fade={false} />;
}

/** Draft tokens belong to this page; leaving applies them to the app once. */
export function AppearancePage() {
  const editor = useAppearanceEditor();
  useFocusEffect(useCallback(() => editor.apply, [editor.apply]));
  return <AppearanceTheme appearance={editor.appearance}><AppearanceContent editor={editor} /></AppearanceTheme>;
}

function AppearanceContent({ editor }: { editor: ReturnType<typeof useAppearanceEditor> }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const { appearance, update, reset, strength, checkpoint, backgroundStrength } = editor;
  const { chatBackground: savedBackground, orbStyle } = usePrefs().prefs;
  const chatBackground = { ...savedBackground, strength: backgroundStrength };
  const machine = useInitialMachine();
  const { hue, saturation, lightness } = appearance;
  const choose = (kind: ChatBackgroundPref['kind']) => {
    if (kind === 'photo') void chooseBackgroundPhoto().then(() => { checkpoint(); });
    else { savePrefs(prefs => ({ chatBackground: { ...prefs.chatBackground, kind } })); checkpoint(); }
  };
  return <View testID="appearance-page" style={styles.page}><SettingsPage title="Appearance" trailing={<TextButton label="Default" tone="danger" onPress={() => { void openSheet('appearance-reset', {}).then(confirmed => { if (confirmed) reset(); }); }} />}>
    <Group label="Color">
      <View style={styles.pad}>
        <Range label="Hue" output={String(hue)}>
          <Slider label="Hue" value={hue} min={0} max={360} step={5} track={HUE_TRACK} onChange={value => update({ hue: value })} onComplete={checkpoint} />
        </Range>
        <Range label="Saturation" output={String(saturation)}>
          <Slider label="Saturation" value={saturation} min={0} max={100} step={5} track={[trackColor(hue, 0, 40), trackColor(hue, 100, 45)]} onChange={value => update({ saturation: value })} onComplete={checkpoint} />
        </Range>
        <Range label="Background lightness" output={String(lightness)}>
          <Slider label="Background lightness" value={lightness} min={0} max={30} step={1} track={[trackColor(hue, saturation, 0), trackColor(hue, saturation, 30)]} onChange={value => update({ lightness: value })} onComplete={checkpoint} />
        </Range>
        <View style={styles.range}>
          <View style={styles.rangeHead}><Text style={styles.rangeLabel}>Accent color</Text></View>
          <PickerGrid variant="swatch" options={ACCENT_OPTIONS} value={appearance.accent} columns={ACCENT_OPTIONS.length}
            onChange={accent => { update({ accent }); checkpoint(); }} glyph={accent => <SwatchColor color={accent ?? theme.text} />} />
        </View>
      </View>
    </Group>
    <Group label="Chat background">
      <View style={styles.pad}>
        <View style={styles.options}>
          {BACKGROUNDS.map(option => {
            const on = chatBackground.kind === option.kind;
            return <Pressable key={option.kind} accessibilityRole="radio" accessibilityLabel={option.label} accessibilityState={{ checked: on }} onPress={() => choose(option.kind)} style={styles.option}>
              <View style={[styles.optionPreview, on && styles.optionOn]}>
                {option.kind === 'mascots' && (machine ? <SampleArt machine={machine} background={{ kind: 'mascots', strength: 50 }} tile={28} /> : <Icon name="sparkles" size={22} color={theme.textTertiary} />)}
                {option.kind === 'photo' && (chatBackground.photo && machine ? <SampleArt machine={machine} background={{ kind: 'photo', strength: 100, photo: chatBackground.photo }} /> : <Icon name="image" size={22} color={theme.textTertiary} />)}
              </View>
              <Text style={[styles.optionLabel, on && styles.optionLabelOn]}>{option.label}</Text>
            </Pressable>;
          })}
        </View>
        {chatBackground.kind !== 'none' && <Range label="Strength" output={`${chatBackground.strength}%`}>
          <Slider label="Strength" value={chatBackground.strength} min={BACKGROUND_STRENGTH.min} max={BACKGROUND_STRENGTH.max} step={5} track={[theme.fillControl, theme.textSecondary]} onChange={strength} onComplete={checkpoint} />
        </Range>}
      </View>
    </Group>
    <Group label="Orb style">
      <View style={[styles.pad, styles.options]}>
        {ORB_FAMILIES.map(family => {
          const on = orbStyle === family;
          return <Pressable key={family} testID={`orb-style-${family}`} accessibilityRole="radio" accessibilityLabel={ORB_FAMILY_LABEL[family]} accessibilityState={{ checked: on }} onPress={() => savePrefs({ orbStyle: family })} style={styles.option}>
            <View style={[styles.optionPreview, styles.orbPreview, on && styles.optionOn]}><Orb state="working" size={ORB_PREVIEW} family={family} /></View>
            <Text style={[styles.optionLabel, on && styles.optionLabelOn]}>{ORB_FAMILY_LABEL[family]}</Text>
          </Pressable>;
        })}
      </View>
    </Group>
  </SettingsPage></View>;
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  page: { flex: 1, backgroundColor: theme.bg },
  pad: { paddingTop: 4, paddingHorizontal: 14, paddingBottom: 14 },
  range: { paddingTop: 12 },
  rangeHead: { flexDirection: 'row', justifyContent: 'space-between', marginBottom: 10 },
  rangeLabel: { color: theme.text, fontSize: 15 },
  output: { color: theme.textTertiary, fontSize: font.meta, fontFamily: fontFamily.mono },
  options: { flexDirection: 'row', gap: 10, paddingTop: 12 },
  option: { flex: 1, alignItems: 'center', gap: 6 },
  optionPreview: { width: '100%', aspectRatio: 1.3, borderRadius: radius.md, overflow: 'hidden', backgroundColor: theme.bg, borderWidth: 1, borderColor: theme.strokeControl, alignItems: 'center', justifyContent: 'center' },
  optionOn: { borderWidth: 2, borderColor: theme.accent },
  orbPreview: { aspectRatio: 1.6 },
  optionLabel: { color: theme.textTertiary, fontSize: font.meta },
  optionLabelOn: { color: theme.text },
});
