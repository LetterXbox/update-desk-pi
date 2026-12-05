// Update Desk owner UI. No framework, no inline handlers (CSP script-src 'self').
"use strict";

// Review P421 finding 3: the password asked again before an action is typed
// in a masked field of the page, which the owner can cancel, never in a
// native prompt that shows it and stops the page. Resolves to the password,
// or null when cancelled; the field keeps no value after it closes.
const askPassword = (() => {
  let asking = null;
  return (message) => {
    if (asking) return asking;
    const opener = document.activeElement;
    const d = document.createElement("dialog");
    d.className = "reauth";
    const form = document.createElement("form");
    form.method = "dialog";
    const label = document.createElement("label");
    label.htmlFor = "reauth-password";
    label.textContent = message;
    const input = document.createElement("input");
    input.type = "password";
    input.id = "reauth-password";
    input.autocomplete = "current-password";
    input.required = true;
    const row = document.createElement("div");
    row.className = "row";
    const go = document.createElement("button");
    go.type = "submit";
    go.value = "go";
    go.textContent = "Continue";
    const cancel = document.createElement("button");
    cancel.type = "button";
    cancel.textContent = "Cancel";
    cancel.addEventListener("click", () => d.close(""));
    row.append(go, cancel);
    form.append(label, input, row);
    d.append(form);
    document.body.append(d);
    asking = new Promise((resolve) => {
      d.addEventListener("close", () => {
        const password = d.returnValue === "go" ? input.value : "";
        input.value = "";
        d.remove();
        asking = null;
        if (opener instanceof HTMLElement && opener.isConnected) opener.focus();
        resolve(password || null);
      }, { once: true });
    });
    d.showModal();
    input.focus();
    return asking;
  };
})();
(() => {
  const csrf = document.querySelector('meta[name="ud-csrf"]')?.content;
  const btn = document.getElementById("run-check");
  if (!btn || !csrf) return;
  const STALE = "This page could not be refreshed, so it may be out of date. Trying again…";
  const ENDED = "This page stopped refreshing, so it may be out of date. Reload it.";
  const notice = (text) => {
    let n = document.getElementById("check-stale");
    if (!text) { n?.remove(); return; }
    if (!n) {
      n = document.createElement("p");
      n.id = "check-stale";
      n.className = "status bad";
      n.setAttribute("role", "alert");
      document.querySelector("main")?.prepend(n);
    }
    n.textContent = text;
  };
  const DEADLINE = 10000;
  const GIVE_UP = 6;
  let waiting = false;
  const ask = async () => {
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), DEADLINE);
    try {
      const r = await fetch("/api/status", { credentials: "same-origin", cache: "no-store", signal: controller.signal });
      if (r.redirected || (r.status >= 400 && r.status < 500)) return null;
      if (!r.ok) throw new Error(`HTTP ${r.status}`);
      const s = await r.json();
      if (typeof s?.running !== "boolean") throw new Error("no check state");
      return s.running;
    } finally {
      clearTimeout(timer);
    }
  };
  const waitForCheck = async () => {
    if (waiting) return;
    waiting = true;
    let failures = 0;
    try {
      for (;;) {
        await new Promise((r) => setTimeout(r, failures ? Math.min(1000 * 2 ** (failures - 1), 15000) : 2000));
        let running;
        try {
          running = await ask();
        } catch {
          failures += 1;
          if (failures >= GIVE_UP) { notice(ENDED); return; }
          if (failures >= 3) notice(STALE);
          continue;
        }
        if (running === null) { notice(ENDED); return; }
        if (!running) { location.reload(); return; }
        if (failures >= 3) notice(null);
        failures = 0;
      }
    } finally {
      waiting = false;
    }
  };
  // Review P421 finding 5: a start's answer, its body included, must arrive
  // within DEADLINE; `null` when it did not, or when a 502, 503 or 504 is
  // not the desk's own refusal (review P422 finding 5): a gateway answered
  // in the desk's place, and the start may have reached the desk, so the
  // page is not sent again but waits through the status. The desk's
  // refusal names its `reason` (review P423 B).
  const parsed = (text) => {
    try { return JSON.parse(text) || {}; } catch { return {}; }
  };
  const said = (text) => parsed(text).error;
  const start = async (path) => {
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), DEADLINE);
    try {
      const r = await fetch(path, {
        method: "POST",
        credentials: "same-origin",
        headers: { "Content-Type": "application/json", "X-UD-CSRF": csrf },
        body: "{}",
        signal: controller.signal,
      });
      const text = await r.text();
      if ([502, 503, 504].includes(r.status) && parsed(text).reason !== "checks_not_configured") return null;
      return { status: r.status, text };
    } catch {
      return null;
    } finally {
      clearTimeout(timer);
    }
  };
  if (btn.disabled) waitForCheck();
  btn.addEventListener("click", async () => {
    btn.disabled = true;
    btn.textContent = "Check running…";
    const r = await start("/api/checks/run");
    if (!r || r.status === 202 || r.status === 409) { waitForCheck(); return; }
    btn.textContent = "Run check now";
    btn.disabled = false;
    alert(said(r.text) || r.text);
  });
  // A version-2 row's Re-check (PLAN Task 27b part 2): re-checks that card
  // alone, then reloads when the check ends, as Run check now does. Review
  // P200-C2: a 409 waits only when its `reason` says a check is running;
  // any other refusal (the record left the saved scope) is shown on the row.
  for (const b of document.querySelectorAll("button[data-recheck]")) {
    b.addEventListener("click", async () => {
      b.disabled = true;
      b.textContent = "Re-checking…";
      const r = await start(`/api/records/${encodeURIComponent(b.dataset.recheck)}/recheck`);
      const text = r?.text ?? "";
      let v = {};
      try { v = JSON.parse(text) || {}; } catch { v = {}; }
      if (!r || r.status === 202 || (r.status === 409 && v.reason === "check_running")) {
        btn.disabled = true;
        btn.textContent = "Check running…";
        waitForCheck();
        return;
      }
      b.textContent = "Re-check";
      if (r.status === 409) {
        const msg = b.parentElement.querySelector("[data-recheck-msg]");
        if (msg) { msg.textContent = v.error || text; return; }
      }
      b.disabled = false;
      alert(v.error || text);
    });
  }
})();

// --- Restore from a Not working row (PLAN Task 33 Batch 3) -------------------
// With the owner's confirmation and recent authentication; the run's restore
// then shows on its batch's page.
(() => {
  const csrf = document.querySelector('meta[name="ud-csrf"]')?.content;
  if (!csrf) return;
  for (const box of document.querySelectorAll("[data-row-restore]")) {
    const go = box.querySelector("[data-row-restore-go]");
    const attest = box.querySelector("[data-row-restore-attest]");
    const msg = box.querySelector("[data-row-restore-msg]");
    go.addEventListener("click", async () => {
      if (!attest.checked) {
        msg.textContent = "Tick the confirmation first.";
        return;
      }
      go.disabled = true;
      const path = `/api/records/${encodeURIComponent(box.dataset.rowRestore)}/restore`;
      const send = () => fetch(path, {
        method: "POST",
        credentials: "same-origin",
        headers: { "Content-Type": "application/json", "X-UD-CSRF": csrf },
        body: JSON.stringify({ attested: true, offer: JSON.parse(box.dataset.rowOffer || "null") }),
      });
      let r = await send();
      if (r.status === 403 && (await r.clone().text()).startsWith("Enter your password again")) {
        const password = await askPassword("Enter your password to continue:");
        if (password) {
          const a = await fetch("/api/reauth", {
            method: "POST",
            credentials: "same-origin",
            headers: { "Content-Type": "application/json", "X-UD-CSRF": csrf },
            body: JSON.stringify({ password }),
          });
          if (a.ok) r = await send();
        }
      }
      const t = await r.text();
      let j = null;
      try { j = JSON.parse(t); } catch (_) { /* not JSON */ }
      if (r.ok) {
        msg.textContent = "Restore started; its run shows on the batch's page.";
        return;
      }
      go.disabled = false;
      msg.textContent = (j && j.error) || t || `HTTP ${r.status}`;
    });
  }
})();

