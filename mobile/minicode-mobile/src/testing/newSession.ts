import { fireEvent, screen } from '@testing-library/react-native';
import type { SessionCreateParams } from '@minicode/protocol';
import { presentSheets, settle, type counted } from './home';

type World = Pick<ReturnType<typeof counted>, 'called'> & { scheduler: Parameters<typeof settle>[0] };

export async function openNew(world: World) {
  await fireEvent.press(screen.getByRole('button', { name: 'New session' }));
  await settle(world.scheduler);
}
export async function sheet(world: World, name: string | RegExp) {
  await fireEvent.press(screen.getByRole('button', { name }));
  await presentSheets();
  await settle(world.scheduler);
}
export async function pick(world: World, role: 'button' | 'radio', name: string | RegExp) {
  await fireEvent.press(screen.getByRole(role, { name }));
  await settle(world.scheduler);
}
export async function chooseProject(world: World, name: string) {
  await sheet(world, /^Project: /);
  await pick(world, 'radio', name);
}
export async function send(world: World, text: string) {
  await fireEvent.changeText(screen.getByLabelText('Message'), text);
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(world.scheduler);
}
export const creates = (world: World) => world.called('sessions.create').map(call => call.params as SessionCreateParams);
