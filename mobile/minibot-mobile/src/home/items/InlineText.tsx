import { Text, StyleSheet } from "react-native";
import type { Inline } from "@minicode/minibot/demo";
import { type } from "../../theme/type";
import { colors, themed } from "../../theme/tokens";
export function InlineText({ value }: { value: Inline[] }) {
  return (
    <>
      {value.map((part, index) =>
        "text" in part ? (
          part.text
        ) : "bold" in part ? (
          <Text key={index} style={styles.bold}>
            {part.bold}
          </Text>
        ) : (
          <Text key={index} style={styles.code}>
            {part.code}
          </Text>
        ),
      )}
    </>
  );
}
const styles = themed(() => StyleSheet.create({
  bold: { fontFamily: "Inter-SemiBold" },
  code: { ...type.mono, backgroundColor: colors.sunk, color: colors.ink },
}));
