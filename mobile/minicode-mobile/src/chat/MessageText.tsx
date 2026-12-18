import { createContext, type ReactNode } from 'react';
import { Keyboard, Pressable } from 'react-native';

export const SelectableMessage = createContext(false);

export function selectableMessage(children: ReactNode) {
  return <SelectableMessage.Provider value>
    <Pressable accessible={false} onPress={() => Keyboard.dismiss()}>{children}</Pressable>
  </SelectableMessage.Provider>;
}
