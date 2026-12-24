import { act, fireEvent, render, screen } from '@testing-library/react-native';
import { Linking, StyleSheet, Text } from 'react-native';
import { createFeedLinkViewport, FeedLinkRow, FeedLinksProvider, FeedLinkMark, sentLinkContent, useSentLinkRuns } from './feedLinks';

const colors = { ink: '#000000', surface: '#ffffff', open: '#107444', merged: '#5e3587', closed: '#991b1b', draft: '#686868', running: '#373737' };
const openai = 'https://platform.openai.com/docs';
const unknown = 'https://openai.com.example.invalid/path';
const urls = [`See ${openai} and ${unknown}.`];

function Sent() {
  const [runs] = useSentLinkRuns(urls);
  return <Text>{sentLinkContent(runs, Text)}</Text>;
}

test('hostname aliases share the same bundled tile and a specific subdomain keeps its own mark', async () => {
  const urls = ['https://x.com', 'https://twitter.com', 'https://docs.google.com', 'https://google.com'];
  await render(<FeedLinksProvider active={false} call={jest.fn()} env="machine-a" cwd="/synthetic" colors={colors}>
    <Text>{urls.map(url => <FeedLinkMark key={url} url={url} />)}</Text>
  </FeedLinksProvider>);
  const tiles = screen.getAllByTestId('website-mark-x', { includeHiddenElements: true });
  const docs = screen.getByTestId('website-mark-googledocs', { includeHiddenElements: true });
  const google = screen.getByTestId('website-mark-google', { includeHiddenElements: true });
  expect(tiles).toHaveLength(2);
  const atlas = tiles[0].props.source;
  expect(atlas).toBeTruthy();
  expect(tiles[0].parent).toHaveStyle({ width: 18, height: 18 });
  expect([...tiles, docs, google].map(tile => tile.props.source)).toEqual(urls.map(() => atlas));
  expect(StyleSheet.flatten(tiles[0].props.style)).toEqual(StyleSheet.flatten(tiles[1].props.style));
  expect(StyleSheet.flatten(docs.props.style)).not.toEqual(StyleSheet.flatten(google.props.style));
});

test('sent metadata keeps each original destination and preserves unknown-site fallback on refusal', async () => {
  const call = jest.fn(async (_method, params: { url: string }) => {
    if (params.url === openai) return { title: 'API reference' };
    throw new Error('unavailable');
  });
  const open = jest.spyOn(Linking, 'openURL').mockResolvedValue(true);
  try {
    await render(<FeedLinksProvider active call={call as never} env="machine-a" cwd="/synthetic" colors={colors}><Sent /></FeedLinksProvider>);
    expect(await screen.findByText('API reference')).toBeOnTheScreen();
    expect(screen.getByTestId('website-mark-openai', { includeHiddenElements: true })).toBeOnTheScreen();
    expect(screen.getByTestId('website-mark-globe', { includeHiddenElements: true })).toHaveStyle({ width: 24, height: 18 });
    await fireEvent.press(screen.getByRole('link', { name: openai }));
    await fireEvent.press(screen.getByRole('link', { name: unknown }));
    expect(open.mock.calls).toEqual([[openai], [unknown]]);
    expect(call.mock.calls.map(([method, params]) => [method, params])).toEqual([['links.preview', { url: openai }], ['links.preview', { url: unknown }]]);
  } finally { open.mockRestore(); }
});

test('work-item links share the machine read and only refresh while their row can be seen', async () => {
  jest.useFakeTimers();
  const viewport = createFeedLinkViewport();
  const pull = 'https://github.com/acme/app/pull/42';
  let state = 'pending';
  const call = jest.fn(async (method: string, _params: unknown, _options: unknown) =>
    method === 'inbox.item' ? { state: 'open', draft: false } : { checks: [{ state }, { state: 'fail' }] });
  const badge = (tone: string) => screen.queryAllByTestId(`github-status-${tone}`, { includeHiddenElements: true });
  try {
    await render(<FeedLinksProvider active call={call as never} env="remote" cwd="/remote/project" colors={colors}>
      <FeedLinkRow viewport={viewport} id="row"><Text><FeedLinkMark url={pull} /><FeedLinkMark url={`${pull}/checks`} /></Text></FeedLinkRow>
    </FeedLinksProvider>);
    expect(call).not.toHaveBeenCalled();
    await act(async () => viewport.show(['row']));
    expect(badge('running')).toHaveLength(2);
    expect(call).toHaveBeenCalledTimes(2);
    expect(call).toHaveBeenCalledWith('inbox.item', { provider: 'github', ref: { cwd: '/remote/project', kind: 'pr', repo: 'acme/app', number: 42 } }, expect.objectContaining({ env: 'remote' }));
    expect(call).toHaveBeenCalledWith('inbox.github.prChecks', { cwd: '/remote/project', repo: 'acme/app', number: 42 }, expect.objectContaining({ env: 'remote' }));
    await act(async () => viewport.show([]));
    state = 'pass';
    await act(async () => jest.advanceTimersByTime(60_000));
    expect(call).toHaveBeenCalledTimes(2);
    await act(async () => viewport.show(['row']));
    expect(badge('failed')).toHaveLength(2);
    await act(async () => jest.advanceTimersByTime(60_000));
    expect(call).toHaveBeenCalledTimes(4);
  } finally { jest.useRealTimers(); }
});

