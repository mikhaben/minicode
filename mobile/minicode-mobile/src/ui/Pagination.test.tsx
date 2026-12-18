import 'expo';
import '../app/runtime';
import { fireEvent, render, screen } from '@testing-library/react-native';
import { Pagination } from './Pagination';

test('pagination disables first and last boundaries and uses 25 records per page', async () => {
  const previous = jest.fn(), next = jest.fn();
  const view = await render(<Pagination page={0} total={51} onPrevious={previous} onNext={next} />);
  expect(screen.getByText('1/3')).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Previous page' })).toBeDisabled();
  await fireEvent.press(screen.getByRole('button', { name: 'Next page' }));
  expect(next).toHaveBeenCalledTimes(1);
  await view.rerender(<Pagination page={2} total={51} onPrevious={previous} onNext={next} />);
  expect(screen.getByText('3/3')).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Next page' })).toBeDisabled();
  await fireEvent.press(screen.getByRole('button', { name: 'Previous page' }));
  expect(previous).toHaveBeenCalledTimes(1);
});

test('empty and single-page lists cannot navigate', async () => {
  const view = await render(<Pagination page={0} total={0} onPrevious={jest.fn()} onNext={jest.fn()} />);
  expect(screen.getByText('1/1')).toBeOnTheScreen();
  for (const button of screen.getAllByRole('button')) expect(button).toBeDisabled();
  await view.rerender(<Pagination page={0} total={25} onPrevious={jest.fn()} onNext={jest.fn()} />);
  expect(screen.getByText('1/1')).toBeOnTheScreen();
  for (const button of screen.getAllByRole('button')) expect(button).toBeDisabled();
});
