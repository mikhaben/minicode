import { createRequire } from "node:module";
import { readFileSync, writeFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

const app = new URL("./package.json", import.meta.url);
const require = createRequire(app);
const { EditorState } = require("@codemirror/state");
const { CompletionContext } = require("@codemirror/autocomplete");
const { ensureSyntaxTree } = require("@codemirror/language");
const js = require("@codemirror/lang-javascript");
const python = require("@codemirror/lang-python");
const css = require("@codemirror/lang-css");
const html = require("@codemirror/lang-html");
const sql = require("@codemirror/lang-sql");

const source = (name) => readFileSync(require.resolve(name), "utf8");
const templates = new Map();
for (const name of ["@codemirror/lang-javascript", "@codemirror/lang-python"]) {
  for (const match of source(name).matchAll(/snippetCompletion\("((?:[^"\\]|\\.)*)",\s*\{\s*label:\s*"([^"]+)",\s*detail:\s*"([^"]*)"/g)) {
    templates.set(`${name}:${match[2]}:${match[3]}`, JSON.parse(`"${match[1]}"`));
  }
}

const item = (package_, option) => {
  const template = templates.get(`${package_}:${option.label}:${option.detail ?? ""}`);
  return {
    label: option.label,
    ...(option.type != null ? { kind: option.type } : {}),
    ...(option.detail != null ? { detail: option.detail } : {}),
    ...(option.boost != null ? { boost: option.boost } : {}),
    ...(option.sortText != null ? { sortText: option.sortText } : {}),
    ...(option.section != null ? { section: option.section } : {}),
    ...(option.info ? { info: true } : {}),
    ...(typeof option.apply === "string" ? { text: option.apply } : {}),
    ...(template ? { snippet: template } : {}),
  };
};

async function run(sourceFn, language, doc, explicit = true, pos = doc.length) {
  const initial = EditorState.create({ doc, extensions: language ? [language] : [] });
  ensureSyntaxTree(initial, doc.length, 5000);
  const state = initial.update({}).state;
  const result = await sourceFn(new CompletionContext(state, pos, explicit));
  return result?.options ?? [];
}

const words = (text) => text.split(" ").map((label) => ({ label, kind: "keyword" }));
const jsKeywords = source("@codemirror/lang-javascript").match(/const keywords = (?:\/\*@__PURE__\*\/)?"([^"]+)"/)[1];
const tsExtra = source("@codemirror/lang-javascript").match(/keywords\.concat\((?:\/\*@__PURE__\*\/)?\[([^\]]+)\]/)[1];

const pythonGlobals = await run(python.globalCompletion, python.pythonLanguage, "");
const sqlKeywords = await run(sql.keywordCompletionSource(sql.StandardSQL), sql.StandardSQL.language, "S");
const webkitProperties = JSON.parse(readFileSync(new URL("../parity/corpus/editor/webkit-css-properties.json", import.meta.url), "utf8"));
const cssProperties = webkitProperties.map((label) => ({ label, type: "property", apply: `${label}: ` }));
const cssValues = await run(css.cssCompletionSource, css.cssLanguage, "a { color: r");
const cssPseudo = await run(css.cssCompletionSource, css.cssLanguage, "a:h");
const htmlTags = await run(html.htmlCompletionSource, html.htmlLanguage, "<");
const htmlAttributes = await run(html.htmlCompletionSource, html.htmlLanguage, "<div ");
const rustKeywords = JSON.parse(readFileSync(new URL("./completion-inputs.json", import.meta.url), "utf8")).rustKeywords;

const tables = {
  javascript: [...js.snippets.map((o) => item("@codemirror/lang-javascript", o)), ...words(jsKeywords)],
  typescript: [
    ...js.typescriptSnippets.map((o) => item("@codemirror/lang-javascript", o)),
    ...words(jsKeywords),
    ...words(tsExtra.replace(/"/g, "").split(/,\s*/).join(" ")),
  ],
  python: pythonGlobals.map((o) => item("@codemirror/lang-python", o)),
  sql: sqlKeywords.map((o) => item("@codemirror/lang-sql", o)),
  rust: words(rustKeywords),
  css_properties: cssProperties.map((o) => ({ ...item("@codemirror/lang-css", o), text: o.apply })),
  css_values: cssValues.map((o) => item("@codemirror/lang-css", o)),
  css_pseudo: cssPseudo.map((o) => item("@codemirror/lang-css", o)),
  html_tags: htmlTags.map((o) => ({ ...item("@codemirror/lang-html", o), label: o.label.replace(/^</, "") })),
  html_attributes: htmlAttributes.map((o) => item("@codemirror/lang-html", o)),
};
const out = new URL("../crates/editor/assets/completions.json", import.meta.url);
writeFileSync(out, `${JSON.stringify(tables, null, 1)}\n`);
writeFileSync(
  new URL("../crates/editor/assets/completions.LICENSE", import.meta.url),
  readFileSync(new URL("../LICENSE", pathToFileURL(require.resolve("@codemirror/lang-javascript")))),
);
console.log(Object.entries(tables).map(([k, v]) => `${k}=${v.length}`).join(" "));
