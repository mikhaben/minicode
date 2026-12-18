import { Profiler } from 'react';
import { AppState } from 'react-native';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import * as DocumentPicker from 'expo-document-picker';
import { HostError, type HostDataSource, type HostStatus, type SubscriptionHandlers, type TopicParams } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { HostSession, PendingQuestion, SessionAnswerParams } from '@minicode/protocol';
import { retained } from '../app/types';
import { disposeMachineData } from '../data/sourceData';
import { useSessionSelector } from '../data/sessionStore';
import { ChatHarness, DEMO, openSession } from '../testing/chat';
import { settle } from '../testing/home';
import { Composer, type ComposerSheets } from './Composer';
import { RequestCard, RequestRecovery } from './RequestCard';
import { approvals } from './requestState';
import { groupTurns } from './turns';
import { serveDemo } from '../testing/machines';
import { fakeFileSystem } from '../testing/fakeFileSystem';
import { renderCounter } from '../testing/renderCount';
import { openSheetUntilClosed } from '../sheets/sheetContext';

// Other's Attach opens the composer's attach sheet through `openSheetUntilClosed` (D04), answered here.
jest.mock('../sheets/sheetContext', () => ({ ...jest.requireActual('../sheets/sheetContext'), openSheetUntilClosed: jest.fn() }));

type Mock = ReturnType<typeof createMockHost>;
/** Every request card the transcript shows, as Chat renders them inside their turns. */
function Cards() {
  const value = retained(useSessionSelector(DEMO, sessionOf.current, state => state));
  const turns = value ? groupTurns(value.session.blocks ?? [], value.session) : [];
  return <>{turns.map(turn => turn.kind === 'agent' && turn.request ? <RequestCard key={turn.id} request={turn.request} /> : null)}<RequestRecovery /></>;
}
const sessionOf = { current: '' };
const sheets: ComposerSheets = { model: () => {}, effort: () => {}, access: async () => undefined, objective: () => {},
  open: ((kind, props) => openSheetUntilClosed(kind, props)) as ComposerSheets['open'] };
async function show(sessionId: string, scheduler: ReturnType<typeof createManualScheduler>) {
  sessionOf.current = sessionId;
  await render(<ChatHarness sessionId={sessionId}><Cards /><Composer editing={false} onEditDone={() => {}} onAccepted={() => {}} sheets={sheets} /></ChatHarness>);
  await settle(scheduler);
}
const card = () => within(screen.getByLabelText('Question'));
const composer = () => within(screen.getByTestId('composer-field'));
/** Questions reach the screen with the shape a test needs. */
function reshaped(source: Mock, change: (question: PendingQuestion) => void): HostDataSource {
  return Object.assign(Object.create(source) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      if (topic !== 'session') return source.subscribe(topic, params, handlers, options);
      const session = handlers as SubscriptionHandlers<'session'>;
      const fix = (value: HostSession) => { const copy = structuredClone(value); if (copy.session.pendingQuestion) change(copy.session.pendingQuestion); return copy; };
      return source.subscribe('session', params as TopicParams<'session'>, {
        ...session,
        snapshot: (sync, cursor) => session.snapshot(sync.kind === 'snapshot' ? { ...sync, value: fix(sync.value) } : sync, cursor),
        event: (sync, cursor) => session.event(sync.kind === 'snapshot' || sync.kind === 'delta' ? { ...sync, value: fix(sync.value) } as typeof sync : sync, cursor),
      }, options);
    }) as HostDataSource['subscribe'],
  });
}
/** A fresh session whose turn waits on its question. */
async function questionRun(change?: (question: PendingQuestion) => void) {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler }); serveDemo(change ? reshaped(source, change) : source);
  const created = await source.call('sessions.create', { projectId: 'project-minicode', harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised' });
  const session = openSession(created.sessionId); scheduler.advance(0);
  await source.call('sessions.send', { sessionId: created.sessionId, text: 'question' }); scheduler.advance(360);
  const pending = session.value()!;
  await source.call('sessions.approve', { sessionId: created.sessionId, runId: pending.runId!, requestId: approvals(pending)[0].requestId, decision: 'allow' }); scheduler.advance(120);
  return { source, scheduler, value: session.value()!, release: session.release };
}
function answers(source: HostDataSource) {
  const sent: SessionAnswerParams[] = [];
  const recorded: HostDataSource = Object.assign(Object.create(source) as HostDataSource, { call: ((method, params, options) => {
    if (method === 'sessions.answer') sent.push(structuredClone(params) as SessionAnswerParams);
    return source.call(method, params, options);
  }) as HostDataSource['call'] });
  serveDemo(recorded);
  return sent;
}

const currentState = Object.getOwnPropertyDescriptor(AppState, 'currentState')!;
beforeEach(() => { jest.useFakeTimers(); Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true, writable: true }); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); Object.defineProperty(AppState, 'currentState', currentState); });

