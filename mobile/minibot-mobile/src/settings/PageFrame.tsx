import { useState, type ReactNode } from "react";
import { ScrollView, View } from "react-native";
import { useMinibot } from "@minicode/minibot/demoReact";
import { Face } from "../ui/Face";
import { PreviewTag } from "../ui/PreviewTag";
import { PageHeader, usePageInsets } from "./PageHeader";
import { settingsBody } from "./SettingsScreen";
export function PageFrame({
  title,
  hero = false,
  children,
}: {
  title: string;
  hero?: boolean;
  children: ReactNode;
}) {
  const preview = useMinibot(state => state.preview), name = useMinibot(state => state.mini.name);
  const insets = usePageInsets();
  const [scrolled, setScrolled] = useState(false);
  return (
    <View style={{ flex: 1 }}>
      <ScrollView
        testID="settings-scroll"
        keyboardDismissMode="on-drag"
        keyboardShouldPersistTaps="handled"
        contentContainerStyle={[settingsBody, { paddingTop: insets.top, paddingBottom: insets.bottom + 80 }]}
        scrollIndicatorInsets={{ top: insets.band }}
        onScroll={(e) => setScrolled(e.nativeEvent.contentOffset.y > 96)}
        scrollEventThrottle={16}
      >
        <PreviewTag message={preview.message} />
        {children}
      </ScrollView>
      <PageHeader title={hero ? name : title} face={hero ? <Face size={28} /> : undefined} scrolled={scrolled} />
    </View>
  );
}
