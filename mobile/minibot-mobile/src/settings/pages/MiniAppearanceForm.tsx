import { useRef, useState, type ReactNode } from "react";
import { Pressable, Text, View, StyleSheet } from "react-native";
import Svg, { Path, Rect } from "react-native-svg";
import { FACE_COLORS, SHAPES, eyeRects } from "@minicode/minibot";
import { FaceGlyph } from "../../ui/FaceGlyph";
import { Group, Row, Field } from "../controls";
import { colors, themed } from "../../theme/tokens";
import { type } from "../../theme/type";
export type MiniAppearance = { name: string; color: string; shape: (typeof SHAPES)[number]['id']; persona: string; mind: string };
export function MiniAppearanceForm({ value: mini, personas, hero = true, keepInMind = true, nameAction, onChange }: {
  value: MiniAppearance; personas: readonly (readonly [string, string])[];
  /** The face and name field; off where the page already shows the face and asks for the name. */
  hero?: boolean;
  keepInMind?: boolean;
  /** Shown under the name field, such as the button that saves it. */
  nameAction?: ReactNode;
  onChange(patch: Partial<MiniAppearance>): void;
}) {
  const [name, setName] = useState(mini.name);
  const previous = useRef(mini.name);
  return (
    <>
      {hero ? <View style={styles.hero}>
        <FaceGlyph size={104} live shapeId={mini.shape} color={mini.color} />
        <Field
          accessibilityLabel="Name"
          value={name}
          onFocus={() => {
            previous.current = mini.name;
          }}
          onChangeText={(text) => {
            setName(text);
            if (text.trim()) {
              previous.current = text;
            }
            onChange({ name: text });
          }}
          onBlur={() => {
            if (!name.trim()) {
              setName(previous.current);
              onChange({ name: previous.current });
            }
          }}
          style={styles.name}
        />
        {nameAction}
      </View> : null}
      <Group title="Color">
        <View style={styles.swatches}>
          {FACE_COLORS.map(({ name: label, value: color }) => (
            <Pressable
              key={color}
              accessibilityRole="button"
              accessibilityLabel={label}
              accessibilityState={{ selected: mini.color === color }}
              onPress={() => onChange({ color })}
              style={[
                styles.swatch,
                { backgroundColor: color },
                mini.color === color && {
                  outlineWidth: 2.5,
                  outlineOffset: 3,
                  outlineColor: color,
                },
              ]}
            />
          ))}
        </View>
      </Group>
      <Group title="Shape">
        <View style={styles.shapes}>
          {SHAPES.map((shape) => (
            <Pressable
              key={shape.id}
              accessibilityRole="button"
              accessibilityLabel={shape.name}
              accessibilityState={{ selected: mini.shape === shape.id }}
              onPress={() =>
                onChange({ shape: shape.id })
              }
              style={[
                styles.shape,
                mini.shape === shape.id && { backgroundColor: colors.sunk2 },
              ]}
            >
              <Svg width={34} height={34} viewBox="0 0 100 100">
                <Path d={shape.d} fill={mini.color} />
                {eyeRects(shape).map((r, i) => (
                  <Rect
                    key={i}
                    x={r.x}
                    y={r.y}
                    width={r.w}
                    height={r.h}
                    rx={r.r}
                    fill={colors.faceEye}
                  />
                ))}
              </Svg>
              <Text style={styles.shapeName}>{shape.name}</Text>
            </Pressable>
          ))}
        </View>
      </Group>
      <View style={{ gap: 8 }}>
        <Text style={styles.cap}>Personality</Text>
        {personas.map(([persona, say]) => (
          <Pressable
            key={persona}
            accessibilityRole="radio"
            accessibilityLabel={persona}
            accessibilityState={{ checked: mini.persona === persona }}
            onPress={() =>
              onChange({ persona })
            }
            style={[
              styles.persona,
              mini.persona === persona && { borderColor: colors.accent },
            ]}
          >
            <Text style={type.label}>{persona}</Text>
            <Text
              style={[
                styles.say,
                mini.persona === persona && { color: colors.ink },
              ]}
            >
              {say}
            </Text>
          </Pressable>
        ))}
      </View>
      {keepInMind ? (
        <Group title="Always keep in mind">
          <Row>
            <Field
              accessibilityLabel="Always keep in mind"
              value={mini.mind}
              multiline
              onChangeText={(mind) => onChange({ mind })}
            />
          </Row>
        </Group>
      ) : null}
    </>
  );
}
const styles = themed(() => StyleSheet.create({
  hero: {
    alignItems: "center",
    gap: 10,
    paddingTop: 6,
    paddingHorizontal: 4,
    paddingBottom: 4,
  },
  name: {
    fontFamily: "Inter-Medium",
    fontSize: 36,
    lineHeight: 44,
    letterSpacing: -1.44,
    height: 64,
    textAlign: "center",
    width: "100%",
    flex: 0,
  },
  swatches: {
    flexDirection: "row",
    gap: 12,
    paddingVertical: 10,
    paddingHorizontal: 16,
  },
  swatch: { width: 44, height: 44, borderRadius: 22 },
  shapes: { flexDirection: "row", flexWrap: "wrap", padding: 10, gap: 6 },
  shape: {
    width: "18%",
    flexGrow: 1,
    alignItems: "center",
    paddingVertical: 10,
    borderRadius: 18,
    gap: 6,
  },
  shapeName: { ...type.meta, fontSize: 11 },
  cap: { ...type.meta, fontSize: 13.5, paddingHorizontal: 14 },
  persona: {
    padding: 16,
    borderRadius: 26,
    backgroundColor: colors.surface,
    gap: 12,
    borderWidth: 2,
    borderColor: "transparent",
  },
  say: {
    ...type.body,
    fontSize: 13.5,
    lineHeight: 19.17,
    color: colors.ink2,
    paddingVertical: 10,
    paddingHorizontal: 13,
    borderRadius: 18,
    borderBottomLeftRadius: 6,
    backgroundColor: colors.sunk,
  },
}));
