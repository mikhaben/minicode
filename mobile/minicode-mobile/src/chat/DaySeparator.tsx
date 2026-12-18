import { memo, useSyncExternalStore } from 'react';
import { formatDayLabel, localDay } from '@minicode/core';
import { subscribeSeconds } from '../motion/clock';
import { FeedDivider } from './FeedDivider';

const subscribe = (listener: () => void) => subscribeSeconds(() => listener());
const today = () => localDay(Date.now());

/**
 * The day above the session's first message and above one sent on a new day: "Today", "Yesterday", a weekday within six
 * days, else "7 Oct". It follows the shared 1 Hz clock but re-renders only when the date changes,
 * so "Today" turns into "Yesterday" at midnight with the chat open.
 */
export const DaySeparator = memo(function DaySeparator({ at }: { at: number }) {
  const day = useSyncExternalStore(subscribe, today);
  return <FeedDivider testID="day-separator">{formatDayLabel(at, day)}</FeedDivider>;
});
