// Browser check (Astra P11-C4): the record editor never drops a trusted
// custom command. Edit a custom record, change its ID, restore the original
// ID and save. Usage: node edit_keeps_custom.mjs <base-url> <chromium> <password>
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");

const [base, executablePath, password] = process.argv.slice(2);
const browser = await chromium.launch({ executablePath, headless: !process.env.UD_HEADED });
const page = await browser.newPage();
page.on("dialog", (d) => d.accept());
// Editing a record needs a password (owner decision 52): sign in first.
await page.goto(`${base}/login`);
await page.fill("#password", password);
await Promise.all([page.waitForEvent("load"), page.click("button[type=submit]")]);
await page.goto(`${base}/monitoring`);
const row = page.locator("tr", { has: page.locator("div.cap", { hasText: /^demo-node$/ }) });
await row.locator("button[data-edit-record]").click();
const noteLoaded = await page.locator("#r-keep-installed").isVisible();
await page.fill("#r-id", "demo-node-copy");
const noteChanged = await page.locator("#r-keep-installed").isVisible();
await page.fill("#r-id", "demo-node");
const noteRestored = await page.locator("#r-keep-installed").isVisible();
await page.fill("#r-summary", "Edited in the browser.");
const resp = page.waitForResponse((r) => r.url().endsWith("/api/records"));
await page.locator("#record-editor button[type=submit]").click();
const r = await resp;
const sent = JSON.parse(r.request().postData());
const result = {
  status: r.status(),
  noteLoaded,
  noteChanged,
  noteRestored,
  sentInstalled: "installed" in sent.record ? sent.record.installed : "absent",
};
await browser.close();
console.log(JSON.stringify(result));
