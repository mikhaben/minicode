import type { LinkingOptions, InitialState } from "@react-navigation/native";
import { Linking } from "react-native";
import type { Attachment, CardId, MinibotSource } from "@minicode/minibot/demo";
export type Routes = {
  Home: undefined;
  Task: { id: string };
  Cards: { card: CardId };
  Settings: undefined;
  SettingsPage: { page: string };
  Routine: { id: string };
  Photo: { images: Attachment[]; index: number; messageId: string };
};
const pages = [
  "mini",
  "memory",
  "routines",
  "connectors",
  "plugins",
  "approvals",
  "chats",
  "notifications",
  "engine",
  "machines",
  "devices",
];
export function stateFromPath(
  path: string,
  source: MinibotSource,
): InitialState {
  const [kind, raw] = path
    .split("?")[0]
    .replace(/^\/+|\/+$/g, "")
    .split("/");
  const routes: InitialState["routes"] = [{ name: "Home" }];
  let id = "";
  try {
    id = raw ? decodeURIComponent(raw) : "";
  } catch {
    return { routes, index: 0 };
  }
  if (
    kind === "task" &&
    source
      .getState()
      .tasks.some((t) => t.id === id && !t.archived && !t.deleted)
  )
    routes.push({ name: "Task", params: { id } });
  if (kind === "cards" && ["usage", "brief", "flights"].includes(id))
    routes.push({ name: "Cards", params: { card: id } });
  if (kind === "settings" && (!id || pages.includes(id))) {
    routes.push({ name: "Settings" });
    if (id) routes.push({ name: "SettingsPage", params: { page: id } });
  }
  if (
    kind === "routine" &&
    (id === "new" || source.getState().routines.some((r) => r.id === id))
  )
    routes.push(
      { name: "Settings" },
      { name: "SettingsPage", params: { page: "routines" } },
      { name: "Routine", params: { id } },
    );
  return { routes, index: routes.length - 1 };
}
export function linkingFor(source: MinibotSource): LinkingOptions<Routes> {
  return {
    prefixes: ["minibot://"],
    async getInitialURL() {
      const url = await Linking.getInitialURL();
      return url?.startsWith("minibot://dev") ? null : url;
    },
    subscribe(listener) {
      const subscription = Linking.addEventListener("url", (event) => {
        if (!event.url.startsWith("minibot://dev")) listener(event.url);
      });
      return () => subscription.remove();
    },
    getStateFromPath: (path) => stateFromPath(path, source),
  };
}
