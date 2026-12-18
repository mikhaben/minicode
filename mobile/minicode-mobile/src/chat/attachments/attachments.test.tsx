import 'expo';
import '../../app/runtime';
import { AppState, Keyboard } from 'react-native';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import * as DocumentPicker from 'expo-document-picker';
import * as ImagePicker from 'expo-image-picker';
import { File } from 'expo-file-system';
import type { HostDataSource, SubscriptionHandlers } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { Attachment, Command, McpServer, SessionSendParams } from '@minicode/protocol';
import { DEFAULT_APPEARANCE, deriveTheme } from '@minicode/theme';
import { GROUP_LABEL_STYLE } from '../../testing/groupLabel';
import { serveDemo } from '../../testing/machines';
import App from '../../../App';
import { disposeMachineData } from '../../data/sourceData';
import { loadPrefsSync, updatePrefs } from '../../data/prefs';
import { closeSheet } from '../../sheets/sheetContext';
import { fakeFileSystem } from '../../testing/fakeFileSystem';
import { composerRows, shownDraft } from '../../testing/chat';
import { counted, presentSheets, settle } from '../../testing/home';
import { MessageAttachments } from './MessageAttachments';

const mockedCurrentState = Object.getOwnPropertyDescriptor(AppState, 'currentState')!;
beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); updatePrefs({ undoSend: false }); Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true, writable: true }); });
afterEach(async () => {
  await act(async () => closeSheet());
  disposeMachineData();
  jest.runOnlyPendingTimers(); jest.useRealTimers();
  Object.defineProperty(AppState, 'currentState', mockedCurrentState);
  jest.mocked(DocumentPicker.getDocumentAsync).mockReset().mockResolvedValue({ canceled: true, assets: null });
  jest.mocked(ImagePicker.requestCameraPermissionsAsync).mockClear();
  jest.mocked(ImagePicker.launchCameraAsync).mockClear();
});

type Call = HostDataSource['call'];
type Source = ReturnType<typeof createMockHost>;
/**
 * The demo daemon on the app with Claude's session 3 open, recording calls; `call` may stand in
 * front of the mock's, and `mcp` serves those servers for every folder's `mcp` topic.
 */
async function launch(call?: (source: Source) => Call, mcp?: McpServer[]) {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  const mcpFolders: string[] = [];
  const served: Source = mcp ? Object.assign(Object.create(source) as Source, { subscribe: ((topic, params, handlers, options) => {
    if (topic !== 'mcp') return source.subscribe(topic, params, handlers, options);
    mcpFolders.push((params as { cwd: string }).cwd);
    (handlers as unknown as SubscriptionHandlers<'mcp'>).snapshot({ servers: mcp }, '1');
    return { close() {}, restart() {}, input() {} };
  }) as HostDataSource['subscribe'] }) : source;
  const recorded = counted(served, call?.(source));
  serveDemo(recorded.host);
  await render(<App />);
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: /^Review minicode · 3, / }));
  await settle(scheduler);
  return { scheduler, source, mcpFolders, ...recorded };
}
type World = Awaited<ReturnType<typeof launch>>;

/** One file of every kind the desktop sends, as Files picks it: the tile it shows, its label and the wire kind. */
const KINDS = [
  { name: 'shot.png', mimeType: 'image/png', tile: 'image', label: undefined, wire: 'image' },
  { name: 'clip.mov', mimeType: 'video/quicktime', tile: 'video', label: 'MOV', wire: 'file' },
  { name: 'memo.m4a', mimeType: 'audio/mp4', tile: 'audio', label: 'M4A', wire: 'audio' },
  { name: 'report.pdf', mimeType: 'application/pdf', tile: 'file', label: 'PDF', wire: 'file' },
  { name: 'logs.zip', mimeType: 'application/zip', tile: 'archive', label: 'ZIP', wire: 'file' },
  { name: 'Composer.tsx', mimeType: 'text/plain', tile: 'file', label: 'TSX', wire: 'file' },
  { name: 'notes.txt', mimeType: 'text/plain', tile: 'file', label: 'TXT', wire: 'file' },
  { name: 'README', mimeType: undefined, tile: 'file', label: 'FILE', wire: 'file' },
] as const;

