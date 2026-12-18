import { useEffect } from 'react';
import { AccessibilityInfo } from 'react-native';

export function useAnnouncement(message?: string) {
  useEffect(() => {
    if (message) AccessibilityInfo.announceForAccessibility(message);
  }, [message]);
}
