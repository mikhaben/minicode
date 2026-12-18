import { getCalendars, useCalendars, type Calendar } from 'expo-localization';
import type { ClockFormat } from '@minicode/core';

const clockOf = (calendars: readonly Calendar[]): ClockFormat => calendars[0]?.uses24hourClock === false ? '12h' : '24h';

export function useClock(): ClockFormat {
  return clockOf(useCalendars());
}

export function currentClock(): ClockFormat {
  return clockOf(getCalendars());
}
