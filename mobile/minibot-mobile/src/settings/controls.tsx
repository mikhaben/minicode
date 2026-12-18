import { Children, isValidElement, type ReactNode } from "react";
import {
  Pressable,
  Text,
  TextInput,
  View,
  StyleSheet,
  type TextInputProps,
} from "react-native";
import { modals } from "../modals/modals";
import { Icon, type IconName } from "../ui/Icon";
import { Switch } from "../ui/Switch";
import { type } from "../theme/type";
import { colors, themed } from "../theme/tokens";
/** A section label above a group or a list that isn't a Group. */
export function Caption({ children }: { children: ReactNode }) {
  return <Text style={styles.cap}>{children}</Text>;
}
export function Group({
  title,
  children,
}: {
  title?: string;
  children: ReactNode;
}) {
  return (
    <View style={styles.group}>
      {title ? <Text style={styles.cap}>{title}</Text> : null}
      <View style={styles.cells}>
        {Children.toArray(children)
          .filter(Boolean)
          .map((child, index) => (
            <View key={isValidElement(child) ? child.key : index}>
              {index > 0 ? <View style={styles.separator} /> : null}
              {child}
            </View>
          ))}
      </View>
    </View>
  );
}
export function Tile({ icon, color }: { icon: IconName; color?: string }) {
  return (
    <View style={[styles.tile, color ? { backgroundColor: color } : null]}>
      <Icon name={icon} size={19} color={color ? "#FFFFFF" : colors.ink} />
    </View>
  );
}
export function Row({
  title,
  sub,
  subColor,
  icon,
  color,
  end,
  onPress,
  disabled = false,
  label = title,
  children,
}: {
  title?: string;
  sub?: string;
  subColor?: string;
  icon?: IconName;
  color?: string;
  end?: ReactNode;
  onPress?: () => void;
  disabled?: boolean;
  label?: string;
  children?: ReactNode;
}) {
  const content = (
    <>
      {icon ? <Tile icon={icon} color={color} /> : null}
      {children ?? (
        <View style={styles.text}>
          <Text style={styles.title}>{title}</Text>
          {sub ? <Text style={[styles.sub, subColor ? { color: subColor } : null]}>{sub}</Text> : null}
        </View>
      )}
      {end}
    </>
  );
  return onPress ? (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={label}
      accessibilityState={{ disabled }}
      disabled={disabled}
      onPress={onPress}
      style={[styles.row, disabled && styles.rowOff]}
    >
      {content}
    </Pressable>
  ) : (
    <View style={styles.row}>{content}</View>
  );
}
export function Toggle({
  title,
  sub,
  icon,
  value,
  onChange,
}: {
  title: string;
  sub?: string;
  icon?: IconName;
  value: boolean;
  onChange(value: boolean): void;
}) {
  return (
    <Row
      title={title}
      sub={sub}
      icon={icon}
      end={<Switch label={title} value={value} onChange={onChange} />}
    />
  );
}
export function Choice({
  title,
  value,
  options,
  notes,
  onChange,
  onPick,
}: {
  title: string;
  value: string;
  options: readonly string[];
  notes?: readonly string[];
  onPick?(): Promise<string | undefined>;
  onChange(value: string): void;
}) {
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={title + ": " + value}
      style={styles.choice}
      onPress={() => {
        void (async () => {
          const result = onPick ? await onPick() : await modals.open("choice", {
            title,
            selected: value,
            options: options as string[],
            notes: notes as string[] | undefined,
          });
          if (result !== undefined) onChange(result);
        })();
      }}
    >
      <Text style={styles.choiceText}>{value}</Text>
      <Icon name="chevrons-up-down" size={14} />
    </Pressable>
  );
}
export function Time({
  title,
  value,
  onChange,
  onPick,
}: {
  title: string;
  value: string;
  onChange(value: string): void;
  onPick?(): Promise<string | undefined>;
}) {
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={title + ": " + value}
      style={styles.choice}
      onPress={() => {
        void (async () => {
          const result = onPick ? await onPick() : await modals.open("time", { title, value });
          if (result !== undefined) onChange(result);
        })();
      }}
    >
      <Text style={[styles.choiceText, styles.num]}>{value}</Text>
    </Pressable>
  );
}
export function Radio({
  title,
  sub,
  icon,
  color,
  selected,
  onPress,
}: {
  title: string;
  sub?: string;
  icon?: IconName;
  color?: string;
  selected: boolean;
  onPress(): void;
}) {
  return (
    <Pressable
      accessibilityRole="radio"
      accessibilityLabel={title}
      accessibilityState={{ checked: selected }}
      style={styles.row}
      onPress={onPress}
    >
      {icon ? <Tile icon={icon} color={color} /> : null}
      <View style={styles.text}>
        <Text style={styles.title}>{title}</Text>
        {sub ? <Text style={styles.sub}>{sub}</Text> : null}
      </View>
      <View style={[styles.radio, selected && styles.checked]}>
        {selected ? (
          <Icon name="check" size={16} color={colors.accentInk} />
        ) : null}
      </View>
    </Pressable>
  );
}
export function Field(props: TextInputProps) {
  return (
    <TextInput
      {...props}
      placeholderTextColor={colors.ink3}
      style={[styles.input, props.multiline && styles.textarea, props.style]}
    />
  );
}
export function IconButton({
  label,
  icon,
  onPress,
}: {
  label: string;
  icon: IconName;
  onPress(): void;
}) {
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={label}
      onPress={() => {
        onPress();
      }}
      style={styles.iconButton}
    >
      <Icon name={icon} size={16} />
    </Pressable>
  );
}
/** night.css .acct: a label with its reset or detail, the used share, and a meter below. `used` absent shows an empty meter and a dash. */
export function UsageMeter({ title, sub, used }: { title: string; sub?: string; used?: number }) {
  const share = used === undefined ? undefined : Math.min(100, Math.max(0, used));
  return (
    <View accessible accessibilityLabel={`${title}, ${share === undefined ? "usage unknown" : `${Math.round(share)}% used`}`} style={styles.usage}>
      <View style={styles.usageHead}>
        <View style={styles.text}>
          <Text numberOfLines={2} style={styles.title}>{title}</Text>
          {sub ? <Text style={styles.sub}>{sub}</Text> : null}
        </View>
        <Text style={[styles.pct, styles.num]}>{share === undefined ? "—" : `${Math.round(share)}%`}</Text>
      </View>
      <View style={settingsStyles.meter}>
        {share === undefined ? null : <View style={[settingsStyles.fill, { width: `${share}%`, backgroundColor: share >= 90 ? colors.attn : colors.chart }]} />}
      </View>
    </View>
  );
}
export const settingsStyles = themed(() => StyleSheet.create({
  actions: {
    flexDirection: "row",
    gap: 8,
    flexWrap: "wrap",
    alignItems: "center",
  },
  error: { ...type.body, fontSize: 13, color: colors.attn },
  empty: {
    ...type.body,
    color: colors.ink3,
    textAlign: "center",
    padding: 22,
    fontSize: 14,
  },
  meter: {
    height: 10,
    borderRadius: 999,
    backgroundColor: colors.chart2,
    overflow: "hidden",
  },
  fill: { height: "100%", borderRadius: 999, backgroundColor: colors.chart },
}));
const styles = themed(() => StyleSheet.create({
  group: { gap: 8 },
  cap: { ...type.meta, fontSize: 13.5, paddingHorizontal: 14 },
  cells: {
    borderRadius: 26,
    backgroundColor: colors.surface,
    overflow: "hidden",
  },
  separator: { height: 1, marginHorizontal: 16, backgroundColor: colors.line },
  row: {
    minHeight: 60,
    paddingVertical: 9,
    paddingHorizontal: 14,
    gap: 12,
    flexDirection: "row",
    alignItems: "center",
  },
  rowOff: { opacity: 0.45 },
  tile: {
    width: 40,
    height: 40,
    borderRadius: 13,
    backgroundColor: colors.sunk,
    alignItems: "center",
    justifyContent: "center",
  },
  text: { flex: 1, minWidth: 0, gap: 2 },
  title: { ...type.label, fontFamily: "Inter-Medium", fontSize: 15 },
  sub: { ...type.body, color: colors.ink3, fontSize: 13, lineHeight: 18.85 },
  choice: {
    height: 34,
    paddingLeft: 14,
    paddingRight: 12,
    borderRadius: 999,
    backgroundColor: colors.sunk,
    flexDirection: "row",
    gap: 6,
    alignItems: "center",
  },
  choiceText: { ...type.label, fontFamily: "Inter-Medium", fontSize: 13.5 },
  num: {
    fontFamily: "Inter-Regular",
    letterSpacing: -0.27,
    fontVariant: ["tabular-nums"],
  },
  radio: {
    width: 26,
    height: 26,
    borderRadius: 13,
    borderWidth: 1.5,
    borderColor: colors.line2,
    alignItems: "center",
    justifyContent: "center",
  },
  checked: { backgroundColor: colors.accent, borderColor: colors.accent },
  // iOS puts a single-line TextInput's extra lineHeight above the text, so body's 22.5 would sit the value 4pt below a row title; only multiline fields take it.
  input: { fontFamily: type.body.fontFamily, fontSize: type.body.fontSize, color: type.body.color, flex: 1, minWidth: 0, height: 40, padding: 0 },
  textarea: { height: 100, paddingVertical: 4, lineHeight: type.body.lineHeight, textAlignVertical: "top" },
  usage: { flex: 1, gap: 9, paddingVertical: 4 },
  usageHead: { flexDirection: "row", alignItems: "center", gap: 12 },
  pct: { ...type.body, fontSize: 15, minWidth: 44, textAlign: "right" },
  iconButton: {
    width: 36,
    height: 36,
    borderRadius: 999,
    alignItems: "center",
    justifyContent: "center",
  },
}));