test('typing an Other answer updates the field without rendering the surrounding composer', async () => {
  const fixture = await questionRun();
  const sent = answers(fixture.source);
  const counter = renderCounter();
  sessionOf.current = fixture.value.session.id;
  await render(<Profiler id="answer" onRender={counter.onRender}><ChatHarness sessionId={sessionOf.current}>
    <Cards /><Composer editing={false} onEditDone={() => {}} onAccepted={() => {}} sheets={sheets} />
  </ChatHarness></Profiler>);
  counter.attach(screen.getByTestId('composer-field'));
  await settle(fixture.scheduler);
  await fireEvent.press(card().getByRole('radio', { name: 'Other' }));
  await fireEvent.changeText(screen.getByLabelText(/^Other answer: /), 'O');
  counter.reset();
  for (const text of ['On', 'Onl', 'Only']) await fireEvent.changeText(screen.getByLabelText(/^Other answer: /), text);
  const report = counter.read();
  expect(report.components.Composer ?? 0).toBe(0);
  expect(screen.getByLabelText(/^Other answer: /)).toHaveDisplayValue('Only');
  await fireEvent.press(composer().getByRole('button', { name: 'Continue' }));
  expect(sent[0].reply).toEqual({ kind: 'answered', answers: { next: ['__custom__'] }, custom: { next: 'Only' } });
  fixture.release();
});

test('multi-select and custom answers send exact question/option IDs through the real host', async () => {
  const fixture = await questionRun(question => {
    question.questions[0].multiSelect = true;
    question.questions.push({ id: 'custom-only', prompt: 'Anything else?', allowCustom: true, multiSelect: false, options: [] });
  });
  const sent = answers(fixture.source);
  await show(fixture.value.session.id, fixture.scheduler);
  expect(card().getByRole('button', { name: 'Continue' })).toBeDisabled();
  await fireEvent.press(screen.getByRole('checkbox', { name: 'Small change' }));
  await fireEvent.press(screen.getByRole('checkbox', { name: 'Review first' }));
  await fireEvent.press(card().getByRole('button', { name: 'Continue' }));
  await fireEvent.changeText(screen.getByLabelText('Other answer: Anything else?'), 'Keep the API stable');
  await fireEvent.press(card().getByRole('button', { name: 'Continue' }));
  expect(sent[0]).toMatchObject({ sessionId: fixture.value.session.id, runId: fixture.value.runId, requestId: fixture.value.session.pendingQuestion!.requestId,
    reply: { kind: 'answered', answers: { next: ['small', 'review'] }, custom: { 'custom-only': 'Keep the API stable' } } });
  fixture.release();
});

// The daemon reads a written answer beside chosen options only under the `__custom__` option id
// (harness questions.rs selected_labels). Defect: text written in Other beside a chosen option is dropped.
test.each([[true, ['small', '__custom__']], [false, ['__custom__']]])('Other\'s written answer is sent under __custom__ (multiSelect=%s)', async (multiSelect, expected) => {
  const fixture = await questionRun(question => { Object.assign(question.questions[0], { multiSelect, allowCustom: true }); });
  const sent = answers(fixture.source);
  await show(fixture.value.session.id, fixture.scheduler);
  const role = multiSelect ? 'checkbox' : 'radio';
  await fireEvent.press(screen.getByRole(role, { name: 'Small change' }));
  expect(screen.queryByLabelText(/^Other answer: /)).not.toBeOnTheScreen();
  await fireEvent.press(screen.getByRole(role, { name: 'Other' }));
  await fireEvent.changeText(screen.getByLabelText(/^Other answer: /), 'Only touch the parser\nand its tests');
  await fireEvent.press(card().getByRole('button', { name: 'Continue' }));
  expect(sent[0].reply).toEqual({ kind: 'answered', answers: { next: expected }, custom: { next: 'Only touch the parser\nand its tests' } });
  fixture.release();
});

