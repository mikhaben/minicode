import { memo, type ReactNode } from 'react';
import { Image, View } from 'react-native';
import { SvgXml } from 'react-native-svg';
import type { HostProject } from '@minicode/protocol';
import { projectMark, useProjectAppearance, type ProjectIconId } from '../data/appearance';
import type { MachineKey } from '../data/machines';
import { useProjectLogo } from '../data/projectLogos';
import { useTheme } from '../theme/ThemeProvider';
import { Icon, type IconName } from './Icon';
import { MascotFrames } from './Mascot';


/** The desktop's Hugeicons for each project icon id (`project_appearance::project_icon`). */
export const PROJECT_ICON_GLYPHS: Record<ProjectIconId, IconName> = {
  code: 'sourceCode', globe: 'world', rocket: 'rocket', book: 'book', terminal: 'terminal',
  package: 'package', flask: 'testTube', database: 'database', phone: 'phone', palette: 'paintBoard',
};

/**
 * A project's mark as its machine sets it (`projectMark`): its pixel mascot in the project's color,
 * hopping while `animated`, its icon in that color, or nothing.
 */
export const ProjectMark = memo(function ProjectMark({ project, size, animated = false }: { project: { cwd: string; machine: MachineKey }; size: number; animated?: boolean }) {
  const { mark, mascot, color } = useProjectAppearance(project);
  if (mark.kind === 'mascot') return <MascotFrames mascot={mascot} color={color} size={size} animated={animated} />;
  if (mark.kind === 'logo') return <ProjectLogo machine={project.machine} projectId={mark.projectId} revision={mark.revision} size={size} />;
  if (mark.kind === 'icon') return <View testID={`project-icon:${mark.icon}`} accessibilityElementsHidden importantForAccessibility="no-hide-descendants"><Icon name={PROJECT_ICON_GLYPHS[mark.icon]} size={size} color={color} /></View>;
  return null;
});

export function projectLead(project: HostProject, machine: MachineKey, size: number): ReactNode | undefined {
  return projectMark(project).kind === 'none' ? undefined : <ProjectMark project={{ cwd: project.cwd, machine }} size={size} />;
}

function ProjectLogo({ machine, projectId, revision, size }: { machine: MachineKey; projectId: string; revision: string; size: number }) {
  const theme = useTheme();
  const logo = useProjectLogo(machine, projectId, revision);
  const box = { width: size, height: size, borderRadius: Math.round(size / 5), overflow: 'hidden' as const };
  return <View testID={`project-logo:${logo?.kind ?? 'loading'}`} accessibilityElementsHidden importantForAccessibility="no-hide-descendants" style={box}>
    {logo?.kind === 'image' ? <Image source={{ uri: logo.uri }} style={{ width: size, height: size }} resizeMode="contain" />
      : logo?.kind === 'svg' ? <SvgXml xml={logo.xml} width={size} height={size} />
      : logo?.kind === 'failed' ? <Icon name="alert" size={size} color={theme.failed} /> : null}
  </View>;
}
