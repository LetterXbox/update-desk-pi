// Review P418: Inventory's basket and the assistant's panel never cover
// each other, and the page keeps the viewport's width. Usage:
// node inventory_basket.mjs <base-url> <chromium> <password>
// At 390, 800 and 1280 px, dark and light, with a row ticked and the
// assistant's panel closed and then open, the page is scrolled to its top,
// middle and bottom. Each case reports whether the basket is in view,
// whether its box meets the panel's, and whether each basket button and
// the panel's title bar is the topmost element at its centre. Each page
// also reports, as first loaded, whether the panel is open and whether
// Review is topmost at its centre. At the fractional widths 1099.5 and
// 700.5 px, each reports whether the panel starts open and, for each
// stylesheet rule on that boundary, whether it applies. With UD_SHOTS
// set, each case is also captured there.
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");

const [base, executablePath, password] = process.argv.slice(2);
const shots = process.env.UD_SHOTS;
const browser = await chromium.launch({ executablePath, headless: !process.env.UD_HEADED });
const out = { pages: [], cases: [] };
for (const colorScheme of ["dark", "light"]) {
  for (const [width, height] of [[390, 844], [800, 700], [1280, 700]]) {
    const context = await browser.newContext({ viewport: { width, height }, colorScheme });
    const page = await context.newPage();
    await page.goto(`${base}/login`);
    await page.fill("#password", password);
    await Promise.all([page.waitForNavigation(), page.click("button[type=submit]")]);
    await page.goto(`${base}/`);
    const onLoad = await page.evaluate(() => {
      const review = document.getElementById("basket-review");
      const r = review.getBoundingClientRect();
      const hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
      return {
        openOnLoad: document.querySelector("#assistant > details").open,
        reviewOnLoad: hit === review || review.contains(hit),
      };
    });
    const tick = page.locator("input[data-select-update]").first();
    await tick.evaluate((e) => e.click());
    out.pages.push({
      width,
      colorScheme,
      ...onLoad,
      ticked: await tick.isChecked(),
      statusInTree: await page.locator(".basket").getByRole("status").count(),
      ...(await page.evaluate(() => {
        const short = [...document.querySelectorAll("td.ver")]
          .map((td) => td.firstChild)
          .find((t) => t?.nodeType === Node.TEXT_NODE && /^\d+\.\d+\.\d+$/.test(t.textContent.trim()));
        const range = document.createRange();
        if (short) range.selectNodeContents(short);
        const basket = document.querySelector(".basket").getBoundingClientRect();
        const review = document.getElementById("basket-review").getBoundingClientRect();
        return {
          scrollWidth: document.documentElement.scrollWidth,
          clientWidth: document.documentElement.clientWidth,
          scrollHeight: document.documentElement.scrollHeight,
          innerHeight,
          shortVersionLines: short ? range.getClientRects().length : null,
          reviewInset: Math.round(basket.right - review.right),
          emptyMsgsHidden: [...document.querySelectorAll(".msg")]
            .filter((m) => m.textContent === "" && getComputedStyle(m).display === "none").length,
        };
      })),
    });
    for (const open of [false, true]) {
      await page.evaluate((o) => { document.querySelector("#assistant > details").open = o; }, open);
      for (const at of ["top", "middle", "bottom"]) {
        const c = await page.evaluate((at) => {
          const max = document.documentElement.scrollHeight - innerHeight;
          scrollTo(0, at === "top" ? 0 : at === "middle" ? Math.round(max / 2) : max);
          const box = (e) => e.getBoundingClientRect();
          const name = (e) => e ? `${e.tagName.toLowerCase()}${e.id ? `#${e.id}` : ""}${e.className ? `.${e.className}` : ""}` : null;
          const topmost = (e) => {
            const r = box(e);
            const x = r.left + r.width / 2;
            const y = r.top + r.height / 2;
            if (y < 0 || y >= innerHeight || x < 0 || x >= innerWidth) return "out of view";
            const hit = document.elementFromPoint(x, y);
            return hit === e || e.contains(hit) ? true : name(hit);
          };
          const b = box(document.querySelector(".basket"));
          const panel = document.getElementById("assistant");
          const p = box(panel);
          return {
            basketInView: b.bottom > 0 && b.top < innerHeight,
            meet: b.left < p.right && p.left < b.right && b.top < p.bottom && p.top < b.bottom,
            review: topmost(document.getElementById("basket-review")),
            updateSelected: topmost(document.querySelector("#update-selection button[type=submit]")),
            toggle: topmost(panel.querySelector("summary")),
            scrollY,
          };
        }, at);
        out.cases.push({ width, colorScheme, open, at, ...c });
        if (shots) {
          await page.screenshot({ path: `${shots}/basket-${width}-${colorScheme}-${open ? "open" : "closed"}-${at}.png` });
        }
      }
    }
    await context.close();
  }
}
// Chromium lays a window or a frame out at whole CSS pixels, while a
// browser zoom or a display scale can give a fractional width elsewhere.
// So the page's own width conditions are evaluated at a fractional width:
// the script's, through matchMedia, and the stylesheet's. A rule is of the
// wide layout when it applies at 5000 px.
out.fractional = [];
for (const colorScheme of ["dark", "light"]) {
  for (const width of [1099.5, 700.5]) {
    const context = await browser.newContext({ viewport: { width: 1280, height: 760 }, colorScheme });
    await context.addInitScript((w) => {
      const at = (q, x = w) => {
        const m = /^(not all and )?\((min|max)-width: ?(\d+(?:\.\d+)?)px\)$/.exec(q.trim());
        if (!m) return null;
        const v = m[2] === "min" ? x >= Number(m[3]) : x <= Number(m[3]);
        return m[1] ? !v : v;
      };
      const real = window.matchMedia.bind(window);
      const noop = () => {};
      window.matchMedia = (q) => {
        const v = at(q);
        if (v === null) return real(q);
        return { matches: v, media: q, onchange: null, addEventListener: noop, removeEventListener: noop, addListener: noop, removeListener: noop, dispatchEvent: () => false };
      };
      Object.defineProperty(window, "udWidthAt", { value: at });
    }, width);
    const page = await context.newPage();
    await page.goto(`${base}/login`);
    await page.fill("#password", password);
    await Promise.all([page.waitForNavigation(), page.click("button[type=submit]")]);
    await page.goto(`${base}/`);
    const boundary = width > 1000 ? [1099, 1100] : [700, 701];
    out.fractional.push({
      colorScheme,
      width,
      ...(await page.evaluate((boundary) => {
        const rules = [];
        for (const sheet of document.styleSheets) {
          for (const rule of sheet.cssRules) {
            if (!(rule instanceof CSSMediaRule)) continue;
            const text = rule.conditionText ?? rule.media.mediaText;
            if (!boundary.some((b) => text.includes(`${b}px`))) continue;
            rules.push({ text, wide: window.udWidthAt(text, 5000), matches: window.udWidthAt(text) });
          }
        }
        return {
          openOnLoad: document.querySelector("#assistant > details").open,
          rules,
          wideApplies: rules.some((r) => r.wide && r.matches),
          narrowApplies: rules.some((r) => !r.wide && r.matches),
          allEvaluated: rules.length > 0 && rules.every((r) => r.matches !== null),
        };
      }, boundary)),
    });
    await context.close();
  }
}
await browser.close();
console.log(JSON.stringify(out));
