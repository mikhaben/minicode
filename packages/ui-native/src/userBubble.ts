import type { DimensionValue } from 'react-native';

export const LONG_MESSAGE_CHARS = 280;
export const LONG_MESSAGE_LINES = 6;
export function isLongMessage(text: string): boolean {
  return text.length > LONG_MESSAGE_CHARS || text.split('\n').length > LONG_MESSAGE_LINES;
}
export function userBubbleWidth(text: string): DimensionValue {
  return isLongMessage(text) ? '97%' : '85%';
}
