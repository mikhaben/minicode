import { wire } from "../../wire";
import { settings as empty } from "../empty/settings";

export const settings = wire("SettingsState", {
  revision: 1,
  settings: {
    ...structuredClone(empty.settings),
    "models.defaults": { defaultModels: { claude: "claude:opus-5-5" }, defaultModelSettings: {} },
    "models.lastUsed": { harness: "claude", model: "claude:opus-5-5", settingsByHarness: {} },
    "accounts.labels": { "account:demo": "Personal" },
    "plugins.enabled": [{ id: "edited", digest: "0".repeat(64) }],
  },
});