function seed(name: string, text = `bytes of ${name}`) {
  const uri = `file:///fake/picked/${name}`;
  fakeFileSystem.writeText(uri, text);
  return { uri, name, size: text.length };
}
function pickDocuments(assets: { uri: string; name: string; size: number; mimeType?: string }[]) {
  jest.mocked(DocumentPicker.getDocumentAsync).mockResolvedValueOnce({ canceled: false, assets: assets.map(asset => ({ lastModified: 0, ...asset })) });
}
/** Taps + and a row of the Attach sheet, then lets the sheet it opens present. */
async function attach(world: World, row: string) {
  await fireEvent.press(screen.getByRole('button', { name: 'Attach' }));
  await presentSheets();
  await fireEvent.press(screen.getByRole('button', { name: row }));
  await settle(world.scheduler);
  await presentSheets();
  await settle(world.scheduler);
}
/** Every tile's kind and visible label, so a dropped kind or a blank tile shows as a difference. */
function expectTiles() {
  for (const kind of KINDS) {
    const tile = screen.getByLabelText(kind.name);
    if (kind.tile === 'image') { expect(tile.props.source.uri).toMatch(/^file:\/\//); continue; }
    expect(tile.props.testID).toBe(`attachment-${kind.tile}`);
    expect(within(tile).getByText(kind.label)).toBeOnTheScreen();
  }
  expect(screen.getByLabelText('Desktop architecture').props.testID).toBe('attachment-note');
  expect(within(screen.getByLabelText('Desktop architecture')).getByText('NOTE')).toBeOnTheScreen();
}

// D85, R7. Defects: a kind dropped or drawn blank in the composer or in the sent message, the
// files or the note card missing from `sessions.send`, or a wire kind other than the desktop's.
test('every attachment kind shows as its tile in the composer and in the sent message, and the send carries them and the note card', async () => {
  const world = await launch();
  pickDocuments(KINDS.map(kind => ({ ...seed(kind.name), ...(kind.mimeType ? { mimeType: kind.mimeType } : {}) })));
  await attach(world, 'Files');
  await attach(world, 'Notes');
  await fireEvent.press(screen.getByRole('button', { name: 'Desktop architecture' }));
  await settle(world.scheduler);
  expectTiles();
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(world.scheduler);
  const [sent] = world.called('sessions.send').map(call => call.params as SessionSendParams);
  expect(sent?.attachments?.map(item => [item.name, item.kind])).toEqual(KINDS.map(kind => [kind.name, kind.wire]));
  expect(sent?.attachments?.every(item => !!item.blobId)).toBe(true);
  expect(sent?.presentation?.noteCard).toMatchObject({ id: 'note-architecture', title: 'Desktop architecture' });
  expect(screen.queryByRole('button', { name: 'Remove shot.png' })).not.toBeOnTheScreen();
  await settle(world.scheduler);
  expectTiles();
  const image = screen.getByLabelText('shot.png');
  expect(image.props.source.uri).toContain(sent!.attachments![0]!.blobId!);
});

test('desktop path-only images load from their paired daemon and reuse the read on rerender', async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  const world = counted(source);
  serveDemo(world.host);
  const file: Attachment = { path: '/Users/demo/code/minicode/assets/logo.png', name: 'logo.png', kind: 'image', mimeType: 'image/png', size: 68 };
  const view = await render(<MessageAttachments machineKey="mock-local" attachments={[file]} />);
  await settle(scheduler);
  const uri = screen.getByLabelText('logo.png').props.source?.uri;
  expect(uri).toMatch(/^file:\/\//);
  expect(new File(uri).bytesSync()).toHaveLength(68);
  expect(world.called('files.readBytes').map(call => call.params)).toEqual([{ path: file.path, purpose: 'attach', offset: 0 }]);
  await view.rerender(<MessageAttachments machineKey="mock-local" attachments={[{ ...file }]} />);
  await settle(scheduler);
  expect(world.called('files.readBytes')).toHaveLength(1);
});

// D85: a sent file whose blob is gone (expired, deleted, another machine). Defect: a blank tile or
// a spinner forever instead of the gone state.
test('a sent image whose blob is gone shows as unavailable', async () => {
  jest.useFakeTimers();
  const scheduler = createManualScheduler();
  serveDemo(createMockHost({ scenario: 'demo', scheduler }));
  const files: Attachment[] = [
    { blobId: '00000000-0000-4000-8000-0000000000ff', kind: 'image', mimeType: 'image/png', name: 'gone.png', size: 10 },
    { path: '/Users/demo/code/minicode/src/main.ts', kind: 'file', mimeType: 'text/plain', name: 'main.ts', size: 10 },
  ];
  await render(<MessageAttachments machineKey="mock-local" attachments={files} />);
  await settle(scheduler);
  expect(screen.getByLabelText('gone.png, unavailable')).toBeOnTheScreen();
  expect(within(screen.getByLabelText('main.ts')).getByText('TS')).toBeOnTheScreen();
});

// D23 limits, copied from the desktop. Defects: a silent cap, a partial batch with no message,
// or a file over the upload size that is added and fails later.
test('a 21st file and a file over 20 MiB show the named limit and are not added', async () => {
  const world = await launch();
  const big = seed('film.mov');
  pickDocuments([{ ...big, size: 20 * 1024 * 1024 + 1 }]);
  await attach(world, 'Files');
  expect(screen.getByText('Attached 0 of 1 files; blob_upload_bytes=20971520, asked for 20971521 (film.mov).')).toBeOnTheScreen();
  expect(screen.queryByLabelText(/^film\.mov/)).not.toBeOnTheScreen();
  pickDocuments(Array.from({ length: 21 }, (_, index) => seed(`f${index}.txt`)));
  await attach(world, 'Files');
  expect(screen.getByText('Attached 20 of 21 new files (20 total); attachments=20, asked for 21.')).toBeOnTheScreen();
  expect(screen.getByLabelText('f19.txt')).toBeOnTheScreen();
  expect(screen.queryByLabelText('f20.txt')).not.toBeOnTheScreen();
});

// Owner, 2026-10-13: the pill over the composer clears it instead of closing the keyboard. Defects:
// the pill hiding the keyboard, a draft left in place, its attachments dropped with the text, or the
// pill shown over an empty composer.
test("the composer's Clear pill empties the draft, keeps its attachments and the keyboard", async () => {
  const dismiss = jest.spyOn(Keyboard, 'dismiss');
  try {
    const world = await launch();
    pickDocuments([seed('report.pdf')]);
    await attach(world, 'Files');
    const input = screen.getByLabelText('Message');
    await fireEvent(input, 'focus', { nativeEvent: {} });
    expect(screen.queryByRole('button', { name: 'Clear' })).not.toBeOnTheScreen();
    await fireEvent.changeText(input, 'Look at this');
    // Opening the attach sheet put the keyboard away before the field took focus again.
    dismiss.mockClear();
    await fireEvent.press(screen.getByRole('button', { name: 'Clear' }));
    await settle(world.scheduler);
    expect(screen.getByLabelText('Message')).toHaveDisplayValue('');
    expect(screen.getByLabelText('report.pdf')).toBeOnTheScreen();
    expect(dismiss).not.toHaveBeenCalled();
    expect(screen.queryByRole('button', { name: 'Clear' })).not.toBeOnTheScreen();
  } finally { dismiss.mockRestore(); }
});

// D23, D65. Defects: Send enabled while a file still uploads (the message would go without it),
// a failed upload with no way back, or Retry that starts a second tile.
test('Send waits for uploads; a failed upload shows Retry, which uploads it again', async () => {
  let failNext = true;
  let release: (() => void) | undefined;
  const world = await launch(source => async (method, params, options) => {
    if (method === 'blobs.upload' && failNext) { failNext = false; throw new Error('Disk full'); }
    if (method === 'blobs.upload') await new Promise<void>(resolve => { release = resolve; });
    return source.call(method, params, options);
  });
  pickDocuments([seed('report.pdf')]);
  await attach(world, 'Files');
  expect(screen.getByLabelText('report.pdf, upload failed')).toBeOnTheScreen();
  expect(screen.getByText('Disk full')).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Send' })).toBeDisabled();
  await fireEvent.press(screen.getByRole('button', { name: 'Retry report.pdf' }));
  await settle(world.scheduler);
  expect(screen.getByLabelText('report.pdf, uploading')).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Send' })).toBeDisabled();
  await act(async () => release?.());
  await settle(world.scheduler);
  expect(screen.getByLabelText('report.pdf')).toBeOnTheScreen();
  expect(screen.getAllByLabelText(/^report\.pdf/)).toHaveLength(1);
  expect(screen.getByRole('button', { name: 'Send' })).toBeEnabled();
});

// D23. Defects: the command appended at the end instead of at the cursor, or glued to the word before it.
// Owner, 2026-10-13: the row reads the skill's name as Settings shows it (the mock names it "Review");
// a pick still inserts its invocation with the slash.
test('a picked command is inserted as /{invocation} at the cursor', async () => {
  const world = await launch();
  const input = screen.getByLabelText('Message');
  await fireEvent.changeText(input, 'Please now');
  await fireEvent(input, 'selectionChange', { nativeEvent: { selection: { start: 7, end: 7 } } });
  await attach(world, 'Skills');
  expect(world.called('commands.list').map(call => call.params)).toEqual([{ sessionId: 'session-3' }]);
  await fireEvent.press(screen.getByRole('button', { name: 'Review' }));
  await settle(world.scheduler);
  expect(shownDraft(screen.getByLabelText('Message'))).toBe('Please /review now');
});

// D23. Defect: a sent draft that ends in the space after an inserted command stays in the composer,
// because the message carries the trimmed text.
test('a draft ending in a picked command clears once it is sent', async () => {
  const world = await launch();
  await attach(world, 'Skills');
  await fireEvent.press(screen.getByRole('button', { name: 'Review' }));
  await settle(world.scheduler);
  expect(shownDraft(screen.getByLabelText('Message'))).toBe('/review ');
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(world.scheduler);
  expect(world.called('sessions.send').map(call => (call.params as SessionSendParams).text)).toEqual(['/review']);
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('');
});

// Owner, 2026-11-03: commands and skills highlighted in two colors, in the field and the sent
// message. Defects: both kinds drawn in one color, an unlisted /word marked, or the sent bubble plain.
test('the field and the sent message color /compact as a command and a listed skill as a skill', async () => {
  const world = await launch();
  const theme = deriveTheme(DEFAULT_APPEARANCE);
  const input = screen.getByLabelText('Message');
  await fireEvent.changeText(input, '/compact then /review and /nope');
  await settle(world.scheduler);
  expect(within(input).getByText('/compact')).toHaveStyle({ color: theme.command });
  expect(within(input).getByText('/review')).toHaveStyle({ color: theme.skill });
  expect(within(input).queryByText('/nope')).not.toBeOnTheScreen();
  expect(shownDraft(input)).toBe('/compact then /review and /nope');
  await fireEvent.changeText(input, '/review now');
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(world.scheduler);
  expect(world.called('sessions.send').map(call => (call.params as SessionSendParams).text)).toEqual(['/review now']);
  expect(screen.getByText('/review')).toHaveStyle({ color: theme.skill });
});

const skillPath = (folder: string, name: string) =>`${folder}/.agents/skills/${name}/SKILL.md`;
const CATALOG: Command[] = [
  { kind: 'native', source: 'claude', name: 'compact', invocation: 'compact', description: 'Compact the conversation context.' },
  { kind: 'file', source: 'claude', name: 'review', invocation: 'review', description: 'Review the current change.', path: skillPath('/Users/demo/code/minicode', 'review'), scope: 'project' },
  { kind: 'file', source: 'claude', name: 'test', invocation: 'test', description: 'Run focused tests.', path: skillPath('/Users/demo', 'test'), scope: 'user' },
  { kind: 'file', source: 'claude', name: 'blueprint', invocation: 'blueprint', description: 'Plan builds.', path: skillPath('/Users/demo', 'blueprint'), scope: 'user' },
];
/** The commands sheet's section headings and rows, in order. */
function commandsShown() {
  return screen.getAllByText(/^(blueprint|test|review|compact|Review|Compact|Global skills|Project skills|Commands)$/).map(node => node.props.children as string);
}

// Owner ruling (2026-10-13) and the coordinator's follow-up: built-in commands first, then the
// skills, which are many. Defects: the sections out of order, a heading over an empty section, a
// skill filed under the other scope, the per-row "skill"/"command" label back, or a heading in a
// style other than the shared group label.
test.each([
  ["the session's own list", undefined, ['Commands', 'Compact', 'Project skills', 'Review']],
  ['global and project skills and a command', CATALOG, ['Commands', 'compact', 'Global skills', 'blueprint', 'test', 'Project skills', 'review']],
] as const)('Skills groups %s under Commands, Global skills and Project skills, each only with rows', async (_name, catalog, shown) => {
  const world = await launch(catalog && (source => async (method, params, options) => method === 'commands.list' ? structuredClone(catalog) as never : source.call(method, params, options)));
  await attach(world, 'Skills');
  expect(commandsShown()).toEqual(shown);
  for (const heading of shown.filter(text => /^(Global skills|Project skills|Commands)$/.test(text))) expect(screen.getByRole('header', { name: heading })).toHaveStyle(GROUP_LABEL_STYLE);
  // Names read as Settings lists them, plain: the slash is only what a pick inserts.
  expect(screen.queryByText(/^\//)).not.toBeOnTheScreen();
  expect(screen.queryByText(/^(skill|command)$/)).not.toBeOnTheScreen();
});

// Review C1 (2026-11-03). Defects: Pi's native skills filed under Commands while the field colors
// them as skills, or /compact, which the field colors as a command, filed under the skills.
test("Skills files Pi's native skills under Skills, as the field colors them, and /compact under Commands", async () => {
  const PI: Command[] = [
    { kind: 'native', source: 'pi', name: 'skill:architect', invocation: 'skill:architect', description: 'Design first.' },
    { kind: 'native', source: 'claude', name: 'compact', invocation: 'compact', description: 'Compact the conversation context.' },
  ];
  const world = await launch(source => async (method, params, options) => method === 'commands.list' ? structuredClone(PI) as never : source.call(method, params, options));
  await attach(world, 'Skills');
  expect(screen.getAllByText(/^(Commands|Skills|skill:architect|compact)$/).map(node => node.props.children as string)).toEqual(['Skills', 'Commands', 'compact', 'Skills', 'skill:architect']);
  expect(screen.getAllByRole('header', { name: 'Skills' }).at(-1)).toHaveStyle(GROUP_LABEL_STYLE);
});

const claudeServer = (name: string, scope: string, health?: McpServer['health']): McpServer =>
  ({ provider: 'claude', name, scope, configPath: scope === 'user' ? '/Users/demo/.claude.json' : '/Users/demo/code/minicode/.mcp.json', transport: 'http', enabled: true, ...(health ? { health } : {}) });
const SERVERS: McpServer[] = [
  claudeServer('linear', 'user', { state: 'needsAuth', status: 'Needs authentication' }),
  claudeServer('sentry', 'user', { state: 'connected', status: 'Connected' }),
  { provider: 'codex', name: 'reference', scope: 'user', configPath: '/Users/demo/.codex/config.toml', transport: 'http', enabled: true },
  { provider: 'opencode', name: 'issues', scope: 'user', configPath: '/Users/demo/.config/opencode/opencode.json', transport: 'http', enabled: false },
  claudeServer('docs', 'project', { state: 'connected', status: 'Connected' }),
  claudeServer('notes', 'local'),
];
/** The open MCP tools sheet's headings and rows in order, each row with its provider, status and whether it can be picked. */
function mcpShown() {
  return screen.getAllByText(/^(Global|Project|sentry|linear|issues|reference|docs|notes)$/).flatMap(node => {
    const text = node.props.children as string;
    if (text === 'Global' || text === 'Project') return [text];
    const row = screen.getByRole('button', { name: text });
    const status = within(row).queryByText(/^(Connected|Needs sign-in|Failed|Disabled)$/)?.props.children;
    return [[text, within(row).getByText(/^(Claude Code|Codex|OpenCode)$/).props.children, status ?? '', row.props.accessibilityState.disabled ? 'off' : 'on'].join(' · ')];
  });
}

// Owner ruling (2026-10-13), desktop McpServerPicker. Defects: another harness's server, a disabled
// one or one that needs signing in can be picked (the phone can't sign in); a project's server
// under Global; a row without its provider or health; the servers of a folder other than the
// session's.
test("MCP tools lists the session folder's servers under Global and Project, and only the session harness's usable ones can be picked", async () => {
  const world = await launch(undefined, SERVERS);
  await fireEvent.press(screen.getByRole('button', { name: 'Attach' }));
  await presentSheets();
  expect(screen.getAllByRole('button').map(node => node.props.accessibilityLabel).filter(label => ['Camera', 'Photos', 'Files', 'MCP tools', 'Notes', 'Skills'].includes(label)))
    .toEqual(['Camera', 'Photos', 'Files', 'MCP tools', 'Notes', 'Skills']);
  await fireEvent.press(screen.getByRole('button', { name: 'MCP tools' }));
  await settle(world.scheduler);
  await presentSheets();
  expect(world.mcpFolders).toEqual(['/Users/demo/code/minicode-worktrees/sidebar-polish']);
  expect(mcpShown()).toEqual([
    'Global',
    'sentry · Claude Code · Connected · on',
    'linear · Claude Code · Needs sign-in · off',
    'issues · OpenCode · Disabled · off',
    'reference · Codex ·  · off',
    'Project',
    'docs · Claude Code · Connected · on',
    'notes · Claude Code ·  · on',
  ]);
  expect(screen.queryByRole('button', { name: /Sign in/ })).not.toBeOnTheScreen();
});

// Owner ruling (2026-10-13): both apps send the same message for the same pick. Defects: a tag
// other than core `newMcpTag`'s, a second tag for a server already tagged, the message without
// the MCP context line, or the draft left in the composer after the send.
test("a picked MCP server is tagged as the desktop tags it, and the send names it as the desktop's does", async () => {
  const world = await launch(undefined, SERVERS);
  const input = screen.getByLabelText('Message');
  await fireEvent.changeText(input, 'Ask about errors');
  await fireEvent(input, 'selectionChange', { nativeEvent: { selection: { start: 3, end: 3 } } });
  await attach(world, 'MCP tools');
  await fireEvent.press(screen.getByRole('button', { name: 'sentry' }));
  await settle(world.scheduler);
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('Ask @mcp/sentry about errors');
  await attach(world, 'MCP tools');
  await fireEvent.press(screen.getByRole('button', { name: 'sentry' }));
  await settle(world.scheduler);
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('Ask @mcp/sentry about errors');
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(world.scheduler);
  expect(world.called('sessions.send').map(call => (call.params as SessionSendParams).text)).toEqual([
    'MCP context: Use the configured server "sentry" (claude) when relevant to this request.\n\nAsk @mcp/sentry about errors',
  ]);
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('');
});

// D23. Defects: a crash or a silent nothing when the camera is refused; a photo-library permission
// request, which kills the app when the build lacks its usage description.
test('a refused camera permission says where to allow it, and Photos asks for no permission', async () => {
  const world = await launch();
  const denied = { status: 'denied', granted: false, canAskAgain: false, expires: 'never' } as const;
  jest.mocked(ImagePicker.requestCameraPermissionsAsync).mockResolvedValueOnce(denied as never);
  await attach(world, 'Camera');
  expect(screen.getByText('Allow camera access in Settings')).toBeOnTheScreen();
  expect(ImagePicker.launchCameraAsync).not.toHaveBeenCalled();
  await attach(world, 'Photos');
  expect(ImagePicker.launchImageLibraryAsync).toHaveBeenCalled();
  expect(ImagePicker.requestMediaLibraryPermissionsAsync).not.toHaveBeenCalled();
});

// D65. Defects: a removed tile keeps uploading, or its late completion brings it back.
test('removing a tile stops its upload, and its late completion adds nothing', async () => {
  let release: (() => void) | undefined;
  let signal: AbortSignal | undefined;
  const world = await launch(source => async (method, params, options) => {
    if (method === 'blobs.upload') { signal = options?.signal; await new Promise<void>(resolve => { release = resolve; }); }
    return source.call(method, params, options);
  });
  pickDocuments([seed('report.pdf')]);
  await attach(world, 'Files');
  await fireEvent.press(screen.getByRole('button', { name: 'Remove report.pdf' }));
  expect(signal?.aborted).toBe(true);
  await act(async () => release?.());
  await settle(world.scheduler);
  expect(screen.queryByLabelText(/^report\.pdf/)).not.toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Send' })).toBeDisabled();
});

// Owner, 2026-10-13. Defects: a file attached with no text leaves the composer calm, its input
// squeezed between + and Send under the tile; or removing the last tile keeps the two rows.
test('an attachment with no text opens the typing rows, and removing it returns the calm row', async () => {
  const world = await launch();
  expect(composerRows()).toBe('one row');
  pickDocuments([seed('report.pdf')]);
  await attach(world, 'Files');
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('');
  expect(composerRows()).toBe('two rows');
  await fireEvent.press(screen.getByRole('button', { name: 'Remove report.pdf' }));
  await settle(world.scheduler);
  expect(composerRows()).toBe('one row');
});

test('a batch uploads one file at a time and skips a queued file removed before it starts', async () => {
  let release!: () => void;
  const held = new Promise<void>(resolve => { release = resolve; });
  const world = await launch(source => async (method, params, options) => {
    if (method === 'blobs.upload' && 'name' in params && params.name === 'first.txt') await held;
    return source.call(method, params, options);
  });
  pickDocuments([seed('first.txt'), seed('removed.txt'), seed('last.txt')]);
  await attach(world, 'Files');
  await fireEvent.press(screen.getByRole('button', { name: 'Remove removed.txt' }));
  expect(world.called('blobs.upload').map(call => (call.params as { name: string }).name)).toEqual(['first.txt']);
  await act(async () => release());
  await settle(world.scheduler);
  expect(world.called('blobs.upload').map(call => (call.params as { name: string }).name)).toEqual(['first.txt', 'last.txt']);
  expect(screen.getByLabelText('last.txt')).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Send' })).toBeEnabled();
});

// D65: a receipt clears only the revision that was submitted. Defect: a note attached while
// `sessions.configure` is in flight is cleared by the earlier send that never carried it.
test('a note attached while the configure before Send is in flight stays in the draft', async () => {
  let release!: () => void;
  const held = new Promise<void>(resolve => { release = resolve; });
  const world = await launch(source => async (method, params, options) => {
    if (method === 'sessions.configure') await held;
    return source.call(method, params, options);
  });
  await fireEvent.press(screen.getByRole('button', { name: 'Model: Claude Opus 5.5' }));
  await presentSheets(); await settle(world.scheduler);
  await fireEvent.press(screen.getByRole('radio', { name: 'Codex' }));
  await fireEvent.press(screen.getByRole('radio', { name: 'GPT-5.4, codex' }));
  await settle(world.scheduler);
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Explain this');
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(world.scheduler);
  expect(world.called('sessions.configure')).toHaveLength(1);
  await attach(world, 'Notes');
  await fireEvent.press(screen.getByRole('button', { name: 'Desktop architecture' }));
  await settle(world.scheduler);
  expect(screen.getByLabelText('Desktop architecture')).toBeOnTheScreen();
  await act(async () => release());
  await settle(world.scheduler);
  expect(world.called('sessions.send').map(call => call.params)).toEqual([{ sessionId: 'session-3', text: 'Explain this', followUp: 'steer' }]);
  expect(screen.getByLabelText('Desktop architecture').props.testID).toBe('attachment-note');
});
