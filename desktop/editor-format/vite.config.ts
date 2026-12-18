import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";

export default defineConfig({
  build: {
    outDir: fileURLToPath(new URL("../crates/editor/assets", import.meta.url)),
    emptyOutDir: false,
    minify: true,
    target: "es2020",
    lib: {
      entry: fileURLToPath(new URL("format.ts", import.meta.url)),
      formats: ["iife"],
      name: "minicodeNativeFormat",
      fileName: () => "native-format.js",
    },
    rollupOptions: {
      output: { inlineDynamicImports: true },
    },
  },
});
