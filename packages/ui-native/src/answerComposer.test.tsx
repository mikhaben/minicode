import { act, fireEvent, render } from '@testing-library/react-native';
import { Text, TextInput } from 'react-native';
import { RequestActions } from './RequestActions';
import { answerFieldLabel, useAnswerClaim, useComposerAnswer, type AnswerBinding } from './answerComposer';

const shape = { radius: 7, disabledOpacity: 0.3, pressedOpacity: 0.6 };
const question = { kind: 'question' as const, runId: 'run', question: { requestId: 'q', title: 'Destination', questions: [
  { id: 'dest', prompt: 'Choose destination', options: [{ id: 'a', label: 'Atlas' }], multiSelect: false, allowCustom: true },
] } };

function Composer({ answerKey }: { answerKey: string }) {
  const answer = useComposerAnswer(answerKey);
  return answer ? <TextInput accessibilityLabel={answerFieldLabel(answer.prompt)} autoFocus={answer.focus} value={answer.text} onChangeText={answer.write} onSubmitEditing={answer.submit} />
    : <Text>Chat draft</Text>;
}

test('Other hands its written answer to the composer, not an in-card field, and the composer text reaches the reply; another option takes the composer back', async () => {
  const answer = jest.fn();
  const view = await render(<><RequestActions {...shape} answerKey="chat" request={question} pending={false} onApprove={jest.fn()} onAnswer={answer} /><Composer answerKey="chat" /></>);
  expect(view.getByText('Chat draft')).toBeTruthy();
  await fireEvent.press(view.getByRole('button', { name: 'Other' }));
  const field = view.getByLabelText('Other answer: Choose destination');
  expect(field.props.autoFocus).toBe(true);
  await fireEvent.changeText(field, 'Cirrus');
  await fireEvent.press(view.getByRole('button', { name: 'Atlas' }));
  expect(view.getByText('Chat draft')).toBeTruthy();
  expect(view.getByTestId('question-other-text')).toHaveTextContent('Cirrus');
  await fireEvent.press(view.getByRole('button', { name: 'Other' }));
  await fireEvent(view.getByLabelText('Other answer: Choose destination'), 'submitEditing');
  expect(answer).toHaveBeenCalledWith({ kind: 'answered', answers: { dest: ['__custom__'] }, custom: { dest: 'Cirrus' } });
});

test('a reply on its way gives the composer back to the chat draft', async () => {
  const tree = (pending: boolean) => <><RequestActions {...shape} answerKey="chat" request={question} pending={pending} onApprove={jest.fn()} onAnswer={jest.fn()} /><Composer answerKey="chat" /></>;
  const view = await render(tree(false));
  await fireEvent.press(view.getByRole('button', { name: 'Other' }));
  expect(view.queryByText('Chat draft')).toBeNull();
  await view.rerender(tree(true));
  expect(view.getByText('Chat draft')).toBeTruthy();
});

function Claim({ binding }: { binding: AnswerBinding }) { useAnswerClaim('chat', binding); return null; }
const binding = (prompt: string): AnswerBinding => ({ id: prompt, prompt, text: '', editable: true, submitDisabled: true, focus: false, write: () => {}, submit: () => {} });

test('releasing the latest claim hands the composer back to the earlier card instead of leaving its chosen Other without a field', async () => {
  const first = binding('First'), second = binding('Second');
  const view = await render(<><Claim key="first" binding={first} /><Composer answerKey="chat" /></>);
  expect(view.getByLabelText('Other answer: First')).toBeTruthy();
  await view.rerender(<><Claim key="first" binding={first} /><Claim key="second" binding={second} /><Composer answerKey="chat" /></>);
  expect(view.getByLabelText('Other answer: Second')).toBeTruthy();
  await view.rerender(<><Claim key="first" binding={first} /><Composer answerKey="chat" /></>);
  expect(view.getByLabelText('Other answer: First')).toBeTruthy();
  await act(async () => view.rerender(<Composer answerKey="chat" />));
  expect(view.getByText('Chat draft')).toBeTruthy();
});