// Defects: an empty Other answers the question, or a multi-select's unticked Other keeps
// Continue disabled with real choices ticked.
test.each([true, false])('an empty Other holds Continue until it is written or left (multiSelect=%s)', async multiSelect => {
  const fixture = await questionRun(question => { Object.assign(question.questions[0], { multiSelect, allowCustom: true }); });
  const sent = answers(fixture.source);
  await show(fixture.value.session.id, fixture.scheduler);
  const role = multiSelect ? 'checkbox' : 'radio';
  await fireEvent.press(screen.getByRole(role, { name: 'Small change' }));
  await fireEvent.press(screen.getByRole(role, { name: 'Other' }));
  expect(card().getByRole('button', { name: 'Continue' })).toBeDisabled();
  await fireEvent.changeText(screen.getByLabelText(/^Other answer: /), '   ');
  expect(card().getByRole('button', { name: 'Continue' })).toBeDisabled();
  await fireEvent.press(screen.getByRole(role, { name: multiSelect ? 'Other' : 'Small change' }));
  expect(card().getByRole('button', { name: 'Continue' })).toBeEnabled();
  await fireEvent.press(card().getByRole('button', { name: 'Continue' }));
  expect(sent[0].reply).toEqual({ kind: 'answered', answers: { next: ['small'] } });
  fixture.release();
});

// Defects: choosing another option loses what Other held, leaves its field open, sends its text, or
// reopens Other empty.
test('Other keeps its text as plain text while another option is chosen and edits it again when chosen', async () => {
  const fixture = await questionRun(question => { Object.assign(question.questions[0], { multiSelect: false, allowCustom: true }); });
  const sent = answers(fixture.source);
  await show(fixture.value.session.id, fixture.scheduler);
  await fireEvent.press(screen.getByRole('radio', { name: 'Other' }));
  await fireEvent.changeText(screen.getByLabelText(/^Other answer: /), 'Only touch the parser');
  await fireEvent.press(screen.getByRole('radio', { name: 'Small change' }));
  expect(screen.queryByLabelText(/^Other answer: /)).not.toBeOnTheScreen();
  expect(screen.getByTestId('question-other-text')).toHaveTextContent('Only touch the parser');
  await fireEvent.press(screen.getByRole('radio', { name: 'Other' }));
  expect(screen.getByLabelText(/^Other answer: /)).toHaveDisplayValue('Only touch the parser');
  await fireEvent.press(screen.getByRole('radio', { name: 'Small change' }));
  await fireEvent.press(card().getByRole('button', { name: 'Continue' }));
  expect(sent[0].reply).toEqual({ kind: 'answered', answers: { next: ['small'] } });
  fixture.release();
});

// Defects: a picked file never reaches the reply, Continue waits for text beside it or goes before
// the upload finished, or the file vanishes when another option is chosen.
test('a file attached to Other answers it alone and stays shown while another option is chosen', async () => {
  const fixture = await questionRun(question => { Object.assign(question.questions[0], { allowCustom: true }); });
  const sent = answers(fixture.source);
  await show(fixture.value.session.id, fixture.scheduler);
  fakeFileSystem.writeText('file:///fake/picked/plan.md', '# plan');
  jest.mocked(openSheetUntilClosed).mockResolvedValueOnce('files');
  jest.mocked(DocumentPicker.getDocumentAsync).mockResolvedValueOnce({ canceled: false, assets: [{ uri: 'file:///fake/picked/plan.md', name: 'plan.md', size: 6, mimeType: 'text/markdown', lastModified: 0 }] });
  await fireEvent.press(screen.getByRole('radio', { name: 'Other' }));
  await act(async () => { fireEvent.press(screen.getByRole('button', { name: 'Attach' })); });
  expect(jest.mocked(openSheetUntilClosed).mock.calls[0]!.slice(0, 2)).toEqual(['attach', { mcp: false, queuedEdit: true }]);
  await settle(fixture.scheduler);
  expect(screen.getByRole('button', { name: 'Remove plan.md' })).toBeOnTheScreen();
  expect(card().getByRole('button', { name: 'Continue' })).toBeEnabled();
  await fireEvent.press(screen.getByRole('radio', { name: 'Small change' }));
  expect(screen.queryByLabelText(/^Other answer: /)).not.toBeOnTheScreen();
  expect(screen.getByText('MD')).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Remove plan.md' })).not.toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('radio', { name: 'Other' }));
  await fireEvent.press(card().getByRole('button', { name: 'Continue' }));
  expect(sent[0].reply).toEqual({ kind: 'answered', answers: { next: ['__custom__'] },
    files: { next: [{ blobId: expect.any(String), name: 'plan.md', mimeType: 'text/markdown', size: 6, kind: 'file' }] } });
  fixture.release();
});

