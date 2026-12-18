import { expect, it } from "vitest";
import { DEFAULT_APPEARANCE } from "./appearance";
import { themeCssVariables } from "./css";
import { deriveTheme } from "./tokens";

it("writes one --mc variable per token, plus the desktop scales", () => {
  const tokens = deriveTheme({ ...DEFAULT_APPEARANCE, accent: "#ec4899" });
  const variables = themeCssVariables(tokens);
  expect(variables["--mc-text-secondary"]).toBe(tokens.textSecondary);
  expect(variables["--mc-on-accent"]).toBe("#000000");
  const tokenVariables = Object.keys(variables).filter((name) => !/^--mc-(radius|shadow|duration)-|^--mc-ease$/.test(name));
  expect(tokenVariables.map((name) => name.slice(5).replaceAll("-", "")).sort()).toEqual(Object.keys(tokens).map((key) => key.toLowerCase()).sort());
  for (const [key, value] of Object.entries(tokens)) expect(variables[tokenVariables.find((name) => name.slice(5).replaceAll("-", "") === key.toLowerCase())!]).toBe(value);
  expect(variables).toMatchObject({
    "--mc-radius-md": "10px",
    "--mc-radius-pill": "999px",
    "--mc-shadow-dialog": "0 24px 60px -12px rgba(0,0,0,.6)",
    "--mc-ease": "cubic-bezier(0.22, 1, 0.36, 1)",
    "--mc-duration-quick": "160ms",
    "--mc-duration-slow": "380ms",
  });
});
