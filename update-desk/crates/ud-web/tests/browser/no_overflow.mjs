// Browser check (Astra P13-C2): long execution contexts wrap instead of
// widening Monitoring. Usage: node no_overflow.mjs <base-url> <chromium>
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");

const [base, executablePath] = process.argv.slice(2);
const browser = await chromium.launch({ executablePath, headless: !process.env.UD_HEADED });
const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
// No password by default: the first visit opens the desk.
await page.goto(`${base}/`);
await page.goto(`${base}/monitoring`);
// Open every record card and the suggestion list so the step contexts are laid out too.
for (const d of await page.locator("details.card, #sugg-list").all()) await d.evaluate((e) => { e.open = true; });
const result = await page.evaluate(() => ({
  scrollWidth: document.documentElement.scrollWidth,
  clientWidth: document.documentElement.clientWidth,
  contexts: [...document.querySelectorAll("code.ctx")].map((c) => c.textContent.length),
}));
await browser.close();
console.log(JSON.stringify(result));