// The daemon refuses more than 10,000 characters. Defect: the limit is silent, or Continue sends it.
test('Other names the 10,000-character limit and holds Continue past it', async () => {
  const fixture = await questionRun(question => { Object.assign(question.questions[0], { allowCustom: true }); });
  await show(fixture.value.session.id, fixture.scheduler);
  await fireEvent.press(screen.getByRole('radio', { name: 'Other' }));
  await fireEvent.changeText(screen.getByLabelText(/^Other answer: /), 'x'.repeat(10_000));
  expect(screen.queryByRole('alert')).not.toBeOnTheScreen();
  expect(card().getByRole('button', { name: 'Continue' })).toBeEnabled();
  await fireEvent.changeText(screen.getByLabelText(/^Other answer: /), 'x'.repeat(10_001));
  expect(screen.getByRole('alert')).toHaveTextContent('10,001 of 10,000 characters. Shorten it to continue.');
  expect(card().getByRole('button', { name: 'Continue' })).toBeDisabled();
  fixture.release();
});

// The daemon refuses typed text for a question without allowCustom. Defect: that question's "Other"
// opens a written answer whose text can't be sent.
test('an Other option is an ordinary choice when the question takes no typed text', async () => {
  const fixture = await questionRun(question => {
    Object.assign(question.questions[0], { allowCustom: false });
    question.questions[0].options.push({ id: 'other', label: 'Other' });
  });
  const sent = answers(fixture.source);
  await show(fixture.value.session.id, fixture.scheduler);
  expect(screen.queryByLabelText(/^Other answer: /)).not.toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('radio', { name: 'Other' }));
  await fireEvent.press(card().getByRole('button', { name: 'Continue' }));
  expect(sent[0].reply).toEqual({ kind: 'answered', answers: { next: ['other'] } });
  fixture.release();
});

test('a real stale-run refusal leaves selected answers intact and shows the error', async () => {
  const fixture = await questionRun();
  serveDemo(Object.assign(Object.create(fixture.source) as HostDataSource, {
    // The cancel below lands on the daemon before the screen hears of it.
    subscribe: ((topic, params, handlers, options) => topic === 'session' ? fixture.source.subscribe(topic, params, { ...handlers, event() {} } as never, options) : fixture.source.subscribe(topic, params, handlers, options)) as HostDataSource['subscribe'],
  }));
  await show(fixture.value.session.id, fixture.scheduler);
  await fireEvent.press(screen.getByRole('radio', { name: 'Review first' }));
  await fixture.source.call('sessions.cancel', { sessionId: fixture.value.session.id, runId: fixture.value.runId! });
  await fireEvent.press(card().getByRole('button', { name: 'Continue' }));
  expect(await screen.findByText(/^Turn .* is not running$/)).toBeOnTheScreen();
  expect(screen.getByRole('radio', { name: 'Review first' })).toBeChecked();
  fixture.release();
});

// Claude's AskUserQuestion keys answers by the full question text, so the ids are long and kept as given.
const SCOPE = 'Which part of the sidebar should change first, given the review notes from yesterday?';
const FOUR: PendingQuestion['questions'] = [
  { id: SCOPE, header: 'Scope', prompt: SCOPE, multiSelect: false, allowCustom: true, options: [{ id: 'rows', label: 'Rows' }, { id: 'header', label: 'Header' }] },
  { id: 'checks', header: 'Checks', prompt: 'Which checks should run?', multiSelect: true, allowCustom: true, options: [{ id: 'unit', label: 'Unit' }, { id: 'e2e', label: 'E2E' }] },
  { id: 'naming', header: 'Naming', prompt: 'How should the rows be named?', multiSelect: false, allowCustom: true, options: [{ id: 'short', label: 'Short' }, { id: 'other-name', label: 'Other' }] },
  { id: 'ship', header: 'Ship', prompt: 'When should it ship?', multiSelect: false, allowCustom: false, options: [{ id: 'now', label: 'Now' }, { id: 'later', label: 'Later' }] },
];

