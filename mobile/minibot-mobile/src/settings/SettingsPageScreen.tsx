import { View, Pressable, StyleSheet } from "react-native";
import type { NativeStackScreenProps } from "@react-navigation/native-stack";
import { withAgentRequest } from "@minicode/core";
import { NEW_ROUTINE_REQUEST } from "@minicode/minibot";
import { FIXTURE } from "@minicode/minibot/demo";
import type { Routes } from "../app/linking";
import { useDraft } from "../composer/drafts";
import { PageFrame } from "./PageFrame";
import { Mini } from "./pages/Mini";
import { Memory } from "./pages/Memory";
import { Routines } from "./pages/Routines";
import { Connectors } from "./pages/Connectors";
import { Plugins } from "./pages/Plugins";
import { Approvals } from "./pages/Approvals";
import { Chats } from "./pages/Chats";
import { Notifications } from "./pages/Notifications";
import { Engine } from "./pages/Engine";
import { Machines } from "./pages/Machines";
import { Devices } from "./pages/Devices";
import { Icon } from "../ui/Icon";
import { colors, shadows, themed } from "../theme/tokens";
const pages = {
  mini: Mini,
  memory: Memory,
  connectors: Connectors,
  plugins: Plugins,
  approvals: Approvals,
  chats: Chats,
  notifications: Notifications,
  engine: Engine,
  machines: Machines,
  devices: Devices,
};
export function SettingsPageScreen({
  route,
  navigation,
}: NativeStackScreenProps<Routes, "SettingsPage">) {
  const page = route.params.page;
  const title = FIXTURE.pages.flat().find(([id]) => id === page)?.[1] ?? page;
  const Page = pages[page as keyof typeof pages];
  const draft = useDraft();
  return (
    <View style={{ flex: 1 }}>
      <PageFrame title={title} hero={page === "mini"}>
        {page === "routines" ? (
          <Routines onOpen={(id) => navigation.navigate("Routine", { id })} />
        ) : Page ? (
          <Page />
        ) : null}
      </PageFrame>
      {page === "routines" ? (
        <Pressable
          accessibilityRole="button"
          accessibilityLabel="New routine"
          style={[styles.fab, shadows.float]}
          onPress={() => {
            draft.change(withAgentRequest(draft.text, NEW_ROUTINE_REQUEST));
            navigation.popTo("Home");
          }}
        >
          <Icon name="plus" size={26} color={colors.accentInk} />
        </Pressable>
      ) : null}
    </View>
  );
}
const styles = themed(() => StyleSheet.create({
  fab: {
    position: "absolute",
    right: 20,
    bottom: 34,
    width: 60,
    height: 60,
    borderRadius: 30,
    backgroundColor: colors.accent,
    alignItems: "center",
    justifyContent: "center",
  },
}));
