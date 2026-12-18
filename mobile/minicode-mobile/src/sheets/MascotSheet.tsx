import { View } from 'react-native';
import { PROJECT_COLORS, PROJECT_MASCOTS } from '@minicode/core';
import { PROJECT_ICON_IDS, projectAppearance, updateProject, type ProjectIconId } from '../data/appearance';
import { useIndexValue, useSessionIndex } from '../data/sessionIndex';
import { GroupLabel } from '../ui/GroupLabel';
import { Icon } from '../ui/Icon';
import { MascotGlyph } from '../ui/MascotGlyph';
import { PROJECT_ICON_GLYPHS } from '../ui/ProjectMark';
import { PickerGrid, SwatchColor } from '../ui/PickerGrid';
import { SheetHeader } from './SheetHeader';
import type { SheetContentProps } from './sheetContext';


const MASCOT_OPTIONS = PROJECT_MASCOTS.map(mascot => ({ value: mascot, label: mascot.name }));
const ICON_LABELS: Record<ProjectIconId, string> = {
  code: 'Code', globe: 'Globe', rocket: 'Rocket', book: 'Book', terminal: 'Terminal',
  package: 'Package', flask: 'Test tube', database: 'Database', phone: 'Phone', palette: 'Paint',
};
const ICON_OPTIONS = PROJECT_ICON_IDS.map(icon => ({ value: icon, label: ICON_LABELS[icon] }));
/** The palette without its neutral first entry, by index. */
const COLOR_OPTIONS = PROJECT_COLORS.slice(1).map((_, index) => ({ value: index + 1, label: `Color ${index + 1}` }));

export type MascotSheetProps = { machine: string; projectId: string };
export function MascotSheet({ machine, projectId }: SheetContentProps<'mascot'>) {
  const index = useSessionIndex(machine);
  const project = useIndexValue(index, current => current.getProjects().find(item => item.id === projectId));
  const { mark, mascot: current, color: currentColor } = projectAppearance(project?.cwd ?? '', project);
  const change = (patch: { identity: 'mascot'; mascot: string } | { identity: 'icon'; icon: ProjectIconId } | { colorIndex: number }) => { void updateProject(machine, projectId, patch); };
  return <View>
    <SheetHeader title="Icon" />
    <GroupLabel value="Mascot" />
    <PickerGrid options={MASCOT_OPTIONS} value={mark.kind === 'mascot' ? current : undefined} columns={5} onChange={mascot => change({ identity: 'mascot', mascot: mascot.name })}
      glyph={mascot => <MascotGlyph mascot={mascot} color={currentColor} size={26} />} />
    <GroupLabel value="Icon" />
    <PickerGrid options={ICON_OPTIONS} value={mark.kind === 'icon' ? mark.icon : undefined} columns={5} onChange={icon => change({ identity: 'icon', icon })}
      glyph={icon => <View testID={`icon-choice:${icon}`}><Icon name={PROJECT_ICON_GLYPHS[icon]} size={24} color={currentColor} /></View>} />
    <GroupLabel value="Color" />
    <PickerGrid variant="swatch" options={COLOR_OPTIONS} value={PROJECT_COLORS.findIndex(color => color === currentColor)} columns={COLOR_OPTIONS.length}
      onChange={colorIndex => change({ colorIndex })} glyph={colorIndex => <SwatchColor color={PROJECT_COLORS[colorIndex]} />} />
  </View>;
}
