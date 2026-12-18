import 'expo';
import '../../app/runtime';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import { HostError, type HostDataSource } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { Note, NoteUpsert } from '@minicode/protocol';
import { MOCK_MACHINE, serveDemo, serveMachines } from '../../testing/machines';
import { noteRecentMachine } from '../../data/machines';
import App from '../../../App';
import { StackActions } from '@react-navigation/native';
import { navigationRef } from '../../app/AppNavigator';
import { loadPrefsSync } from '../../data/prefs';
import { disposeMachineData } from '../../data/sourceData';
import { presentSheets, settle } from '../../testing/home';
import { swipeBack } from '../../testing/navigation';
import { expectInlineCodePill } from '../../testing/markdown';


const MINICODE = '/Users/demo/code/minicode';
type Source = ReturnType<typeof createMockHost>;
type Call = { method: string; params: unknown; env: string | undefined };

function note(patch: Partial<NoteUpsert> & Pick<NoteUpsert, 'id' | 'title'>): { note: NoteUpsert } {
  return { note: { body: '', ...patch } };
}
const scoped = (projectId: string) => ({ kind: 'project' as const, projectId });

/**
 * The demo daemon as the paired machine "Demo", every call recorded with its machine. `gateway`
 * pairs a second machine, "Gateway server", seeded the same way; its calls land in `calls` too.
 */
async function launch(seed?: (source: Source) => Promise<unknown>, gateway?: (source: Source) => Promise<unknown>) {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  await seed?.(source);
  const calls: Call[] = [];
  const recording = (mock: Source, env: string): HostDataSource => Object.assign(Object.create(mock) as HostDataSource, {
    call: ((method, params, options) => { calls.push({ method, params, env: options?.env ?? env }); return mock.call(method, params, options); }) as HostDataSource['call'],
  });
  const machines: Record<string, HostDataSource> = { [MOCK_MACHINE]: recording(source, MOCK_MACHINE) };
  let remote: Source | undefined;
  if (gateway) {
    remote = createMockHost({ scenario: 'empty', scheduler, environmentId: 'gateway' });
    await gateway(remote);
    machines.gateway = recording(remote, 'gateway');
  }
  serveMachines(machines, { [MOCK_MACHINE]: 'Demo', gateway: 'Gateway server' });
  await render(<App />);
  await settle(scheduler);
  return { scheduler, source, remote, calls, called: (method: string) => calls.filter(call => call.method === method) };
}
async function openNotes(scheduler: ReturnType<typeof createManualScheduler>) {
  await fireEvent.press(screen.getByRole('button', { name: 'Notes' }));
  await settle(scheduler);
}
async function tap(name: string | RegExp, role: 'button' | 'radio' = 'button') {
  await fireEvent.press(screen.getByRole(role, { name }));
  await presentSheets();
}
const route = () => navigationRef.getCurrentRoute();
const upserts = (calls: Call[]) => calls.filter(call => call.method === 'notes.upsert').map(call => (call.params as { note: NoteUpsert }).note);

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

