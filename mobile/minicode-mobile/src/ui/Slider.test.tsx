import { useState } from 'react';
import { act, fireEvent, render, screen } from '@testing-library/react-native';
import { fireGestureHandler, getByGestureTestId } from 'react-native-gesture-handler/jest-utils';
import type { PanGesture } from 'react-native-gesture-handler';
import { Slider, sliderValue } from './Slider';

function Harness({ initial = 50, min = 0, max = 100, onChange }: { initial?: number; min?: number; max?: number; onChange?: (value: number) => void }) {
  const [value, setValue] = useState(initial);
  return <Slider label="Level" value={value} min={min} max={max} track={['#000000', '#ffffff']} onChange={next => { setValue(next); onChange?.(next); }} />;
}
const laidOut = (width: number) => fireEvent(screen.getByRole('adjustable', { name: 'Level' }), 'layout', { nativeEvent: { layout: { width, height: 32, x: 0, y: 0 } } });

// Defect: the thumb's center mapped over the full width, so the ends of the track cannot be reached.
test('a touch maps onto the track between the thumb\'s centers and clamps at both ends', () => {
  expect(sliderValue(11, 222, 0, 100)).toBe(0);
  expect(sliderValue(211, 222, 0, 100)).toBe(100);
  expect(sliderValue(111, 222, 0, 100)).toBe(50);
  expect(sliderValue(-40, 222, 5, 60)).toBe(5);
  expect(sliderValue(900, 222, 5, 60)).toBe(60);
  expect(sliderValue(111, 222, 0, 360)).toBe(180);
});

// Defect: dragging rounds to whole units instead of the configured step, or loses a fractional strength stop.
test('touch values snap to five-unit color steps and fractional strength steps', () => {
  expect(sliderValue(90, 222, 0, 360, 5)).toBe(140);
  expect(sliderValue(91, 222, 0, 360, 5)).toBe(145);
  expect(sliderValue(92, 222, 0, 360, 5)).toBe(145);
  expect(sliderValue(58, 222, 0, 100, 5)).toBe(25);
  expect(sliderValue(76, 222, 5, 60, 2.5)).toBe(22.5);
  expect(sliderValue(211, 222, 5, 60, 2.5)).toBe(60);
});

// Defect: rapid VoiceOver actions reuse a stale controlled prop while the page waits for its frame.
test('rapid VoiceOver steps accumulate without waiting for a React render', async () => {
  const picked = jest.fn();
  const complete = jest.fn();
  await render(<Slider label="Level" value={0} min={0} max={100} step={5} track={['#000', '#fff']} onChange={picked} onComplete={complete} />);
  const slider = screen.getByRole('adjustable', { name: 'Level' });
  for (let index = 0; index < 3; index++) await fireEvent(slider, 'accessibilityAction', { nativeEvent: { actionName: 'increment' } });
  expect(picked.mock.calls.map(call => call[0])).toEqual([5, 10, 15]);
  expect(complete).toHaveBeenCalledTimes(3);
});

// Defect: a tap or drag that does not reach onChange, or reaches it before the track has a width.
test('a touch down and a drag pick whole values', async () => {
  const picked = jest.fn();
  await render(<Harness onChange={picked} />);
  await act(async () => { fireGestureHandler<PanGesture>(getByGestureTestId('slider Level'), [{ x: 111 }]); });
  expect(picked).not.toHaveBeenCalled();
  await act(async () => { laidOut(222); });
  await act(async () => { fireGestureHandler<PanGesture>(getByGestureTestId('slider Level'), [{ x: 61 }, { x: 161 }]); });
  expect(picked.mock.calls.map(call => call[0])).toEqual([25, 75]);
  expect(screen.getByRole('adjustable', { name: 'Level' })).toHaveProp('accessibilityValue', { min: 0, max: 100, now: 75 });
});

// Defect: VoiceOver cannot change the value, or steps past the range.
test('VoiceOver increments and decrements by 5 percent of the range within it', async () => {
  const picked = jest.fn();
  await render(<Harness initial={98} max={100} onChange={picked} />);
  const slider = screen.getByRole('adjustable', { name: 'Level' });
  await act(async () => { fireEvent(slider, 'accessibilityAction', { nativeEvent: { actionName: 'increment' } }); });
  expect(picked).toHaveBeenLastCalledWith(100);
  await act(async () => { fireEvent(slider, 'accessibilityAction', { nativeEvent: { actionName: 'decrement' } }); });
  expect(picked).toHaveBeenLastCalledWith(95);
});
