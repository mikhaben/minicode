import { readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

type ObjectValue = Record<string, unknown>;
interface OpenUnion {
  name: string;
  property: string;
  roles: string[];
  members: unknown[];
  keyword: "oneOf" | "anyOf";
  fallback: number;
}

const rootKeys = new Set([
  "$schema", "$defs", "title", "protocol", "frames", "error", "methods", "topics", "clientRequests",
]);
const schemaKeys = new Set([
  "$ref", "type", "properties", "required", "oneOf", "anyOf", "const", "enum", "not",
  "additionalProperties", "patternProperties", "items", "format", "default", "minimum", "maximum",
  "minLength", "maxLength", "pattern", "maxItems", "maxProperties", "description",
]);

function object(value: unknown, pointer: string): ObjectValue {
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    throw new Error(`generate: expected object at ${pointer}`);
  }
  return value as ObjectValue;
}

function child(pointer: string, key: string | number): string {
  return `${pointer}/${String(key).replaceAll("~", "~0").replaceAll("/", "~1")}`;
}

function unsupported(keyword: string, pointer: string): never {
  throw new Error(`generate: unsupported keyword "${keyword}" at ${child(pointer, keyword)}`);
}

function checkKeys(node: ObjectValue, keys: Set<string>, pointer: string): void {
  for (const key of Object.keys(node)) {
    if (!keys.has(key)) unsupported(key, pointer);
  }
}

function doc(description: unknown): string {
  if (typeof description !== "string") return "";
  return `/**\n${description.replaceAll("*/", "* /").split("\n").map(line => ` * ${line}`.trimEnd()).join("\n")}\n */\n`;
}

function constant(value: unknown, pointer: string): string {
  if (value === null || ["string", "boolean", "number"].includes(typeof value)) {
    return JSON.stringify(value);
  }
  throw new Error(`generate: expected literal at ${pointer}`);
}

