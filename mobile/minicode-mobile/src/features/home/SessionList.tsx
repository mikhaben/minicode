import { useCallback, useContext, useEffect, useMemo, useRef, type ReactElement } from 'react';
import { StyleSheet, View, type LayoutChangeEvent, type ViewStyle } from 'react-native';
import { NavigationContext } from '@react-navigation/native';
import { FlashList, type FlashListRef, type ListRenderItemInfo } from '@shopify/flash-list';
import type { ThemeTokens } from '@minicode/theme';
import type { HostProject } from '@minicode/protocol';
import { projectGroupKey } from '@minicode/core';
import type { MachineKey } from '../../data/machines';
import { NO_CONTENT_ANCHOR } from '../../ui/listAnchor';
import { feedKey, type HomeItem } from '../../data/sessionIndex';
import { useStyles } from '../../theme/ThemeProvider';
import { radius, space } from '../../theme/type';
import { ProjectSection, PinnedSection } from './ProjectSection';
import { RowActionsContext, SessionRow, type RowActions } from './SessionRow';


type Props = {
  items: readonly HomeItem[]; projects: ReadonlyMap<string, HostProject>;
  actions: RowActions; machineNames?: ReadonlyMap<MachineKey, string>;
  showRowMachines?: boolean;
  archived?: boolean; reminders?: ReadonlyMap<string, number>; onToggle?: (key: string) => void;
  header?: ReactElement | null; empty?: ReactElement | null; footer?: ReactElement | null;
  contentStyle: ViewStyle; testID?: string; onLayout?: (event: LayoutChangeEvent) => void;
  onInteractionChange?: (active: boolean) => void;
  /** A new value starts the list from the top: another query or view is another list. */
  resetKey?: string;
};

type PinnedItem = { kind: 'pinned'; key: string; item: HomeItem; last: boolean };
type ListItem = HomeItem | PinnedItem;
const pinnedItems = new WeakMap<HomeItem, PinnedItem>();

function pinnedItem(item: HomeItem, last: boolean): PinnedItem {
  const cached = pinnedItems.get(item);
  if (cached?.last === last) return cached;
  const cell: PinnedItem = { kind: 'pinned', key: item.key, item, last };
  pinnedItems.set(item, cell);
  return cell;
}

