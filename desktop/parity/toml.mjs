const KEY = /^([A-Za-z0-9_-]+)\s*=\s*(.*)$/;

function readString(text, start, where) {
  let end = start + 1;
  while (end < text.length && text[end] !== '"') end += text[end] === "\\" ? 2 : 1;
  if (end >= text.length) throw new Error(`${where}: unterminated string`);
  try {
    return { value: JSON.parse(text.slice(start, end + 1)), end: end + 1 };
  } catch {
    throw new Error(`${where}: unsupported escape in ${text.slice(start, end + 1)}`);
  }
}

function readValue(text, where) {
  const trimmed = text.trim();
  if (trimmed.startsWith('"')) {
    const { value, end } = readString(trimmed, 0, where);
    if (trimmed.slice(end).trim()) throw new Error(`${where}: unexpected text after string`);
    return value;
  }
  if (trimmed.startsWith("[")) {
    const values = [];
    let index = 1;
    for (;;) {
      while (index < trimmed.length && /[\s,]/.test(trimmed[index])) index += 1;
      if (trimmed[index] === "]") {
        if (trimmed.slice(index + 1).trim()) throw new Error(`${where}: unexpected text after array`);
        return values;
      }
      if (trimmed[index] !== '"') throw new Error(`${where}: arrays hold only strings`);
      const { value, end } = readString(trimmed, index, where);
      values.push(value);
      index = end;
    }
  }
  if (/^[0-9]+$/.test(trimmed)) return Number(trimmed);
  throw new Error(`${where}: values are strings, arrays of strings or whole numbers, got ${trimmed}`);
}

export function parseTables(text, table, source = "toml") {
  const rows = [];
  const lines = text.split("\n");
  for (let index = 0; index < lines.length; index += 1) {
    const where = `${source}:${index + 1}`;
    const line = lines[index].trim();
    if (!line) continue;
    if (line.startsWith("[[")) {
      if (line !== `[[${table}]]`) throw new Error(`${where}: expected [[${table}]], got ${line}`);
      rows.push({});
      continue;
    }
    const match = KEY.exec(line);
    if (!match) throw new Error(`${where}: expected key = value, got ${line}`);
    if (!rows.length) throw new Error(`${where}: key ${match[1]} before the first [[${table}]]`);
    let value = match[2];
    if (value.trim().startsWith("[")) {
      while (!value.trimEnd().endsWith("]") && index + 1 < lines.length) {
        index += 1;
        value += `\n${lines[index]}`;
      }
    }
    const row = rows.at(-1);
    if (match[1] in row) throw new Error(`${where}: duplicate key ${match[1]}`);
    row[match[1]] = readValue(value, where);
  }
  return rows;
}

