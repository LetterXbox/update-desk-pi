// Review P409 Major 5: a batch page opened while its item is starting
// follows the item without a reload. Usage:
// node batch_refresh.mjs <base-url> <chromium> <batch> <item> <password> [fault]
// Prints "opened" once the page shows the item starting, then waits for
// the item's Stop, and prints the result as JSON. With a fault (review
// P410 Major 5), the page's next three refreshes fail, as a 503 (`503`) or
// as a body cut off after its headers (`body`); the page must say it may be
// out of date, keep trying, and follow the item once a refresh succeeds.
// With `gone` (review P412) every refresh answers 404: the page must say
// it stopped refreshing, and ask nothing more in the next 5 seconds. With
// `stall` (review P416) the next three bodies never finish after their
// headers: each refresh must give up, and the page say it may be out of
// date, then follow the item once a refresh succeeds.
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");

const [base, executablePath, batch, item, password, fault = "none"] = process.argv.slice(2);
const browser = await chromium.launch({ executablePath, headless: !process.env.UD_HEADED });
const page = await browser.newPage({ viewport: { width: 390, height: 844 } });
await page.goto(`${base}/login`);
await page.fill("#password", password);
await Promise.all([page.waitForNavigation(), page.click("button[type=submit]")]);
await page.goto(`${base}/batches/${batch}`);
const state = `td[data-item="${item}"] .item-state`;
const stop = `form[action="/batches/${batch}/items/${item}/stop"] button`;
const startedAs = await page.locator(state).textContent();
const stopAtOpen = await page.locator(stop).count();
await page.locator(`form[action="/batches/${batch}/stop"] button`).focus();
let failed = 0;
const pageUrl = `${base}/batches/${batch}`;
const failing = (route) => {
  if (failed >= 3) return route.continue();
  failed += 1;
  return route.fulfill({ status: 503, contentType: "text/plain", body: "busy" });
};
if (fault === "503") await page.route(pageUrl, failing);
if (fault === "gone") {
  await page.route(pageUrl, (route) => {
    failed += 1;
    return route.fulfill({ status: 404, contentType: "text/plain", body: "gone" });
  });
}
if (fault === "stall") {
  await page.evaluate(() => {
    const text = Response.prototype.text;
    let stalled = 3;
    Response.prototype.text = function () {
      if (stalled > 0) {
        stalled -= 1;
        return new Promise(() => {});
      }
      return text.call(this);
    };
  });
}
if (fault === "body") {
  await page.evaluate(() => {
    const text = Response.prototype.text;
    let cut = 3;
    Response.prototype.text = function () {
      if (cut > 0) {
        cut -= 1;
        return Promise.reject(new TypeError("the body was cut off"));
      }
      return text.call(this);
    };
  });
}
console.log("opened");
const result = {};
if (fault !== "none") {
  const notice = page.locator("#batch-status", {
    hasText: fault === "gone" ? "stopped refreshing" : "may be out of date",
  });
  await notice.waitFor({ timeout: fault === "stall" ? 90000 : 30000 });
  result.stale = await notice.textContent();
  result.staleBox = await notice.boundingBox();
  result.staleStateShown = await page.locator(state).textContent();
  result.staleScrollWidth = await page.evaluate(() => document.documentElement.scrollWidth);
  result.staleClientWidth = await page.evaluate(() => document.documentElement.clientWidth);
}
if (fault === "gone") {
  await page.waitForTimeout(5000);
  result.failed = failed;
  result.startedAs = startedAs;
  result.stopAtOpen = stopAtOpen;
  await browser.close();
  console.log(JSON.stringify(result));
  process.exit(0);
}
await page.locator(stop).waitFor({ timeout: 60000 });
Object.assign(result, await page.evaluate(() => ({
  focused: document.activeElement?.closest("form")?.getAttribute("action") ?? null,
  status: document.querySelector("[role=status]")?.textContent ?? null,
  statusShown: (() => {
    const s = document.getElementById("batch-status");
    return !!s && s.offsetWidth > 1 && s.offsetHeight > 1;
  })(),
  scrollWidth: document.documentElement.scrollWidth,
  clientWidth: document.documentElement.clientWidth,
})));
result.startedAs = startedAs;
result.stopAtOpen = stopAtOpen;
result.failed = failed;
result.runningAs = await page.locator(state).textContent();
await Promise.all([page.waitForNavigation(), page.locator(stop).click()]);
result.afterStop = await page.locator(state).textContent();
await browser.close();
console.log(JSON.stringify(result));
