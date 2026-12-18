import { LONG_MESSAGE_CHARS, LONG_MESSAGE_LINES, userBubbleWidth } from './userBubble';

test('a message over the long threshold, by characters or by lines, widens its bubble to 97% while a standard one stays at 85%', () => {
  expect(userBubbleWidth('x'.repeat(LONG_MESSAGE_CHARS))).toBe('85%');
  expect(userBubbleWidth('x'.repeat(LONG_MESSAGE_CHARS + 1))).toBe('97%');
  expect(userBubbleWidth(Array(LONG_MESSAGE_LINES).fill('line').join('\n'))).toBe('85%');
  expect(userBubbleWidth(Array(LONG_MESSAGE_LINES + 1).fill('line').join('\n'))).toBe('97%');
});