// --- Update selection (DESIGN 14.1 item 1; PLAN Task 27b part 2) -------------
// The ticked rows join one form; its Update is the click, with no further
// prompt. Rows without an Update control have no box to tick.
(() => {
  const form = document.getElementById("update-selection");
  if (!form) return;
  const boxes = [...document.querySelectorAll('input[data-select-update][form="update-selection"]')];
  const count = document.getElementById("selection-count");
  const button = form.querySelector('button[type="submit"]');
  const max = Number(form.dataset.max);
  const update = () => {
    const n = boxes.filter((b) => b.checked).length;
    count.textContent = n === 0
      ? `Tick rows that offer Update to update them in one click (at most ${max}).`
      : `${n} ticked for Update${n >= max ? `: the most one click holds` : ""}.`;
    button.textContent = n === 0 ? "Update selected" : `Update ${n} selected`;
    button.disabled = n === 0;
    for (const b of boxes) if (!b.checked) b.disabled = n >= max;
  };
  boxes.forEach((b) => b.addEventListener("change", update));
  form.addEventListener("submit", () => { setTimeout(() => { button.disabled = true; }, 0); });
  window.addEventListener("pageshow", update);
  update();
})();

// --- Monitoring editors ------------------------------------------------------
(() => {
  const csrf = document.querySelector('meta[name="ud-csrf"]')?.content;
  if (!csrf) return;

  // With `deadline` (ms), each request, the password check included, and
  // its answer's body must arrive in time, or it rejects with an
  // AbortError; the password asked meanwhile is not timed.
  async function post(path, body, deadline) {
    const send = async (to, data) => {
      const controller = new AbortController();
      const timer = deadline ? setTimeout(() => controller.abort(), deadline) : null;
      try {
        const r = await fetch(to, {
          method: "POST",
          credentials: "same-origin",
          headers: { "Content-Type": "application/json", "X-UD-CSRF": csrf },
          body: JSON.stringify(data),
          signal: controller.signal,
        });
        if (!deadline) return r;
        const text = await r.text();
        return new Response(text || null, { status: r.status, statusText: r.statusText, headers: r.headers });
      } finally {
        clearTimeout(timer);
      }
    };
    let r = await send(path, body);
    if (r.status === 403) {
      const text = await r.clone().text();
      if (text.startsWith("Enter your password again")) {
        const password = await askPassword("Enter your password to continue:");
        if (!password) return r;
        const a = await send("/api/reauth", { password });
        if (!a.ok) return a;
        r = await send(path, body);
      }
    }
    return r;
  }

  async function errorText(r) {
    const t = await r.text();
    try { return JSON.parse(t).error || t; } catch { return t; }
  }

  function setPath(obj, path, value) {
    const parts = path.split(".");
    let o = obj;
    for (const p of parts.slice(0, -1)) o = o[p] ??= {};
    o[parts[parts.length - 1]] = value;
  }

  function formBody(form) {
    const shape = form.dataset.shape;
    const body = {};
    for (const el of form.elements) {
      if (!el.name) continue;
      let v;
      if (el.type === "checkbox") v = el.checked;
      else if (el.hasAttribute("data-bool")) v = el.value === "true";
      else if (el.hasAttribute("data-lines")) v = el.value.split("\n").map((s) => s.trim()).filter(Boolean);
      else if (el.type === "number") { if (el.value === "") continue; v = Number(el.value); }
      else { if (el.value === "") continue; v = el.value; }
      setPath(body, el.name, v);
    }
    const rev = Number(form.dataset.rev);
    if (shape === "record") {
      // "none" and cleared fields are explicit removals (null), not
      // "leave unchanged".
      if (keepInstalled(form)) delete body.installed;
      else if (!body.installed || !body.installed.template) body.installed = null;
      if (!body.upstream || !body.upstream.adapter) body.upstream = null;
      if (!body.parent) body.parent = null;
      // Card sections: empty parts are omitted, an empty [about] removed.
      if (body.upstream && body.upstream.expect && !Object.keys(body.upstream.expect).length) delete body.upstream.expect;
      if (body.about && Array.isArray(body.about.docs) && !body.about.docs.length) delete body.about.docs;
      if (!body.about || !Object.keys(body.about).length) body.about = null;
      return { expected_rev: rev, record: body };
    }
    if (shape === "custom") { delete body.id; }
    // Per-user logins (with --pi-updates): "user [identity]" a line; empty
    // keeps the saved ones, "none" removes them.
    if (shape === "host" && Array.isArray(body.accounts)) {
      if (!body.accounts.length) delete body.accounts;
      else if (body.accounts.length === 1 && body.accounts[0] === "none") body.accounts = [];
      else body.accounts = body.accounts.map((l) => {
        const [user, ...rest] = l.split(/\s+/);
        return rest.length ? { user, identity: rest.join(" ") } : { user };
      });
    }
    return { expected_rev: rev, ...body };
  }

  // Edit: load a record's current fields into the record editor, so a save
  // changes only what the owner changed.
  // Whether the editor leaves the installed probe as it is: the loaded
  // record has a trusted custom command and is still saved under its own
  // ID. Derived from the current ID, so it is right at submission.
  function keepInstalled(form) {
    return !!form.dataset.loadedCustom && form.elements.id.value === form.dataset.loadedId;
  }
  function syncKeep(form) {
    const keep = keepInstalled(form);
    for (const el of form.elements) if (el.name && el.name.startsWith("installed.")) el.disabled = keep;
    document.getElementById("r-keep-installed").hidden = !keep;
  }

  function getPath(obj, path) {
    let o = obj;
    for (const p of path.split(".")) { if (o == null || typeof o !== "object") return undefined; o = o[p]; }
    return o;
  }
  for (const btn of document.querySelectorAll("button[data-edit-record]")) {
    btn.addEventListener("click", () => {
      const rec = JSON.parse(btn.dataset.editRecord);
      const editor = document.getElementById("record-editor");
      const form = editor.querySelector("form");
      // A custom command is changed only through the trust confirmation;
      // the editor leaves it as it is.
      const keep = !!(rec.installed && rec.installed.template === "custom_command");
      if (keep) form.dataset.loadedCustom = "1"; else delete form.dataset.loadedCustom;
      for (const el of form.elements) {
        if (!el.name) continue;
        el.disabled = keep && el.name.startsWith("installed.");
        if (el.disabled) { el.value = ""; continue; }
        const v = getPath(rec, el.name);
        if (el.hasAttribute("data-lines")) el.value = Array.isArray(v) ? v.join("\n") : "";
        else if (el.tagName === "SELECT") el.value = v == null ? (el.options[0] ? el.options[0].value : "") : String(v);
        else el.value = v == null ? "" : String(v);
      }
      form.dataset.loadedId = rec.id || "";
      syncKeep(form);
      editor.open = true;
      form.elements.id.focus();
    });
  }
  // Saving under a different ID creates a new record, which cannot carry
  // the loaded record's trusted command: the probe fields come back, and go
  // again if the original ID is restored.
  const recordForm = document.querySelector("#record-editor form");
  recordForm?.elements.id.addEventListener("input", () => syncKeep(recordForm));

  let savedForm = null;
  try {
    savedForm = sessionStorage.getItem("ud-saved");
    sessionStorage.removeItem("ud-saved");
  } catch {
    savedForm = null;
  }
  for (const [i, form] of [...document.querySelectorAll("form[data-api]")].entries()) {
    const key = `${location.pathname} ${i} ${form.dataset.api}`;
    if (savedForm === key) {
      const msg = form.querySelector(".msg");
      if (msg) msg.textContent = "Saved.";
    }
    form.addEventListener("submit", async (ev) => {
      ev.preventDefault();
      const msg = form.querySelector(".msg");
      let path = form.dataset.api;
      if (form.dataset.shape === "custom") path = path.replace("{id}", encodeURIComponent(form.elements.id.value));
      const r = await post(path, formBody(form));
      if (r.ok) {
        try { sessionStorage.setItem("ud-saved", key); } catch {}
        location.reload();
        return;
      }
      if (msg) msg.textContent = await errorText(r);
    });
  }

  document.addEventListener("click", async (ev) => {
    const btn = ev.target instanceof Element ? ev.target.closest("button[data-post]") : null;
    if (!btn) return;
    if (btn.dataset.confirm && !window.confirm(btn.dataset.confirm)) return;
    const body = btn.dataset.rev ? { expected_rev: Number(btn.dataset.rev) } : {};
    // The owner confirmed the warning in the dialog above.
    if (btn.hasAttribute("data-ack")) body.acknowledged = true;
    if (btn.dataset.ackField) body[btn.dataset.ackField] = true;
    // data-body-<name>: extra fields (numbers stay numbers).
    for (const [k, v] of Object.entries(btn.dataset)) {
      if (!k.startsWith("body") || k.length <= 4) continue;
      const name = k.slice(4, 5).toLowerCase() + k.slice(5);
      body[name] = /^-?[0-9]+$/.test(v) ? Number(v) : v;
    }
    const r = await post(btn.dataset.post, body);
    if (r.ok) { location.reload(); return; }
    window.alert(await errorText(r));
  });

  // Retiring keeps a reason, so discovery does not offer the record again.
  for (const btn of document.querySelectorAll("button[data-retire]")) {
    btn.addEventListener("click", async () => {
      const reason = window.prompt(
        `Retire record ${btn.dataset.id}? It leaves monitoring, and discovery will not suggest it again. Reason:`);
      if (reason === null) return;
      const r = await post(btn.dataset.retire, { expected_rev: Number(btn.dataset.rev), reason });
      if (r.ok) { location.reload(); return; }
      window.alert(await errorText(r));
    });
  }

  const FETCH_KEY_WITHIN = 30000;
  const CONFIRM_WITHIN = 180000;
  for (const btn of document.querySelectorAll("button[data-enroll]")) {
    btn.addEventListener("click", async () => {
      const id = btn.dataset.enroll;
      const body = {};
      // With --pi-updates: an optional expected fingerprint (PLAN Task 26).
      if (btn.hasAttribute("data-enroll-expected")) {
        const expected = window.prompt(
          `Expected host key fingerprint (optional) for ${id}, as ssh-keygen -l shows it (SHA256:…). Leave empty to compare it yourself next.`, "");
        if (expected === null) return;
        if (expected.trim()) body.expected_fingerprint = expected.trim();
      }
      const label = btn.textContent;
      const busy = async (text, step) => {
        btn.disabled = true;
        btn.textContent = text;
        try {
          return await step();
        } finally {
          btn.disabled = false;
          btn.textContent = label;
        }
      };
      let step = "fetch";
      try {
        const k = await busy("Fetching the host key…", async () => {
          const r = await post(`/api/hosts/${encodeURIComponent(id)}/enroll`, body, FETCH_KEY_WITHIN);
          if (!r.ok) throw new Error(await errorText(r));
          const v = await r.json().catch(() => null);
          if (typeof v?.token !== "string" || typeof v.fingerprint !== "string") throw new Error("The desk's answer could not be read.");
          return v;
        });
        const ok = window.confirm(
          `Host ${id} presented this ${k.key_type} key:\n\n${k.fingerprint}\n\n` +
          (k.expected_matched ? "It matches the fingerprint you entered. Trust it?" :
            "Compare it with a fingerprint obtained out of band (for example on the host's console). Trust it?"));
        if (!ok) return;
        step = "confirm";
        const done = await busy("Checking the host…", async () => {
          const c = await post(`/api/hosts/${encodeURIComponent(id)}/enroll/confirm`, { token: k.token }, CONFIRM_WITHIN);
          if (!c.ok) throw new Error(await errorText(c));
          return c.json().catch(() => null);
        });
        const reset = {
          another: `Host ${id} answered as another machine. Its discovery and what was set up for the old machine were reset.`,
          unconfirmed: `The desk could not confirm that host ${id} is the machine enrolled before. Its discovery and what was set up for that machine were reset.`,
        }[done?.machine];
        if (reset) window.alert(reset);
        location.reload();
      } catch (e) {
        if (e?.name === "AbortError") {
          window.alert(step === "fetch"
            ? "The desk did not answer in time. Nothing was trusted; try again."
            : `The desk did not answer in time, so whether ${id} was enrolled is not known. Reload Monitoring to see.`);
          return;
        }
        window.alert(e instanceof TypeError ? `The desk could not be reached: ${e.message}` : e.message);
      }
    });
  }

  for (const btn of document.querySelectorAll("button[data-discover]")) {
    btn.addEventListener("click", async () => {
      const id = btn.dataset.discover;
      const template = document.querySelector(`select[data-discover-select="${CSS.escape(id)}"]`).value;
      const body = { template };
      // The Homebrew listing reads beneath one standard prefix.
      if (template === "brew_list") body.prefix = document.querySelector(`select[data-discover-prefix="${CSS.escape(id)}"]`).value;
      btn.disabled = true;
      const r = await post(`/api/hosts/${encodeURIComponent(id)}/discover`, body);
      btn.disabled = false;
      if (!r.ok) { window.alert(await errorText(r)); return; }
      const d = await r.json();
      window.alert(`${d.added} new suggestion(s)` +
        (d.capped ? "; the listing stopped early, so it is incomplete" : "") +
        (d.skipped ? `; ${d.skipped} entries skipped because they did not validate` : "") +
        (d.unreadable ? `; ${d.unreadable} entries could not be read, so the list is incomplete` : "") +
        (d.uncertain ? `; ${d.uncertain} versions not shown because an unreadable entry could hide them` : "") +
        (d.withheld ? `; ${d.withheld} entries withheld because they contain a saved secret` : "") +
        (d.retired ? `; ${d.retired} entries not suggested because their records were retired` : ""));
      location.reload();
    });
  }

  for (const sel of document.querySelectorAll("select[data-warning-target]")) {
    const target = document.getElementById(sel.dataset.warningTarget);
    const show = () => { target.textContent = sel.selectedOptions[0]?.dataset.warning || ""; };
    sel.addEventListener("change", show);
    show();
  }
})();

