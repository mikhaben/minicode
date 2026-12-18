import { useState } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { BottomSheetScrollView, BottomSheetTextInput } from '@gorhom/bottom-sheet';
import {
  HARNESS_TITLE, modelPickerView, pickerHarnesses, resolveModelAvailability, toggledFavorites,
  type ModelPickerTab,
} from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import type { AgentModel, HostModelCatalog } from '@minicode/protocol';
import { retained } from '../app/types';
import type { MachineKey } from '../data/machines';
import { useModelCatalog } from '../data/modelCatalog';
import { useBackendSetting } from '../data/settings';
import { modelKey, settingsFor } from '../features/sessionOptions';
import { font, radius, space } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { ErrorState } from '../ui/ErrorState';
import { GroupLabel } from '../ui/GroupLabel';
import { HarnessLogo } from '../ui/HarnessLogo';
import { Icon } from '../ui/Icon';
import { LoadingState } from '../ui/LoadingState';
import { Seg } from '../ui/Seg';
import { SheetHeader } from './SheetHeader';
import { SheetRow } from './SheetRow';
import type { SheetContentProps } from './sheetContext';


/** A model with values for its settings, as `sessions.configure` takes them. */
export type ModelChoice = { model: AgentModel; modelSettings: Record<string, string> };
/**
 * The model sheet, every model choice on the phone (mockup app.js, root D29): Favorites and the
 * machine's CLIs the machine and project don't hide, then that tab's models, grouped by provider
 * as core `pickerList` groups them; a star on each row stars it in the machine's
 * `models.favorites`, which the desktop shares. A pick closes it. `onChange` also gets the pick
 * with `settings` kept where the new model offers them, else at its defaults.
 */
export type ModelSheetProps = { projectId?: string; machine: string; boundHarness?: string; selected?: string; excluded?: string; settings?: Record<string, string>; onChange?: (choice: ModelChoice) => void };

/** Picks a model from the machine's retained project catalog. */
export function ModelSheet({ projectId, machine, boundHarness, selected, excluded, settings, onChange, resolve }: SheetContentProps<'model'>) {
  const { state: catalog, reload, facts, current } = useModelCatalog(machine, projectId);
  const [hidden] = useBackendSetting('models.pickerHidden', machine);
  const selection = boundHarness ? { kind: 'bound' as const, harness: boundHarness } : { kind: 'offers' as const };
  const value = retained(catalog) && { models: resolveModelAvailability({ ...facts, hidden, selection }).models, errors: {} };
  const pick = (model: AgentModel) => {
    const live = resolveModelAvailability({ ...current(), hidden, selection }).models[model.harness]?.find(item => item.id === model.id);
    if (!live || (excluded && modelKey(live) === excluded)) return;
    onChange?.({ model: live, modelSettings: settingsFor(live, settings) }); resolve(live);
  };
  return <View style={styles.sheet}>
    <SheetHeader title="Model" />
    {!value ? catalog.kind === 'error' ? <ErrorState inline context="models" error={catalog.message} onRetry={() => reload()} /> : <LoadingState inline label="Loading models" />
      : <Models catalog={value} machine={machine} selected={selected} excluded={excluded} onPick={pick} />}
  </View>;
}

/**
 * The tab row and the search field stay put while the models scroll under them; the field shows
 * for a tab with core's `MODEL_SEARCH_FROM` models or more and starts empty on each tab.
 */
function Models({ catalog, machine, selected, excluded, onPick }: {
  catalog: HostModelCatalog; machine: MachineKey; selected?: string; excluded?: string; onPick: (model: AgentModel) => void;
}) {
  const theme = useTheme();
  const themed = useStyles(makeStyles);
  const [favorites, saveFavorites] = useBackendSetting('models.favorites', machine);
  const [pickerHidden] = useBackendSetting('models.pickerHidden', machine);
  const listed = pickerHarnesses(harness => (catalog.models[harness]?.length ?? 0) > 0, pickerHidden);
  const starred = favorites.map(favorite => favorite.model);
  const current = Object.values(catalog.models).flat().find(model => modelKey(model) === selected);
  // Until a tab is chosen the sheet stays on the one it opens on, which follows the favorites as they load.
  const [tab, setTab] = useState<ModelPickerTab>();
  const [query, setQuery] = useState('');
  const { shown, searchable, needle, groups, harnesses } = modelPickerView({ tab, query, models: catalog.models, errors: catalog.errors, harnesses: listed, favorites: starred, current });
  const tabs = [
    { value: 'favorites' as const, label: 'Favorites', icon: <Icon name="star" size={16} filled={shown === 'favorites'} color={shown === 'favorites' ? theme.text : theme.textTertiary} /> },
    ...harnesses.map(id => ({ value: id, label: HARNESS_TITLE[id], icon: <HarnessLogo harness={id} size={16} color={id === shown ? theme.text : theme.textTertiary} /> })),
  ];
  return <View style={styles.sheet}>
    <Seg scroll options={tabs} value={shown} onChange={(next: ModelPickerTab) => { setTab(next); setQuery(''); }} />
    {searchable && <View style={themed.search}>
      <Icon name="search" size={16} color={theme.textTertiary} />
      <BottomSheetTextInput selectionColor={theme.accent} accessibilityLabel="Search models" placeholder="Search" placeholderTextColor={theme.textTertiary} value={query} onChangeText={setQuery}
        autoCorrect={false} autoCapitalize="none" spellCheck={false} clearButtonMode="while-editing" returnKeyType="search" style={themed.input} />
    </View>}
    <BottomSheetScrollView showsVerticalScrollIndicator={false} keyboardShouldPersistTaps="handled" keyboardDismissMode="on-drag" contentContainerStyle={styles.models}>
      {groups.map((group, index) => <View key={group.id}>
        {group.name ? <GroupLabel value={group.name} first={index === 0} /> : null}
        {group.models.map(({ model }) => {
          const favorite = starred.includes(model.id);
          const star = () => saveFavorites(toggledFavorites(favorites, model));
          const starLabel = `${favorite ? 'Remove' : 'Add'} ${model.name} ${favorite ? 'from' : 'to'} favorites`;
          return <SheetRow key={modelKey(model)} title={model.name} on={modelKey(model) === selected} disabled={modelKey(model) === excluded}
            accessibilityLabel={`${model.name}, ${model.harness}`} onPress={() => onPick(model)} action={{ label: starLabel, run: star }}
            tail={<Pressable accessibilityRole="button" accessibilityLabel={starLabel} hitSlop={10} onPress={star}>
              <Icon name="star" size={16} filled={favorite} color={favorite ? theme.textSecondary : theme.textFaint} />
            </Pressable>} />;
        })}
      </View>)}
      {!groups.length ? <Text style={themed.empty}>{needle ? `No models match “${needle}”` : shown === 'favorites' ? 'No favorite models' : 'No models available'}</Text> : null}
    </BottomSheetScrollView>
  </View>;
}
const styles = StyleSheet.create({ sheet: { flex: 1 }, models: { paddingTop: 10 } });
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  search: { flexDirection: 'row', alignItems: 'center', gap: space.sm, height: 38, marginTop: 10, paddingHorizontal: 10, borderRadius: radius.md, backgroundColor: theme.fillSubtle },
  input: { flex: 1, minWidth: 0, color: theme.text, fontSize: font.body },
  empty: { marginTop: 6, marginHorizontal: 10, color: theme.textTertiary, fontSize: font.meta },
});