// The Mac's question flow. Defects: every question shows at once, Back loses an answer, a page's
// written answer is dropped, or the pages send more than one reply.
test('four questions page one at a time and send one reply', async () => {
  const fixture = await questionRun(question => { question.questions = structuredClone(FOUR); });
  const sent = answers(fixture.source);
  await show(fixture.value.session.id, fixture.scheduler);
  expect(screen.getByText('1 of 4')).toBeOnTheScreen();
  expect(screen.getByText(SCOPE)).toBeOnTheScreen();
  expect(screen.queryByText('Which checks should run?')).not.toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Back' })).not.toBeOnTheScreen();
  expect(card().getByRole('button', { name: 'Continue' })).toBeDisabled();
  await fireEvent.press(screen.getByRole('radio', { name: 'Rows' }));
  await fireEvent.press(card().getByRole('button', { name: 'Continue' }));

  expect(screen.getByText('2 of 4')).toBeOnTheScreen();
  expect(screen.queryByText(SCOPE)).not.toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('checkbox', { name: 'Unit' }));
  await fireEvent.press(screen.getByRole('checkbox', { name: 'Other' }));
  await fireEvent.changeText(screen.getByLabelText('Other answer: Which checks should run?'), 'Screenshots');
  await fireEvent.press(screen.getByRole('button', { name: 'Back' }));
  expect(screen.getByText('1 of 4')).toBeOnTheScreen();
  expect(screen.getByRole('radio', { name: 'Rows' })).toBeChecked();
  await fireEvent.press(card().getByRole('button', { name: 'Continue' }));
  expect(screen.getByRole('checkbox', { name: 'Unit' })).toBeChecked();
  expect(screen.getByLabelText('Other answer: Which checks should run?')).toHaveDisplayValue('Screenshots');
  await fireEvent.press(card().getByRole('button', { name: 'Continue' }));

  expect(screen.getByText('3 of 4')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('radio', { name: 'Other' }));
  await fireEvent.changeText(screen.getByLabelText('Other answer: How should the rows be named?'), 'Descriptive');
  await fireEvent.press(card().getByRole('button', { name: 'Continue' }));

  expect(screen.getByText('4 of 4')).toBeOnTheScreen();
  expect(screen.queryByLabelText(/^Other answer: /)).not.toBeOnTheScreen();
  expect(sent).toHaveLength(0);
  await fireEvent.press(screen.getByRole('button', { name: 'Skip' }));
  expect(sent).toHaveLength(1);
  expect(sent[0].reply).toEqual({ kind: 'answered', answers: { [SCOPE]: ['rows'], checks: ['unit', '__custom__'], naming: ['other-name'] }, custom: { checks: 'Screenshots', naming: 'Descriptive' } });
  fixture.release();
});

test('Skip releases the real question gate without manufacturing an answer', async () => {
  const fixture = await questionRun();
  await show(fixture.value.session.id, fixture.scheduler);
  expect(screen.queryByText(/^1 of /)).not.toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Back' })).not.toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Skip' }));
  await settle(fixture.scheduler, 240);
  const after = openSession(fixture.value.session.id);
  expect(after.value()?.session.pendingQuestion).toBeUndefined();
  expect(after.value()?.status).toBe('idle');
  after.release(); fixture.release();
});

// mobile-app D10. Defects: an old run's undecided approval stays actionable, or Deny decides the wrong request.
test('old undecided approvals stay disabled while a new run waits; Deny targets the current request', async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler }); serveDemo(source);
  const session = openSession('session-rich'); scheduler.advance(0);
  await source.call('sessions.send', { sessionId: 'session-rich', text: 'New turn' }); scheduler.advance(360);
  await show('session-rich', scheduler);
  const allow = screen.getAllByRole('button', { name: 'Allow' });
  expect(allow).toHaveLength(2); expect(allow[0]).toBeDisabled(); expect(allow[1]).toBeEnabled();
  expect(screen.getByText('Request unavailable')).toBeOnTheScreen();
  await fireEvent.press(screen.getAllByRole('button', { name: 'Deny' })[1]);
  await settle(scheduler, 360);
  const latest = session.value()!;
  expect(latest.status).toBe('idle');
  expect(approvals(latest).map(item => item.requestId)).toEqual(['approval-pending']);
  session.release();
});

