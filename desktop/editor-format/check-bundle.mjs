import { readFileSync } from "node:fs";
import vm from "node:vm";

const bundle = new URL("../crates/editor/assets/native-format.js", import.meta.url);
const context = vm.createContext({});
vm.runInContext(readFileSync(bundle, "utf8"), context);
const result = await context.minicodeFormat("x.ts", "a={b:1}", 0);
if (result.kind !== "formatted" || result.text !== "a = { b: 1 };\n") {
  throw new Error(`native-format bundle check failed: ${JSON.stringify(result)}`);
}
console.log(`native-format: ok (${readFileSync(bundle).length} bytes)`);
