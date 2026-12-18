import { writeFileSync } from "node:fs";
import { webkit } from "playwright";
const browser = await webkit.launch();
const page = await browser.newPage();
await page.setContent("<body></body>");
const names = await page.evaluate(() => {
  const { style } = document.body, names = [], seen = new Set();
  for (let prop in style) if (prop != "cssText" && prop != "cssFloat" && typeof style[prop] == "string") {
    if (/[A-Z]/.test(prop)) prop = prop.replace(/[A-Z]/g, ch => "-" + ch.toLowerCase());
    if (!seen.has(prop)) { names.push(prop); seen.add(prop); }
  }
  return names.sort();
});
await browser.close();
writeFileSync(process.argv[2], JSON.stringify(names));
