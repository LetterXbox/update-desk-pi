// Review P421 findings 4 and 6: the discovery panel keeps following a
// running session through reads that stall or answer with a body that is
// not JSON, and a session that ends on its own leaves focus where the
// owner had it. Usage: node disc_follow.mjs <base-url> <chromium> <password> <host> <session>
// Case `faults`: after the open read, the next read stalls and the two
// after it answer 200 with an HTML body, then reads go through. It
// reports the page's uncaught errors, whether the stale notice was shown
// after the third failure and hidden after a read went through, and how
// many reads were made. Case `focus`: with focus on the session's Open
// button, the next read says the session ended; it reports the focused
// element's label once the list is read again.
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");

const [base, executablePath, password, host, session] = process.argv.slice(2);
const browser = await chromium.launch({ executablePath, headless: !process.env.UD_HEADED });
const out = {};
const open = async (page) => {
  await page.goto(`${base}/login`);
  await page.fill("#password", password);
  await Promise.all([page.waitForNavigation(), page.click("button[type=submit]")]);
  await page.goto(`${base}/monitoring`);
  await page.selectOption("#disc-host", host);
  const b = page.locator(`button[aria-label="Open session ${session}"]`);
  await b.waitFor({ timeout: 15000 });
  return b;
};
const stale = (page) => page.evaluate(() => {
  const n = document.getElementById("disc-stale");
  return !!n && !n.hidden && n.textContent.includes("may be out of date");
});
{
  const page = await browser.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  const b = await open(page);
  let reads = 0;
  await page.route(`${base}/api/discovery/sessions/${session}`, async (route) => {
    if (route.request().method() !== "GET") return route.continue();
    reads += 1;
    if (reads === 2) return undefined;
    if (reads === 3 || reads === 4) return route.fulfill({ status: 200, contentType: "text/html", body: "<html><body>sign in</body></html>" });
    return route.continue();
  });
  await b.click();
  let shown = false;
  const until = Date.now() + 70000;
  while (Date.now() < until && !shown) {
    await page.waitForTimeout(500);
    shown = await stale(page);
  }
  const readsAtStale = reads;
  let hidden = false;
  const until2 = Date.now() + 45000;
  while (shown && Date.now() < until2 && !hidden) {
    await page.waitForTimeout(500);
    hidden = !(await stale(page));
  }
  out.faults = { errors, shown, readsAtStale, hidden, reads };
  await page.close();
}
{
  const page = await browser.newPage();
  const b = await open(page);
  let reads = 0;
  let relisted = 0;
  await page.route(`${base}/api/discovery/hosts/${host}/sessions`, (route) => {
    relisted += 1;
    return route.continue();
  });
  await page.route(`${base}/api/discovery/sessions/${session}`, async (route) => {
    if (route.request().method() !== "GET") return route.continue();
    reads += 1;
    if (reads < 2) return route.continue();
    const r = await route.fetch();
    const j = await r.json();
    return route.fulfill({ response: r, json: { ...j, ended: true } });
  });
  await b.click();
  await page.waitForTimeout(500);
  const listedBefore = relisted;
  await page.focus(`button[aria-label="Open session ${session}"]`);
  const until = Date.now() + 15000;
  while (Date.now() < until && relisted === listedBefore) await page.waitForTimeout(200);
  await page.waitForTimeout(500);
  out.focus = {
    relisted: relisted > listedBefore,
    focused: await page.evaluate(() => document.activeElement?.getAttribute("aria-label") ?? document.activeElement?.tagName),
  };
  await page.close();
}
await browser.close();
console.log(JSON.stringify(out));