export function generate(schema: unknown): string {
  const root = object(schema, "#");
  checkKeys(root, rootKeys, "#");
  const defs = object(root.$defs, "#/$defs");
  const names = Object.keys(defs).sort();
  const allowedNot = new Set<string>();
  const openUnions: OpenUnion[] = [];

  function reference(ref: unknown, pointer: string): string {
    if (typeof ref !== "string" || !ref.startsWith("#/$defs/")) {
      throw new Error(`generate: unsupported reference at ${pointer}`);
    }
    const name = ref.slice("#/$defs/".length).replaceAll("~1", "/").replaceAll("~0", "~");
    if (!Object.hasOwn(defs, name)) throw new Error(`generate: missing definition "${name}" at ${pointer}`);
    return name;
  }

  for (const name of names) {
    if (!/^[A-Za-z_$][\w$]*$/.test(name)) throw new Error(`generate: invalid definition name "${name}"`);
    if (defs[name] === true) continue;
    const definition = object(defs[name], child("#/$defs", name));
    for (const keyword of ["oneOf", "anyOf"] as const) {
      const members = definition[keyword];
      if (!Array.isArray(members)) continue;
      members.forEach((value, fallback) => {
        if (value === true) return;
        const member = object(value, child(child(child("#/$defs", name), keyword), fallback));
        const targetName = member.$ref === undefined ? undefined : reference(member.$ref, "#/$defs");
        if (targetName !== undefined && defs[targetName] === true) return;
        const target = targetName === undefined ? member : object(defs[targetName], child("#/$defs", targetName));
        if (target.properties === undefined) return;
        for (const [property, value] of Object.entries(object(target.properties, "#/$defs"))) {
          if (value === true) continue;
          const field = object(value, "#/$defs");
          if (field.not === undefined) continue;
          const pointer = child(child(targetName === undefined
            ? child(child(child("#/$defs", name), keyword), fallback)
            : child("#/$defs", targetName), "properties"), property);
          const not = object(field.not, child(pointer, "not"));
          if (field.type !== "string" || Object.keys(not).length !== 1 || !Array.isArray(not.enum)
              || !not.enum.every(role => typeof role === "string")) unsupported("not", pointer);
          const roles = not.enum as string[];
          const knownRoles = members.filter((_, index) => index !== fallback).map(value => {
            const properties = object(object(value, "#/$defs").properties, "#/$defs");
            return object(properties[property], "#/$defs").const;
          });
          if (knownRoles.length !== roles.length || knownRoles.some(role => !roles.includes(role as string))) {
            unsupported("not", pointer);
          }
          allowedNot.add(pointer);
          openUnions.push({ name, property, roles, members, keyword, fallback });
        }
      });
    }
  }

  function validate(value: unknown, pointer: string): void {
    if (value === true) return;
    const node = object(value, pointer);
    checkKeys(node, schemaKeys, pointer);
    if (node.not !== undefined && !allowedNot.has(pointer)) unsupported("not", pointer);
    if (node.properties !== undefined) {
      for (const [key, property] of Object.entries(object(node.properties, child(pointer, "properties")))) {
        validate(property, child(child(pointer, "properties"), key));
      }
    }
    if (node.patternProperties !== undefined) {
      const patterns = node.patternProperties;
      if (patterns === null || typeof patterns !== "object" || Array.isArray(patterns)
          || node.type !== "object" || node.additionalProperties !== false
          || Object.keys(patterns).length !== 1
          || ["properties", "required", "oneOf", "anyOf", "$ref", "const", "enum", "not", "items"]
            .some(key => node[key] !== undefined)) unsupported("patternProperties", pointer);
      for (const [pattern, property] of Object.entries(patterns)) {
        validate(property, child(child(pointer, "patternProperties"), pattern));
      }
    }
    if (node.items !== undefined) validate(node.items, child(pointer, "items"));
    if (node.additionalProperties !== undefined && typeof node.additionalProperties !== "boolean") {
      validate(node.additionalProperties, child(pointer, "additionalProperties"));
    }
    for (const keyword of ["oneOf", "anyOf"] as const) {
      if (node[keyword] === undefined) continue;
      const members = node[keyword];
      if (!Array.isArray(members)) throw new Error(`generate: expected union array at ${child(pointer, keyword)}`);
      members.forEach((member, index) => validate(member, child(child(pointer, keyword), index)));
    }
  }

  function render(value: unknown, pointer: string, description = true): string {
    if (value === true) return "unknown";
    const node = object(value, pointer);
    const parts: string[] = [];
    if (node.$ref !== undefined) parts.push(reference(node.$ref, child(pointer, "$ref")));

    let structure: string | undefined;
    if (node.patternProperties !== undefined) {
      const patterns = object(node.patternProperties, child(pointer, "patternProperties"));
      const [pattern] = Object.keys(patterns);
      structure = `Record<string, ${render(patterns[pattern], child(child(pointer, "patternProperties"), pattern))}>`;
    } else if (node.additionalProperties !== undefined && typeof node.additionalProperties !== "boolean") {
      if (node.properties !== undefined) unsupported("additionalProperties", pointer);
      structure = `Record<string, ${render(node.additionalProperties, child(pointer, "additionalProperties"))}>`;
    } else if (node.properties !== undefined || node.type === "object" || node.additionalProperties === true) {
      const properties = node.properties === undefined ? {} : object(node.properties, child(pointer, "properties"));
      const required = node.required === undefined ? [] : node.required;
      if (!Array.isArray(required) || !required.every(key => typeof key === "string")) {
        throw new Error(`generate: expected required names at ${child(pointer, "required")}`);
      }
      const fields = Object.keys(properties).sort().map(key => {
        const property = properties[key];
        const comment = property === true ? "" : doc(object(property, child(pointer, key)).description);
        return `${comment}${JSON.stringify(key)}${required.includes(key) ? "" : "?"}: ${render(property, child(child(pointer, "properties"), key), false)};`;
      });
      if (node.additionalProperties === true) fields.push("[key: string]: unknown;");
      structure = fields.length === 0
        ? node.additionalProperties === false ? "Record<string, never>" : "Record<string, unknown>"
        : `{\n${fields.map(field => field.split("\n").map(line => `  ${line}`).join("\n")).join("\n")}\n}`;
    }

    function primitive(type: unknown): string {
      switch (type) {
        case "string": return "string";
        case "integer": case "number": return "number";
        case "boolean": return "boolean";
        case "null": return "null";
        case "array": return `(${render(node.items ?? true, child(pointer, "items"))})[]`;
        case "object": return structure ?? "Record<string, unknown>";
        default: throw new Error(`generate: unsupported type "${String(type)}" at ${child(pointer, "type")}`);
      }
    }

    if (node.const !== undefined) parts.push(constant(node.const, child(pointer, "const")));
    else if (node.enum !== undefined) {
      if (!Array.isArray(node.enum)) throw new Error(`generate: expected enum array at ${child(pointer, "enum")}`);
      parts.push(`(${node.enum.map((value, index) => constant(value, child(child(pointer, "enum"), index))).join(" | ") || "never"})`);
    } else if (Array.isArray(node.type)) {
      parts.push(`(${node.type.map(primitive).join(" | ")})`);
    } else if (structure !== undefined) parts.push(structure);
    else if (node.type !== undefined) parts.push(primitive(node.type));

    for (const keyword of ["oneOf", "anyOf"] as const) {
      if (node[keyword] === undefined) continue;
      const members = node[keyword];
      if (!Array.isArray(members)) throw new Error(`generate: expected union array at ${child(pointer, keyword)}`);
      parts.push(`(${members.map((member, index) => render(member, child(child(pointer, keyword), index))).join(" | ") || "never"})`);
    }
    return `${description ? doc(node.description) : ""}${parts.join(" & ") || "unknown"}`;
  }

  const lines = [
    "// Generated by packages/protocol/scripts/generate.ts from backend/server/schema/protocol.schema.json. Do not edit.",
    `export const PROTOCOL_GENERATION = ${constant(root.protocol, "#/protocol")};`,
  ];
  for (const name of names) {
    const pointer = child("#/$defs", name);
    validate(defs[name], pointer);
    const description = defs[name] === true ? "" : doc(object(defs[name], pointer).description);
    lines.push(`${description}export type ${name} = ${render(defs[name], pointer, false)};`);
  }
  if (root.frames !== undefined) {
    const frames = object(root.frames, "#/frames");
    checkKeys(frames, new Set(["client", "server"]), "#/frames");
    for (const [name, value] of Object.entries(frames)) validate(value, child("#/frames", name));
  }
  if (root.error !== undefined) validate(root.error, "#/error");
  lines.push(`export interface Defs {\n${names.map(name => `  ${name}: ${name};`).join("\n")}\n}`, "export type DefName = keyof Defs;");

  const methodAttrs: ObjectValue = {};
  const topicAttrs: ObjectValue = {};
  for (const [group, interfaceName, fields] of [
    ["methods", "Methods", ["params", "result"]],
    ["topics", "Topics", ["params", "snapshot", "event"]],
    ["clientRequests", "ClientRequests", ["params", "result"]],
  ] as const) {
    const entries = object(root[group] ?? {}, child("#", group));
    const declarations: string[] = [];
    for (const name of Object.keys(entries).sort()) {
      const pointer = child(child("#", group), name);
      const entry = object(entries[name], pointer);
      checkKeys(entry, new Set<string>([...fields, ...(group === "methods" ? ["attrs"] : group === "topics" ? ["attrs", "kind"] : [])]), pointer);
      const members = fields.map(field => {
        validate(entry[field], child(pointer, field));
        return `${field}: ${render(entry[field], child(pointer, field))};`;
      });
      if (group !== "clientRequests") {
        const attrs = object(entry.attrs, child(pointer, "attrs"));
        checkKeys(attrs, new Set(["webview", "remote", "command"]), child(pointer, "attrs"));
        for (const attr of ["webview", "remote", "command"]) {
          if (typeof attrs[attr] !== "boolean") throw new Error(`generate: expected boolean at ${child(child(pointer, "attrs"), attr)}`);
        }
        if (group === "methods") methodAttrs[name] = attrs;
        else {
          if (!["value", "delta", "stream"].includes(String(entry.kind))) {
            throw new Error(`generate: unsupported topic kind at ${child(pointer, "kind")}`);
          }
          members.push(`kind: ${constant(entry.kind, child(pointer, "kind"))};`);
          topicAttrs[name] = { kind: entry.kind, webview: attrs.webview, remote: attrs.remote };
        }
      }
      declarations.push(`  ${JSON.stringify(name)}: { ${members.join(" ")} };`);
    }
    lines.push(`export interface ${interfaceName} {\n${declarations.join("\n")}\n}`);
  }
  lines.push(
    "export type MethodName = keyof Methods;",
    "export type TopicName = keyof Topics;",
    "export type ClientRequestName = keyof ClientRequests;",
    "interface MethodAttrs { readonly webview: boolean; readonly remote: boolean; readonly command: boolean }",
    'interface TopicAttrs { readonly kind: "value" | "delta" | "stream"; readonly webview: boolean; readonly remote: boolean }',
    `export const METHOD_ATTRS = ${JSON.stringify(methodAttrs, null, 2)} as const satisfies Record<MethodName, MethodAttrs>;`,
    `export const TOPIC_ATTRS = ${JSON.stringify(topicAttrs, null, 2)} as const satisfies Record<TopicName, TopicAttrs>;`,
    'export type CommandMethodName = { [M in MethodName]: (typeof METHOD_ATTRS)[M]["command"] extends true ? M : never }[MethodName];',
    'export type WebviewMethodName = { [M in MethodName]: (typeof METHOD_ATTRS)[M]["webview"] extends true ? M : never }[MethodName];',
  );
  for (const union of openUnions) {
    const listName = `KNOWN_${union.name.replace(/([a-z])([A-Z])/g, "$1_$2").toUpperCase()}_${union.property.toUpperCase()}S`;
    const members = union.members.flatMap((member, index) => index === union.fallback ? []
      : [render(member, child(child(child("#/$defs", union.name), union.keyword), index))]);
    lines.push(
      `export type Known${union.name} = ${members.join(" | ")};`,
      `export const ${listName} = ${JSON.stringify(union.roles)} as const;`,
      `export function isKnown${union.name}(value: ${union.name}): value is Known${union.name} {\n  return (${listName} as readonly string[]).includes(value[${JSON.stringify(union.property)}]);\n}`,
    );
  }
  return `${lines.join("\n\n")}\n`;
}

if (process.argv[1] !== undefined && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    let input = "../../backend/server/schema/protocol.schema.json";
    let output = "src/generated.ts";
    for (let index = 2; index < process.argv.length; index += 2) {
      const flag = process.argv[index];
      const value = process.argv[index + 1];
      if ((flag !== "--in" && flag !== "--out") || value === undefined) {
        throw new Error("generate: expected --in <path> or --out <path>");
      }
      if (flag === "--in") input = value;
      else output = value;
    }
    writeFileSync(output, generate(JSON.parse(readFileSync(input, "utf8"))));
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
