import { AUTOMATION_WEEKDAYS, formatClockText, type ClockFormat } from '@minicode/core';


const MONTHS = [
  { name: 'January', days: 31 }, { name: 'February', days: 29 }, { name: 'March', days: 31 }, { name: 'April', days: 30 },
  { name: 'May', days: 31 }, { name: 'June', days: 30 }, { name: 'July', days: 31 }, { name: 'August', days: 31 },
  { name: 'September', days: 30 }, { name: 'October', days: 31 }, { name: 'November', days: 30 }, { name: 'December', days: 31 },
] as const;
const SHORTEST_MONTH = 28;
const LISTED_AT_MOST = 4;
const pad2 = (value: number) => String(value).padStart(2, '0');
const ruleNames = (names: readonly string[]) => names.map(name => name.slice(0, 3).toLowerCase());

function fieldValue(text: string, min: number, max: number, names: readonly string[]): number | undefined {
  const named = names.indexOf(text.toLowerCase());
  const value = named >= 0 ? min + named : /^\d+$/.test(text) ? Number(text) : NaN;
  return value >= min && value <= max ? value : undefined;
}

function fieldValues(text: string, min: number, max: number, names: readonly string[] = []): number[] | undefined {
  const values = new Set<number>();
  for (const part of text.split(',')) {
    const [range = '', stepText, ...rest] = part.split('/');
    if (rest.length || (stepText !== undefined && !/^\d+$/.test(stepText))) return undefined;
    const step = stepText === undefined ? 1 : Number(stepText);
    const ends = range.split('-');
    const first = range === '*' ? min : fieldValue(ends[0]!, min, max, names);
    const last = range === '*' ? max : ends.length === 2 ? fieldValue(ends[1]!, min, max, names) : ends.length > 2 ? undefined : stepText === undefined ? first : max;
    if (first === undefined || last === undefined || first > last || step < 1) return undefined;
    for (let value = first; value <= last; value += step) values.add(value);
  }
  return [...values].sort((a, b) => a - b);
}

const listed = (items: readonly string[]) => items.length < 2 ? items.join('') : `${items.slice(0, -1).join(', ')} and ${items[items.length - 1]}`;

function spans(values: readonly number[], name: (value: number) => string): string {
  const parts: string[] = [];
  for (let start = 0; start < values.length;) {
    let end = start;
    while (values[end + 1] === values[end]! + 1) end += 1;
    if (end - start >= 2) parts.push(`${name(values[start]!)} to ${name(values[end]!)}`);
    else for (let index = start; index <= end; index += 1) parts.push(name(values[index]!));
    start = end + 1;
  }
  return listed(parts);
}

function ordinal(value: number): string {
  const teen = value >= 11 && value <= 13;
  return `${value}${teen ? 'th' : ['th', 'st', 'nd', 'rd'][value % 10] ?? 'th'}`;
}

function evenStep(values: readonly number[], size: number): number | undefined {
  const step = values.length > 1 ? values[1]! - values[0]! : size;
  return values[0] === 0 && values.length * step === size && values.every((value, index) => value === index * step) ? step : undefined;
}

function minutesText(minutes: readonly number[]): string | undefined {
  const step = evenStep(minutes, 60);
  if (step === 1) return 'every minute';
  if (step !== undefined && step < 60 && minutes.length > 2) return `every ${step} minutes`;
  return minutes.length <= LISTED_AT_MOST ? `every hour at ${listed(minutes.map(minute => `:${pad2(minute)}`))}` : undefined;
}

type TimeText = { at?: string; every?: string };