test.each(['sessions.approve', 'sessions.answer'] as const)('%s retains original-ID retry after the live request disappears and Chat reopens', async method => {
  const fixture = await questionRun();
  if (method === 'sessions.approve') {
    await fixture.source.call('sessions.cancel', { sessionId: fixture.value.session.id, runId: fixture.value.runId! });
    await fixture.source.call('sessions.send', { sessionId: fixture.value.session.id, text: 'New change' }); fixture.scheduler.advance(360);
  }
  let lost = false;
  const sent: { id?: string; params: unknown }[] = [];
  serveDemo(Object.assign(Object.create(fixture.source) as HostDataSource, { call: (async (name, params, options) => {
    const result = await fixture.source.call(name, params, options);
    if (name === method) {
      sent.push({ id: options?.commandId, params: structuredClone(params) });
      if (!lost) { lost = true; throw new HostError('Acknowledgment lost', { kind: 'disconnected', uncertain: true }); }
    }
    return result;
  }) as HostDataSource['call'] }));
  const sessionId = fixture.value.session.id;
  // One client for both screens, as the app keeps it across chats.
  sessionOf.current = sessionId;
  const screenFor = (key: string) => <ChatHarness sessionId={sessionId}><Cards key={key} /></ChatHarness>;
  await render(screenFor('original'));
  await settle(fixture.scheduler);
  await fireEvent.press(screen.getByRole('button', { name: method === 'sessions.approve' ? 'Allow' : 'Skip' }));
  await settle(fixture.scheduler, 360);
  expect(screen.queryByText('Which approach?')).not.toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Retry original command' })).toBeOnTheScreen();
  await screen.rerender(screenFor('reopened'));
  await settle(fixture.scheduler);
  await act(async () => { fireEvent.press(screen.getByRole('button', { name: 'Retry original command' })); });
  await settle(fixture.scheduler);
  expect(sent).toHaveLength(2); expect(sent[0].id).toBeDefined(); expect(sent[1]).toEqual(sent[0]);
  expect(screen.queryByRole('button', { name: 'Retry original command' })).not.toBeOnTheScreen();
  fixture.release();
});

function calls(source: Mock) {
  const made: { method: string; params: unknown }[] = [];
  serveDemo(Object.assign(Object.create(source) as HostDataSource, { call: ((method, params, options) => {
    made.push({ method, params: structuredClone(params) });
    return source.call(method, params, options);
  }) as HostDataSource['call'] }));
  return made;
}
const MESSAGE_METHODS = ['sessions.send', 'sessions.queue', 'sessions.steer'];

test.each(['the answer sent', 'another option', 'Skip', 'the question going away'] as const)('answering Other in the composer neither loses, mixes in nor queues the session draft, which comes back whole once answer mode ends by %s', async ending => {
  const fixture = await questionRun();
  const made = calls(fixture.source);
  await show(fixture.value.session.id, fixture.scheduler);
  fakeFileSystem.writeText('file:///fake/picked/notes.md', '# notes');
  jest.mocked(openSheetUntilClosed).mockResolvedValueOnce('files');
  jest.mocked(DocumentPicker.getDocumentAsync).mockResolvedValueOnce({ canceled: false, assets: [{ uri: 'file:///fake/picked/notes.md', name: 'notes.md', size: 7, mimeType: 'text/markdown', lastModified: 0 }] });
  await fireEvent.changeText(screen.getByLabelText('Message'), 'My own follow-up');
  await act(async () => { fireEvent.press(composer().getByRole('button', { name: 'Attach' })); });
  await settle(fixture.scheduler);
  expect(screen.getByRole('button', { name: 'Remove notes.md' })).toBeOnTheScreen();

  await fireEvent.press(card().getByRole('radio', { name: 'Other' }));
  expect(card().getByRole('radio', { name: 'Other' })).toBeChecked();
  expect(screen.queryByLabelText('Message')).not.toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Remove notes.md' })).not.toBeOnTheScreen();
  const field = composer().getByLabelText('Other answer: Which approach?');
  expect(field).toHaveDisplayValue('');
  expect(field.props.autoFocus).toBe(true);
  expect(composer().getByRole('button', { name: 'Continue' })).toBeDisabled();
  await fireEvent.changeText(field, 'Only the parser');

  if (ending === 'the answer sent') await fireEvent.press(composer().getByRole('button', { name: 'Continue' }));
  else if (ending === 'another option') await fireEvent.press(card().getByRole('radio', { name: 'Small change' }));
  else if (ending === 'Skip') await fireEvent.press(card().getByRole('button', { name: 'Skip' }));
  else await act(async () => { await fixture.source.call('sessions.cancel', { sessionId: fixture.value.session.id, runId: fixture.value.runId! }); });
  await settle(fixture.scheduler, 240);

  expect(screen.queryByLabelText(/^Other answer: /)).not.toBeOnTheScreen();
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('My own follow-up');
  expect(screen.getByRole('button', { name: 'Remove notes.md' })).toBeOnTheScreen();
  expect(made.filter(call => MESSAGE_METHODS.includes(call.method))).toEqual([]);
  if (ending === 'the answer sent') expect(made.filter(call => call.method === 'sessions.answer').map(call => call.params)).toEqual([expect.objectContaining({
    reply: { kind: 'answered', answers: { next: ['__custom__'] }, custom: { next: 'Only the parser' } } })]);
  fixture.release();
});

