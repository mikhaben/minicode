import { MOTION, RADIUS, SHADOW } from "./scales";
import type { ThemeTokens } from "./tokens";

const kebab = (name: string) => name.replace(/[A-Z]/g, (letter) => `-${letter.toLowerCase()}`);

export function themeCssVariables(tokens: ThemeTokens): Record<`--${string}`, string> {
  const variables: Record<`--${string}`, string> = {};
  for (const [key, value] of Object.entries(tokens)) variables[`--mc-${kebab(key)}`] = value;
  for (const [name, value] of Object.entries(RADIUS.desktop)) variables[`--mc-radius-${name}`] = `${value}px`;
  for (const [name, value] of Object.entries(SHADOW)) variables[`--mc-shadow-${name}`] = value;
  variables["--mc-ease"] = `cubic-bezier(${MOTION.ease.join(", ")})`;
  variables["--mc-duration-quick"] = `${MOTION.quick}ms`;
  variables["--mc-duration-base"] = `${MOTION.base}ms`;
  variables["--mc-duration-slow"] = `${MOTION.slow}ms`;
  return variables;
}
