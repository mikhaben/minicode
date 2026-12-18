import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { generate } from "../scripts/generate.ts";

const read = (path: string): string => readFileSync(new URL(path, import.meta.url), "utf8");
const schema = JSON.parse(read("../../../backend/server/schema/protocol.schema.json"));

test("staleness: schema changes cannot leave the committed types behind", () => {
  assert.equal(generate(schema), read("../src/generated.ts"));
});

test("unsupported keyword: allOf cannot pass silently", () => {
  const fixture = JSON.parse(read("./fixtures/unsupported-keyword.schema.json"));
  assert.throws(() => generate(fixture), {
    message: 'generate: unsupported keyword "allOf" at #/$defs/Bad/allOf',
  });
});

test("completeness: every schema definition has an exported type", () => {
  const names = new Set(Object.keys(schema.$defs));
  const exported = [...generate(schema).matchAll(/^export type (\w+) =/gm)]
    .map(match => match[1]).filter(name => names.has(name));
  assert.equal(exported.length, names.size);
  assert.deepEqual(new Set(exported), names);
});

test("unsupported patternProperties: multiple patterns cannot lose constraints silently", () => {
  const fixture = JSON.parse(read("./fixtures/unsupported-pattern-properties.schema.json"));
  assert.throws(() => generate(fixture), {
    message: 'generate: unsupported keyword "patternProperties" at #/$defs/Bad/patternProperties',
  });
  const supported = {
    protocol: 1,
    $defs: {
      Models: {
        type: "object",
        additionalProperties: false,
        patternProperties: { "^[a-z][a-z0-9-]*$": { type: "array", items: { type: "string" } } },
      },
    },
  };
  assert.match(generate(supported), /export type Models = Record<string, \(string\)\[\]>;/);
});
