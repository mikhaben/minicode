import type { PluginSettingControl, PluginSettingValue, PluginsListResult } from "@minicode/protocol";
import { checkLimit, serverError } from "../../errors";
import { plugins } from "../fixtures/demo/plugins";
import type { MockDomain } from "../state";
import { writeSetting } from "./settings";

declare module "../state" {
  interface MockSlices { plugins: PluginsListResult }
}

const TEXT_SETTING_CHARS = 1024;

function fits(control: PluginSettingControl, value: PluginSettingValue) {
  switch (control.kind) {
    case "toggle": return typeof value === "boolean";
    case "select": return control.options.some(option => option.value === value);
    case "text": return typeof value === "string" && !/\p{Cc}/u.test(value) && [...value].length <= TEXT_SETTING_CHARS;
    case "unknown": return false;
  }
}

export const pluginsDomain = {
  createSlice: scenario => ({ plugins: structuredClone(scenario === "empty" ? { ...plugins, plugins: [] } : plugins) }),
  methods: {
    "plugins.settings.set": (ctx, { pluginId, settingId, value }) => {
      const path = `setting plugins.settings at value.${pluginId}`;
      const plugin = ctx.slice("plugins").plugins.find(item => item.id === pluginId && !item.problem);
      if (!plugin) throw serverError("bad_request", `${path}: no such plugin`);
      const control = plugin.settings?.find(item => item.id === settingId)?.control;
      if (!control) throw serverError("bad_request", `${path}.${settingId}: the plugin declares no setting of that id`);
      const stored = structuredClone(ctx.slice("settings").settings["plugins.settings"] ?? {});
      if (value == null) {
        const values = stored[pluginId];
        if (values) {
          delete values[settingId];
          if (Object.keys(values).length === 0) delete stored[pluginId];
        }
      } else {
        if (control.kind === "text" && typeof value === "string") checkLimit("plugin_text_setting_chars", TEXT_SETTING_CHARS, [...value].length);
        if (!fits(control, value)) throw serverError("bad_request", `${path}.${settingId}: the value doesn't fit`);
        stored[pluginId] = { ...stored[pluginId], [settingId]: value };
      }
      writeSetting(ctx, "plugins.settings", stored);
      return { ok: true };
    },
    "plugins.list": ctx => {
      const enabled = ctx.slice("settings").settings["plugins.enabled"] ?? [];
      const stored = ctx.slice("settings").settings["plugins.settings"] ?? {};
      const result = structuredClone(ctx.slice("plugins"));
      result.plugins = result.plugins.map(plugin => {
        const entry = enabled.find(item => item.id === plugin.id);
        for (const { id, control } of plugin.settings ?? []) {
          const value = stored[plugin.id]?.[id];
          if (value !== undefined && fits(control, value)) Object.assign(control, { value });
        }
        return {
          ...plugin,
          enabled: !plugin.problem && entry?.digest === plugin.digest,
          changed: !plugin.problem && entry !== undefined && entry.digest !== plugin.digest,
        };
      }).sort((left, right) => left.id < right.id ? -1 : left.id > right.id ? 1 : 0);
      return result;
    },
  },
  topics: {},
} satisfies MockDomain;