test('viewport visibility toggles start and stop watchers without re-rendering sent messages or marks until previews change', async () => {
  jest.useFakeTimers();
  const viewport = createFeedLinkViewport();
  const pull = 'https://github.com/acme/app/pull/88';
  const doc = 'https://example.invalid/guide';
  const sentTexts = [`Check ${pull}, ${pull}, and ${doc}`];
  let sentRenders = 0;
  let markRowRenders = 0;
  let resolvePull!: (value: unknown) => void;
  let resolveDoc!: (value: unknown) => void;
  const signals: AbortSignal[] = [];
  const call = jest.fn((method: string, _params: unknown, options: { signal: AbortSignal }) => {
    signals.push(options.signal);
    if (method === 'links.preview') return new Promise(resolve => { resolveDoc = resolve; });
    if (method === 'inbox.item') return new Promise(resolve => { resolvePull = resolve; });
    return Promise.resolve({ checks: [{ state: 'pending' }] });
  });
  function SentRow() {
    sentRenders++;
    const [runs] = useSentLinkRuns(sentTexts);
    return <Text>{sentLinkContent(runs, Text)}</Text>;
  }
  function ReplyRow() {
    markRowRenders++;
    return <Text><FeedLinkMark url={pull} /></Text>;
  }
  const otherRow = viewport.row('other');
  const otherSpy = jest.fn();
  const stopOther = otherRow.subscribe(otherSpy);
  try {
    const view = await render(<FeedLinksProvider active call={call as never} env="machine-a" cwd="/synthetic" colors={colors}>
      <FeedLinkRow viewport={viewport} id="sent"><SentRow /></FeedLinkRow>
      <FeedLinkRow viewport={viewport} id="reply"><ReplyRow /></FeedLinkRow>
    </FeedLinksProvider>);
    expect(call).toHaveBeenCalledTimes(1);
    expect(call).toHaveBeenCalledWith('links.preview', { url: doc }, expect.objectContaining({ env: 'machine-a' }));
    const sentBefore = sentRenders;
    const replyBefore = markRowRenders;
    for (let step = 0; step < 5; step++) {
      await act(async () => viewport.show(['sent', 'reply']));
      await act(async () => viewport.show([]));
    }
    expect(sentRenders).toBe(sentBefore);
    expect(markRowRenders).toBe(replyBefore);
    expect(otherSpy).not.toHaveBeenCalled();
    expect(call).toHaveBeenCalledTimes(2);
    expect(call).toHaveBeenLastCalledWith('inbox.item', { provider: 'github', ref: { cwd: '/synthetic', kind: 'pr', repo: 'acme/app', number: 88 } }, expect.objectContaining({ env: 'machine-a' }));
    await act(async () => viewport.show(['sent', 'reply']));
    await act(async () => {
      resolveDoc({ title: 'Guide', faviconDataUrl: 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGO4P9XrPwAG0wK+YHcNKAAAAABJRU5ErkJggg==' });
      resolvePull({ state: 'open', draft: false });
    });
    expect(await screen.findByText('Guide')).toBeOnTheScreen();
    expect(screen.getByTestId('website-mark-favicon', { includeHiddenElements: true })).toHaveStyle({ width: 18, height: 18 });
    expect(screen.getAllByTestId('github-status-running', { includeHiddenElements: true })).toHaveLength(3);
    await view.rerender(<FeedLinksProvider active={false} call={call as never} env="machine-a" cwd="/synthetic" colors={colors}>
      <FeedLinkRow viewport={viewport} id="sent"><SentRow /></FeedLinkRow>
      <FeedLinkRow viewport={viewport} id="reply"><ReplyRow /></FeedLinkRow>
    </FeedLinksProvider>);
    expect(signals.at(-1)?.aborted).toBe(true);
    const callsWhilePaused = call.mock.calls.length;
    await act(async () => jest.advanceTimersByTime(60_000));
    expect(call).toHaveBeenCalledTimes(callsWhilePaused);
    await view.rerender(<FeedLinksProvider active call={call as never} env="machine-a" cwd="/synthetic" colors={colors}>
      <FeedLinkRow viewport={viewport} id="sent"><SentRow /></FeedLinkRow>
      <FeedLinkRow viewport={viewport} id="reply"><ReplyRow /></FeedLinkRow>
    </FeedLinksProvider>);
    await act(async () => jest.advanceTimersByTime(60_000));
    expect(call.mock.calls.length).toBeGreaterThan(callsWhilePaused);
    await view.unmount();
    const callsAtUnmount = call.mock.calls.length;
    await act(async () => jest.advanceTimersByTime(60_000));
    expect(call).toHaveBeenCalledTimes(callsAtUnmount);
  } finally {
    stopOther();
    jest.useRealTimers();
  }
});
