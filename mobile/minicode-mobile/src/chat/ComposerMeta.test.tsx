import { render, screen } from '@testing-library/react-native';
import { MotionProvider } from '../motion/MotionProvider';
import { SheetVisibilityContext, type SheetKind } from '../sheets/sheetContext';
import type { HostModelCatalog } from '@minicode/protocol';
import { StyleSheet } from 'react-native';
import FlashIcon from '@hugeicons/core-free-icons/FlashIcon';
import PencilEdit02Icon from '@hugeicons/core-free-icons/PencilEdit02Icon';
import ShieldAlertIcon from '@hugeicons/core-free-icons/ShieldAlertIcon';
import SparklesIcon from '@hugeicons/core-free-icons/SparklesIcon';
import SquareLock02Icon from '@hugeicons/core-free-icons/SquareLock02Icon';
import { DEFAULT_APPEARANCE, deriveTheme } from '@minicode/theme';
import { ComposerMeta, type SessionConfig } from './ComposerMeta';

test.each(['model', 'access'] as const)('the shared Chat/New Session %s chevron follows its own picker', async kind => {
  const meta = (open: ReadonlySet<SheetKind>) => <MotionProvider><SheetVisibilityContext.Provider value={open}>
    <ComposerMeta config={{ harness: 'claude', model: 'claude:opus-5-5', modelSettings: {}, runtimeMode: 'supervised' }} shownAccess="supervised" disabled={false} onModel={() => {}} onEffort={() => {}} onAccess={() => {}} />
  </SheetVisibilityContext.Provider></MotionProvider>;
  const view = await render(meta(new Set()));
  const chevron = (picker: string) => screen.getByTestId(`picker-chevron-${picker}`, { includeHiddenElements: true });
  expect(chevron(kind).props.accessibilityState.expanded).toBe(false);
  await view.rerender(meta(new Set([kind])));
  expect(chevron(kind).props.accessibilityState.expanded).toBe(true);
  expect(chevron(kind === 'model' ? 'access' : 'model').props.accessibilityState.expanded).toBe(false);
  await view.rerender(meta(new Set()));
  expect(chevron(kind).props.accessibilityState.expanded).toBe(false);
});

// Root D29. Defect: an effort control for a model that has no levels, or none for one that has them.
test('a model without levels hides effort', async () => {
  const catalog: HostModelCatalog = { errors: {}, models: {
    claude: [{ id: 'claude:opus-5-5', harness: 'claude', name: 'Claude Opus 5.5', settings: [{ id: 'effort', label: 'Reasoning', kind: 'select', value: 'high', options: [{ value: 'low', label: 'Low' }, { value: 'high', label: 'High' }] }] }],
    codex: [{ id: 'codex:gpt-5.4', harness: 'codex', name: 'GPT-5.4' }],
  } };
  const meta = (harness: string, model: string) => <MotionProvider>
    <ComposerMeta config={{ harness, model, modelSettings: {}, runtimeMode: 'supervised' }} shownAccess="supervised" catalog={catalog} disabled={false} onModel={() => {}} onEffort={() => {}} onAccess={() => {}} />
  </MotionProvider>;
  const view = await render(meta('claude', 'claude:opus-5-5'));
  expect(screen.getByRole('button', { name: 'Model: Claude Opus 5.5' })).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Reasoning: High' })).toBeOnTheScreen();
  await view.rerender(meta('codex', 'codex:gpt-5.4'));
  expect(screen.getByRole('button', { name: 'Model: GPT-5.4' })).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: /^Reasoning/ })).not.toBeOnTheScreen();
  expect(screen.getAllByRole('button')).toHaveLength(2);
});

