import { act, fireEvent, screen } from '@testing-library/react-native';
import { navigationRef } from '../app/AppNavigator';

/** The native-stack swipe back, which Jest cannot perform; refused where the page disables the gesture. */
export async function swipeBack() {
  if ((navigationRef.getCurrentOptions() as { gestureEnabled?: boolean } | undefined)?.gestureEnabled === false) throw new Error('Swipe back is disabled on this page');
  await act(async () => { navigationRef.goBack(); });
}

/** Settings → Machines → the served demo machine's page from Home. */
export async function openDemo() {
  await fireEvent.press(screen.getByRole('button', { name: 'Settings' }));
  await fireEvent.press(screen.getByRole('button', { name: 'Machines' }));
  await fireEvent.press(screen.getByRole('button', { name: 'Demo' }));
}
