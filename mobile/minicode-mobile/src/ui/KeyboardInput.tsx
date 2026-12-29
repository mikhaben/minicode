import { useId, useState } from 'react';
import { InputAccessoryView, StyleSheet, TextInput, View, type StyleProp, type TextInputProps, type ViewStyle } from 'react-native';
import { KeyboardController } from 'react-native-keyboard-controller';
import { useTheme } from '../theme/ThemeProvider';
import { size, space } from '../theme/type';
import { FrostedPill } from './FrostedPill';


/**
 * The frosted Clear pill over the keyboard (owner, 2026-10-13: "it should clear the input"): it
 * empties the input it belongs to and leaves the keyboard up and the focus where it is; a tap on free
 * space hides the keyboard instead. Callers show it only while their input holds text.
 */
export function ClearInput({ onClear, ordered = false, style }: { onClear: () => void; ordered?: boolean; style?: StyleProp<ViewStyle> }) {
  return <FrostedPill label="Clear" accessibilityLabel="Clear" ordered={ordered} onPress={onClear} style={style} />;
}

/**
 * A text input whose native accessory floats the Clear pill over the keyboard's top edge while it
 * holds text; iOS includes the accessory in the keyboard frame, including interactive dismissal.
 * Clearing goes through `onChangeText('')`, as typing the text away would. With `accessory` off the
 * screen places its own pill, as the composers do above their field, because a hardware keyboard
 * leaves the accessory on screen while iOS reports no keyboard to lift the composer above it.
 */
export function KeyboardInput({ multiline, onFocus, onBlur, onSubmitEditing, accessory = true, ...props }: TextInputProps & { accessory?: boolean }) {
  const id = `minicode.keyboard.${useId()}`;
  const [focused, setFocused] = useState(false);
  const filled = !!props.value;
  const theme = useTheme();
  return <>
    <TextInput returnKeyType={multiline ? 'default' : 'done'} submitBehavior={multiline ? 'newline' : 'blurAndSubmit'} selectionColor={theme.accent} {...props}
      multiline={multiline} {...(accessory ? { inputAccessoryViewID: id } : {})}
      onFocus={event => { setFocused(true); onFocus?.(event); }}
      onBlur={event => { setFocused(false); onBlur?.(event); }}
      onSubmitEditing={onSubmitEditing ?? (multiline ? undefined : () => { void KeyboardController.dismiss(); })} />
    {accessory && <InputAccessoryView nativeID={id} backgroundColor="transparent">
      <View accessibilityElementsHidden={!focused} pointerEvents="box-none" style={styles.bar}>
        {filled && <ClearInput onClear={() => props.onChangeText?.('')} />}
      </View>
    </InputAccessoryView>}
  </>;
}
const styles = StyleSheet.create({
  bar: { height: size.hit, flexDirection: 'row', justifyContent: 'flex-end', alignItems: 'center', paddingHorizontal: space.md },
});
