import { memo } from 'react';
import { Pressable, StyleSheet, Text } from 'react-native';
import { RUNTIME_MODE_LABEL, type AccessMode } from '@minicode/core';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import type { HostModelCatalog } from '@minicode/protocol';
import type { MachineKey } from '../data/machines';
import { useModelCatalog } from '../data/modelCatalog';
import { retained } from '../app/types';
import { effortLabel, effortSetting, fastModeOn } from '../features/sessionOptions';
import { font, size } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { AccessIcon } from '../ui/AccessIcon';
import { HarnessLogo } from '../ui/HarnessLogo';
import { Icon } from '../ui/Icon';
import { PickerChevron } from '../ui/PickerChevron';


/** What a session runs with, or will after the next send applies it with `sessions.configure` (D18). */
export type SessionConfig = { harness: string; model: string; modelSettings: Record<string, string>; runtimeMode: string };

/** The machine's retained project catalog supplies model names and setting labels. */
export function useProjectModels(projectId: string, env: MachineKey): HostModelCatalog | undefined {
  return retained(useModelCatalog(env, projectId).state);
}

export const ComposerMeta = memo(function ComposerMeta({ config, shownAccess, catalog, disabled, accessDisabled = false, onModel, onEffort, onAccess }: {
  config: SessionConfig; shownAccess: string; catalog?: HostModelCatalog; disabled: boolean; accessDisabled?: boolean; onModel: () => void; onEffort: () => void; onAccess: () => void;
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const model = catalog?.models[config.harness]?.find(item => item.id === config.model);
  const effort = effortSetting(model);
  const level = effort ? effortLabel(effort, config.modelSettings) : undefined;
  const access = RUNTIME_MODE_LABEL[shownAccess as AccessMode] ?? shownAccess;
  const fast = fastModeOn(model, config.modelSettings);
  const bolt = fast && <Icon name="flash" filled size={font.meta} color={theme.needs} />;
  const withFast = (label: string, shown: boolean) => fast && shown ? `${label}, Fast mode` : label;
  // While the session is not live (a saved copy, a resync) the pickers answer nothing, and look it.
  const style = ({ pressed }: { pressed: boolean }) => [styles.button, pressed && styles.pressed, disabled && styles.disabled];
  return <>
    <Pressable accessibilityRole="button" accessibilityLabel={withFast(`Model: ${model?.name ?? config.model}`, !effort)} disabled={disabled} onPress={onModel} style={style}>
      <HarnessLogo harness={config.harness} mono size={size.metaLogo} color={theme.textTertiary} />
      <Text numberOfLines={1} style={styles.text}>{model?.name ?? config.model}</Text>
      {!effort && bolt}
      <PickerChevron kind="model" size={font.meta} color={theme.textFaint} />
    </Pressable>
    {effort && <Pressable accessibilityRole="button" accessibilityLabel={withFast(`${effort.label}: ${level}`, true)} disabled={disabled} onPress={onEffort} style={style}>
      <Text numberOfLines={1} style={styles.text}>{level}</Text>
      {bolt}
      <PickerChevron kind="effort" size={font.meta} color={theme.textFaint} />
    </Pressable>}
    <Pressable accessibilityRole="button" accessibilityLabel={`Access: ${access}`} disabled={disabled || accessDisabled} onPress={onAccess} style={accessDisabled ? [styles.button, styles.disabled] : style}>
      <AccessIcon mode={shownAccess} size={font.meta} />
      <Text numberOfLines={1} style={[styles.text, shownAccess === 'full-access' && styles.fullAccess]}>{access}</Text>
      <PickerChevron kind="access" size={font.meta} color={theme.textFaint} />
    </Pressable>
  </>;
});
/** The model and access buttons' height. */
export const META_ROW = 26;
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  button: { flexDirection: 'row', alignItems: 'center', gap: 6, minHeight: META_ROW, flexShrink: 1 },
  pressed: { opacity: OPACITY.pressed },
  // The header buttons' and sheet rows' disabled look.
  disabled: { opacity: OPACITY.disabled },
  text: { color: theme.textTertiary, fontSize: font.meta, flexShrink: 1 },
  fullAccess: { color: theme.needs },
});
