import { readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";

const require = createRequire(new URL("./package.json", import.meta.url));
const license = readFileSync(require.resolve("prettier/LICENSE"), "utf8");
const notices = readFileSync(require.resolve("prettier/THIRD-PARTY-NOTICES.md"), "utf8");
writeFileSync(new URL("../crates/editor/assets/native-format.LICENSE", import.meta.url), `${license}\n${notices}`);
