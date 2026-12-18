import { act, type render } from '@testing-library/react-native';
import { processColor, StyleSheet, type ViewStyle } from 'react-native';
import { setThemeMode } from '../theme/tokens';
import { fixture, openSide } from './journeys.fixture';

type ReactTestInstance = ReturnType<Awaited<ReturnType<typeof render>>['getByTestId']>;

beforeEach(() => jest.useFakeTimers());
afterEach(() => { setThemeMode('dark'); jest.useRealTimers(); });

const styleOf = (node: ReactTestInstance) => StyleSheet.flatten(node.props.style as ViewStyle | undefined) ?? {};
const alphaOf = (color: ViewStyle['backgroundColor']) => ((processColor(color) as number) >>> 24) & 0xff;

function floatingPills(header: ReactTestInstance): ReactTestInstance[] {
  const own = styleOf(header).shadowOpacity !== undefined && styleOf(header).backgroundColor !== undefined ? [header] : [];
  return [...own, ...(header.children as (ReactTestInstance | string)[]).flatMap(child => typeof child === 'string' ? [] : floatingPills(child))];
}
function seeThrough(node: ReactTestInstance) {
  const problems: string[] = [];
  if (alphaOf(styleOf(node).backgroundColor) !== 0xff) problems.push(`fill ${String(styleOf(node).backgroundColor)}`);
  for (let at: ReactTestInstance | null = node; at; at = at.parent) {
    const opacity = styleOf(at).opacity;
    if (typeof opacity === 'number' && opacity < 1) problems.push(`opacity ${opacity}`);
  }
  return problems;
}

test.each(['dark', 'light'] as const)('every floating header pill is an opaque surface, so transcript text cannot show through it (%s) (defect: the Mini/Done and side chats pills read as glass over the transcript)', async theme => {
  setThemeMode(theme);
  const f = await fixture();
  await act(async () => jest.advanceTimersByTime(1000)); await f.flush();
  const home = floatingPills(f.view.getByTestId('home-chat-header'));
  expect(home.length).toBeGreaterThanOrEqual(2);
  for (const pill of home) expect(seeThrough(pill)).toEqual([]);
  await openSide(f, 'Real conversation');
  const side = floatingPills(f.view.getByTestId('side-chat-header'));
  expect(side.length).toBeGreaterThanOrEqual(3);
  for (const pill of side) expect(seeThrough(pill)).toEqual([]);
  await f.view.unmount();
});
