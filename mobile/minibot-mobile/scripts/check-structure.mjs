import { readdirSync, readFileSync } from "node:fs";
import { join, relative } from "node:path";
import { fileURLToPath } from "node:url";
const root = fileURLToPath(new URL("..", import.meta.url));
function sources(dir) {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) =>
    entry.isDirectory()
      ? sources(join(dir, entry.name))
      : /\.[jt]sx?$/.test(entry.name) && !/\.test\./.test(entry.name)
        ? [join(dir, entry.name)]
        : [],
  );
}
const violations = [];
for (const file of [join(root, "App.tsx"), ...sources(join(root, "src"))]) {
  const text = readFileSync(file, "utf8");
  if (/from ['"]expo-blur['"]|\bBlurView\b/.test(text))
    violations.push(
      relative(root, file) + ": floating surfaces are flat; use FloatSurface and the shared float shadow, not blur",
    );
  if (/\bKeyboardAvoidingView\b|\bsetInterval\s*\(/.test(text))
    violations.push(
      file + ": use keyboard controller and owned animation lifetimes",
    );
}
if (violations.length) {
  console.error(violations.join("\n"));
  process.exit(1);
}
console.log("structure: ok");