// --- Inventory basket and Review ---------------------------------------------
(() => {
  const csrf = document.querySelector('meta[name="ud-csrf"]')?.content;
  if (!csrf) return;
  const json = (path, body) => fetch(path, {
    method: "POST",
    credentials: "same-origin",
    headers: { "Content-Type": "application/json", "X-UD-CSRF": csrf },
    body: JSON.stringify(body),
  });
  async function errorText(r) {
    const t = await r.text();
    try { return JSON.parse(t).error || t; } catch { return t; }
  }

  const basket = document.querySelector(".basket[data-rev]");
  if (basket) {
    const boxes = [...document.querySelectorAll("input[data-record]")];
    const count = document.getElementById("basket-count");
    const button = document.getElementById("basket-review");
    const msg = basket.querySelector(".msg");
    const update = () => {
      const n = boxes.filter((b) => b.checked).length;
      count.textContent = `${n} selected`;
      button.disabled = n === 0;
    };
    boxes.forEach((b) => b.addEventListener("change", update));
    update();
    button.addEventListener("click", async () => {
      const records = boxes.filter((b) => b.checked).map((b) => b.dataset.record);
      button.disabled = true;
      button.textContent = "Rendering…";
      msg.textContent = "Downloading and checking artifacts…";
      const r = await json("/api/review", { records, expected_rev: Number(basket.dataset.rev) });
      if (r.ok) { location.href = `/review/${encodeURIComponent((await r.json()).plan_id)}`; return; }
      msg.textContent = await errorText(r);
      button.textContent = "Review";
      update();
    });
  }

  const form = document.getElementById("approve-form");
  if (form) {
    const msg = form.querySelector(".msg");
    form.addEventListener("submit", async (ev) => {
      ev.preventDefault();
      const selected = [...form.querySelectorAll('input[name="selected"]:checked')].map((b) => b.value);
      const acknowledged = [...form.querySelectorAll('input[name="acknowledged"]:checked')].map((b) => b.value);
      const coordination = {};
      for (const r of form.querySelectorAll('input[type="radio"][name^="coord."]:checked')) {
        coordination[r.name.slice(6)] = r.value;
      }
      const executor = form.querySelector('input[name="executor"]:checked')?.value ?? "desk";
      const body = { selected, acknowledged, coordination, executor, expiry_hours: Number(form.elements.expiry_hours.value) };
      const send = () => json(`/api/review/${encodeURIComponent(form.dataset.plan)}/approve`, body);
      let r = await send();
      if (r.status === 403 && (await r.clone().text()).startsWith("Enter your password again")) {
        const password = await askPassword("Enter your password to approve:");
        if (!password) return;
        const a = await json("/api/reauth", { password });
        if (!a.ok) { msg.textContent = await errorText(a); return; }
        r = await send();
      }
      if (r.ok) { location.href = `/batches/${encodeURIComponent((await r.json()).batch_id)}`; return; }
      msg.textContent = await errorText(r);
    });
  }
})();

