import { useState } from 'react';
import { Keyboard } from 'react-native';
import { fireEvent, render, screen } from '@testing-library/react-native';
import { KeyboardController } from 'react-native-keyboard-controller';
import { ComposerField } from '../chat/ComposerField';
import { useTheme } from '../theme/ThemeProvider';
import { ClearInput, KeyboardInput } from './KeyboardInput';


beforeEach(() => jest.clearAllMocks());
afterEach(() => jest.restoreAllMocks());

// Owner, 2026-10-13: the pill over the keyboard clears the input instead of closing the keyboard.
// Defects: the composer keeping a keyboard accessory (a hardware keyboard leaves it over the
// composer), the pill hiding the keyboard or blurring the input, or a draft not cleared through its
// own change path.
test("the composer's Clear pill empties a multiline draft and keeps the keyboard and focus", async () => {
  const dismiss = jest.spyOn(Keyboard, 'dismiss');
  const send = jest.fn(), change = jest.fn(), focus = jest.fn();
  await render(<><ComposerField text={'First line\nSecond line\nThird line'} attached={false} placeholder="Message" editable mode="send" sendDisabled={false} attachDisabled={false}
    onChangeText={change} onSelectionChange={() => {}} onAttach={() => {}} onSend={send} onFocusChange={focus} /><ClearInput onClear={() => change('')} /></>);
  const input = screen.getByLabelText('Message');
  expect(input.props.inputAccessoryViewID).toBeUndefined();
  await fireEvent(input, 'focus', { nativeEvent: {} });
  expect(focus).toHaveBeenLastCalledWith(true);
  await fireEvent.press(screen.getByRole('button', { name: 'Clear' }));
  expect(change.mock.calls).toEqual([['']]);
  expect(dismiss).not.toHaveBeenCalled();
  expect(focus).not.toHaveBeenCalledWith(false);
  expect(send).not.toHaveBeenCalled();
  expect(input.props.submitBehavior).toBe('newline');
  expect(input.props.onSubmitEditing).toBeUndefined();
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  expect(send).toHaveBeenCalledTimes(1);
});

// Defects: an accessory pill that hides the keyboard or blurs the input, one that leaves the text,
// or one shown over an empty input.
test("an input's accessory Clear pill empties it, keeps focus, and shows only while it holds text", async () => {
  const dismiss = jest.spyOn(Keyboard, 'dismiss'), hide = jest.spyOn(KeyboardController, 'dismiss');
  const blur = jest.fn();
  function Field() {
    const [value, setValue] = useState('atlas');
    return <KeyboardInput accessibilityLabel="Search" value={value} onChangeText={setValue} onBlur={blur} />;
  }
  await render(<Field />);
  await fireEvent(screen.getByLabelText('Search'), 'focus', { nativeEvent: {} });
  await fireEvent.press(screen.getByRole('button', { name: 'Clear' }));
  expect(screen.getByLabelText('Search')).toHaveDisplayValue('');
  expect(dismiss).not.toHaveBeenCalled();
  expect(hide).not.toHaveBeenCalled();
  expect(blur).not.toHaveBeenCalled();
  expect(screen.queryByRole('button', { name: 'Clear' })).not.toBeOnTheScreen();
  await fireEvent.changeText(screen.getByLabelText('Search'), 'n');
  expect(screen.getByRole('button', { name: 'Clear' })).toBeOnTheScreen();
});

test('search Return dismisses without clearing its query; every input has its own native accessory', async () => {
  const dismiss = jest.spyOn(KeyboardController, 'dismiss');
  const change = jest.fn();
  await render(<><KeyboardInput accessibilityLabel="Search" value="atlas" onChangeText={change} returnKeyType="search" /><KeyboardInput accessibilityLabel="Title" value="Keep this" /></>);
  const search = screen.getByLabelText('Search'), title = screen.getByLabelText('Title');
  expect(search.props.inputAccessoryViewID).not.toBe(title.props.inputAccessoryViewID);
  await fireEvent(search, 'submitEditing', { nativeEvent: { text: 'atlas' } });
  expect(dismiss).toHaveBeenCalledTimes(1);
  expect(search.props.returnKeyType).toBe('search');
  expect(search.props.value).toBe('atlas');
  expect(change).not.toHaveBeenCalled();
});

test("the composer and every keyboard input draw their caret in the theme's accent", async () => {
  let accent: string | undefined;
  function Probe() { accent = useTheme().accent; return null; }
  await render(<><Probe /><KeyboardInput accessibilityLabel="Search" value="atlas" /><ComposerField text="" attached={false} placeholder="Message" editable mode="send" sendDisabled attachDisabled={false}
    onChangeText={() => {}} onSelectionChange={() => {}} onAttach={() => {}} onSend={() => {}} /></>);
  expect(accent).toBeTruthy();
  expect(screen.getByLabelText('Search').props.selectionColor).toBe(accent);
  expect(screen.getByLabelText('Message').props.selectionColor).toBe(accent);
});
