import { AccessibilityInfo, StyleSheet } from 'react-native';
import { render, screen } from '@testing-library/react-native';
import type { TestInstance } from 'test-renderer';
import { StateView } from './StateView';

test('new retryable errors are announced once; loading and unrelated rerenders stay silent', async () => {
  const announce = jest.spyOn(AccessibilityInfo, 'announceForAccessibility').mockImplementation(() => {});
  try {
    await render(<StateView message="Loading conversation" loading />);
    expect(announce).not.toHaveBeenCalled();
    await screen.rerender(<StateView message="Conversation unavailable: disconnected" onRetry={() => {}} />);
    expect(screen.getByRole('alert')).toHaveTextContent('Conversation unavailable: disconnected');
    expect(screen.getByRole('button', { name: 'Retry' })).toBeEnabled();
    expect(announce).toHaveBeenCalledWith('Conversation unavailable: disconnected');
    await screen.rerender(<StateView message="Conversation unavailable: disconnected" onRetry={() => {}} />);
    expect(announce).toHaveBeenCalledTimes(1);
    await screen.rerender(<StateView message="Conversation unavailable: session_not_found" onRetry={() => {}} />);
    expect(announce).toHaveBeenLastCalledWith('Conversation unavailable: session_not_found');
    expect(announce).toHaveBeenCalledTimes(2);
  } finally { announce.mockRestore(); }
});

// D53, owner's MCP screenshot (2026-10-13). Defect: the spinner centred on a line of its own above
// left-aligned text, instead of on the text's line, before it.
test('a loading line puts its spinner before its text in one centred row container', async () => {
  const spinners = (node: TestInstance) => node.queryAll(child => child.type === 'ActivityIndicator');
  await render(<StateView message="Loading MCP servers" loading />);
  const text = screen.getByText('Loading MCP servers');
  let line: TestInstance | null = text;
  while (line && StyleSheet.flatten(line.props.style)?.flexDirection !== 'row') line = line.parent;
  expect(StyleSheet.flatten(line?.props.style)).toMatchObject({ flexDirection: 'row', alignItems: 'center' });
  const order = line!.queryAll(child => child === text || child.type === 'ActivityIndicator').map(child => child === text ? 'text' : 'spinner');
  expect(order).toEqual(['spinner', 'text']);
  await screen.rerender(<StateView message="No notes here" />);
  expect(spinners(screen.root!)).toHaveLength(0);
});