// Desktop ModelPicker parity. Defects: Codex's service tier shown as the effort because it comes
// first, or OpenCode's agent shown as the effort of a model without variants.
test('the effort chip is the effort setting, never the service tier or OpenCode agent', async () => {
  const option = (value: string, label: string) => ({ value, label });
  const catalog: HostModelCatalog = { errors: {}, models: {
    codex: [{ id: 'codex:gpt-6', harness: 'codex', name: 'GPT-6', settings: [
      { id: 'serviceTier', label: 'Service Tier', kind: 'select', value: 'default', options: [option('default', 'Standard'), option('fast', 'Fast')] },
      { id: 'reasoningEffort', label: 'Reasoning', kind: 'select', value: 'medium', options: [option('low', 'Low'), option('medium', 'Medium')] },
    ] }],
    opencode: [{ id: 'opencode:glm', harness: 'opencode', name: 'GLM', settings: [
      { id: 'agent', label: 'Agent', kind: 'select', value: 'build', options: [option('build', 'Build'), option('plan', 'Plan')] },
    ] }],
  } };
  const meta = (harness: string, model: string) => <MotionProvider>
    <ComposerMeta config={{ harness, model, modelSettings: {}, runtimeMode: 'supervised' }} shownAccess="supervised" catalog={catalog} disabled={false} onModel={() => {}} onEffort={() => {}} onAccess={() => {}} />
  </MotionProvider>;
  const view = await render(meta('codex', 'codex:gpt-6'));
  expect(screen.getByRole('button', { name: 'Reasoning: Medium' })).toBeOnTheScreen();
  await view.rerender(meta('opencode', 'opencode:glm'));
  expect(screen.queryByRole('button', { name: /^Agent/ })).not.toBeOnTheScreen();
  expect(screen.getAllByRole('button')).toHaveLength(2);
});

test('the Astra composer shows Persistent for the saved Codex identifier', async () => {
  const model = 'codex:gpt-6.3-astra';
  const catalog: HostModelCatalog = { errors: {}, models: { codex: [{ id: model, harness: 'codex', name: 'GPT-6.3-Astra', settings: [
    { id: 'reasoningEffort', label: 'Reasoning', kind: 'select', value: 'high', options: [option('high', 'High'), option('persistent', 'persistent')] },
  ] }] } };
  await render(<MotionProvider>
    <ComposerMeta config={{ harness: 'codex', model, modelSettings: { reasoningEffort: 'persistent' }, runtimeMode: 'supervised' }}
      shownAccess="supervised" catalog={catalog} disabled={false} onModel={() => {}} onEffort={() => {}} onAccess={() => {}} />
  </MotionProvider>);
  expect(screen.getByText('Persistent')).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Reasoning: Persistent' })).toBeOnTheScreen();
});

type Node = { type: string; props: Record<string, any>; children: (Node | string)[] };
const drawn = (node: Node): Node[] => node.props.testID?.startsWith('picker-chevron') ? [] : [node, ...node.children.flatMap(child => typeof child === 'string' ? [] : drawn(child))];
const icons = (button: Node) => drawn(button).filter(node => node.type === 'RNSVGSvgView').map(svg => ({
  color: svg.props.color, fill: svg.props.fill, paths: drawn(svg).filter(node => node.type === 'RNSVGPath'),
}));
const ink = (text: Node) => StyleSheet.flatten(text.props.style).color;
const texts = (button: Node) => drawn(button).filter(node => node.type === 'Text');
const option = (value: string, label: string) => ({ value, label });
const effortSettingOf = { id: 'effort', label: 'Reasoning', kind: 'select' as const, value: 'high', options: [option('low', 'Low'), option('high', 'High')] };
const fastToggle = { id: 'fast', label: 'Fast mode', kind: 'toggle' as const, value: 'false', options: [option('false', 'Off'), option('true', 'On')] };
const fastCatalog: HostModelCatalog = { errors: {}, models: {
  claude: [{ id: 'claude:opus', harness: 'claude', name: 'Claude Opus', settings: [effortSettingOf, fastToggle] }],
  codex: [{ id: 'codex:gpt-6', harness: 'codex', name: 'GPT-6', settings: [{ id: 'serviceTier', label: 'Service Tier', kind: 'select', value: 'default', options: [option('default', 'Standard'), option('fast', 'Fast')] }] }],
} };
const metaOf = (config: Partial<SessionConfig>) => <MotionProvider>
  <ComposerMeta config={{ harness: 'claude', model: 'claude:opus', modelSettings: {}, runtimeMode: 'supervised', ...config }} shownAccess={config.runtimeMode ?? 'supervised'} catalog={fastCatalog} disabled={false} onModel={() => {}} onEffort={() => {}} onAccess={() => {}} />
