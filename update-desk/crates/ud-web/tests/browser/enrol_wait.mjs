// Review P409 observation 1 (P421 item 4d): Enroll host key… shows it is
// fetching the host's key, and an answer that fails, or never arrives as
// JSON, is said. Usage: node enrol_wait.mjs <base-url> <chromium> <password> <host>
// The key fetch is answered after 1.5 s with the case's fault: a refused
// connection (`net`), a body that is not JSON (`body`), or a 502 with an
// error (`refused`). Each case reports the button while the fetch is
// pending and after it, and the dialogs shown. With UD_SHOTS set, the
// pending button is captured there.
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");

const [base, executablePath, password, host] = process.argv.slice(2);
const browser = await chromium.launch({ executablePath, headless: !process.env.UD_HEADED });
const out = [];
for (const fault of ["net", "body", "refused"]) {
  const page = await browser.newPage();
  await page.goto(`${base}/login`);
  await page.fill("#password", password);
  await Promise.all([page.waitForNavigation(), page.click("button[type=submit]")]);
  await page.goto(`${base}/monitoring`);
  const dialogs = [];
  page.on("dialog", (d) => {
    dialogs.push({ type: d.type(), message: d.message() });
    if (d.type() === "prompt") d.accept("");
    else d.dismiss();
  });
  await page.route(`${base}/api/hosts/${host}/enroll`, async (route) => {
    await new Promise((r) => setTimeout(r, 1500));
    if (fault === "net") return route.abort("failed");
    if (fault === "body") return route.fulfill({ status: 200, contentType: "application/json", body: "{\"token\":" });
    return route.fulfill({ status: 502, contentType: "application/json", body: '{"error":"the host did not answer"}' });
  });
  const button = page.locator(`button[data-enroll="${host}"]`);
  const before = await button.textContent();
  await button.click();
  await page.waitForTimeout(500);
  const pending = { text: await button.textContent(), disabled: await button.isDisabled() };
  if (process.env.UD_SHOTS && fault === "net") await button.screenshot({ path: `${process.env.UD_SHOTS}/enrol-fetching.png` });
  await page.waitForTimeout(3000);
  const after = { text: await button.textContent(), disabled: await button.isDisabled() };
  out.push({ fault, before, pending, after, dialogs });
  await page.close();
}
await browser.close();
console.log(JSON.stringify(out));
