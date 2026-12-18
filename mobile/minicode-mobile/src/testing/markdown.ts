import { StyleSheet } from 'react-native';
import { screen, within } from '@testing-library/react-native';
import { radius } from '../theme/type';

/**
 * Asserts that `code` shows as the chat's inline code pill, the one `markdownNodes` styles for
 * every page: a padded, rounded View on the text baseline holding 13 pt Menlo.
 */
export function expectInlineCodePill(code: string) {
  const pill = screen.getAllByTestId('inline-code').find(node => within(node).queryByText(code));
  if (!pill) throw new Error(`"${code}" is not drawn as an inline code pill`);
  expect(StyleSheet.flatten(pill.props.style)).toMatchObject({ paddingHorizontal: 6, paddingVertical: 2, borderRadius: radius.xs, transform: [{ translateY: 1.75 }] });
  expect(StyleSheet.flatten(within(pill).getByText(code).props.style)).toMatchObject({ fontFamily: 'Menlo', fontSize: 13, lineHeight: 17 });
}
