import { useRef, useState } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { ScrollView } from 'react-native-gesture-handler';
import { BottomSheetTextInput } from '@gorhom/bottom-sheet';
import { HARNESS_TITLE, modelPickerView, modelProvider, resolveModelAvailability, toggledFavorites, type ModelPickerTab } from '@minicode/core';
import type { AgentModel, FavoriteModel } from '@minicode/protocol';
import type { ModalContentProps } from '@minicode/modals';
import type { LiveModalDefs } from '../modals/modals';
import { Sheet } from '../modals/Sheet';
import { Icon } from '../ui/Icon';
import { ProviderMark } from '../ui/ProviderMark';
import { RowsSkeleton } from '../ui/Skeleton';
import { type } from '../theme/type';
import { colors, themed } from '../theme/tokens';
import { useMachineAgents } from './agent';
import { useRuntime } from './runtime';

const same = (a: readonly FavoriteModel[], b: readonly FavoriteModel[]) => a.length === b.length && a.every((item, index) => item.model === b[index]?.model);

/**
 * Every model choice on the phone, as the desktop picker has it (composer mock 10 · Grows): Favorites and a tab per
 * harness the machine runs, rows and search from core `modelPickerView`. A star keeps a model in the machine's
 * `models.favorites`, shared with the desktop and Minicode. A pick resolves the model; the caller applies it.
 */
