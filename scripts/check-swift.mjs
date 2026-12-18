import { execFileSync, spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';

const paths = execFileSync('git', ['ls-files', '-z', '--cached', '--others', '--exclude-standard', '--', '*.swift'], { encoding: 'utf8' })
  .split('\0').filter(path => path && !/(?:^|\/)(?:vendor|corpus|refs|node_modules|target)\//.test(path));
if (!paths.length) throw new Error('No first-party Swift sources found. Run the check in the repository root.');
for (const path of paths) {
  if (/swiftlint\s*:\s*disable/.test(readFileSync(path, 'utf8'))) throw new Error(`${path}: remove inline SwiftLint disables`);
}
const result = spawnSync('swiftlint', ['lint', '--strict', '--quiet', '--no-cache', '--baseline', '.swiftlint.baseline', ...paths], { stdio: 'inherit' });
if (result.error) throw result.error;
process.exitCode = result.status ?? 1;
if (!process.exitCode) console.log(`SwiftLint passed for ${paths.length} files`);
