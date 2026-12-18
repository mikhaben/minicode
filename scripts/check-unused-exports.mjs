import { spawnSync } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const repository = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const BASELINE = join(repository, 'scripts/unused-exports-baseline.json');
export const UNUSED_EXPORT_MESSAGE = 'is exported but nothing outside its file imports it; delete it with its last caller, or drop the export keyword';

export function unusedExports(report) {
  return Object.fromEntries(report.issues.filter(issue => issue.exports?.length).map(issue => [issue.file, issue.exports.map(entry => entry.name).sort()]));
}

export function unusedExportFindings(found, baseline) {
  const findings = [];
  for (const [file, names] of Object.entries(found)) {
    for (const name of names) if (!baseline[file]?.includes(name)) findings.push(`${file}: ${name} ${UNUSED_EXPORT_MESSAGE}`);
  }
  for (const [file, names] of Object.entries(baseline)) {
    for (const name of names) if (!found[file]?.includes(name)) findings.push(`scripts/unused-exports-baseline.json: ${file} ${name} is used or gone now; remove the entry`);
  }
  return findings;
}

function scan() {
  const run = spawnSync(join(repository, 'node_modules/.bin/knip'), ['--include', 'exports', '--reporter', 'json', '--no-exit-code'], { cwd: repository, encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 });
  if (run.status !== 0) throw new Error(`knip exited ${run.status}: ${run.stderr}`);
  return unusedExports(JSON.parse(run.stdout));
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const found = scan();
  if (process.argv.includes('--write-baseline')) {
    writeFileSync(BASELINE, `${JSON.stringify(found, null, 2)}\n`);
  } else {
    const findings = unusedExportFindings(found, JSON.parse(readFileSync(BASELINE, 'utf8')));
    for (const finding of findings) console.error(finding);
    console.log(findings.length ? `unused exports: ${findings.length} findings` : 'unused exports: ok');
    process.exitCode = findings.length ? 1 : 0;
  }
}
