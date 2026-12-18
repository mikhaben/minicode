import { createFakeNotifications } from '@minicode/platform-native/testing';

/** The one device every test's App talks to: `jest.setup.ts` serves it as expo-notifications. */
export const notificationsFake = createFakeNotifications();
export const expoNotificationsModule = { ...notificationsFake.module, AndroidImportance: { HIGH: 5 } };