test.each(['view', 'editor'])('the note %s keeps its data and offers Retry after a refresh fails', async place => {
  const { scheduler, source } = await launch();
  await openNotes(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Review checklist' }));
  await settle(scheduler);
  if (place === 'editor') {
    await fireEvent.press(screen.getByRole('button', { name: 'Edit' }));
    await fireEvent.changeText(screen.getByLabelText('Title'), 'Unsaved title');
  }
  const original = source.call.bind(source);
  const spy = jest.spyOn(source, 'call').mockImplementation(((method, params, options) => method === 'notes.list'
    ? Promise.reject(new HostError('Notes load failed', { kind: 'disconnected' }))
    : original(method, params, options)) as HostDataSource['call']);
  await act(async () => { source.simulateReconnect(); });
  await settle(scheduler);
  expect(screen.getByText('the connection to the machine dropped (Notes load failed)')).toBeOnTheScreen();
  expect(screen.queryByTestId('error-notes')).not.toBeOnTheScreen();
  spy.mockRestore();
  await fireEvent.press(screen.getByRole('button', { name: 'Retry' }));
  await settle(scheduler);
  expect(screen.queryByText('the connection to the machine dropped (Notes load failed)')).not.toBeOnTheScreen();
  if (place === 'editor') expect(screen.getByLabelText('Title').props.value).toBe('Unsaved title');
  else expect(screen.getAllByRole('header', { name: 'Review checklist' })[0]).toBeOnTheScreen();
});

// D10, task 5.1 list. Defects: the project filter drops the machine's own notes or keeps another project's, a row without its scope, or an unreadable preview.
test('the list shows every note on the machine and a project filter keeps its notes plus the machine\'s', async () => {
  const { scheduler } = await launch(async source => {
    await source.call('notes.upsert', note({ id: 'plan', title: 'Minicode plan', body: '# Minicode plan\n\nShip the notes page.', scope: scoped('project-minicode') }));
    await source.call('notes.upsert', note({ id: 'atlas', title: 'Atlas plan', body: 'Index the orders.', scope: scoped('project-atlas') }));
  });
  await openNotes(scheduler);
  for (const title of ['Desktop architecture', 'Review checklist', 'Minicode plan', 'Atlas plan']) expect(screen.getByRole('button', { name: title })).toBeOnTheScreen();
  const architecture = screen.getByRole('button', { name: 'Desktop architecture' });
  expect(within(architecture).getByText(/^The daemon does the work\./)).toBeOnTheScreen();
  expect(within(architecture).getByText('All projects')).toBeOnTheScreen();
  expect(within(screen.getByRole('button', { name: 'Minicode plan' })).getByText('minicode')).toBeOnTheScreen();
  expect(within(screen.getByRole('button', { name: 'Minicode plan' })).getByText('Ship the notes page.')).toBeOnTheScreen();

  await tap('All projects, Demo');
  expect(within(screen.getByRole('radio', { name: 'All projects' })).getByText('4')).toBeOnTheScreen();
  expect(within(screen.getByRole('radio', { name: 'minicode' })).getByText('3')).toBeOnTheScreen();
  expect(within(screen.getByRole('radio', { name: 'atlas-api' })).getByText('3')).toBeOnTheScreen();
  await tap('minicode', 'radio');
  await settle(scheduler);
  expect(screen.getByRole('button', { name: 'minicode, Demo' })).toBeOnTheScreen();
  for (const title of ['Desktop architecture', 'Review checklist', 'Minicode plan']) expect(screen.getByRole('button', { name: title })).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Atlas plan' })).not.toBeOnTheScreen();
  expect(within(screen.getByRole('button', { name: 'Minicode plan' })).queryByText('minicode')).not.toBeOnTheScreen();
});

// Task 5.1 empty state. Defect: a blank page on a machine without notes.
test('a machine without notes shows the empty state', async () => {
  const scheduler = createManualScheduler();
  serveDemo(createMockHost({ scenario: 'empty', scheduler }));
  await render(<App />);
  await settle(scheduler);
  await openNotes(scheduler);
  expect(screen.getByTestId('empty-notes')).toBeOnTheScreen();
});

// Task 5.1 source row. Defects: no From row, a chat opened in the wrong project, the message to scroll to dropped, or a note without a source showing one.
test('a note saved from a message links to its session and message, and one without a source shows no From row', async () => {
  let title = '';
  const { scheduler } = await launch(async source => {
    const sessions = await source.call('sessions.list', { projectId: 'project-minicode' });
    const session = sessions[0]!;
    title = session.title.replace(/^[^·]*· /, '');
    await source.call('notes.upsert', note({ id: 'from-chat', title: 'From a chat', body: 'The **answer**.', sourceSessionId: session.id, sourceBlockId: 'block-7', sourceCwd: MINICODE, scope: scoped('project-minicode') }));
  });
  await openNotes(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Desktop architecture' }));
  await settle(scheduler);
  expect(route()).toMatchObject({ name: 'Note', params: { noteId: 'note-architecture' } });
  // The page title, and the body's own "# Desktop architecture" heading.
  expect(screen.getAllByRole('header', { name: 'Desktop architecture' })).toHaveLength(2);
  expect(screen.queryByRole('button', { name: /^From / })).not.toBeOnTheScreen();
  await swipeBack();
  await settle(scheduler);

  await fireEvent.press(screen.getByRole('button', { name: 'From a chat' }));
  await settle(scheduler);
  expect(screen.getByText('answer')).toBeOnTheScreen();
  expect(screen.getByText('minicode')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: `From ${title}` }));
  await settle(scheduler);
  expect(route()).toMatchObject({ name: 'Chat', params: { projectId: 'project-minicode', blockId: 'block-7', sessionId: expect.any(String) } });
});

