import { useState, useSyncExternalStore } from 'react';
import { Platform, StyleSheet, Text, View } from 'react-native';
import { appRelease, buildLabel, defaultDeviceIcon, DEVICE_NAME_CHARS, isMachineIcon } from '@minicode/core';
import { machineGlyph } from '@minicode/minibot';
import { liveModals } from '../modals/modals';
import { Group, Row } from '../settings/controls';
import { Icon } from '../ui/Icon';
import { colors, themed } from '../theme/tokens';
import { type } from '../theme/type';
import { Page, useLiveNavigation, useRuntime } from './runtime';

const phoneTitle = Platform.OS === 'android' ? 'This phone' : 'This iPhone';
const NO_SUBSCRIPTION = () => () => {};
/** This phone's saved name and icon, or undefined on a source that has none. */
function useOwnIdentity() {
  const { identity } = useRuntime();
  return useSyncExternalStore(identity?.subscribe ?? NO_SUBSCRIPTION, () => identity?.read());
}
/** The Machines page's first group: this phone's icon and name, opening its own page. */
export function ThisPhoneRow() {
  const navigation = useLiveNavigation(), own = useOwnIdentity();
  if (!own) return null;
  return <Group><Row title={own.name} icon={own.icon && isMachineIcon(own.icon) ? machineGlyph(own.icon) : 'smartphone'} onPress={() => navigation.push('ThisPhone')} end={<Icon name="chevron-right" size={16} color={colors.ink3} />} /></Group>;
}
/** This phone's own name and icon, saved here and sent to every open machine; the machines that kept the old ones are listed until the next change. */
export function ThisPhoneScreen() {
  const { identity } = useRuntime(), own = useOwnIdentity(), [missed, setMissed] = useState<readonly string[]>([]);
  if (!identity || !own) return <Page title={phoneTitle} scroll><View /></Page>;
  const save = identity.save;
  async function apply(change: { name: string } | { icon: string }) {
    try {
      const failures = await save(change);
      setMissed(failures.map(item => `Not updated on ${item.name}: ${item.message}`));
      return undefined;
    } catch (failure) { return failure instanceof Error ? failure.message : String(failure); }
  }
  const icon = own.icon && isMachineIcon(own.icon) ? own.icon : defaultDeviceIcon('mobile') ?? '';
  const build = buildLabel(appRelease(), null);
  return <Page title={phoneTitle} scroll>
    <Group>
      <Row title="Name" onPress={() => { void liveModals.open('rename', { label: Platform.OS === 'android' ? 'Phone name' : 'iPhone name', value: own.name, chars: DEVICE_NAME_CHARS, required: true, placeholder: 'Device name', onSave: name => apply({ name }) }); }}
        end={<View style={styles.value}><Text numberOfLines={1} style={styles.valueText}>{own.name}</Text><Icon name="chevron-right" size={14} color={colors.ink3} /></View>} />
      <Row title="Icon" onPress={() => { void liveModals.open('machine-icon', { value: icon, onSave: next => apply({ icon: next }) }); }}
        end={<View style={styles.value}><Icon name={machineGlyph(icon)} size={18} color={colors.ink2} /><Icon name="chevron-right" size={14} color={colors.ink3} /></View>} />
      {build ? <Row title="App build" end={<View style={styles.value}><Text numberOfLines={1} style={styles.valueText}>{build}</Text></View>} /> : null}
    </Group>
    {missed.map(line => <Text key={line} accessibilityRole="alert" style={styles.missed}>{line}</Text>)}
  </Page>;
}
const styles = themed(() => StyleSheet.create({
  value: { flexDirection: 'row', alignItems: 'center', gap: 7, flexShrink: 1, maxWidth: '62%' },
  valueText: { ...type.meta, fontSize: 14, color: colors.ink2, flexShrink: 1 },
  missed: { ...type.meta, marginHorizontal: 14 },
}));
