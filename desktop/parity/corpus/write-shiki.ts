import { execFileSync } from "node:child_process";
import { createRequire } from "node:module";
import { mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const THEME = "github-dark";
const WITHOUT_LINE_TIME_LIMIT = 0;
const corpus = dirname(fileURLToPath(import.meta.url));
const appPackage = join(corpus, "../package.json");
const fromApp = createRequire(appPackage);
const load = (specifier: string) => import(pathToFileURL(fromApp.resolve(specifier)).href);

const [{ createHighlighter }, { createJavaScriptRegexEngine }, { bundledLanguages, bundledLanguagesInfo }, { bundledThemes }] =
  await Promise.all([load("shiki"), load("shiki/engine/javascript"), load("shiki/langs"), load("shiki/themes")]);
const shikiPackage = join(dirname(fromApp.resolve("shiki")), "..");
const shikiVersion: string = JSON.parse(readFileSync(join(shikiPackage, "package.json"), "utf8")).version;
const NOTICES_FROM_SHIKI = "3.23.0";
if (shikiVersion !== NOTICES_FROM_SHIKI) {
  throw new Error(
    `desktop/crates/syntax/grammars.NOTICE and themes.NOTICE are the tm-grammars and tm-themes NOTICE files bundled by shiki ${NOTICES_FROM_SHIKI}, actual shiki ${shikiVersion}: replace them with the versions shiki ${shikiVersion} bundles, then update NOTICES_FROM_SHIKI`,
  );
}

async function writeReference(id: string) {
  const engine = createJavaScriptRegexEngine({ forgiving: true });
  const highlighter = await createHighlighter({ themes: [THEME], langs: [id], engine });
  const source = readFileSync(join(corpus, "code", `${id}.sample`), "utf8");
  const tokens = highlighter.codeToTokensBase(source, { lang: id, theme: THEME, tokenizeTimeLimit: WITHOUT_LINE_TIME_LIMIT });
  const lines = tokens.map((line: { content: string; color?: string; fontStyle?: number }[]) => {
    const runs: [number, string, number][] = [];
    for (const token of line) {
      const bytes = Buffer.byteLength(token.content);
      const color = (token.color ?? "").toLowerCase();
      const style = token.fontStyle ?? 0;
      const last = runs.at(-1);
      if (last && last[1] === color && last[2] === style) last[0] += bytes;
      else if (bytes > 0) runs.push([bytes, color, style]);
    }
    return runs;
  });
  writeFileSync(join(corpus, "shiki", `${id}.json`), `${JSON.stringify({ lines })}\n`);
  highlighter.dispose();
}

const writeReferenceOutsideSharedV8RegexpState = (id: string) =>
  execFileSync(process.execPath, [...process.execArgv, fileURLToPath(import.meta.url), id], { stdio: "inherit" });

const languageForThisProcess = process.argv[2];
if (languageForThisProcess) {
  await writeReference(languageForThisProcess);
  process.exit();
}

type Info = { id: string; name: string; aliases?: string[] };
const languages = (bundledLanguagesInfo as Info[])
  .map(({ id, name, aliases }) => ({ id, name, aliases: aliases ?? [], sample: `code/${id}.sample` }))
  .sort((a, b) => a.id.localeCompare(b.id));

writeFileSync(
  join(corpus, "shiki-languages.json"),
  `${JSON.stringify({ shiki: shikiVersion, theme: THEME, languages }, null, 2)}\n`,
);

type Registration = { name: string };
const syntax = join(corpus, "../../crates/syntax");
rmSync(join(syntax, "grammars"), { recursive: true, force: true });
mkdirSync(join(syntax, "grammars"), { recursive: true });
mkdirSync(join(syntax, "themes"), { recursive: true });
const grammars = new Map<string, string>();
const index = [];
for (const { id, aliases } of languages) {
  const registrations: Registration[] = (await bundledLanguages[id]()).default;
  for (const registration of registrations) grammars.set(registration.name, `${JSON.stringify(registration)}\n`);
  const root = registrations.find((registration) => registration.name === id) ?? registrations.at(-1);
  if (!root) throw new Error(`shiki lists ${id} without a grammar`);
  index.push({ id, aliases, root: root.name, grammars: registrations.map((registration) => registration.name) });
}
for (const [name, json] of grammars) writeFileSync(join(syntax, "grammars", `${name}.json`), json);
writeFileSync(join(syntax, "languages.json"), `${JSON.stringify({ shiki: shikiVersion, languages: index }, null, 2)}\n`);
writeFileSync(join(syntax, "themes", `${THEME}.json`), `${JSON.stringify((await bundledThemes[THEME]()).default, null, 2)}\n`);
writeFileSync(join(syntax, "shiki.LICENSE"), readFileSync(join(shikiPackage, "LICENSE")));

const out = join(corpus, "shiki");
rmSync(out, { recursive: true, force: true });
mkdirSync(out);
const samples = new Set(readdirSync(join(corpus, "code")));
const missing: string[] = [];
for (const { id } of languages) {
  if (samples.has(`${id}.sample`)) writeReferenceOutsideSharedV8RegexpState(id);
  else missing.push(id);
}
console.log(`shiki ${shikiVersion} ${THEME}: ${languages.length - missing.length} languages written, ${grammars.size} grammars exported`);
if (missing.length > 0) {
  console.error(`no sample for: ${missing.join(", ")}`);
  process.exitCode = 1;
}
