import { wire } from "../../wire";
import { settings as demo } from "../demo/settings";

export const settings = wire("SettingsState", {
  revision: 1,
  settings: {
    ...structuredClone(demo.settings),
    "accounts.labels": { "account:demo": "Personal account with a long descriptive label" },
    "providers.binaryPaths": { claude: "/Users/demo/development/tools/claude-code/bin/claude" },
  },
});