export function ModelSheet({ environmentId, projectId, title, selected, boundHarness, resolve }: ModalContentProps<LiveModalDefs['model-picker']> & LiveModalDefs['model-picker']['props']) {
  const agents = useMachineAgents(environmentId, projectId), { host } = useRuntime();
  const [tab, setTab] = useState<ModelPickerTab>(), [query, setQuery] = useState('');
  const bar = useRef<ScrollView>(null), revealed = useRef(false);
  /** A star sent from the machine's list `from`; it shows until that list changes, as the machine's echo changes it. */
  const [starring, setStarring] = useState<{ from: readonly FavoriteModel[]; next: FavoriteModel[] }>(), [error, setError] = useState<string>();
  const availability = agents && resolveModelAvailability({ ...agents.available, selection: boundHarness ? { kind: 'bound', harness: boundHarness } : { kind: 'offers' } });
  if (!agents) return <Sheet title={title}><RowsSkeleton label="Reading models" rows={4} /></Sheet>;
  const favorites = starring && same(starring.from, agents.favorites) ? starring.next : agents.favorites, starred = favorites.map(item => item.model);
  const current = selected && agents.catalog.models[selected.harness]?.find(model => model.id === selected.model);
  const { shown, searchable, needle, groups, harnesses } = modelPickerView({ tab, query, models: availability?.models ?? {}, harnesses: agents.harnesses.filter(id => !!availability?.models[id]), favorites: starred, current });
  function star(model: AgentModel) {
    if (!agents?.offers(model.harness, model.id, boundHarness)) return;
    const next = toggledFavorites(favorites, model);
    setStarring({ from: agents.favorites, next }); setError(undefined);
    host.call('settings.set', { key: 'models.favorites', value: next }, { env: environmentId }).catch((failure: unknown) => {
      setStarring(undefined); setError(failure instanceof Error ? failure.message : String(failure));
    });
  }
  const tabs: { id: ModelPickerTab; label: string }[] = [{ id: 'favorites', label: 'Favorites' }, ...harnesses.map(id => ({ id, label: HARNESS_TITLE[id] }))];
  const toolbar = <>
    <ScrollView ref={bar} horizontal showsHorizontalScrollIndicator={false} accessibilityRole="tablist" style={styles.bar} contentContainerStyle={styles.tabs}>
      {tabs.map(item => <Pressable key={item.id} accessibilityRole="tab" accessibilityLabel={item.label} accessibilityState={{ selected: item.id === shown }} onPress={() => { setTab(item.id); setQuery(''); }}
        onLayout={item.id === shown ? event => { if (revealed.current) return; revealed.current = true; bar.current?.scrollTo({ x: Math.max(0, event.nativeEvent.layout.x - TAB_INSET), animated: false }); } : undefined} style={[styles.tab, item.id === shown && styles.tabOn]}>
        {item.id === 'favorites' ? <Icon name="star" size={16} color={item.id === shown ? colors.ink : colors.ink2} /> : <ProviderMark id={item.id} size={18} />}
        <Text style={[styles.tabText, item.id === shown && { color: colors.ink }]}>{item.label}</Text>
      </Pressable>)}
    </ScrollView>
    {searchable && <View style={styles.search}><Icon name="search" size={16} color={colors.ink3} />
      <BottomSheetTextInput accessibilityLabel="Search models" placeholder={shown === 'favorites' ? 'Search favorites' : `Search ${HARNESS_TITLE[shown]} models`} placeholderTextColor={colors.ink3} value={query} onChangeText={setQuery}
        autoCorrect={false} autoCapitalize="none" spellCheck={false} clearButtonMode="while-editing" returnKeyType="search" style={styles.input} /></View>}
    {error && <Text accessibilityRole="alert" style={styles.error}>{error}</Text>}
  </>;
  return <Sheet title={title} toolbar={toolbar}>
    <View style={styles.list}>
      {groups.map(group => <View key={group.id}>
        {group.name ? <Text accessibilityRole="header" style={styles.group}>{group.name}</Text> : null}
        {group.models.map(({ model }) => {
          const on = !!current && model.harness === current.harness && model.id === current.id, favorite = starred.includes(model.id);
          const provider = shown === 'favorites' ? modelProvider(model) : undefined;
          const starLabel = `${favorite ? 'Remove' : 'Add'} ${model.name} ${favorite ? 'from' : 'to'} favorites`;
          return <View key={`${model.harness}:${model.id}`} style={styles.row}>
            <Pressable accessibilityRole="radio" accessibilityLabel={provider ? `${model.name}, ${provider.name}` : model.name} accessibilityState={{ checked: on }} onPress={() => { if (agents.offers(model.harness, model.id, boundHarness)) resolve(model); }} style={styles.pick}>
              {shown === 'favorites' && <ProviderMark id={model.harness} size={20} />}
              <Text numberOfLines={1} style={styles.name}>{model.name}</Text>
              {provider && <Text numberOfLines={1} style={type.meta}>{provider.name}</Text>}
              {on && <Icon name="check" size={18} color={colors.accent} />}
            </Pressable>
            <Pressable accessibilityRole="button" accessibilityLabel={starLabel} accessibilityState={{ selected: favorite }} hitSlop={10} onPress={() => star(model)} style={styles.star}>
              <Icon name="star" size={18} color={favorite ? colors.ink : colors.ink3} fill={favorite ? colors.ink : 'none'} />
            </Pressable>
          </View>;
        })}
      </View>)}
      {!groups.length && <Text style={styles.none}>{needle ? `No models match “${needle}”` : harnesses.length ? 'Star a model to keep it here and in the composer.' : 'No models available'}</Text>}
    </View>
  </Sheet>;
}
/** The sheet's 16 pt body margin, as the bar's content inset: the first tab lines up with the body and the rest run off the sheet's edge. */
const TAB_INSET = 16;
const styles = themed(() => StyleSheet.create({
  // A ScrollView shrinks by default, so a list that overflows the sheet would clip the bar.
  bar: { flexGrow: 0, flexShrink: 0 },
  tabs: { gap: 4, paddingHorizontal: TAB_INSET },
  tab: { flexDirection: 'row', alignItems: 'center', gap: 7, height: 38, paddingHorizontal: 12, borderRadius: 11 },
  tabOn: { backgroundColor: colors.sunk2 },
  tabText: { ...type.label, fontSize: 14, color: colors.ink2 },
  search: { flexDirection: 'row', alignItems: 'center', gap: 8, height: 42, marginTop: 10, marginHorizontal: 16, paddingHorizontal: 12, borderRadius: 12, backgroundColor: colors.sunk },
  input: { ...type.body, flex: 1, minWidth: 0, fontSize: 15.5, color: colors.ink },
  error: { ...type.meta, color: colors.attn, marginHorizontal: 20, marginTop: 8 },
  list: { marginHorizontal: -8, paddingTop: 8 },
  group: { ...type.meta, marginTop: 10, marginBottom: 2, marginHorizontal: 12 },
  row: { flexDirection: 'row', alignItems: 'center' },
  pick: { flex: 1, minWidth: 0, flexDirection: 'row', alignItems: 'center', gap: 10, minHeight: 50, paddingHorizontal: 12, borderRadius: 12 },
  name: { ...type.body, flexShrink: 1, fontSize: 16, color: colors.ink },
  star: { width: 44, height: 50, alignItems: 'center', justifyContent: 'center' },
  none: { ...type.body, fontSize: 14, color: colors.ink3, textAlign: 'center', padding: 22 },
}));
