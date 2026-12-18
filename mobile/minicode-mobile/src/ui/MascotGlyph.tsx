import { memo } from 'react';
import Svg, { Path } from 'react-native-svg';
import { MASCOT_GRID, type ProjectMascot } from '@minicode/core';


/**
 * The 8×8 viewBox that centers a frame's painted pixels in the glyph's box. Art that leaves an
 * edge row or column blank, like the invader's bottom row, would otherwise sit half a pixel off.
 */
export function centeredViewBox(rows: readonly string[]): string {
  const painted = rows.flatMap((row, y) => [...row].flatMap((pixel, x) => pixel === '#' ? [{ x, y }] : []));
  const offset = (axis: 'x' | 'y') => {
    const values = painted.map(point => point[axis]);
    return (Math.min(...values) + Math.max(...values) + 1 - MASCOT_GRID) / 2;
  };
  return `${offset('x')} ${offset('y')} ${MASCOT_GRID} ${MASCOT_GRID}`;
}

/** A mascot's rest frame in a given color, centered in its box, without any project lookup (the mascot picker). */
export const MascotGlyph = memo(function MascotGlyph({ mascot, color, size }: { mascot: ProjectMascot; color: string; size: number }) {
  return <Svg width={size} height={size} viewBox={centeredViewBox(mascot.rest)} accessibilityElementsHidden importantForAccessibility="no-hide-descendants">
    <Path d={mascot.restPath} fill={color} />
  </Svg>;
});
