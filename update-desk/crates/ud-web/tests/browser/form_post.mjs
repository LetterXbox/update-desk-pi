// Browser check: turn a password on in Settings with the one-time setup
// code, then a real HTML form POST (sign out) passes the Origin and CSRF
// checks. Usage: node form_post.mjs <base-url> <chromium> <setup-code>
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");

const [base, executablePath, setupCode] = process.argv.slice(2);
const browser = await chromium.launch({ executablePath, headless: !process.env.UD_HEADED });
const page = await browser.newPage();
await page.goto(`${base}/settings`);
await page.fill("#s-code", setupCode);
await page.fill("#s-password", "browser-test-password-1");
await page.fill("#s-confirm", "browser-test-password-1");
await Promise.all([
  page.waitForEvent("load", { timeout: 15000 }),
  page.click("#s-on"),
]);
const passwordShown = await page.locator("text=A password is required to use this desk.").isVisible();
const resp = page.waitForResponse((r) => r.url().endsWith("/logout"));
await page.click("button:has-text('Sign out')");
const status = (await resp).status();
await page.waitForLoadState("load");
const result = { passwordShown, logoutStatus: status, finalPath: new URL(page.url()).pathname };
await browser.close();
console.log(JSON.stringify(result));