</MotionProvider>;
const theme = deriveTheme(DEFAULT_APPEARANCE);

test('the model, effort and access labels share the faint ink, size and weight', async () => {
  await render(metaOf({}));
  const labels = [/^Model: /, /^Reasoning: /, /^Access: /].flatMap(name => texts(screen.getByRole('button', { name })));
  const face = (text: Node) => { const style = StyleSheet.flatten(text.props.style); return { color: style.color, fontSize: style.fontSize, fontWeight: style.fontWeight }; };
  expect(labels.map(ink)).toEqual([theme.textTertiary, theme.textTertiary, theme.textTertiary]);
  expect(labels.map(face)).toEqual(Array(3).fill(face(labels[2]!)));
});

test.each(['claude', 'codex'])('the %s mark is drawn in the row ink only', async harness => {
  await render(metaOf({ harness, model: harness === 'claude' ? 'claude:opus' : 'codex:gpt-6' }));
  const [logo] = icons(screen.getByRole('button', { name: /^Model: / }));
  expect(logo!.color).toBe(theme.textTertiary);
  expect(logo!.paths.length).toBeGreaterThan(0);
  expect(logo!.paths.map(path => path.props.fill)).toEqual(logo!.paths.map(() => ({ type: 2 })));
});

const isFlash = (icon: ReturnType<typeof icons>[number]) => icon.paths[0]?.props.d === FlashIcon[0]![1].d && icon.fill === 'currentColor' && icon.color === theme.needs;

test('Fast on shows the filled amber bolt beside the effort, or the model when it has no effort', async () => {
  const view = await render(metaOf({ modelSettings: { fast: 'true' } }));
  expect(icons(screen.getByRole('button', { name: 'Reasoning: High, Fast mode' })).filter(isFlash)).toHaveLength(1);
  expect(icons(screen.getByRole('button', { name: 'Model: Claude Opus' })).filter(isFlash)).toHaveLength(0);
  await view.rerender(metaOf({ modelSettings: { fast: 'false' } }));
  expect(icons(screen.getByRole('button', { name: 'Reasoning: High' })).filter(isFlash)).toHaveLength(0);
  await view.rerender(metaOf({ harness: 'codex', model: 'codex:gpt-6', modelSettings: { serviceTier: 'fast' } }));
  expect(icons(screen.getByRole('button', { name: 'Model: GPT-6, Fast mode' })).filter(isFlash)).toHaveLength(1);
  await view.rerender(metaOf({ harness: 'codex', model: 'codex:gpt-6', modelSettings: {} }));
  expect(icons(screen.getByRole('button', { name: 'Model: GPT-6' })).filter(isFlash)).toHaveLength(0);
});

test.each([
  ['supervised', 'Supervised', SquareLock02Icon, 'textTertiary'],
  ['auto-accept-edits', 'Auto-accept edits', PencilEdit02Icon, 'textTertiary'],
  ['auto', 'Auto', SparklesIcon, 'textTertiary'],
  ['full-access', 'Full access', ShieldAlertIcon, 'needs'],
] as const)('%s access draws its desktop icon and ink', async (runtimeMode, label, glyph, tone) => {
  await render(metaOf({ runtimeMode }));
  const button = screen.getByRole('button', { name: `Access: ${label}` });
  const [icon] = icons(button);
  expect(icon!.paths[0]!.props.d.startsWith(glyph[0]![1].d)).toBe(true);
  expect(icon!.color).toBe(theme[tone]);
  expect(texts(button).map(ink)).toEqual([theme[tone]]);
});
