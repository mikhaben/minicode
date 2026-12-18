import { fireEvent, render, screen } from '@testing-library/react-native';
import { Sparkline } from './Sparkline';

type Node = { type: string; props: Record<string, unknown>; children: Node[] | null };

/** The sparkline's line, as the points of its stroked path, after it is laid out `width` wide. */
async function line(values: number[], width: number) {
  await render(<Sparkline values={values} color="#38bdf8" height={40} />);
  await fireEvent(screen.root!, 'layout', { nativeEvent: { layout: { width, height: 40, x: 0, y: 0 } } });
  const paths: Node[] = [];
  const walk = (node: Node | null) => {
    if (!node) return;
    if (node.type === 'RNSVGPath' && node.props.stroke != null) paths.push(node);
    node.children?.forEach(walk);
  };
  walk(screen.toJSON() as Node);
  return String(paths[0]!.props.d).slice(1).split('L').map(point => point.split(',').map(Number));
}

// Defect: a short history draws as a sliver at the right edge, or the scale follows the samples instead of 0–100 %.
test('draws the history across the whole width on a fixed 0–100 % scale', async () => {
  // 3 px insets on a 200 × 40 chart: x runs 3 to 197, 0 % sits at y 37 and 100 % at y 3.
  expect(await line([10, 20, 30], 200)).toEqual([[3, 33.6], [100, 30.2], [197, 26.8]]);
  const full = await line(Array.from({ length: 60 }, (_, index) => (index === 59 ? 100 : 0)), 200);
  expect(full).toHaveLength(60);
  expect([full[0], full.at(-1)]).toEqual([[3, 37], [197, 3]]);
});
