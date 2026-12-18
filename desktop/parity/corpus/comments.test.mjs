import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const corpus = dirname(fileURLToPath(import.meta.url));
const { theme, languages } = JSON.parse(readFileSync(join(corpus, "shiki-languages.json"), "utf8"));
const GITHUB_DARK_COMMENT = "#6a737d";
const SAMPLES_WITHOUT_A_SHIKI_COMMENT = new Set([
  "angular-ts", "diff", "erb", "gleam", "json", "jsonl", "lean", "mdx", "mojo", "ocaml", "pkl",
  "shellsession", "splunk", "vue-html", "vue-vine", "wenyan", "wikitext",
]);

const hasComment = id => JSON.parse(readFileSync(join(corpus, "shiki", `${id}.json`), "utf8"))
  .lines.some(line => line.some(([, color]) => color === GITHUB_DARK_COMMENT));

test("every sample keeps a comment that Shiki colours as one, except the listed samples", () => {
  assert.equal(theme, "github-dark");
  const missing = languages.map(({ id }) => id).filter(id => !SAMPLES_WITHOUT_A_SHIKI_COMMENT.has(id) && !hasComment(id));
  assert.deepEqual(missing, [], `samples whose comments Shiki no longer colours: ${missing.join(", ")}`);
});

test("the samples listed without a comment still have none", () => {
  const listed = [...SAMPLES_WITHOUT_A_SHIKI_COMMENT];
  assert.deepEqual(listed.filter(id => !languages.some(language => language.id === id)), [], "listed ids that are not Shiki languages");
  const nowCommented = listed.filter(hasComment);
  assert.deepEqual(nowCommented, [], `remove from SAMPLES_WITHOUT_A_SHIKI_COMMENT: ${nowCommented.join(", ")}`);
});
