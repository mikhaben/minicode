import { useRef, type RefObject } from 'react';
import { TextInput } from 'react-native';
import type { TaskItem, ThreadItem } from '@minicode/minibot/demo';
import { Composer } from './Composer';
import { DockSurface } from './DockSurface';
import type { ThreadPosition } from './useThreadPosition';

export function ComposerDock<T extends TaskItem | ThreadItem>({ position, taskId, inputRef }: {
  position: ThreadPosition<T>; taskId?: string; inputRef?: RefObject<TextInput | null>;
}) {
  const ownInput = useRef<TextInput>(null), input = inputRef ?? ownInput;
  return <DockSurface showJump={position.showJump} onHeight={position.setDockHeight} onJump={position.jump}>
    <Composer taskId={taskId} inputRef={input} onFocusChange={position.setFocused} onSent={position.jump} />
  </DockSurface>;
}
