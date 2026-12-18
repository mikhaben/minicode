import { useState } from "react";
import { Pressable, ScrollView, Text, View, StyleSheet } from "react-native";
import type { NativeStackScreenProps } from "@react-navigation/native-stack";
import { FIXTURE, settingsSummary } from "@minicode/minibot/demo";
import { useMinibot } from "@minicode/minibot/demoReact";
import type { Routes } from "../app/linking";
import { PageHeader, usePageInsets } from "./PageHeader";
import { Group, Row } from "./controls";
import { Face } from "../ui/Face";
import { Icon, type IconName } from "../ui/Icon";
import { type } from "../theme/type";
import { colors, themed } from "../theme/tokens";
export function SettingsScreen({
  navigation,
}: NativeStackScreenProps<Routes, "Settings">) {
  const state = useMinibot((s) => s);
  const summary = settingsSummary(state);
  const [scrolled, setScrolled] = useState(false);
  const insets = usePageInsets();
  return (
    <View style={{ flex: 1 }}>
      <ScrollView
        contentContainerStyle={[styles.body, { paddingTop: insets.top, paddingBottom: insets.bottom + 80 }]}
        scrollIndicatorInsets={{ top: insets.band }}
        onScroll={(e) => setScrolled(e.nativeEvent.contentOffset.y > 96)}
        scrollEventThrottle={16}
      >
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={"Customize " + state.mini.name}
          onPress={() => navigation.navigate("SettingsPage", { page: "mini" })}
          style={styles.hero}
        >
          <Face size={60} live />
          <View style={{ flex: 1, gap: 3 }}>
            <Text style={styles.name}>{state.mini.name}</Text>
            <Text style={styles.detail}>
              {state.mini.persona + " · " + state.engine.model}
            </Text>
          </View>
          <Icon name="chevron-right" />
        </Pressable>
        {FIXTURE.pages.map((group, index) => (
          <Group key={index}>
            {group
              .filter(([id]) => id !== "mini")
              .map(([id, title, icon]) => (
                <Row
                  key={id}
                  title={title}
                  icon={icon as IconName}
                  onPress={() =>
                    navigation.navigate("SettingsPage", { page: id })
                  }
                  end={
                    <View style={styles.end}>
                      {id === "memory" && state.memory.suggestion ? (
                        <View
                          testID="memory-suggestion-dot"
                          style={styles.dot}
                        />
                      ) : null}
                      <Text style={styles.value}>
                        {summary[id as keyof typeof summary] ?? ""}
                      </Text>
                      <Icon name="chevron-right" size={14} />
                    </View>
                  }
                />
              ))}
          </Group>
        ))}
      </ScrollView>
      <PageHeader title={state.mini.name} face={<Face size={28} />} scrolled={scrolled} />
    </View>
  );
}
export const settingsBody = {
  paddingTop: 112,
  paddingHorizontal: 14,
  paddingBottom: 120,
  gap: 22,
} as const;
const styles = themed(() => StyleSheet.create({
  body: settingsBody,
  hero: {
    flexDirection: "row",
    alignItems: "center",
    gap: 16,
    paddingLeft: 16,
    paddingRight: 18,
    paddingVertical: 16,
    borderRadius: 30,
    backgroundColor: colors.surface,
  },
  name: { ...type.title, fontSize: 26, lineHeight: 27.3, letterSpacing: -0.91 },
  detail: { ...type.body, fontSize: 13.5, color: colors.ink3 },
  end: { flexDirection: "row", alignItems: "center", gap: 10 },
  value: { ...type.body, fontSize: 14, color: colors.ink3 },
  dot: { width: 8, height: 8, borderRadius: 4, backgroundColor: colors.accent },
}));
