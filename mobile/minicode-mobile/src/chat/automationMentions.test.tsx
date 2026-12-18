import 'expo';
import '../app/runtime';
import { fireEvent, screen, within } from '@testing-library/react-native';
import type { HostDataSource } from '@minicode/host';
import type { SessionSync } from '@minicode/protocol';
import { disposeMachineData } from '../data/sourceData';
import { loadPrefsSync, updatePrefs } from '../data/prefs';
import { launchChat, type ChatWorld } from '../testing/chatWorld';
import { settle } from '../testing/home';

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

test('a sent mention reads as the automation name, never its brackets or id', async () => {
  const world = await launchChat({}, { scenario: 'agents' });
  await world.openChat('auto-mention');
  const transcript = within(screen.getByTestId('transcript'));
  expect(transcript.getByText(/Why did Nightly triage fail three times in a row\?/)).toBeOnTheScreen();
  expect(transcript.queryByText(/\[@@|automation:|nightly-triage/)).toBeNull();
});

const MENTION = 'Why did [@@Nightly triage](automation:nightly-triage) fail three times in a row?';
const SHOWN = 'Why did @@Nightly triage fail three times in a row?';
const SENDS = ['sessions.editLastTurn', 'sessions.send', 'sessions.queue', 'sessions.steer'];
const field = () => screen.getByLabelText('Message');
const sentTexts = (world: ChatWorld) => SENDS.flatMap(method => world.called(method).map(call => (call.params as { text?: string }).text));

async function editTheAsk(world: ChatWorld) {
  await world.openChat('auto-mention');
  await fireEvent.press(screen.getByRole('button', { name: 'Edit and resend' }));
  await settle(world.scheduler);
  expect(field()).toHaveDisplayValue(SHOWN);
}

async function sendAndExpectTheMention(world: ChatWorld, count: number) {
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(world.scheduler);
  const texts = sentTexts(world);
  expect(texts).toHaveLength(count);
  expect(texts.at(-1)).toBe(MENTION);
}

function refuseEverySend(world: ChatWorld) {
  const original = world.source.subscribe;
  const refused = { code: 'unavailable' as const, message: 'The model is unavailable', retryable: false, uncertain: false };
  const mark = (sync: SessionSync): SessionSync => sync.kind !== 'snapshot' && sync.kind !== 'delta' ? sync
    : { ...sync, value: { ...sync.value, session: { ...sync.value.session, sending: sync.value.session.sending?.map(entry => ({ ...entry, refused })) } } } as SessionSync;
  world.source.subscribe = ((topic, params, handlers, options) => topic !== 'session' ? original(topic, params, handlers, options)
    : original(topic, params, { ...handlers, snapshot: (sync, cursor) => handlers.snapshot(mark(sync as SessionSync) as never, cursor), event: (sync, cursor) => handlers.event(mark(sync as SessionSync) as never, cursor) } as typeof handlers, options)) as HostDataSource['subscribe'];
}

test('Undo of a message with a mention gives it back as @@ and the name, and the resend names the same automation', async () => {
  updatePrefs({ undoSend: true });
  const world = await launchChat({}, { scenario: 'agents' });
  await editTheAsk(world);
  await sendAndExpectTheMention(world, 1);
  await fireEvent.press(screen.getByRole('button', { name: 'Undo send' }));
  await settle(world.scheduler);
  expect(field()).toHaveDisplayValue(SHOWN);
  await sendAndExpectTheMention(world, 2);
});

test('Edit on a Not sent message with a mention gives it back as @@ and the name, and the resend names the same automation', async () => {
  updatePrefs({ undoSend: true });
  const world = await launchChat({}, { scenario: 'agents' });
  refuseEverySend(world);
  await editTheAsk(world);
  await sendAndExpectTheMention(world, 1);
  expect(screen.getByLabelText('Not sent')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Edit' }));
  await settle(world.scheduler);
  expect(field()).toHaveDisplayValue(SHOWN);
  await sendAndExpectTheMention(world, 2);
});