// Owner (2026-10-13): a note shows markdown as the chat does. Defect: a note's inline code drawn as
// a flat run instead of the chat's pill.
test("a note's inline code is the chat's pill", async () => {
  const { scheduler } = await launch(source => source.call('notes.upsert', note({ id: 'commands', title: 'Commands', body: 'Run `git status` first.' })));
  await openNotes(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Commands' }));
  await settle(scheduler);
  expectInlineCodePill('git status');
});

// L1, desktop note images. Defects: a note's own image left as "[Image: alt]", read from the wrong
// machine, or a workspace path (no file view on the phone) read as a note image.
test("a note's blob image shows from the cache; a file path stays a placeholder", async () => {
  const blobId = '00000000-0000-4000-8000-00000000a11b';
  const { scheduler, called } = await launch(async source => {
    await source.call('blobs.upload', { id: blobId, name: 'shot.png', mimeType: 'image/png', size: 4, offset: 0, data: 'AQIDBA==' });
    const saved = await source.call('notes.saveImage', { noteId: 'pictured', blobId });
    await source.call('notes.upsert', note({ id: 'pictured', title: 'Pictured', body: `Before\n\n![Sidebar shot](${saved.ref})\n\n![diagram](docs/diagram.png)` }));
  });
  await openNotes(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Pictured' }));
  await settle(scheduler);
  await settle(scheduler);
  expect(screen.getByLabelText('Sidebar shot').props.source).toEqual({ uri: expect.stringMatching(/^file:\/\//) });
  expect(called('blobs.read').map(call => call.env)).toEqual([MOCK_MACHINE]);
  expect(screen.getByText('[Image: diagram]')).toBeOnTheScreen();
});

// D63. Defects: a source whose session is not in the index never opening (its project is found by
// folder), opening in a project that does not hold the folder, or a source with no such project
// not being a link (the chat takes the project from the session; chat.test covers that).
test('a source without a session row opens in the project that holds its folder, else without a project', async () => {
  const { scheduler } = await launch(async source => {
    await source.call('notes.upsert', note({ id: 'by-folder', title: 'By folder', sourceSessionId: 'gone-a', sourceBlockId: 'b1', sourceCwd: '/Users/demo/code/atlas-api/' }));
    await source.call('notes.upsert', note({ id: 'orphan', title: 'Orphan', sourceSessionId: 'gone-b', sourceBlockId: 'b2', sourceCwd: '/somewhere/else' }));
  });
  await openNotes(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Orphan' }));
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'From a session' }));
  await settle(scheduler);
  expect(route()).toMatchObject({ name: 'Chat', params: { sessionId: 'gone-b', blockId: 'b2' } });
  expect(route()?.params).not.toHaveProperty('projectId');
  expect(within(screen.getByTestId('error-session')).getByText('Conversation unavailable: the machine can’t find it')).toBeOnTheScreen();
  await swipeBack();
  await settle(scheduler);
  await swipeBack();
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'By folder' }));
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'From a session' }));
  await settle(scheduler);
  expect(route()).toMatchObject({ name: 'Chat', params: { sessionId: 'gone-a', projectId: 'project-atlas', blockId: 'b1' } });
});

// Task 5.1 create. Defects: the chosen scope not sent, a second write for one Done, or the page left in edit mode after saving.
test('+ opens a new note in edit mode; Done saves it once with the chosen scope and shows it', async () => {
  const { scheduler, calls } = await launch();
  await openNotes(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'New note' }));
  await settle(scheduler);
  expect(screen.getByRole('header', { name: 'New note' })).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Delete' })).not.toBeOnTheScreen();
  await fireEvent.changeText(screen.getByLabelText('Title'), 'Release plan');
  await fireEvent.changeText(screen.getByLabelText('Note'), 'Tag the **frontend**.');
  await tap(/^Scope, All projects/);
  // A new note can still move to another machine; a saved one cannot (below).
  expect(screen.getByRole('radio', { name: 'Demo' })).toBeOnTheScreen();
  await tap('minicode', 'radio');
  expect(screen.getByRole('button', { name: 'Scope, minicode, Demo' })).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Done' }));
  await settle(scheduler);
  expect(upserts(calls)).toEqual([{ id: expect.stringMatching(/^[0-9a-f-]{36}$/), title: 'Release plan', body: 'Tag the **frontend**.', scope: scoped('project-minicode'), finalizeSlug: true }]);
  expect(screen.getByRole('header', { name: 'Release plan' })).toBeOnTheScreen();
  expect(screen.getByText('frontend')).toBeOnTheScreen();
  expect(route()?.name).toBe('Note');
});

