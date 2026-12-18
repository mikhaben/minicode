import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const native = resolve(dirname(fileURLToPath(import.meta.url)), "..");
export const VECTORS = join(native, "crates/platform/tests/fixtures/intl-dates.tsv");

export const LOCALES = [
  "en-US", "en-GB", "de-DE", "fr-FR", "es-ES", "it-IT", "pt-BR", "nl-NL", "sv-SE", "da-DK",
  "nb-NO", "fi-FI", "pl-PL", "cs-CZ", "ru-RU", "uk-UA", "tr-TR", "el-GR", "hu-HU", "ro-RO",
  "ar-EG", "he-IL", "hi-IN", "th-TH", "vi-VN", "id-ID", "ja-JP", "ko-KR", "zh-CN", "zh-TW",
];

const at = (year, month, day, hour = 0, minute = 0, second = 0) => Date.UTC(year, month - 1, day, hour, minute, second);
const FRIDAY = at(2026, 11, 6);
const LAST_MARCH = at(2025, 3, 7);
const MORNING = at(2000, 1, 1, 9, 5);
const EVENING = at(2000, 1, 1, 21, 40);
const SEEN = at(2026, 11, 6, 21, 5, 9);

const format = (locale, options, time) => new Intl.DateTimeFormat(locale, { ...options, timeZone: "UTC" }).format(time);
const TWELVE = { hour: "numeric", minute: "2-digit", hourCycle: "h12" };
const TWENTY_FOUR = { hour: "2-digit", minute: "2-digit", hourCycle: "h23" };

export const COLUMNS = {
  date: (locale) => format(locale, { day: "numeric", month: "short" }, FRIDAY),
  date_march: (locale) => format(locale, { day: "numeric", month: "short" }, LAST_MARCH),
  date_with_year: (locale) => format(locale, { day: "numeric", month: "short", year: "numeric" }, LAST_MARCH),
  weekday: (locale) => format(locale, { weekday: "short" }, FRIDAY),
  weekday_long: (locale) => format(locale, { weekday: "long" }, FRIDAY),
  month: (locale) => format(locale, { month: "long" }, FRIDAY),
  clock_12_morning: (locale) => format(locale, TWELVE, MORNING),
  clock_12_evening: (locale) => format(locale, TWELVE, EVENING),
  clock_24_morning: (locale) => format(locale, TWENTY_FOUR, MORNING),
  clock_24_evening: (locale) => format(locale, TWENTY_FOUR, EVENING),
  date_time: (locale) => new Date(SEEN).toLocaleString(locale, { timeZone: "UTC" }),
  clock: (locale) => (["h11", "h12"].includes(new Intl.DateTimeFormat(locale, { hour: "numeric" }).resolvedOptions().hourCycle) ? "12h" : "24h"),
};

export function vectors() {
  const header = `# Intl.DateTimeFormat of node ${process.version}, ICU ${process.versions.icu}, CLDR ${process.versions.cldr}; regenerate with node desktop/scripts/intl-date-vectors.mjs`;
  const rows = LOCALES.map((locale) => [locale, ...Object.values(COLUMNS).map((column) => column(locale))]);
  for (const row of rows) {
    if (row.some((cell) => /[\t\n]/.test(cell))) throw new Error(`a cell holds a tab or newline: ${JSON.stringify(row)}`);
  }
  return [header, ["locale", ...Object.keys(COLUMNS)].join("\t"), ...rows.map((row) => row.join("\t"))].join("\n") + "\n";
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const text = vectors();
  if (process.argv.includes("--check")) {
    if (readFileSync(VECTORS, "utf8") !== text) {
      console.error(`${VECTORS} differs from this node's Intl; rerun without --check to record it`);
      process.exit(1);
    }
  } else {
    writeFileSync(VECTORS, text);
  }
}