function timeText(minutes: readonly number[], hours: readonly number[], clock: ClockFormat, locale?: string): TimeText | undefined {
  const time = (hour: number, minute: number) => formatClockText(`${pad2(hour)}:${pad2(minute)}`, clock, locale);
  if (minutes.length * hours.length <= LISTED_AT_MOST) return { at: `at ${listed(hours.flatMap(hour => minutes.map(minute => time(hour, minute))))}` };
  const often = minutesText(minutes);
  if (hours.length === 24) return often ? { every: often } : undefined;
  const step = evenStep(hours, 24);
  if (step !== undefined && minutes.length === 1) return { every: `every ${step} hours at :${pad2(minutes[0]!)}` };
  const firstHour = hours[0]!, lastHour = hours[hours.length - 1]!;
  if (!often || lastHour - firstHour !== hours.length - 1) return undefined;
  const span = `from ${time(firstHour, minutes[0]!)} to ${time(lastHour, minutes[minutes.length - 1]!)}`;
  if (minutes.length === 1) return { every: `every hour ${span}` };
  return often.startsWith('every hour') ? undefined : { every: `${often} ${span}` };
}

function weekdayText(weekdays: readonly number[]): string {
  if (weekdays.join() === '1,2,3,4,5') return 'every weekday';
  const fromMonday = weekdays.map(day => (day + 6) % 7).sort((a, b) => a - b);
  return `every ${spans(fromMonday, day => AUTOMATION_WEEKDAYS[(day + 1) % 7]!)}`;
}

function datesText(days: readonly number[], months: readonly number[]): string | undefined {
  if (months.length === 12) return `on the ${spans(days, ordinal)} of ${days[days.length - 1]! <= SHORTEST_MONTH ? 'every' : 'the'} month`;
  const dated = months.map(month => ({ month, days: days.filter(day => day <= MONTHS[month - 1]!.days) })).filter(entry => entry.days.length);
  if (!dated.length) return undefined;
  const leapDay = dated.some(entry => entry.month === 2 && entry.days.includes(29));
  if (leapDay) return dated.length === 1 && dated[0]!.days.length === 1 ? 'every leap year on February 29' : undefined;
  return `every year on ${listed(dated.map(entry => `${MONTHS[entry.month - 1]!.name} ${spans(entry.days, String)}`))}`;
}

function dayText(dayField: string, weekdayField: string, days: readonly number[], months: readonly number[], weekdays: readonly number[]): string | undefined {
  const anyMonth = months.length === 12;
  const inMonths = anyMonth ? '' : ` in ${spans(months, month => MONTHS[month - 1]!.name)}`;
  const anyDate = days.length === 31, anyWeekday = weekdays.length === 7;
  const both = dayField.startsWith('*') || weekdayField.startsWith('*');
  if (both ? anyDate && anyWeekday : anyDate || anyWeekday) return `every day${inMonths}`;
  if (both && anyDate) return `${weekdayText(weekdays)}${inMonths}`;
  if (both && anyWeekday) return datesText(days, months);
  if (both || !anyMonth) return undefined;
  return `${datesText(days, months)} and ${weekdayText(weekdays)}`;
}

export function describeCron(cron: string, clock: ClockFormat, locale?: string): string | undefined {
  const fields = cron.trim().split(/\s+/);
  if (fields.length !== 5) return undefined;
  const [minute, hour, day, month, weekday] = fields as [string, string, string, string, string];
  const minutes = fieldValues(minute, 0, 59), hours = fieldValues(hour, 0, 23), days = fieldValues(day, 1, 31);
  const months = fieldValues(month, 1, 12, ruleNames(MONTHS.map(entry => entry.name)));
  const namedWeekdays = fieldValues(weekday, 0, 7, ruleNames(AUTOMATION_WEEKDAYS));
  if (!minutes || !hours || !days || !months || !namedWeekdays) return undefined;
  const weekdays = [...new Set(namedWeekdays.map(value => value % 7))].sort((a, b) => a - b);
  const when = timeText(minutes, hours, clock, locale);
  const on = dayText(day, weekday, days, months, weekdays);
  if (!when || !on) return undefined;
  const words = when.at ? `${on} ${when.at}` : on === 'every day' ? when.every! : `${when.every!}, ${on}`;
  return words.charAt(0).toUpperCase() + words.slice(1);
}
