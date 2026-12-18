import { defaultDeviceIcon, defaultMachineIcon, isMachineIcon, type MachineIconName } from '@minicode/core';
import type { DeviceKind } from '@minicode/protocol';

/** The lucide glyph and name each shared machine icon id draws with in both MiniBot apps. */
export const MACHINE_ICON_GLYPHS = {
  laptop: { glyph: 'laptop', label: 'Laptop' },
  computer: { glyph: 'monitor', label: 'Computer' },
  phone: { glyph: 'smartphone', label: 'Phone' },
  server: { glyph: 'server', label: 'Server' },
  cloud: { glyph: 'cloud', label: 'Cloud' },
  home: { glyph: 'house', label: 'Home' },
  work: { glyph: 'briefcase', label: 'Work' },
  office: { glyph: 'building', label: 'Office' },
  cpu: { glyph: 'cpu', label: 'CPU' },
  database: { glyph: 'database', label: 'Database' },
  game: { glyph: 'gamepad-2', label: 'Game' },
  coffee: { glyph: 'coffee', label: 'Coffee' },
  travel: { glyph: 'plane', label: 'Travel' },
  rocket: { glyph: 'rocket', label: 'Rocket' },
  satellite: { glyph: 'satellite', label: 'Satellite' },
  atom: { glyph: 'atom', label: 'Atom' },
} as const satisfies Record<MachineIconName, { glyph: string; label: string }>;
export type MachineGlyph = (typeof MACHINE_ICON_GLYPHS)[MachineIconName]['glyph'];

/** A machine's icon id; without one, or with an id this build doesn't know, the default for a machine reached directly. */
export const machineIconId = (icon: string | null | undefined): MachineIconName => isMachineIcon(icon) ? icon : defaultMachineIcon('paired');
/** The glyph for a machine's icon. */
export const machineGlyph = (icon: string | null | undefined): MachineGlyph => MACHINE_ICON_GLYPHS[machineIconId(icon)].glyph;
const KIND_GLYPH = { desktop: 'monitor', mobile: 'smartphone', web: 'globe', unknown: 'smartphone' } as const satisfies Record<DeviceKind, string>;
/** The glyph for a paired device: its picked icon, else its kind's default (a phone app draws the phone icon). */
export function deviceGlyph(kind: DeviceKind, icon: string | null | undefined): MachineGlyph | (typeof KIND_GLYPH)[DeviceKind] {
  const shown = isMachineIcon(icon) ? icon : defaultDeviceIcon(kind);
  return shown ? MACHINE_ICON_GLYPHS[shown].glyph : KIND_GLYPH[kind];
}