// Leaving (D83). Defects: a swipe back that writes a draft the user abandoned, one that drops typed
// edits without asking, Keep editing that loses them, or a prompt over an untouched editor.
test('leaving the editor with edits asks first; Discard drops a new note and an edit', async () => {
  const { scheduler, source, calls } = await launch();
  await openNotes(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'New note' }));
  await settle(scheduler);
  await fireEvent.changeText(screen.getByLabelText('Title'), 'Typed, never finished');
  await swipeBack();
  await presentSheets();
  expect(screen.getByRole('header', { name: 'Discard changes?' })).toBeOnTheScreen();
  await tap('Keep editing');
  await settle(scheduler);
  expect(route()?.name).toBe('Note');
  expect(screen.getByLabelText('Title').props.value).toBe('Typed, never finished');
  await swipeBack();
  await presentSheets();
  await tap('Discard');
  await settle(scheduler);
  expect(route()?.name).toBe('Notes');
  expect(screen.queryByRole('button', { name: 'Typed, never finished' })).not.toBeOnTheScreen();

  await fireEvent.press(screen.getByRole('button', { name: 'Review checklist' }));
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Edit' }));
  await swipeBack();
  await settle(scheduler);
  expect(route()?.name).toBe('Notes');
  await fireEvent.press(screen.getByRole('button', { name: 'Review checklist' }));
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Edit' }));
  await fireEvent.changeText(screen.getByLabelText('Title'), 'Abandoned title');
  await swipeBack();
  await presentSheets();
  await tap('Discard');
  await settle(scheduler);
  expect(route()?.name).toBe('Notes');
  expect(upserts(calls)).toEqual([]);
  expect((await source.call('notes.list', {})).find(item => item.id === 'note-review')).toMatchObject({ title: 'Review checklist' });
});

test('a failed Done keeps the typed note in the editor for retry', async () => {
  const { scheduler, source } = await launch();
  await openNotes(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'New note' }));
  await settle(scheduler);
  await fireEvent.changeText(screen.getByLabelText('Title'), 'Do not lose this');
  const original = source.call.bind(source);
  const call = jest.spyOn(source, 'call').mockImplementation(((method, params, options) => method === 'notes.upsert'
    ? Promise.reject(new HostError('Connection lost', { kind: 'disconnected' }))
    : original(method, params, options)) as HostDataSource['call']);
  await fireEvent.press(screen.getByRole('button', { name: 'Done' }));
  await settle(scheduler);
  expect(screen.getByRole('alert', { name: 'Connection lost' })).toBeOnTheScreen();
  expect(screen.getByLabelText('Title').props.value).toBe('Do not lose this');
  call.mockRestore();
  await fireEvent.press(screen.getByRole('button', { name: 'Done' }));
  await settle(scheduler);
  expect(screen.getByRole('header', { name: 'Do not lose this' })).toBeOnTheScreen();
});

