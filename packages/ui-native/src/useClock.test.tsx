import { renderHook } from '@testing-library/react-native';
import { currentClock, useClock } from './useClock';

let mockCalendars: { uses24hourClock: boolean | null }[] = [];
jest.mock('expo-localization', () => ({ useCalendars: () => mockCalendars, getCalendars: () => mockCalendars }));

test.each([
  [[{ uses24hourClock: true }], '24h'],
  [[{ uses24hourClock: false }], '12h'],
  [[{ uses24hourClock: null }], '24h'],
  [[], '24h'],
] as const)('times follow the phone\'s 24-Hour Time setting, and an unreadable setting falls back to 24-hour: %j', async (calendars, clock) => {
  mockCalendars = [...calendars];
  const { result } = await renderHook(() => useClock());
  expect(result.current).toBe(clock);
  expect(currentClock()).toBe(clock);
});
