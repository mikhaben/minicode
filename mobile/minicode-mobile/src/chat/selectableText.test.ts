import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';

const source = readFileSync(join(dirname(require.resolve('@bsky.app/react-native-uitextview/package.json')), 'ios/RNUITextView.mm'), 'utf8');
const methods = source.split(/^(?=[-+] \()/m);

test('a selectable text listens for taps across the window only while it holds a selection, so a long chat adds no work to each touch', () => {
  const listening = methods.filter(method => /window addGestureRecognizer:/.test(method));
  expect(listening).toHaveLength(1);
  expect(listening[0]).toContain('UIWindow *window = _textView.selectedRange.length > 0 ? self.window : nil;');
  expect(methods.find(method => method.startsWith('- (void)didMoveToWindow'))).not.toMatch(/addGestureRecognizer/);
});