// --- Settings → Sign-in ------------------------------------------------------
(() => {
  const csrf = document.querySelector('meta[name="ud-csrf"]')?.content;
  const on = document.getElementById("signin-on");
  const off = document.getElementById("signin-off");
  if (!csrf || (!on && !off)) return;
  const send = (path, body) => fetch(path, {
    method: "POST",
    credentials: "same-origin",
    headers: { "Content-Type": "application/json", "X-UD-CSRF": csrf },
    body: JSON.stringify(body ?? {}),
  });
  async function errorText(r) {
    const t = await r.text();
    try { return JSON.parse(t).error || t; } catch { return t || `Failed (${r.status})`; }
  }
  if (on) {
    const msg = on.querySelector(".msg");
    const btn = document.getElementById("s-on");
    // Never a native submission: it would put the password in the URL.
    on.addEventListener("submit", (ev) => { ev.preventDefault(); btn.click(); });
    btn.addEventListener("click", async () => {
      const setup_code = on.elements.setup_code.value.trim();
      const password = on.elements.password.value;
      const confirm = on.elements.confirm.value;
      if (!setup_code) { msg.textContent = "Enter the setup code from the desk's startup output."; return; }
      if (password !== confirm) { msg.textContent = "The passwords do not match."; return; }
      btn.disabled = true;
      msg.textContent = "";
      const r = await send("/api/auth/password", { setup_code, password, confirm });
      if (r.ok) { location.reload(); return; }
      btn.disabled = false;
      msg.textContent = await errorText(r);
    });
  }
  if (off) {
    const msg = off.querySelector(".msg");
    const btn = document.getElementById("s-off");
    btn.addEventListener("click", async () => {
      btn.disabled = true;
      msg.textContent = "";
      // Turning the password off needs it entered within the last minutes.
      let r = await send("/api/auth/password/remove");
      if (r.status === 403 && (await r.clone().text()).startsWith("Enter your password again")) {
        const password = await askPassword("Enter your password to continue:");
        if (!password) { btn.disabled = false; return; }
        const a = await send("/api/reauth", { password });
        r = a.ok ? await send("/api/auth/password/remove") : a;
      }
      if (r.ok) { location.reload(); return; }
      btn.disabled = false;
      msg.textContent = await errorText(r);
    });
  }
})();

