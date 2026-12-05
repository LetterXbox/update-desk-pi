// Review P421 finding 3: entering the password again is asked in a masked
// field the owner can cancel, never a native prompt, and Enroll host key…
// is usable again when the desk never answers. Usage:
// node reauth_dialog.mjs <base-url> <chromium> <password> <host>
// The first key fetch answers that the password is needed again. Case
// `cancel`: the field is reported, captured in dark and light under
// UD_SHOTS with nothing typed, then cancelled. Case `enter`: the password
// is typed and the fetch is sent again. Case `stall`: the key fetch never
// answers. Case `stall-reauth`: the password is typed and its check never
// answers (review P422 finding 3). Each reports the dialogs Chromium raised, the requests made,
// and the button afterwards.
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");

const [base, executablePath, password, host] = process.argv.slice(2);
const browser = await chromium.launch({ executablePath, headless: !process.env.UD_HEADED });
const out = [];
for (const fault of ["cancel", "enter", "stall", "stall-reauth"]) {
  for (const colorScheme of fault === "cancel" ? ["dark", "light"] : ["dark"]) {
    const page = await browser.newPage({ colorScheme, viewport: { width: 390, height: 844 } });
    await page.goto(`${base}/login`);
    await page.fill("#password", password);
    await Promise.all([page.waitForNavigation(), page.click("button[type=submit]")]);
    await page.goto(`${base}/monitoring`);
    const dialogs = [];
    page.on("dialog", (d) => {
      dialogs.push({ type: d.type(), message: d.message() });
      d.dismiss();
    });
    let fetches = 0;
    let reauths = 0;
    await page.route(`${base}/api/reauth`, (route) => {
      reauths += 1;
      if (fault === "stall-reauth") return undefined;
      return route.continue();
    });
    await page.route(`${base}/api/hosts/${host}/enroll`, (route) => {
      fetches += 1;
      if (fault === "stall") return undefined;
      if (fetches === 1) return route.fulfill({ status: 403, contentType: "text/plain", body: "Enter your password again to continue." });
      return route.continue();
    });
    const button = page.locator(`button[data-enroll="${host}"]`);
    const label = await button.textContent();
    await button.click();
    const result = { fault, colorScheme };
    if (fault === "stall") {
      const until = Date.now() + 60000;
      while (Date.now() < until && (await button.isDisabled())) await page.waitForTimeout(500);
    } else {
      const field = page.locator("dialog[open] input[type=password]");
      try {
        await field.waitFor({ timeout: 10000 });
        result.field = {
          type: await field.getAttribute("type"),
          focused: await field.evaluate((e) => e === document.activeElement),
          ticking: await page.evaluate(() => new Promise((r) => setTimeout(() => r(true), 50))),
        };
        if (process.env.UD_SHOTS && fault === "cancel") {
          await page.screenshot({ path: `${process.env.UD_SHOTS}/reauth-dialog-${colorScheme}.png` });
        }
        if (fault === "cancel") {
          await page.locator("dialog[open] button", { hasText: "Cancel" }).click();
        } else {
          await field.fill(password);
          await page.locator("dialog[open] button[type=submit]").click();
        }
      } catch {
        result.field = null;
      }
      if (fault === "stall-reauth") {
        const until = Date.now() + 60000;
        while (Date.now() < until && (await button.isDisabled())) await page.waitForTimeout(500);
      } else {
        await page.waitForTimeout(2000);
      }
      result.openAfter = await page.locator("dialog[open]").count();
      result.leftValue = await page.evaluate(() => [...document.querySelectorAll("input[type=password]")].some((i) => i.closest("dialog") && i.value !== ""));
    }
    result.dialogs = dialogs;
    result.fetches = fetches;
    result.reauths = reauths;
    result.after = { text: await button.textContent(), disabled: await button.isDisabled(), label };
    out.push(result);
    await page.close();
  }
}
await browser.close();
console.log(JSON.stringify(out));