// Task 5.1 edit. Defects: the scope rewritten by an edit that did not touch it, or the old body left on the page.
test('a phone title edit saves over the latest desktop body and scope without overwriting them', async () => {
  const { scheduler, source, calls } = await launch();
  await openNotes(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Review checklist' }));
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Edit' }));
  await fireEvent.changeText(screen.getByLabelText('Title'), 'My title');
  await act(async () => {
    scheduler.advance(1);
    await source.call('notes.upsert', note({ id: 'note-review', title: 'Desktop title', body: 'Body edited on the desktop', scope: scoped('project-minicode') }));
  });
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Done' }));
  await settle(scheduler);
  expect((await source.call('notes.list', {})).find(item => item.id === 'note-review')).toMatchObject({ title: 'My title', body: 'Body edited on the desktop', scope: scoped('project-minicode') });
  expect(upserts(calls)).toEqual([{ id: 'note-review', title: 'My title', body: 'Body edited on the desktop', finalizeSlug: true }]);
});

test('untouched note fields follow each revision while a same-field phone edit wins on Done', async () => {
  const { scheduler, source } = await launch();
  await openNotes(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Review checklist' }));
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Edit' }));
  await fireEvent.changeText(screen.getByLabelText('Note'), 'Phone body');
  for (const title of ['First desktop title', 'Latest desktop title']) {
    await act(async () => { await source.call('notes.upsert', note({ id: 'note-review', title, body: 'Desktop body', scope: scoped('project-atlas') })); });
    await settle(scheduler);
    expect(screen.getByLabelText('Title').props.value).toBe(title);
    expect(screen.getByLabelText('Note').props.value).toBe('Phone body');
    expect(screen.getByRole('button', { name: 'Scope, atlas-api, Demo' })).toBeOnTheScreen();
  }
  await tap(/^Scope, atlas-api/);
  expect(screen.queryByRole('radio', { name: 'Demo' })).not.toBeOnTheScreen();
  await tap('atlas-api', 'radio');
  await fireEvent.press(screen.getByRole('button', { name: 'Done' }));
  await settle(scheduler);
  expect((await source.call('notes.list', {})).find(item => item.id === 'note-review')).toMatchObject({ title: 'Latest desktop title', body: 'Phone body', scope: scoped('project-atlas') });
});

test('reverting a field lets later remote edits follow it and leaving sends no write', async () => {
  const { scheduler, source, calls } = await launch();
  await openNotes(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Review checklist' }));
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Edit' }));
  await fireEvent.changeText(screen.getByLabelText('Title'), 'Temporary');
  await fireEvent.changeText(screen.getByLabelText('Title'), 'Review checklist');
  await act(async () => { await source.call('notes.upsert', note({ id: 'note-review', title: 'Remote title', body: 'Remote body' })); });
  await settle(scheduler);
  expect(screen.getByLabelText('Title').props.value).toBe('Remote title');
  expect(screen.getByLabelText('Note').props.value).toBe('Remote body');
  await swipeBack();
  await settle(scheduler);
  expect(upserts(calls)).toEqual([]);
});

// The desktop's d8507462. Defect: a note still slugged untitled (saved untitled elsewhere, or on
// the phone with an empty title) keeps that slug after the phone gives it a title.
test('titling an untitled note on the phone gives it a slug from that title', async () => {
  const { scheduler, source } = await launch();
  await act(async () => { await source.call('notes.upsert', note({ id: 'note-blank', title: '', body: 'Started elsewhere' })); });
  expect((await source.call('notes.list', {})).find(item => item.id === 'note-blank')?.slug).toMatch(/^untitled/);
  await openNotes(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: /Started elsewhere|Untitled/ }));
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Edit' }));
  await fireEvent.changeText(screen.getByLabelText('Title'), 'Trip plan');
  await fireEvent.press(screen.getByRole('button', { name: 'Done' }));
  await settle(scheduler);
  expect((await source.call('notes.list', {})).find(item => item.id === 'note-blank')?.slug).toBe('trip-plan');
});

test('editing a note keeps its id, sends no scope it was not given, and shows the new body', async () => {
  const { scheduler, calls } = await launch();
  await openNotes(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Review checklist' }));
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Edit' }));
  expect(screen.getByRole('header', { name: 'Edit note' })).toBeOnTheScreen();
  expect(screen.getByLabelText('Title').props.value).toBe('Review checklist');
  await fireEvent.changeText(screen.getByLabelText('Note'), 'Check the wire only.');
  await fireEvent.press(screen.getByRole('button', { name: 'Done' }));
  await settle(scheduler);
  expect(upserts(calls)).toEqual([{ id: 'note-review', title: 'Review checklist', body: 'Check the wire only.', finalizeSlug: true }]);
  expect(screen.getByText('Check the wire only.')).toBeOnTheScreen();
  expect(screen.queryByLabelText('Note')).not.toBeOnTheScreen();
});

// Task 5.1 delete. Defects: deleting without the confirmation, the wrong note, or staying on the deleted note's page.
test('Delete asks first, then removes the note and returns to the list', async () => {
  const { scheduler, called } = await launch();
  await openNotes(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Review checklist' }));
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Edit' }));
  // A confirmed delete leaves without the discard prompt, even with edits typed.
  await fireEvent.changeText(screen.getByLabelText('Title'), 'Edited, then deleted');
  await tap('Delete');
  expect(screen.getByText('“Review checklist” is removed from your notes.')).toBeOnTheScreen();
  await tap('Cancel');
  expect(called('notes.delete')).toHaveLength(0);
  await tap('Delete');
  await fireEvent.press(screen.getAllByRole('button', { name: 'Delete' }).at(-1)!);
  await settle(scheduler);
  expect(called('notes.delete').map(call => call.params)).toEqual([{ id: 'note-review' }]);
  expect(route()?.name).toBe('Notes');
  expect(screen.queryByRole('button', { name: 'Review checklist' })).not.toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Desktop architecture' })).toBeOnTheScreen();
});

// D53 offline and Lane B's rule (2026-11-02). Defects: writes still offered while the daemon is
// unreachable, a note opening for editing it cannot save, an open draft lost or saved into a drop,
// or writes left off after the daemon returns.
test('offline the list stays readable, New note and Edit wait, an open draft keeps Done off, until the daemon returns', async () => {
  const { scheduler, source } = await launch();
  await openNotes(scheduler);
  await act(async () => { source.simulateReconnect(); });
  expect(screen.getByRole('button', { name: 'New note' })).toBeDisabled();
  await fireEvent.press(screen.getByRole('button', { name: 'Review checklist' }));
  expect(screen.getByRole('button', { name: 'Edit' })).toBeDisabled();
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Edit' }));
  await fireEvent.changeText(screen.getByLabelText('Title'), 'Review checklist, kept');
  await act(async () => { source.simulateReconnect(); });
  expect(screen.getByLabelText('Title')).toHaveDisplayValue('Review checklist, kept');
  expect(screen.getByRole('button', { name: 'Done' })).toBeDisabled();
  expect(screen.getByRole('button', { name: 'Delete' })).toBeDisabled();
  await settle(scheduler);
  expect(screen.getByRole('button', { name: 'Done' })).toBeEnabled();
});

// Root I-D2, D12. Defects: reads and writes sent to the first machine after the header picked
// another, or the first machine's notes shown for it.
test('a machine picked in the Notes header gets the list and a new note, and no other machine does', async () => {
  const { scheduler, source, calls } = await launch(
    source => source.call('notes.upsert', note({ id: 'demo-only', title: 'Demo only' })),
    remote => remote.call('notes.upsert', note({ id: 'gateway-only', title: 'Gateway only' })));
  await openNotes(scheduler);
  expect(screen.getByRole('button', { name: 'Demo only' })).toBeOnTheScreen();
  await tap('All projects, Demo');
  await tap('Gateway server', 'radio');
  await settle(scheduler);
  expect(screen.getByRole('button', { name: 'Gateway only' })).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Demo only' })).not.toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'All projects, Gateway server' })).toBeOnTheScreen();
  expect(calls.filter(call => call.method === 'notes.list').at(-1)?.env).toBe('gateway');

  await fireEvent.press(screen.getByRole('button', { name: 'New note' }));
  await settle(scheduler);
  expect(route()?.params).toMatchObject({ machine: 'gateway' });
  await fireEvent.changeText(screen.getByLabelText('Title'), 'Written remotely');
  await fireEvent.press(screen.getByRole('button', { name: 'Done' }));
  await settle(scheduler);
  expect(calls.filter(call => call.method === 'notes.upsert' && (call.params as { note: Note }).note.title === 'Written remotely').map(call => call.env)).toEqual(['gateway']);
  expect(await source.call('notes.list', {})).not.toContainEqual(expect.objectContaining({ title: 'Written remotely' }));
});

// Root E40, I-D2. Defect: a mounted editor that reads the picked or default machine when it saves,
// so the edit lands on the other machine's note with the same id.
test('an open Note editor for machine A saves to A after another page picks B', async () => {
  const { scheduler, source, remote, calls } = await launch(
    source => source.call('notes.upsert', note({ id: 'shared', title: 'Shared on Demo' })),
    remote => remote.call('notes.upsert', note({ id: 'shared', title: 'Shared on Gateway' })));
  await openNotes(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Shared on Demo' }));
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Edit' }));
  await fireEvent.changeText(screen.getByLabelText('Title'), 'Edited on Demo');

  await act(async () => { navigationRef.dispatch(StackActions.push('Notes')); });
  await settle(scheduler);
  await tap('All projects, Demo');
  await tap('Gateway server', 'radio');
  await settle(scheduler);
  expect(screen.getByRole('button', { name: 'Shared on Gateway' })).toBeOnTheScreen();
  await act(async () => { noteRecentMachine('gateway'); });
  await swipeBack();
  expect(route()).toMatchObject({ name: 'Note', params: { machine: MOCK_MACHINE, noteId: 'shared' } });

  await fireEvent.press(screen.getByRole('button', { name: 'Done' }));
  await settle(scheduler);
  expect(calls.filter(call => call.method === 'notes.upsert' && (call.params as { note: Note }).note.title === 'Edited on Demo').map(call => call.env)).toEqual([MOCK_MACHINE]);
  expect((await source.call('notes.list', {})).find(item => item.id === 'shared')?.title).toBe('Edited on Demo');
  expect((await remote!.call('notes.list', {})).find(item => item.id === 'shared')?.title).toBe('Shared on Gateway');
});
