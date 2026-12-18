import { AccessibilityInfo } from 'react-native';
import { fireEvent, render, screen, within } from '@testing-library/react-native';
import type { TestInstance } from 'test-renderer';
import { ErrorState } from './ErrorState';
import { ERROR_LOOKS, errorLook, type ErrorContext } from './errorLines';

const svgs = (node: TestInstance) => node.queryAll(child => child.type === 'RNSVGSvgView');

// Owner, 2026-10-13 (shot 13: "MCP servers unavailable: not_found" and Retry, top left of an empty
// page). Defects: an error page without the empty state's glyph and line, a line that hides the
// actual error, Retry offered with nothing to retry or missing when there is, or a new error that
// VoiceOver never hears.
test('an error state shows a glyph, a line for its context, the actual error and Retry only when offered', async () => {
  const announce = jest.spyOn(AccessibilityInfo, 'announceForAccessibility').mockImplementation(() => {});
  try {
    const retry = jest.fn();
    const error = 'MCP servers unavailable: the machine can’t find it';
    await render(<ErrorState context="mcp" error={error} onRetry={retry} />);
    const state = within(screen.getByTestId('error-mcp'));
    expect(svgs(screen.getByTestId('error-mcp'))).toHaveLength(1);
    expect(ERROR_LOOKS.mcp.lines).toContain(state.getByRole('header').props.children);
    expect(state.getByText(error)).toBeOnTheScreen();
    await fireEvent.press(state.getByRole('button', { name: 'Retry' }));
    expect(retry).toHaveBeenCalledTimes(1);
    expect(announce).toHaveBeenCalledWith(error);

    await screen.rerender(<ErrorState context="machine" error="This machine is no longer listed." />);
    const gone = within(screen.getByTestId('error-machine'));
    expect(gone.getByText('This machine is no longer listed.')).toBeOnTheScreen();
    expect(gone.queryByRole('button')).not.toBeOnTheScreen();
  } finally { announce.mockRestore(); }
});

// Defects: a line picked at random, so the page reads differently on every render, or a context
// without a glyph or lines.
test('each context has a glyph and lines, and the same error always picks the same line', () => {
  for (const context of Object.keys(ERROR_LOOKS) as ErrorContext[]) {
    expect(ERROR_LOOKS[context].lines.length).toBeGreaterThan(0);
    const look = errorLook(context, 'Notes unavailable: the machine hit an error');
    expect(look).toEqual(errorLook(context, 'Notes unavailable: the machine hit an error'));
    expect(ERROR_LOOKS[context].lines).toContain(look.line);
  }
  const picks = new Set(['a', 'b', 'c', 'd', 'e', 'f', 'g', 'h'].map(error => errorLook('session', error).line));
  expect(picks.size).toBeGreaterThan(1);
});