// --- Settings → Assistant ----------------------------------------------------
(() => {
  const csrf = document.querySelector('meta[name="ud-csrf"]')?.content;
  const form = document.getElementById("assistant-form");
  if (!csrf || !form) return;
  const msg = form.querySelector(".msg");
  const send = (method, path, body) => fetch(path, {
    method,
    credentials: "same-origin",
    headers: { "Content-Type": "application/json", "X-UD-CSRF": csrf },
    body: JSON.stringify(body ?? {}),
  });
  // Re-authenticates once when the server asks for the password.
  async function call(method, path, body) {
    let r = await send(method, path, body);
    if (r.status === 403 && (await r.clone().text()).startsWith("Enter your password again")) {
      const password = await askPassword("Enter your password to continue:");
      if (!password) return null;
      const a = await send("POST", "/api/reauth", { password });
      if (!a.ok) return a;
      r = await send(method, path, body);
    }
    return r;
  }
  async function errorOf(r) {
    const t = await r.text();
    try { return JSON.parse(t); } catch { return { error: t }; }
  }
  const rev = () => Number(form.dataset.rev);
  const settings = () => ({
    expected_rev: rev(),
    provider: form.elements.provider.value,
    model: form.elements.model.value.trim(),
    base_url: form.elements.base_url.value.trim() || null,
  });
  async function done(r) {
    if (r === null) return;
    if (r.ok) { form.elements.api_key.value = ""; location.reload(); return; }
    msg.textContent = (await errorOf(r)).error || `Failed (${r.status})`;
  }

  // The base URL field follows the provider's policy.
  const sel = form.elements.provider;
  const base = form.elements.base_url;
  const note = document.getElementById("a-base-note");
  const row = document.getElementById("a-base-row");
  const showPolicy = () => {
    const o = sel.selectedOptions[0];
    const policy = o?.dataset.policy || "required";
    row.hidden = policy === "fixed";
    base.required = policy === "required";
    base.placeholder = o?.dataset.default || "https://…";
    note.textContent = policy === "required"
      ? "Required. https:// only; http:// is allowed for 127.x.x.x and [::1]."
      : policy === "optional_override"
        ? `Optional. Leave empty for ${o.dataset.default}.`
        : "";
  };
  sel.addEventListener("change", () => { if (sel.selectedOptions[0]?.dataset.policy === "fixed") base.value = ""; showPolicy(); });
  showPolicy();

  // Save settings; a destination change with a saved key asks first.
  const dest = document.getElementById("a-dest");
  const destQ = document.getElementById("a-dest-q");
  let pending = null;
  document.getElementById("a-save").addEventListener("click", async () => {
    msg.textContent = "";
    const body = settings();
    const r = await call("PUT", "/api/settings/assistant", body);
    if (r && r.status === 422) {
      const e = await errorOf(r.clone());
      if (e.needs === "key_on_destination_change") {
        pending = body;
        destQ.textContent = "Use the saved key with the new provider or address? Detaching keeps it saved but unused until you choose again.";
        dest.hidden = false;
        return;
      }
    }
    await done(r);
  });
  dest.addEventListener("click", async (ev) => {
    const choice = ev.target.dataset?.dest;
    if (!choice) return;
    dest.hidden = true;
    if (choice === "cancel" || !pending) { pending = null; return; }
    const r = await call("PUT", "/api/settings/assistant", { ...pending, key_on_destination_change: choice });
    pending = null;
    await done(r);
  });

  document.getElementById("a-save-key").addEventListener("click", async () => {
    msg.textContent = "";
    if (!form.elements.api_key.value) { msg.textContent = "Enter the API key to save it with these settings."; return; }
    await done(await call("POST", "/api/settings/assistant/configure", { ...settings(), api_key: form.elements.api_key.value }));
  });
  document.getElementById("a-replace").addEventListener("click", async () => {
    msg.textContent = "";
    if (!form.elements.api_key.value) { msg.textContent = "Enter the new API key first."; return; }
    if (!window.confirm("Replace the saved key? The old key is deleted once the new one is saved.")) return;
    await done(await call("PUT", "/api/settings/assistant/key", { expected_rev: rev(), api_key: form.elements.api_key.value }));
  });
  document.getElementById("a-delete").addEventListener("click", async () => {
    msg.textContent = "";
    if (!window.confirm("Delete the saved key? Provider, address and model stay.")) return;
    await done(await call("DELETE", "/api/settings/assistant/key", { expected_rev: rev() }));
  });
  document.getElementById("a-attach")?.addEventListener("click", async () => {
    msg.textContent = "";
    if (!window.confirm("Use the saved key with this provider and address?")) return;
    await done(await call("PUT", "/api/settings/assistant", { ...settings(), key_on_destination_change: "use" }));
  });
  document.getElementById("a-retry")?.addEventListener("click", async () => {
    msg.textContent = "";
    await done(await call("POST", "/api/settings/assistant/key/retry", {}));
  });
  const ack = document.getElementById("a-ack");
  const test = document.getElementById("a-test");
  ack?.addEventListener("change", () => { test.disabled = !ack.checked; });
  test?.addEventListener("click", async () => {
    const out = document.getElementById("a-test-result");
    test.disabled = true;
    out.textContent = "Sending one test request…";
    const r = await call("POST", "/api/settings/assistant/test", { expected_rev: rev(), acknowledge_billable: ack.checked });
    ack.checked = false;
    if (!r) { out.textContent = ""; return; }
    if (!r.ok) { out.textContent = (await errorOf(r)).error; return; }
    const t = await r.json();
    // As `routes::settings::test_text` writes it.
    const at = t.at.slice(11, 19) + " UTC";
    const text = t.ok ? t.message : `Test failed (${t.class}) at ${at}: ${t.message}`;
    out.textContent = t.current ? text : `For an earlier configuration: ${text}`;
  });
  document.getElementById("a-check").addEventListener("click", async () => {
    msg.textContent = "";
    const list = document.getElementById("a-findings");
    list.replaceChildren();
    const r = await call("POST", "/api/settings/assistant/check", {});
    if (!r) return;
    if (!r.ok) { msg.textContent = (await errorOf(r)).error; return; }
    const c = await r.json();
    for (const f of c.findings) {
      const li = document.createElement("li");
      li.textContent = f;
      list.append(li);
    }
  });
})();

(() => {
  const list = document.getElementById("sugg-list");
  if (!list) return;
  try { list.open = sessionStorage.getItem("ud-sugg-open") === "1"; } catch {}
  list.addEventListener("toggle", () => {
    try { sessionStorage.setItem("ud-sugg-open", list.open ? "1" : "0"); } catch {}
  });
})();

