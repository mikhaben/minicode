import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';

// Perf test 23. Defect: a contributor reintroduces a banned pattern and lint stays green.
const script = join(__dirname, '..', 'scripts', 'check-structure.mjs');
function check(files: Record<string, string>): { ok: boolean; output: string } {
  const root = mkdtempSync(join(tmpdir(), 'mobile-structure-'));
  try {
    mkdirSync(join(root, 'src'));
    writeFileSync(join(root, 'App.tsx'), 'export {};\n');
    for (const [path, text] of Object.entries(files)) {
      mkdirSync(dirname(join(root, path)), { recursive: true });
      writeFileSync(join(root, path), text);
    }
    try { return { ok: true, output: execFileSync(process.execPath, [script, root], { encoding: 'utf8', stdio: 'pipe' }) }; }
    catch (error) { return { ok: false, output: String((error as { stderr?: string }).stderr) }; }
  } finally { rmSync(root, { recursive: true, force: true }); }
}

test('the allowed modules pass', () => {
  expect(check({
    'src/ui/BlurBand.tsx': "import { BlurView } from 'expo-blur';\nimport MaskedView from '@react-native-masked-view/masked-view';\n",
    'src/ui/Frosted.tsx': "import { BlurView } from 'expo-blur';\n",
    'src/motion/WaveText.tsx': "import MaskedView from '@react-native-masked-view/masked-view';\n",
    'src/motion/clock.ts': 'setInterval(() => {}, 1000);\n',
    'src/screens/Home.test.tsx': 'setInterval(() => {}, 1);\n',
  })).toEqual({ ok: true, output: 'structure: ok (5 files)\n' });
});

test.each([
  ['src/chat/Row.tsx', "import { BlurView } from 'expo-blur';", 'BlurView outside'],
  ['src/ui/Frosted.tsx', "import MaskedView from '@react-native-masked-view/masked-view';", 'MaskedView outside'],
  ['src/ui/Ticker.tsx', 'const id = setInterval(tick, 80);', 'setInterval outside'],
  ['src/screens/Chat.tsx', "import { KeyboardAvoidingView } from 'react-native';", 'KeyboardAvoidingView'],
  ['App.tsx', 'const uri = `data:${mime};base64,${body}`;', 'data: URI'],
  ['src/chat/Image.tsx', "const uri = 'data:image/png;base64,AAAA';", 'data: URI'],
])('%s fails on: %s', (path, line, rule) => {
  const result = check({ [path]: `${line}\n` });
  expect(result.ok).toBe(false);
  expect(result.output).toContain(`${path}:1: ${rule}`);
});
