// Structure rules for the iPhone app (perf.md PC-9, PC-10, PC-17, PC-19; plan D72, perf test 23).
// Usage: node scripts/check-structure.mjs [appRoot]. Scans App.tsx and src/, tests excluded.
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join, relative, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = process.argv[2] ?? fileURLToPath(new URL('..', import.meta.url));

const BLUR = ['src/ui/BlurBand.tsx', 'src/ui/Frosted.tsx'];
const MASK = ['src/ui/BlurBand.tsx', 'src/motion/WaveText.tsx'];
const CLOCK = ['src/motion/clock.ts'];
const MASCOTS = ['src/ui/Mascot.tsx', 'src/ui/MascotGlyph.tsx', 'src/chat/ChatBackground.tsx'];

const rules = [
  { name: 'BlurView outside the band and frosted modules (D72)', pattern: /from\s+['"]expo-blur['"]/, allowed: BLUR },
  { name: 'MaskedView outside the band and wave modules (PC-10, D108)', pattern: /from\s+['"]@react-native-masked-view\/masked-view['"]/, allowed: MASK },
  { name: 'setInterval outside src/motion/clock.ts (PC-9)', pattern: /\bsetInterval\s*\(/, allowed: CLOCK },
  { name: 'mascot frames outside the mascot components; render Mascot or MascotGlyph', pattern: /\.(restPath|talkPath)\b/, allowed: MASCOTS },
  { name: 'KeyboardAvoidingView (PC-19)', pattern: /\bKeyboardAvoidingView\b/, allowed: [] },
  { name: 'data: URI (PC-17)', pattern: /['"`]data:/, allowed: [] },
  { name: 'sheet loaded at launch; write get component() { return Sheet; }', pattern: /\bcomponent:\s/, only: 'src/sheets/registry.tsx' },
  { name: 'screen loaded at launch; write getComponent={() => Screen}', pattern: /\scomponent=\{(?!(HomeScreen|SettingsRoute)\})/, only: 'src/app/AppNavigator.tsx' },
];

function sources(dir) {
  return readdirSync(dir).flatMap(name => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return sources(path);
    return /\.(ts|tsx)$/.test(name) && !/\.test\.tsx?$/.test(name) ? [path] : [];
  });
}

const files = [join(root, 'App.tsx'), ...sources(join(root, 'src'))].filter(path => { try { return statSync(path).isFile(); } catch { return false; } });
const violations = [];
for (const path of files) {
  const file = relative(root, path).split(sep).join('/');
  readFileSync(path, 'utf8').split('\n').forEach((line, index) => {
    for (const rule of rules) if (rule.pattern.test(line) && (rule.only ? rule.only === file : !rule.allowed.includes(file))) violations.push(`${file}:${index + 1}: ${rule.name}`);
  });
}
if (violations.length) {
  console.error(`structure: ${violations.length} violation${violations.length === 1 ? '' : 's'}\n${violations.join('\n')}`);
  process.exit(1);
}
console.log(`structure: ok (${files.length} files)`);