// --- Assistant panel (DESIGN 7.6, 7.7, 11) -----------------------------------
// State comes from a snapshot and the server's ordered events (panel.js);
// any gap, reset or reconnection loads a new snapshot.
(() => {
  const details = document.querySelector("#assistant > details");
  if (details && !window.matchMedia("(min-width: 1100px)").matches) details.open = false;
  const csrf = document.querySelector('meta[name="ud-csrf"]')?.content;
  const form = document.getElementById("a-form");
  if (!csrf || !form || typeof PanelModel === "undefined") return;
  const log = document.getElementById("a-log");
  const text = document.getElementById("a-text");
  const send = document.getElementById("a-send");
  const stop = document.getElementById("a-stop");
  const confirmBtn = document.getElementById("a-confirm");
  const newBtn = document.getElementById("a-new");
  const endBtn = document.getElementById("a-end");
  const error = document.getElementById("a-error");
  const disclosure = document.getElementById("a-disclosure");
  const model = new PanelModel();
  let posting = false;

  const showError = (m) => { error.textContent = m; error.hidden = !m; };
  function render() {
    log.replaceChildren(...model.rows.map((r) => {
      const li = document.createElement("li");
      li.className = "a-" + r.role;
      li.textContent = r.text;
      return li;
    }));
    if (model.ended && model.rows.length) {
      const li = document.createElement("li");
      li.className = "a-notice";
      li.textContent = "This conversation has ended; the next message starts a new one.";
      log.appendChild(li);
    }
    log.lastElementChild?.scrollIntoView({ block: "nearest" });
    // Before a session, the disclosure stands above the composer; a
    // session states it once, as its first row.
    disclosure.hidden = !model.ended;
    send.disabled = posting || !model.canSend();
    stop.disabled = !model.canStop();
    endBtn.disabled = !model.canEnd();
    newBtn.hidden = !(model.contextFull && !model.ended);
  }

  let syncing = 0;
  async function resync() {
    const mine = ++syncing;
    model.unsync();
    render();
    for (;;) {
      try {
        const r = await fetch("/api/assistant/transcript", { credentials: "same-origin" });
        if (r.ok) {
          const snap = await r.json();
          if (mine !== syncing) return;
          if (model.snapshot(snap)) return resync();
          render();
          return;
        }
      } catch (_) { /* retried below */ }
      if (mine !== syncing) return;
      await new Promise((ok) => setTimeout(ok, 2000));
    }
  }

  let es = null;
  function connect() {
    es = new EventSource("/api/assistant/stream");
    // Every (re)connection may have missed events.
    es.onopen = () => resync();
    es.onmessage = (m) => {
      if (model.event(JSON.parse(m.data))) resync();
      else render();
    };
    // A reset: what was missed is in the transcript.
    es.addEventListener("reset", () => {
      es.close();
      model.unsync();
      connect();
    });
    es.onerror = () => {
      if (es.readyState === EventSource.CLOSED) setTimeout(connect, 2000);
    };
  }

  async function post(path, body) {
    return fetch(path, {
      method: "POST",
      credentials: "same-origin",
      headers: { "Content-Type": "application/json", "X-UD-CSRF": csrf },
      body: JSON.stringify(body || {}),
    });
  }
  async function submit(confirmed) {
    const message = text.value;
    if (!message.trim() || !model.canSend()) return;
    showError("");
    confirmBtn.hidden = true;
    posting = true;
    render();
    try {
      const r = await post("/api/assistant/message", { text: message, confirm_key_shaped: confirmed });
      if (r.ok) { text.value = ""; return; }
      const b = await r.json().catch(() => ({}));
      showError(b.error || "The message was not sent");
      if (b.needs_confirmation) confirmBtn.hidden = false;
    } catch (_) {
      showError("The message may not have been sent; reload to see the transcript");
    } finally {
      posting = false;
      render();
      // The button that had focus is disabled while the reply runs; the
      // composer keeps it.
      if (document.activeElement === document.body || document.activeElement === send) text.focus();
    }
  }
  form.addEventListener("submit", (ev) => { ev.preventDefault(); submit(false); });
  confirmBtn.addEventListener("click", () => submit(true));
  stop.addEventListener("click", () => { text.focus(); stop.disabled = true; post("/api/assistant/stop"); });
  const end = () => { text.focus(); post("/api/assistant/end"); };
  endBtn.addEventListener("click", end);
  newBtn.addEventListener("click", end);
  connect();
})();

// --- Assistant drafts (PLAN Task 20) -----------------------------------------
// Opening a draft renders a plan from the published evidence, as the basket
// does; the owner then reviews and approves it.
(() => {
  const csrf = document.querySelector('meta[name="ud-csrf"]')?.content;
  const section = document.querySelector("section.drafts");
  if (!csrf || !section) return;
  const status = document.getElementById("drafts-status");
  const title = document.getElementById("drafts-title");
  const post = (path) => fetch(path, {
    method: "POST",
    credentials: "same-origin",
    headers: { "Content-Type": "application/json", "X-UD-CSRF": csrf },
    body: "{}",
  });
  const reason = async (r) => (await r.json().catch(() => ({}))).error;
  for (const d of section.querySelectorAll("article.draft[data-draft]")) {
    const id = d.dataset.draft;
    const msg = d.querySelector(".msg");
    const open = d.querySelector(".draft-open");
    const dismiss = d.querySelector(".draft-dismiss");
    open.addEventListener("click", async () => {
      open.disabled = dismiss.disabled = true;
      msg.textContent = "Rendering the plan…";
      try {
        const r = await post(`/api/drafts/${id}/review`);
        const b = await r.json().catch(() => ({}));
        if (r.ok && b.plan_id) { location.href = `/review/${encodeURIComponent(b.plan_id)}`; return; }
        msg.textContent = b.error || "The plan could not be rendered";
      } catch (_) {
        msg.textContent = "Update Desk could not be reached; try again";
      }
      open.disabled = dismiss.disabled = false;
    });
    dismiss.addEventListener("click", async () => {
      open.disabled = dismiss.disabled = true;
      try {
        const r = await post(`/api/drafts/${id}/dismiss`);
        if (r.ok) {
          const next = d.nextElementSibling?.querySelector(".draft-open")
            || d.previousElementSibling?.querySelector(".draft-open");
          d.remove();
          status.textContent = `Draft ${id} dismissed`;
          (next || title).focus();
          return;
        }
        msg.textContent = (await reason(r)) || "The draft could not be dismissed";
      } catch (_) {
        msg.textContent = "Update Desk could not be reached; try again";
      }
      open.disabled = dismiss.disabled = false;
    });
  }
})();