test('the composer answers only the page shown: a next page without Other leaves answer mode, and Back to the Other page binds its written answer again', async () => {
  const fixture = await questionRun(question => {
    question.questions = [
      { id: 'scope', prompt: 'Which part first?', multiSelect: false, allowCustom: true, options: [{ id: 'rows', label: 'Rows' }] },
      { id: 'ship', prompt: 'When should it ship?', multiSelect: false, allowCustom: true, options: [{ id: 'now', label: 'Now' }] },
    ];
  });
  const sent = answers(fixture.source);
  await show(fixture.value.session.id, fixture.scheduler);
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Kept aside');
  await fireEvent.press(card().getByRole('radio', { name: 'Other' }));
  await fireEvent.changeText(composer().getByLabelText('Other answer: Which part first?'), 'The header');
  await fireEvent.press(composer().getByRole('button', { name: 'Continue' }));

  expect(screen.getByText('2 of 2')).toBeOnTheScreen();
  expect(screen.queryByLabelText(/^Other answer: /)).not.toBeOnTheScreen();
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('Kept aside');
  await fireEvent.press(card().getByRole('button', { name: 'Back' }));
  const field = composer().getByLabelText('Other answer: Which part first?');
  expect(field).toHaveDisplayValue('The header');
  expect(field.props.autoFocus).toBe(false);
  await fireEvent.press(composer().getByRole('button', { name: 'Continue' }));
  await fireEvent.press(card().getByRole('radio', { name: 'Now' }));
  await fireEvent.press(card().getByRole('button', { name: 'Continue' }));
  expect(sent.map(call => call.reply)).toEqual([{ kind: 'answered', answers: { scope: ['__custom__'], ship: ['now'] }, custom: { scope: 'The header' } }]);
  fixture.release();
});

test('a native Antigravity form submits its option ids and the written answer together', async () => {
  const fixture = await questionRun(question => {
    question.questions = [
      { id: 'q2', prompt: 'Which package manager?', multiSelect: false, allowCustom: false, options: [{ id: 'native-pnpm', label: 'pnpm' }] },
      { id: 'q10', prompt: 'Which checks?', multiSelect: true, allowCustom: true, options: [{ id: 'native-tests', label: 'Tests' }] },
    ];
  });
  const sent = answers(fixture.source);
  await show(fixture.value.session.id, fixture.scheduler);
  await fireEvent.press(card().getByRole('radio', { name: 'pnpm' }));
  await fireEvent.press(card().getByRole('button', { name: 'Continue' }));
  expect(sent).toHaveLength(0);
  await fireEvent.press(card().getByRole('checkbox', { name: 'Tests' }));
  await fireEvent.press(card().getByRole('checkbox', { name: 'Other' }));
  await fireEvent.changeText(composer().getByLabelText('Other answer: Which checks?'), 'Check the docs');
  await fireEvent.press(composer().getByRole('button', { name: 'Continue' }));
  expect(sent.map(call => call.reply)).toEqual([{
    kind: 'answered', answers: { q2: ['native-pnpm'], q10: ['native-tests', '__custom__'] }, custom: { q10: 'Check the docs' },
  }]);
  fixture.release();
});

