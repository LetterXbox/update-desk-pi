// Review P416 (browser observation; P421 item 4b): Save scope reloads the
// page and then says it saved. Usage:
// node scope_saved.mjs <base-url> <chromium> <password>
// Prints the scope form's message after the save, and again after a
// further reload, as JSON. With UD_SHOTS set, the form is captured there.
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");

const [base, executablePath, password] = process.argv.slice(2);
const browser = await chromium.launch({ executablePath, headless: !process.env.UD_HEADED });
const page = await browser.newPage({ viewport: { width: 390, height: 844 } });
await page.goto(`${base}/login`);
await page.fill("#password", password);
await Promise.all([page.waitForNavigation(), page.click("button[type=submit]")]);
await page.goto(`${base}/monitoring`);
const form = 'form[data-api="/api/scope"]';
await Promise.all([page.waitForEvent("load", { timeout: 15000 }), page.click(`${form} button[type=submit]`)]);
const message = async () => page.evaluate((f) => {
  const m = document.querySelector(`${f} .msg`);
  const r = m?.getBoundingClientRect();
  return { text: m?.textContent ?? null, role: m?.getAttribute("role") ?? null, shown: !!r && r.width > 1 && r.height > 1 };
}, form);
const afterSave = await message();
if (process.env.UD_SHOTS) await page.locator(form).screenshot({ path: `${process.env.UD_SHOTS}/scope-saved.png` });
await page.reload();
const afterReload = await message();
await browser.close();
console.log(JSON.stringify({ afterSave, afterReload }));
