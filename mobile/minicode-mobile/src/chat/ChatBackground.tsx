import { memo } from 'react';
import { Image, StyleSheet, View } from 'react-native';
import { LinearGradient } from 'expo-linear-gradient';
import Svg, { Defs, G, Path, Pattern, Rect } from 'react-native-svg';
import { useProjectAppearance } from '../data/appearance';
import type { MachineKey } from '../data/machines';
import { usePrefs } from '../data/prefs';
import { useTheme } from '../theme/ThemeProvider';
import { hexColor } from '../widgets/snapshot';


/** One tile of the mascot pattern: two copies at 1.5× (mockup `PATTERN`, app.js:462). */
const TILE = 56;
const MASCOT_SCALE = 1.5;

const MascotPattern = memo(function MascotPattern({ restPath, color, strength, tile = TILE }: { restPath: string; color: string; strength: number; tile?: number }) {
  const scale = tile / TILE;
  return <Svg style={[StyleSheet.absoluteFill, { opacity: strength / 100 }]} width="100%" height="100%">
    <Defs>
      <Pattern id="mascots" width={tile} height={tile} patternUnits="userSpaceOnUse">
        <G fill={color}>
          <Path d={restPath} transform={`translate(${8 * scale} ${8 * scale}) scale(${MASCOT_SCALE * scale})`} />
          <Path d={restPath} transform={`translate(${36 * scale} ${36 * scale}) scale(${MASCOT_SCALE * scale})`} />
        </G>
      </Pattern>
    </Defs>
    <Rect width="100%" height="100%" fill="url(#mascots)" />
  </Svg>;
});

/** The art dissolves into the page background from 15% to 85% of the height (mockup `.art` mask). */
function Fade() {
  const theme = useTheme();
  return <LinearGradient pointerEvents="none" colors={[`${hexColor(theme.bg)}00`, theme.bg]} locations={[0.15, 0.85]} start={{ x: 0, y: 0 }} end={{ x: 0, y: 1 }} style={StyleSheet.absoluteFill} />;
}

type Project = { cwd: string; machine: MachineKey };
type Background = { kind: 'none' | 'mascots' | 'photo'; strength: number; photo?: string };

/** The layer for an explicit background: nothing, the project's mascot pattern, or the photo. `tile` shrinks the pattern and `fade` off keeps it uniform, for previews. */
export const BackgroundArt = memo(function BackgroundArt({ background: { kind, strength, photo }, project, tile, fade = true }: { background: Background; project: Project; tile?: number; fade?: boolean }) {
  const { mascot, color } = useProjectAppearance(project);
  if (kind === 'none' || (kind === 'photo' && !photo)) return null;
  return <View pointerEvents="none" accessibilityElementsHidden importantForAccessibility="no-hide-descendants" style={StyleSheet.absoluteFill}>
    {kind === 'photo'
      ? <Image testID="chat-background-photo" source={{ uri: photo }} resizeMode="cover" style={[StyleSheet.absoluteFill, { opacity: strength / 100 }]} />
      : <MascotPattern restPath={mascot.restPath} color={color} strength={strength} tile={tile} />}
    {fade && <Fade />}
  </View>;
});

/** The chat's background layer (D55), absolutely filling its parent, as this phone's preference sets it. */
export function ChatBackground({ project }: { project: Project }) {
  return <BackgroundArt background={usePrefs().prefs.chatBackground} project={project} />;
}