// --- Discovery (DESIGN 7.8; PLAN Task 20b Part 3) ------------------------------
// The owner's side of a discovery session: the host's settings, sessions,
// the paths waiting for an answer, documentation addresses and the log.
// What happens when is `DiscoveryController`'s (static/discovery.js); this
// draws. Everything the server returns is shown as text: targets and
// outcomes may come from a host or a page, and an address is never a live
// link.
(() => {
  const csrf = document.querySelector('meta[name="ud-csrf"]')?.content;
  const panel = document.getElementById("discovery");
  if (!csrf || !panel || typeof DiscoveryController === "undefined") return;
  const $ = (id) => document.getElementById(id);
  const hostSel = $("disc-host");
  const saveBtn = $("disc-settings").querySelector("button[type=submit]");
  const startBtn = $("disc-start").querySelector("button[type=submit]");

  // Review P421 finding 4: each request and its answer's body must arrive
  // within DEADLINE, or the call fails; the password asked meanwhile is not
  // timed. `{ status, text }`.
  const DEADLINE = 10000;
  async function within(path, init) {
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), DEADLINE);
    try {
      const r = await fetch(path, { ...init, signal: controller.signal });
      return { status: r.status, ok: r.ok, text: await r.text() };
    } finally {
      clearTimeout(timer);
    }
  }
  async function send(method, path, body) {
    const go = () => within(path, {
      method,
      credentials: "same-origin",
      headers: { "Content-Type": "application/json", "X-UD-CSRF": csrf },
      body: method === "GET" ? undefined : JSON.stringify(body || {}),
    });
    let r = await go();
    if (r.status === 403 && r.text.startsWith("Enter your password again")) {
      const password = await askPassword("Enter your password to continue:");
      if (!password) return r;
      const a = await within("/api/reauth", {
        method: "POST",
        credentials: "same-origin",
        headers: { "Content-Type": "application/json", "X-UD-CSRF": csrf },
        body: JSON.stringify({ password }),
      });
      if (!a.ok) return a;
      r = await go();
    }
    return r;
  }
  // `{ ok, data }` or `{ ok: false, error }`, whatever went wrong: an answer
  // whose body is not a JSON object is a failed call.
  async function call(method, path, body) {
    try {
      const r = await send(method, path, body);
      let j = null;
      try { j = JSON.parse(r.text); } catch (_) { /* not JSON */ }
      if (r.ok && (j === null || typeof j !== "object")) return { ok: false, error: "The desk's answer could not be read" };
      return r.ok
        ? { ok: true, data: j }
        : { ok: false, error: (j && j.error) || r.text || `HTTP ${r.status}`, needsConfirmation: !!(j && j.needs_confirmation) };
    } catch (e) {
      return { ok: false, error: e?.name === "AbortError" ? "Update Desk did not answer in time" : "Update Desk could not be reached" };
    }
  }
  const h = (id) => encodeURIComponent(id);
  const api = {
    getHost: (host) => call("GET", `/api/discovery/hosts/${h(host)}`),
    putHost: (host, v) => call("PUT", `/api/discovery/hosts/${h(host)}`, v),
    sessions: (host) => call("GET", `/api/discovery/hosts/${h(host)}/sessions`),
    start: async (host, request, destination) => {
      const body = { host_id: host, request: request || null, destination };
      const r = await call("POST", "/api/discovery/sessions", body);
      if (r.ok || !r.needsConfirmation || !window.confirm(r.error)) return r;
      return call("POST", "/api/discovery/sessions", { ...body, confirm_key_shaped: true });
    },
    session: (id) => call("GET", `/api/discovery/sessions/${id}`),
    answer: (id, path, request, allow) => call("POST", `/api/discovery/sessions/${id}/consents`, { path, request, allow }),
    addResource: (id, url) => call("POST", `/api/discovery/sessions/${id}/resources`, { url }),
    end: (id) => call("POST", `/api/discovery/sessions/${id}/end`),
  };

  const lines = (t) => t.split("\n").map((l) => l.trim()).filter(Boolean);
  const el = (tag, text, cls) => {
    const e = document.createElement(tag);
    if (text !== undefined) e.textContent = text;
    if (cls) e.className = cls;
    return e;
  };
  const when = (t) => new Date(t).toLocaleString();
  const button = (label, onClick, aria) => {
    const b = el("button", label);
    b.type = "button";
    if (aria) b.setAttribute("aria-label", aria);
    b.addEventListener("click", onClick);
    return b;
  };

  let ctl = null;
  const view = {
    hostLoading() {
      saveBtn.disabled = true;
      startBtn.disabled = true;
      $("disc-settings-msg").textContent = "Loading…";
      $("disc-start-msg").textContent = "";
      $("disc-sessions").replaceChildren();
      $("disc-session").hidden = true;
    },
    hostFailed(error) {
      $("disc-settings-msg").textContent = error;
    },
    hostSettings(hs, keepMessage) {
      $("disc-enabled").checked = !!hs.enabled;
      $("disc-roots").value = (hs.roots || []).join("\n");
      $("disc-deny").value = (hs.denylist || []).join("\n");
      if (!keepMessage) $("disc-settings-msg").textContent = hs.saved ? "" : "Proposed roots; not saved.";
      startBtn.disabled = false;
    },
    saveEnabled(enabled) {
      saveBtn.disabled = !enabled;
    },
    settingsUnavailable(error) {
      saveBtn.disabled = true;
      startBtn.disabled = true;
      $("disc-settings-msg").textContent = error;
    },
    saved(r) {
      if (!r.ok) { $("disc-settings-msg").textContent = r.error; return; }
      $("disc-roots").value = (r.data.roots || []).join("\n");
      $("disc-settings-msg").textContent = "Saved.";
    },
    sessions(list) {
      const body = $("disc-sessions");
      const was = document.activeElement;
      const kept = was instanceof HTMLElement && body.contains(was) ? was.getAttribute("aria-label") : null;
      body.replaceChildren();
      if (!list) return;
      if (!list.length) {
        const tr = el("tr");
        const td = el("td", "No sessions yet.");
        td.colSpan = 6;
        tr.append(td);
        body.append(tr);
      }
      for (const s of list) {
        const tr = el("tr");
        tr.append(
          el("td", String(s.session_id)),
          el("td", when(s.created_at)),
          el("td", s.request || "Full survey"),
          el("td", `${s.operations_left} operations`),
          el("td", s.ended ? "Ended" : "Active"),
        );
        const td = el("td");
        const open = button("Open", () => ctl.open(s.session_id, true), `Open session ${s.session_id}`);
        td.append(open);
        tr.append(td);
        body.append(tr);
        if (kept !== null && open.getAttribute("aria-label") === kept) open.focus();
      }
    },
    starting(pending) {
      startBtn.disabled = pending || ctl.target() === null;
      if (pending) $("disc-start-msg").textContent = "Starting…";
    },
    started(r) {
      $("disc-start-msg").textContent = r.ok ? `Session ${r.data.session_id} started; the assistant is exploring.` : r.error;
      if (r.ok) $("disc-request").value = "";
    },
    session(s, focus) {
      const was = document.activeElement;
      const kept = !focus && was instanceof HTMLElement && $("disc-session").contains(was) ? was.getAttribute("aria-label") : null;
      $("disc-session").hidden = false;
      $("disc-session-h").textContent = `Session ${s.session_id}${s.ended ? " (ended)" : ""}`;
      $("disc-session-meta").textContent =
        `${s.request ? `Request: ${s.request}. ` : "Full survey. "}${s.operations_left} operations and ${Math.round(s.bytes_left / 1024)} KiB left; ${s.ended ? "ended" : `ends ${when(s.expires_at)}`}.`;
      const consents = $("disc-consents");
      consents.replaceChildren();
      const waiting = s.consents.filter((c) => c.state === "requested");
      if (!waiting.length) consents.append(el("li", "Nothing is waiting.", "note"));
      for (const c of waiting) {
        const li = el("li");
        const group = el("div", undefined, "row");
        for (const [label, allow] of [["Allow one read", true], ["Refuse", false]]) {
          const b = button(label, () => ctl.answer(c.path, c.request, allow), `${label}: ${c.path}`);
          b.disabled = s.ended;
          group.append(b);
        }
        li.append(el("code", c.path), group);
        consents.append(li);
      }
      for (const c of s.consents.filter((x) => x.state !== "requested")) {
        consents.append(el("li", `${c.path}: ${c.state}`, "note"));
      }
      const res = $("disc-resources");
      res.replaceChildren();
      if (!s.resources.length) res.append(el("li", "None yet.", "note"));
      for (const x of s.resources) {
        const li = el("li");
        li.append(el("code", x.url), el("span", ` ${x.source}`, "note"));
        res.append(li);
      }
      $("disc-add").hidden = s.ended;
      const log = $("disc-log");
      log.replaceChildren();
      for (const e of s.log) {
        const tr = el("tr");
        const outcome = el("td", e.outcome);
        const moved = /^moved: (https:\/\/\S+)$/.exec(e.outcome);
        if (moved && !s.ended && !s.resources.some((x) => x.url === moved[1])) {
          outcome.append(el("span", " "), button("Add this address", () => ctl.addResource(moved[1], true), `Add ${moved[1]}`));
        }
        tr.append(el("td", when(e.at)), el("td", e.op), el("td", e.target), el("td", String(e.bytes)), outcome);
        log.append(tr);
      }
      $("disc-end").disabled = s.ended;
      // After an answer, the button that was pressed is gone: focus goes
      // back to the session.
      if (focus) $("disc-session-h").focus();
      else if (kept) [...$("disc-session").querySelectorAll("button[aria-label]")].find((b) => b.getAttribute("aria-label") === kept)?.focus();
    },
    answered(r) {
      if (!r.ok) alert(r.error);
    },
    added(r) {
      $("disc-add-msg").textContent = r.ok ? `Added ${r.data.url}` : r.error;
      if (r.ok) $("disc-url").value = "";
    },
    followStale(stale) {
      const n = $("disc-stale");
      n.textContent = stale ? "This session could not be refreshed, so it may be out of date. Trying again…" : "";
      n.hidden = !stale;
    },
  };
  ctl = new DiscoveryController(api, view);

  hostSel.addEventListener("change", () => ctl.selectHost(hostSel.value));
  $("disc-settings").addEventListener("submit", (ev) => {
    ev.preventDefault();
    ctl.save({ enabled: $("disc-enabled").checked, roots: lines($("disc-roots").value), denylist: lines($("disc-deny").value) });
  });
  $("disc-start").addEventListener("submit", (ev) => {
    ev.preventDefault();
    ctl.start($("disc-request").value.trim());
  });
  $("disc-add").addEventListener("submit", (ev) => {
    ev.preventDefault();
    const url = $("disc-url").value.trim();
    if (url) ctl.addResource(url, false);
  });
  $("disc-refresh").addEventListener("click", () => ctl.refresh());
  $("disc-reload").addEventListener("click", () => ctl.reloadSettings());
  $("disc-end").addEventListener("click", () => ctl.end());
  if (hostSel.value) ctl.selectHost(hostSel.value);
})();