test('offline, the answer field keeps its text but takes no typing and its Continue sends nothing', async () => {
  const fixture = await questionRun();
  let status: HostStatus | undefined;
  const listeners = new Set<(next: HostStatus) => void>();
  const host = Object.assign(Object.create(fixture.source) as HostDataSource, { onStatus: (listener: (next: HostStatus) => void) => {
    listeners.add(listener); const off = fixture.source.onStatus(listener); return () => { listeners.delete(listener); off(); };
  } });
  Object.defineProperty(host, 'status', { get: () => status ?? fixture.source.status });
  serveDemo(host);
  await show(fixture.value.session.id, fixture.scheduler);
  await fireEvent.press(card().getByRole('radio', { name: 'Other' }));
  await fireEvent.changeText(composer().getByLabelText(/^Other answer: /), 'Draft answer');
  await act(async () => { status = { kind: 'failed', reason: 'stopped', message: 'Offline' }; for (const listener of listeners) listener(status); });
  expect(composer().getByLabelText(/^Other answer: /)).toHaveDisplayValue('Draft answer');
  expect(composer().getByLabelText(/^Other answer: /).props.editable).toBe(false);
  expect(composer().getByRole('button', { name: 'Continue' })).toBeDisabled();
  fixture.release();
});

const ONLY_WRITTEN = (question: PendingQuestion) => {
  question.questions = [{ id: 'free', prompt: 'Anything else?', multiSelect: false, allowCustom: true, options: [] }];
};
async function waitingOnApproval(change: (question: PendingQuestion) => void) {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler }), served = reshaped(source, change); serveDemo(served);
  const created = await source.call('sessions.create', { projectId: 'project-minicode', harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised' });
  const session = openSession(created.sessionId); scheduler.advance(0);
  await source.call('sessions.send', { sessionId: created.sessionId, text: 'question' }); scheduler.advance(360);
  return { served, scheduler, sessionId: created.sessionId, release: session.release };
}

test('a question taking only typed text that arrives while the composer holds a message leaves the message there and offers Other, does not grab the composer once it is emptied, and its Other answers in the composer before the message returns', async () => {
  const fixture = await waitingOnApproval(ONLY_WRITTEN);
  const sent = answers(fixture.served);
  await show(fixture.sessionId, fixture.scheduler);
  await fireEvent.changeText(screen.getByLabelText('Message'), 'My own follow-up');
  await fireEvent.press(screen.getByRole('button', { name: 'Allow' }));
  await settle(fixture.scheduler, 120);

  expect(card().getByText('Anything else?')).toBeOnTheScreen();
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('My own follow-up');
  expect(screen.queryByLabelText(/^Other answer: /)).not.toBeOnTheScreen();
  expect(card().getByRole('radio', { name: 'Other' })).not.toBeChecked();
  await fireEvent.changeText(screen.getByLabelText('Message'), '');
  await settle(fixture.scheduler);
  expect(screen.queryByLabelText(/^Other answer: /)).not.toBeOnTheScreen();

  await fireEvent.changeText(screen.getByLabelText('Message'), 'My own follow-up');
  await fireEvent.press(card().getByRole('radio', { name: 'Other' }));
  expect(card().getByRole('radio', { name: 'Other' })).toBeChecked();
  const field = composer().getByLabelText('Other answer: Anything else?');
  expect(field.props.autoFocus).toBe(true);
  await fireEvent.changeText(field, 'Keep the API stable');
  await fireEvent.press(composer().getByRole('button', { name: 'Continue' }));
  await settle(fixture.scheduler, 240);
  expect(sent.map(call => call.reply)).toEqual([{ kind: 'answered', answers: { free: ['__custom__'] }, custom: { free: 'Keep the API stable' } }]);
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('My own follow-up');
  fixture.release();
});

test('a question taking only typed text binds an idle, empty composer at once without taking the keyboard', async () => {
  const fixture = await waitingOnApproval(ONLY_WRITTEN);
  await show(fixture.sessionId, fixture.scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Allow' }));
  await settle(fixture.scheduler, 120);
  const field = composer().getByLabelText('Other answer: Anything else?');
  expect(field.props.autoFocus).toBe(false);
  expect(card().getByRole('radio', { name: 'Other' })).toBeChecked();
  expect(screen.queryByLabelText('Message')).not.toBeOnTheScreen();
  fixture.release();
});
