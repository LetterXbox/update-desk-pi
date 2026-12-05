// Review P420: after Run check now or a row's Re-check, the page waits for
// the check to end through /api/status, then reloads. Usage:
// node check_wait.mjs <base-url> <chromium> <password>
// Each case answers the start with 202 and /api/status with a fault: the
// first three asks fail as a 503 (`503`), a cut-off JSON body (`json`), a
// failed connection (`net`) or an answer that never comes (`stall`), and
// the next says the check ended; every ask answers 401 (`gone`); every ask
// answers 503 (`down`). Review P421 finding 5: the start itself fails, its
// connection cut (`lost`) or its answer never arriving (`stall-start`),
// while the check runs and ends as usual. Review P422 finding 5: a gateway
// answers the start with a 504 page after the desk accepted it
// (`gateway`), or the desk itself refuses it with its JSON 503
// (`refused`). Review P423 B: a gateway's 504 whose body is JSON with an
// `error` but not the desk's `reason` (`gateway-json`) is waited on as
// well. Each case reports the notice
// shown while the page may be out of date, whether it said so before
// giving up, whether the page reloaded, how many asks and starts were
// made, and again 5 seconds later when the page gave up. With UD_SHOTS
// set, the notices are captured there.
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");

const [base, executablePath, password] = process.argv.slice(2);
const browser = await chromium.launch({ executablePath, headless: !process.env.UD_HEADED });
const cases = [
  ["run", "503"], ["run", "json"], ["run", "net"], ["run", "stall"], ["run", "gone"], ["run", "down"],
  ["recheck", "503"], ["recheck", "gone"],
  ["run", "lost"], ["run", "stall-start"], ["recheck", "lost"],
  ["run", "gateway"], ["recheck", "gateway"], ["run", "refused"],
  ["run", "gateway-json"], ["recheck", "gateway-json"], ["recheck", "refused"],
];
const out = [];
const notice = async (page) => page.evaluate(() => {
  const n = document.getElementById("check-stale");
  if (!n) return null;
  const r = n.getBoundingClientRect();
  return {
    text: n.textContent,
    role: n.getAttribute("role"),
    shown: r.width > 1 && r.height > 1 && getComputedStyle(n).visibility !== "hidden",
  };
});
for (const [entry, fault] of cases) {
  const context = await browser.newContext({ viewport: { width: 390, height: 844 } });
  const page = await context.newPage();
  await page.goto(`${base}/login`);
  await page.fill("#password", password);
  await Promise.all([page.waitForNavigation(), page.click("button[type=submit]")]);
  await page.goto(`${base}/`);
  const startFault = ["lost", "stall-start", "gateway", "gateway-json", "refused"].includes(fault);
  const dialogs = [];
  page.on("dialog", (d) => {
    dialogs.push({ type: d.type(), message: d.message() });
    d.dismiss();
  });
  let posts = 0;
  const held = [];
  const started = (route) => {
    posts += 1;
    if (fault === "lost") return route.abort("failed");
    if (fault === "stall-start") { held.push(route); return undefined; }
    if (fault === "gateway") return route.fulfill({ status: 504, contentType: "text/html", body: "<html><body>504 Gateway Time-out</body></html>" });
    if (fault === "gateway-json") return route.fulfill({ status: 504, contentType: "application/json", body: '{"error":"Gateway timeout"}' });
    if (fault === "refused") return route.fulfill({ status: 503, contentType: "application/json", body: '{"error":"Checks are not configured","reason":"checks_not_configured"}' });
    return route.fulfill({ status: 202, contentType: "application/json", body: '{"started":true}' });
  };
  await page.route(`${base}/api/checks/run`, started);
  await page.route(/\/api\/records\/[^/]+\/recheck$/, started);
  let asked = 0;
  await page.route(`${base}/api/status`, (route) => {
    asked += 1;
    const failing = !startFault && (fault === "gone" || fault === "down" || asked <= 3);
    if (!failing) {
      return route.fulfill({ status: 200, contentType: "application/json", body: '{"running":false}' });
    }
    if (fault === "503" || fault === "down") return route.fulfill({ status: 503, contentType: "text/plain", body: "busy" });
    if (fault === "json") return route.fulfill({ status: 200, contentType: "application/json", body: '{"running":' });
    if (fault === "net") return route.abort("failed");
    if (fault === "gone") return route.fulfill({ status: 401, contentType: "text/plain", body: "sign in" });
    held.push(route);
    return undefined;
  });
  const result = { entry, fault };
  const button = entry === "run" ? page.locator("#run-check") : page.locator("button[data-recheck]").first();
  result.button = await button.count();
  if (!result.button) {
    out.push(result);
    await context.close();
    continue;
  }
  const reloaded = page.waitForEvent("load", { timeout: 120000 }).then(() => true, () => false);
  await button.click();
  const stale = page.locator("#check-stale", { hasText: "may be out of date" });
  const ended = page.locator("#check-stale", { hasText: "stopped refreshing" });
  if (fault !== "gone" && !startFault) {
    try {
      await stale.waitFor({ timeout: fault === "stall" ? 60000 : 30000 });
      result.stale = await notice(page);
      if (process.env.UD_SHOTS && fault === "503") await page.screenshot({ path: `${process.env.UD_SHOTS}/check-wait-${entry}-stale.png` });
    } catch {
      result.stale = null;
    }
  }
  if (fault === "refused") {
    await page.waitForTimeout(5000);
    result.reloaded = await Promise.race([reloaded, new Promise((r) => setTimeout(() => r(false), 100))]);
  } else if (fault === "gone" || fault === "down") {
    try {
      await ended.waitFor({ timeout: 60000 });
      result.ended = await notice(page);
      if (process.env.UD_SHOTS) await page.screenshot({ path: `${process.env.UD_SHOTS}/check-wait-${entry}-${fault}-ended.png` });
      result.askedAtEnd = asked;
      await page.waitForTimeout(5000);
      result.askedLater = asked;
    } catch {
      result.ended = null;
    }
    result.reloaded = await Promise.race([reloaded, new Promise((r) => setTimeout(() => r(false), 100))]);
  } else {
    result.reloaded = await reloaded;
    result.afterReload = result.reloaded ? await notice(page) : undefined;
  }
  result.asked = asked;
  result.posts = posts;
  result.dialogs = dialogs;
  out.push(result);
  await context.close();
}
await browser.close();
console.log(JSON.stringify(out));