// --- Install bundle: re-enter the password to see it (PLAN Task 27 Part E) --
(() => {
  const csrf = document.querySelector('meta[name="ud-csrf"]')?.content;
  const btn = document.querySelector("button[data-reauth-reload]");
  if (!btn || !csrf) return;
  btn.addEventListener("click", async () => {
    const password = await askPassword("Enter your password to continue:");
    if (!password) return;
    const r = await fetch("/api/reauth", {
      method: "POST",
      credentials: "same-origin",
      headers: { "Content-Type": "application/json", "X-UD-CSRF": csrf },
      body: JSON.stringify({ password }),
    });
    if (r.ok) location.reload();
    else alert("The password was not accepted.");
  });
})();

(() => {
  const csrf = document.querySelector('meta[name="ud-csrf"]')?.content;
  if (!csrf) return;
  const post = async (path, body) => {
    const send = () => fetch(path, {
      method: "POST",
      credentials: "same-origin",
      headers: { "Content-Type": "application/json", "X-UD-CSRF": csrf },
      body: JSON.stringify(body),
    });
    let r = await send();
    if (r.status === 403 && (await r.clone().text()).startsWith("Enter your password again")) {
      const password = await askPassword("Enter your password to continue:");
      if (password) {
        const a = await fetch("/api/reauth", {
          method: "POST",
          credentials: "same-origin",
          headers: { "Content-Type": "application/json", "X-UD-CSRF": csrf },
          body: JSON.stringify({ password }),
        });
        if (a.ok) r = await send();
      }
    }
    const t = await r.text();
    let j = null;
    try { j = JSON.parse(t); } catch (_) { /* not JSON */ }
    return { ok: r.ok, text: (j && j.error) || t || `HTTP ${r.status}` };
  };
  for (const box of document.querySelectorAll("[data-approval]")) {
    const msg = box.querySelector("[data-approval-msg]");
    const base = `/api/records/${encodeURIComponent(box.dataset.approval)}/approvals`;
    const go = box.querySelector("[data-approval-go]");
    if (go) {
      const ack = box.querySelector("[data-approval-ack]");
      go.addEventListener("click", async () => {
        if (!ack.checked) {
          msg.textContent = "Tick the acknowledgement first.";
          return;
        }
        go.disabled = true;
        const r = await post(base, { acknowledged: true, offer: JSON.parse(box.dataset.approvalOffer || "null") });
        if (r.ok) { window.location.reload(); return; }
        go.disabled = false;
        msg.textContent = r.text;
      });
    }
    const withdraw = box.querySelector("[data-approval-withdraw]");
    if (withdraw) {
      withdraw.addEventListener("click", async () => {
        withdraw.disabled = true;
        const r = await post(`${base}/withdraw`, { kind: box.dataset.approvalKind || "origin" });
        if (r.ok) { window.location.reload(); return; }
        withdraw.disabled = false;
        msg.textContent = r.text;
      });
    }
  }
})();

(() => {
  let batch = document.getElementById("batch");
  const status = document.getElementById("batch-status");
  if (!batch?.hasAttribute("data-refresh")) return;
  const STALE = "This page could not be refreshed, so it may be out of date. Trying again…";
  const ENDED = "This page stopped refreshing, so it may be out of date. Reload it.";
  const say = (text, shown) => {
    if (!status) return;
    status.textContent = text;
    status.classList.toggle("visually-hidden", !shown);
    status.classList.toggle("status", shown);
    status.classList.toggle("bad", shown);
  };
  const states = (root) => new Map([...root.querySelectorAll("td[data-item]")].map((td) => [
    td.dataset.item,
    { name: td.closest("tr")?.cells[0]?.textContent ?? "", state: td.querySelector(".item-state")?.textContent ?? "" },
  ]));
  const focusSelector = (el) => {
    if (!(el instanceof Element) || !batch.contains(el)) return null;
    if (el.matches("button[data-post]")) return `button[data-post="${CSS.escape(el.dataset.post)}"]`;
    const form = el.closest("form[action]");
    return form ? `form[action="${CSS.escape(form.getAttribute("action"))}"] button` : null;
  };
  let failures = 0;
  const DEADLINE = 10000;
  const read = async (signal) => {
    const r = await fetch(location.href, { credentials: "same-origin", cache: "no-store", signal });
    if (r.redirected || (r.status >= 400 && r.status < 500)) return null;
    if (!r.ok) throw new Error(`HTTP ${r.status}`);
    const next = new DOMParser().parseFromString(await r.text(), "text/html").getElementById("batch");
    if (!next) throw new Error("no batch in the page");
    return next;
  };
  const tick = async () => {
    let next;
    const controller = new AbortController();
    let timer;
    try {
      next = await Promise.race([
        read(controller.signal),
        new Promise((_, reject) => {
          timer = setTimeout(() => {
            controller.abort();
            reject(new Error("the refresh took too long"));
          }, DEADLINE);
        }),
      ]);
      clearTimeout(timer);
      if (next === null) {
        say(ENDED, true);
        return;
      }
    } catch {
      clearTimeout(timer);
      failures += 1;
      if (failures >= 3) say(STALE, true);
      setTimeout(tick, Math.min(1000 * 2 ** (failures - 1), 15000));
      return;
    }
    const recovered = failures >= 3;
    failures = 0;
    let moved = [];
    if (next.outerHTML !== batch.outerHTML) {
      const focus = focusSelector(document.activeElement);
      const before = states(batch);
      const fresh = document.importNode(next, true);
      batch.replaceWith(fresh);
      batch = fresh;
      if (focus) batch.querySelector(focus)?.focus();
      moved = [...states(batch)]
        .filter(([id, s]) => before.get(id)?.state !== s.state)
        .map(([, s]) => `${s.name}: ${s.state}`);
    }
    if (moved.length) say(moved.join("; "), false);
    else if (recovered) say("Up to date again.", false);
    if (batch.hasAttribute("data-refresh")) setTimeout(tick, 2000);
  };
  setTimeout(tick, 2000);
})();
