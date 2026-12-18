import { act, fireEvent, render, screen } from '@testing-library/react-native';
import { liveModals } from '../modals/modals';
import { IconSheet, RenameSheet } from './IdentitySheets';

const sheetProps = { data: undefined, resolve: () => {} };
// Defect (review L1): dismissing the sheet during a slow save let the save's later close shut the sheet underneath.
test('a rename that finishes after the sheet was dismissed closes nothing', async () => {
  let finish!: (failure: string | undefined) => void;
  const onSave = jest.fn(() => new Promise<string | undefined>(resolve => { finish = resolve; })), close = jest.spyOn(liveModals, 'close').mockImplementation(() => {});
  const view = await render(<RenameSheet label="Machine name" value="Atlas" chars={100} required={false} placeholder="atlas" onSave={onSave} {...sheetProps} />);
  await fireEvent.changeText(screen.getByLabelText('Machine name'), 'Kitchen Mac');
  await fireEvent.press(screen.getByRole('button', { name: 'Save' }));
  expect(onSave).toHaveBeenCalledWith('Kitchen Mac');
  await view.unmount();
  await act(async () => finish(undefined));
  expect(close).not.toHaveBeenCalled();
  close.mockRestore();
});
// Defect: a refused icon closes silently, as if it had saved.
test('a refused icon stays open and says why', async () => {
  const close = jest.spyOn(liveModals, 'close').mockImplementation(() => {});
  await render(<IconSheet value="laptop" onSave={async () => 'Machine is offline'} {...sheetProps} />);
  await fireEvent.press(screen.getByRole('radio', { name: 'Home' }));
  expect(await screen.findByText('Machine is offline')).toBeOnTheScreen();
  expect(close).not.toHaveBeenCalled();
  close.mockRestore();
});