/** Filtered index items, in the same virtualized rows on Home and Archived. Screens own their query and empty-state copy. */
export function SessionList({ items, projects, actions, machineNames, showRowMachines = false, archived = false, reminders, onToggle, header, empty, footer, contentStyle, testID, onLayout, onInteractionChange, resetKey }: Props) {
  const styles = useStyles(makeStyles);
  const navigation = useContext(NavigationContext);
  const interaction = useRef({ touching: false, dragging: false, momentum: false });
  const interact = useCallback((kind: keyof typeof interaction.current, active: boolean) => {
    interaction.current[kind] = active;
    const state = interaction.current;
    onInteractionChange?.(state.touching || state.dragging || state.momentum);
  }, [onInteractionChange]);
  const resetInteraction = useCallback(() => {
    const state = interaction.current;
    if (!state.touching && !state.dragging && !state.momentum) return;
    interaction.current = { touching: false, dragging: false, momentum: false };
    onInteractionChange?.(false);
  }, [onInteractionChange]);
  useEffect(() => () => onInteractionChange?.(false), [onInteractionChange]);
  useEffect(() => {
    if (!navigation) return;
    const blur = navigation.addListener('blur', resetInteraction);
    const focus = navigation.addListener('focus', resetInteraction);
    return () => { blur(); focus(); };
  }, [navigation, resetInteraction]);
  const list = useRef<FlashListRef<ListItem>>(null);
  // The list keeps its offset as the data changes, which leaves a new query's results scrolled part
  // way down; a new list starts at its top instead.
  useEffect(() => { list.current?.scrollToOffset({ offset: 0, animated: false }); }, [resetKey]);
  const emptyList = items.length === 0;
  useEffect(() => {
    if (emptyList) {
      interaction.current = { touching: false, dragging: false, momentum: false };
      onInteractionChange?.(false);
    }
  }, [emptyList, onInteractionChange]);
  const cells = useMemo(() => {
    const firstItem = items[0];
    if (archived || firstItem?.kind !== 'header' || !firstItem.pinned) return items;
    const last = firstItem.collapsed ? 0 : Math.min(firstItem.counts.total, items.length - 1);
    return items.map((item, index) => index <= last ? pinnedItem(item, index === last) : item);
  }, [archived, items]);
  const renderItem = useCallback(({ item: cell, index }: ListRenderItemInfo<ListItem>) => {
    const item = cell.kind === 'pinned' ? cell.item : cell;
    if (item.kind === 'header' && item.machine !== undefined && item.projectId !== undefined) {
      return <ProjectSection group={item.group} project={projects.get(projectGroupKey(item.machine, item.projectId))} machine={item.machine} title={item.title}
        {...(item.machines ? { machineKeys: JSON.stringify(item.machines) } : {})}
        {...(machineNames ? { machineName: machineNames.get(item.machine) ?? item.machine } : {})}
        total={item.counts.total} needs={item.counts.needs} working={item.counts.working} done={item.counts.done} collapsed={item.collapsed}
        first={index === 0} onToggle={onToggle} archived={archived} />;
    }
    if (item.kind === 'header') return <PinnedSection group={item.group} title={item.title} total={item.counts.total}
      collapsed={item.collapsed} first={index === 0} onToggle={onToggle}
      surface={cell.kind === 'pinned' ? cell.last ? 'closed' : 'open' : undefined} />;
    const content = <SessionRow item={item} inPinnedGroup={cell.kind === 'pinned'} showMachine={showRowMachines || (!!machineNames && !!item.session.pinned)}
      reminder={reminders?.has(feedKey(item.machine, item.session.id)) ?? false} archived={archived} />;
    return cell.kind === 'pinned'
      ? <View style={[styles.pinned, cell.last && styles.pinnedBottom]}>{content}</View>
      : content;
  }, [projects, machineNames, showRowMachines, archived, reminders, onToggle, styles]);
  // Nothing to list: the header and the empty state hold still instead of scrolling.
  if (items.length === 0) return <View style={[styles.list, contentStyle]} testID={testID} onLayout={onLayout}>{header}{empty}{footer}</View>;
  return <RowActionsContext.Provider value={actions}>
    <View style={styles.list} testID={testID} onLayout={onLayout}
      onTouchStart={() => interact('touching', true)} onTouchEnd={() => interact('touching', false)} onTouchCancel={() => interact('touching', false)}>
      <FlashList ref={list} testID={testID ? `${testID}-scroll` : undefined} data={cells} renderItem={renderItem} keyExtractor={keyOf} getItemType={item => item.kind === 'pinned' ? `pinned-${item.item.kind}` : item.kind}
        ListHeaderComponent={header} ListEmptyComponent={empty} ListFooterComponent={footer} contentContainerStyle={contentStyle} maintainVisibleContentPosition={NO_CONTENT_ANCHOR} overrideProps={FIRST_SCREEN_AT_ONCE}
        onScrollBeginDrag={() => interact('dragging', true)} onScrollEndDrag={event => {
          const velocity = event.nativeEvent.velocity;
          if (velocity && (velocity.x !== 0 || velocity.y !== 0)) interact('momentum', true);
          interact('dragging', false);
        }}
        onMomentumScrollBegin={() => interact('momentum', true)} onMomentumScrollEnd={() => interact('momentum', false)}
        {...(!archived ? { keyboardShouldPersistTaps: 'handled' as const, keyboardDismissMode: 'on-drag' as const } : {})} />
    </View>
  </RowActionsContext.Provider>;
}
const FIRST_SCREEN_AT_ONCE = { initialDrawBatchSize: 24 };
function keyOf(item: ListItem) { return item.key; }
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  list: { flex: 1 },
  pinned: { backgroundColor: theme.surfaceSheet },
  pinnedBottom: { borderBottomLeftRadius: radius.md, borderBottomRightRadius: radius.md, marginBottom: space.sm },
});
