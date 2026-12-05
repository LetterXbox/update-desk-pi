// The Discovery section's handlers (static/discovery.js; reviews P68-C2,
// P69-C1), driven with answers that arrive when the test says.
// Run with `node --test crates/ud-web/tests/js/discovery.test.js`.
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const { DiscoveryController } = require("../../static/discovery.js");

/** An `api` whose every call waits until the test answers it. */
function deferredApi() {
  const pending = [];
  // Answering a call, by `answer_` or its own `resolve`, takes it off the
  // pending list.
  const call = (name) => (...args) =>
    new Promise((resolve) => {
      const p = { name, args };
      p.resolve = (v) => {
        const i = pending.indexOf(p);
        if (i !== -1) pending.splice(i, 1);
        resolve(v);
      };
      pending.push(p);
    });
  const api = {};
  for (const n of ["getHost", "putHost", "sessions", "start", "session", "answer", "addResource", "end"]) {
    api[n] = call(n);
  }
  /** Answers the oldest pending call named `name` (with `args[0]`, if
   * given), then lets the handler run on. */
  api.answer_ = async (name, first, result) => {
    const i = pending.findIndex((p) => p.name === name && (first === undefined || p.args[0] === first));
    assert.notEqual(i, -1, `no pending ${name}(${first})`);
    pending[i].resolve(result);
    for (let k = 0; k < 10; k++) await Promise.resolve();
  };
  api.pending = pending;
  return api;
}

/** A `view` that records what it was asked to draw. */
function recordingView() {
  const drawn = [];
  const v = { drawn };
  for (const n of ["hostLoading", "hostFailed", "hostSettings", "saveEnabled", "settingsUnavailable", "saved", "sessions", "starting", "started", "session", "answered", "added", "followStale"]) {
    v[n] = (...args) => drawn.push([n, ...args]);
  }
  v.last = (n) => [...drawn].reverse().find((d) => d[0] === n);
  return v;
}

const ok = (data) => ({ ok: true, data });
const settings = (host) => ok({ enabled: host === "host-a", roots: [`/${host}`], denylist: [], saved: true, destination: `d-${host}` });
const session = (id, host) => ok({ session_id: id, host_id: host, consents: [], resources: [], log: [], ended: false });

/** A controller on `host`, its settings and session list loaded. */
async function onHost(host) {
  const api = deferredApi();
  const view = recordingView();
  const c = new DiscoveryController(api, view);
  c.selectHost(host);
  await api.answer_("getHost", host, settings(host));
  await api.answer_("sessions", host, ok({ sessions: [] }));
  return { api, view, c };
}

test("a host's late settings are not shown or saved for another host", async () => {
  const api = deferredApi();
  const view = recordingView();
  const c = new DiscoveryController(api, view);
  c.selectHost("host-a");
  c.selectHost("host-b");
  await api.answer_("getHost", "host-b", settings("host-b"));
  await api.answer_("getHost", "host-a", settings("host-a"));
  assert.deepEqual(view.last("hostSettings")[1].roots, ["/host-b"]);
  assert.equal(view.drawn.filter((d) => d[0] === "hostSettings").length, 1);
  c.save({ enabled: true, roots: ["/"], denylist: [] });
  await Promise.resolve();
  assert.equal(api.pending.at(-1).name, "putHost");
  assert.equal(api.pending.at(-1).args[0], "host-b");
});

test("A, then B, then A again: only the last load counts", async () => {
  const api = deferredApi();
  const view = recordingView();
  const c = new DiscoveryController(api, view);
  c.selectHost("host-a");
  c.selectHost("host-b");
  c.selectHost("host-a");
  // The first load of A answers last but one, the second answers first.
  await api.answer_("getHost", "host-b", settings("host-b"));
  const first = api.pending.findIndex((p) => p.name === "getHost");
  api.pending[first].resolve(ok({ enabled: false, roots: ["/stale"], denylist: [], saved: true }));
  await Promise.resolve();
  assert.equal(view.last("hostSettings"), undefined, "neither stale load drawn");
  await api.answer_("getHost", "host-a", settings("host-a"));
  assert.deepEqual(view.last("hostSettings")[1].roots, ["/host-a"]);
});

test("nothing is saved or started for a host whose settings failed to load", async () => {
  const api = deferredApi();
  const view = recordingView();
  const c = new DiscoveryController(api, view);
  c.selectHost("host-a");
  await api.answer_("getHost", "host-a", { ok: false, error: "Unknown host" });
  assert.equal(view.last("hostFailed")[1], "Unknown host");
  assert.equal(c.target(), null);
  await c.save({ enabled: true, roots: ["/"], denylist: [] });
  await c.start("x");
  assert.equal(api.pending.filter((p) => p.name === "putHost" || p.name === "start").length, 0);
});

test("one start at a time: a second click while the first is pending sends nothing", async () => {
  const { api, view, c } = await onHost("host-a");
  c.start("find it");
  await Promise.resolve();
  assert.deepEqual(view.last("starting"), ["starting", true]);
  await c.start("again");
  assert.equal(api.pending.filter((p) => p.name === "start").length, 1);
  await api.answer_("start", "host-a", ok({ session_id: 9 }));
  assert.deepEqual(view.last("starting"), ["starting", false]);
  assert.equal(view.last("started")[1].data.session_id, 9);
  c.start("next");
  await Promise.resolve();
  assert.equal(api.pending.filter((p) => p.name === "start").length, 1, "free again");
});

test("a refused start re-reads the list, and opens nothing", async () => {
  const { api, view, c } = await onHost("host-a");
  c.start("find it");
  await api.answer_("start", "host-a", { ok: false, error: "The assistant did not take the discovery request; its session was closed" });
  assert.equal(view.last("started")[1].ok, false);
  assert.equal(api.pending.filter((p) => p.name === "sessions").length, 1);
  assert.equal(api.pending.filter((p) => p.name === "session").length, 0);
});

test("an answer given in host A's session does not reopen it under host B", async () => {
  const { api, view, c } = await onHost("host-a");
  c.open(7, false);
  await api.answer_("session", 7, session(7, "host-a"));
  const drawn = view.drawn.filter((d) => d[0] === "session").length;
  c.answer("/opt/app/settings.yml", true);
  c.selectHost("host-b");
  await api.answer_("answer", 7, ok({}));
  assert.equal(api.pending.filter((p) => p.name === "session").length, 0, "not reopened");
  assert.equal(view.drawn.filter((d) => d[0] === "session").length, drawn);
  assert.equal(view.last("answered"), undefined);
});

test("start and end stop when the owner has moved on", async () => {
  const { api, view, c } = await onHost("host-a");
  c.start("find it");
  c.selectHost("host-b");
  await api.answer_("start", "host-a", ok({ session_id: 9 }));
  assert.equal(view.last("started"), undefined);
  assert.equal(api.pending.filter((p) => p.name === "sessions" || p.name === "session").length, 0);
  // End: the host changes while the session list reloads.
  const b = await onHost("host-a");
  b.c.open(3, false);
  await b.api.answer_("session", 3, session(3, "host-a"));
  b.c.end();
  await b.api.answer_("end", 3, ok({ ended: true }));
  const drawn = b.view.drawn.filter((d) => d[0] === "session").length;
  b.c.selectHost("host-b");
  await b.api.answer_("sessions", "host-a", ok({ sessions: [] }));
  await b.api.answer_("session", 3, session(3, "host-a"));
  assert.equal(b.view.drawn.filter((d) => d[0] === "session").length, drawn, "the old session is not drawn");
  assert.equal(b.view.last("sessions")[1].length, 0, "host A's list is not drawn for B");
});

test("a host's late session list and another host's session are not shown", async () => {
  const api = deferredApi();
  const view = recordingView();
  const c = new DiscoveryController(api, view);
  c.selectHost("host-a");
  await api.answer_("getHost", "host-a", settings("host-a"));
  c.selectHost("host-b");
  await api.answer_("sessions", "host-a", ok({ sessions: [{ session_id: 1 }] }));
  assert.equal(view.last("sessions"), undefined);
  await api.answer_("getHost", "host-b", settings("host-b"));
  // A session that belongs to host A, opened while B is on screen.
  c.open(1, true);
  await api.answer_("session", 1, session(1, "host-a"));
  assert.equal(view.last("session"), undefined);
  assert.equal(c.session, null);
});

test("a late answer for one session is not shown after another is opened", async () => {
  const { api, view, c } = await onHost("host-a");
  c.open(1, false);
  c.open(2, false);
  await api.answer_("session", 2, session(2, "host-a"));
  await api.answer_("session", 1, session(1, "host-a"));
  assert.equal(view.last("session")[1].session_id, 2);
  assert.equal(c.session, 2);
});

// Review P70-C1: refreshing is not navigating, and an action's reload is
// newer than anything read before it.
const withConsent = (id, state) =>
  ok({ session_id: id, host_id: "host-a", consents: [{ path: "/p", state }], resources: [], log: [], ended: false });

test("a refresh during an answer does not hide the answer's result", async () => {
  const { api, view, c } = await onHost("host-a");
  c.open(1, false);
  await api.answer_("session", 1, withConsent(1, "requested"));
  c.answer("/p", true);
  c.refresh();
  // The refresh answers first, with the state before the answer.
  await api.answer_("session", 1, withConsent(1, "requested"));
  await api.answer_("answer", 1, ok({}));
  await api.answer_("session", 1, withConsent(1, "allowed"));
  assert.equal(view.last("session")[1].consents[0].state, "allowed");
  assert.ok(view.last("answered"));
});

test("a refresh sent before an answer's reload is not drawn after it", async () => {
  const { api, view, c } = await onHost("host-a");
  c.open(1, false);
  await api.answer_("session", 1, withConsent(1, "requested"));
  c.answer("/p", true);
  c.refresh();
  await api.answer_("answer", 1, ok({}));
  // Two reads are pending: the refresh (older) and the reload (newer).
  const reads = api.pending.filter((p) => p.name === "session");
  assert.equal(reads.length, 2);
  reads[1].resolve(withConsent(1, "allowed"));
  for (let k = 0; k < 10; k++) await Promise.resolve();
  reads[0].resolve(withConsent(1, "requested"));
  for (let k = 0; k < 10; k++) await Promise.resolve();
  assert.equal(view.last("session")[1].consents[0].state, "allowed");
});

test("refresh while a session opens reads the session being opened", async () => {
  const { api, view, c } = await onHost("host-a");
  c.open(1, false);
  await api.answer_("session", 1, session(1, "host-a"));
  c.open(2, true);
  c.refresh();
  assert.deepEqual(api.pending.filter((p) => p.name === "session").map((p) => p.args[0]), [2, 2]);
  await api.answer_("session", 2, session(2, "host-a"));
  await api.answer_("session", 2, session(2, "host-a"));
  assert.equal(view.last("session")[1].session_id, 2);
  assert.equal(c.session, 2);
});

test("start does not open its session after the owner opened another", async () => {
  const { api, view, c } = await onHost("host-a");
  c.start("find it");
  c.open(4, true);
  await api.answer_("session", 4, session(4, "host-a"));
  await api.answer_("start", "host-a", ok({ session_id: 9 }));
  await api.answer_("sessions", "host-a", ok({ sessions: [] }));
  assert.equal(api.pending.filter((p) => p.name === "session").length, 0, "9 not opened");
  assert.equal(view.last("session")[1].session_id, 4);
});

test("a failed refresh keeps the session shown, and an action still reloads it", async () => {
  const { api, view, c } = await onHost("host-a");
  c.open(1, false);
  await api.answer_("session", 1, withConsent(1, "requested"));
  c.refresh();
  await api.answer_("session", 1, { ok: false, error: "offline" });
  assert.equal(c.session, 1);
  c.answer("/p", false);
  await api.answer_("answer", 1, ok({}));
  await api.answer_("session", 1, withConsent(1, "refused"));
  assert.equal(view.last("session")[1].consents[0].state, "refused");
});

test("two actions at once: the last reload is what is shown", async () => {
  const { api, view, c } = await onHost("host-a");
  c.open(1, false);
  await api.answer_("session", 1, withConsent(1, "requested"));
  c.answer("/p", true);
  c.addResource("https://docs.example.org/", false);
  await api.answer_("answer", 1, ok({}));
  await api.answer_("addResource", 1, ok({ url: "https://docs.example.org/" }));
  const reads = api.pending.filter((p) => p.name === "session");
  assert.equal(reads.length, 2);
  // The newer reload answers first; the older one is then not drawn.
  const later = { ...withConsent(1, "allowed").data, resources: [{ url: "https://docs.example.org/" }] };
  reads[1].resolve(ok(later));
  for (let k = 0; k < 10; k++) await Promise.resolve();
  reads[0].resolve(withConsent(1, "allowed"));
  for (let k = 0; k < 10; k++) await Promise.resolve();
  assert.equal(view.last("session")[1].resources.length, 1);
});

test("a refresh older than an action's failed reload is not drawn", async () => {
  const { api, view, c } = await onHost("host-a");
  c.open(1, false);
  await api.answer_("session", 1, withConsent(1, "requested"));
  c.answer("/p", true);
  c.refresh();
  await api.answer_("answer", 1, ok({}));
  const reads = api.pending.filter((p) => p.name === "session");
  // The reload fails; the older refresh then arrives with the old state.
  reads[1].resolve({ ok: false, error: "offline" });
  for (let k = 0; k < 10; k++) await Promise.resolve();
  reads[0].resolve(withConsent(1, "requested"));
  for (let k = 0; k < 10; k++) await Promise.resolve();
  assert.equal(view.drawn.filter((d) => d[0] === "session").length, 1, "only the first draw");
});

test("no action while another session is opening", async () => {
  const { api, c } = await onHost("host-a");
  c.open(1, false);
  await api.answer_("session", 1, withConsent(1, "requested"));
  c.open(2, false);
  c.answer("/p", true);
  await Promise.resolve();
  assert.equal(api.pending.filter((p) => p.name === "answer").length, 0);
});

test("a session opening when the owner chooses another host is not shown", async () => {
  const { api, view, c } = await onHost("host-a");
  c.open(1, false);
  c.selectHost("host-b");
  await api.answer_("session", 1, session(1, "host-a"));
  assert.equal(view.last("session"), undefined);
  assert.equal(c.session, null);
});

test("two reads answered out of order: the older is not drawn", async () => {
  const { api, view, c } = await onHost("host-a");
  c.open(1, false);
  c.refresh();
  const reads = api.pending.filter((p) => p.name === "session");
  reads[1].resolve(withConsent(1, "allowed"));
  for (let k = 0; k < 10; k++) await Promise.resolve();
  reads[0].resolve(withConsent(1, "requested"));
  for (let k = 0; k < 10; k++) await Promise.resolve();
  assert.equal(view.last("session")[1].consents[0].state, "allowed");
  assert.equal(view.drawn.filter((d) => d[0] === "session").length, 1);
});

// Review P71: End reloads the session at once and the list separately;
// lists are ordered like sessions.
const ended = (id) => ok({ session_id: id, host_id: "host-a", consents: [], resources: [], log: [], ended: true });
const row = (id, state) => ({ session_id: id, ended: state === "ended" });

test("after End, a refresh from before it is not drawn, even while the list is pending", async () => {
  const { api, view, c } = await onHost("host-a");
  c.open(1, false);
  await api.answer_("session", 1, session(1, "host-a"));
  c.refresh();
  c.end();
  await api.answer_("end", 1, ok({ ended: true }));
  // The list reload stays pending; two session reads are out.
  const reads = api.pending.filter((p) => p.name === "session");
  assert.equal(reads.length, 2, "reloaded at once, without waiting for the list");
  reads[0].resolve(session(1, "host-a"));
  for (let k = 0; k < 10; k++) await Promise.resolve();
  assert.equal(view.last("session")[1].ended, false, "still the first draw");
  assert.equal(view.drawn.filter((d) => d[0] === "session").length, 1);
  reads[1].resolve(ended(1));
  for (let k = 0; k < 10; k++) await Promise.resolve();
  assert.equal(view.last("session")[1].ended, true);
  assert.equal(api.pending.filter((p) => p.name === "sessions").length, 1, "the list still pending");
});

test("an older list is not drawn over the one after Start", async () => {
  const api = deferredApi();
  const view = recordingView();
  const c = new DiscoveryController(api, view);
  c.selectHost("host-a");
  await api.answer_("getHost", "host-a", settings("host-a"));
  // The first list is still pending when a session starts.
  c.start("x");
  await api.answer_("start", "host-a", ok({ session_id: 2 }));
  const lists = api.pending.filter((p) => p.name === "sessions");
  assert.equal(lists.length, 2);
  lists[1].resolve(ok({ sessions: [row(2, "active"), row(1, "ended")] }));
  for (let k = 0; k < 10; k++) await Promise.resolve();
  lists[0].resolve(ok({ sessions: [row(1, "active")] }));
  for (let k = 0; k < 10; k++) await Promise.resolve();
  assert.deepEqual(view.last("sessions")[1].map((s) => s.session_id), [2, 1]);
});

test("a failed list after Start leaves the list shown; an older one is not drawn", async () => {
  const api = deferredApi();
  const view = recordingView();
  const c = new DiscoveryController(api, view);
  c.selectHost("host-a");
  await api.answer_("getHost", "host-a", settings("host-a"));
  c.start("x");
  await api.answer_("start", "host-a", ok({ session_id: 2 }));
  const lists = api.pending.filter((p) => p.name === "sessions");
  // The newer list fails; then the list from before Start arrives.
  lists[1].resolve({ ok: false, error: "offline" });
  for (let k = 0; k < 10; k++) await Promise.resolve();
  lists[0].resolve(ok({ sessions: [row(1, "active")] }));
  for (let k = 0; k < 10; k++) await Promise.resolve();
  assert.equal(view.last("sessions"), undefined, "neither drawn");
});

// Review P72-C1: End's list update does not depend on the owner staying
// on the session.
test("End overlapping Start: the list from before End is not drawn after it", async () => {
  const { api, view, c } = await onHost("host-a");
  c.open(1, false);
  await api.answer_("session", 1, session(1, "host-a"));
  c.start("x");
  c.end();
  // Start completes: it re-reads the list and opens session 2.
  await api.answer_("start", "host-a", ok({ session_id: 2 }));
  await api.answer_("session", 2, session(2, "host-a"));
  // End completes after the owner moved to session 2.
  await api.answer_("end", 1, ok({ ended: true }));
  const lists = api.pending.filter((p) => p.name === "sessions");
  assert.equal(lists.length, 2, "End re-read the list");
  lists[1].resolve(ok({ sessions: [row(2, "active"), row(1, "ended")] }));
  for (let k = 0; k < 10; k++) await Promise.resolve();
  lists[0].resolve(ok({ sessions: [row(2, "active"), row(1, "active")] }));
  for (let k = 0; k < 10; k++) await Promise.resolve();
  assert.deepEqual(view.last("sessions")[1].map((r) => r.ended), [false, true]);
  assert.equal(view.last("session")[1].session_id, 2, "session 2 stays shown");
});

test("End while the owner opens another session: the list is re-read, a failed re-read leaves it", async () => {
  const { api, view, c } = await onHost("host-a");
  c.open(1, false);
  await api.answer_("session", 1, session(1, "host-a"));
  // A list read is in flight from before End.
  c.relist(c.hostGen);
  const drawnBefore = view.drawn.filter((d) => d[0] === "sessions").length;
  c.end();
  c.open(3, false);
  await api.answer_("session", 3, session(3, "host-a"));
  await api.answer_("end", 1, ok({ ended: true }));
  const lists = api.pending.filter((p) => p.name === "sessions");
  assert.equal(lists.length, 2);
  // The re-read fails; the read from before End then arrives.
  lists[1].resolve({ ok: false, error: "offline" });
  for (let k = 0; k < 10; k++) await Promise.resolve();
  lists[0].resolve(ok({ sessions: [row(1, "active")] }));
  for (let k = 0; k < 10; k++) await Promise.resolve();
  assert.equal(view.drawn.filter((d) => d[0] === "sessions").length, drawnBefore, "neither drawn");
  assert.equal(api.pending.filter((p) => p.name === "session").length, 0, "session 1 not re-read");
  assert.equal(view.last("session")[1].session_id, 3);
});


test("no End while another session is opening", async () => {
  const { api, c } = await onHost("host-a");
  c.open(1, false);
  await api.answer_("session", 1, session(1, "host-a"));
  c.open(2, false);
  c.end();
  await Promise.resolve();
  assert.equal(api.pending.filter((p) => p.name === "end").length, 0);
});

// Review P73-C1: an action's session is read again if it is the one the
// owner is on now, even after reopening it.
test("End, then Open on the same session: the snapshot from before End is not drawn", async () => {
  const { api, view, c } = await onHost("host-a");
  c.open(1, false);
  await api.answer_("session", 1, session(1, "host-a"));
  c.end();
  c.open(1, false);
  await api.answer_("end", 1, ok({ ended: true }));
  const reads = api.pending.filter((p) => p.name === "session");
  assert.equal(reads.length, 2, "the reopen's read and End's reload");
  reads[0].resolve(session(1, "host-a"));
  for (let k = 0; k < 10; k++) await Promise.resolve();
  assert.equal(view.last("session")[1].ended, false, "only the first draw so far");
  assert.equal(view.drawn.filter((d) => d[0] === "session").length, 1);
  reads[1].resolve(ended(1));
  for (let k = 0; k < 10; k++) await Promise.resolve();
  assert.equal(view.last("session")[1].ended, true);
});

test("an answer completing after leaving and coming back reloads, without reporting", async () => {
  const { api, view, c } = await onHost("host-a");
  c.open(1, false);
  await api.answer_("session", 1, withConsent(1, "requested"));
  c.answer("/p", true);
  c.open(2, false);
  c.open(1, false);
  await api.answer_("answer", 1, ok({}));
  const reads = api.pending.filter((p) => p.name === "session");
  assert.deepEqual(reads.map((p) => p.args[0]), [2, 1, 1]);
  // The reopen's snapshot predates the answer; the reload follows it.
  reads[1].resolve(withConsent(1, "requested"));
  reads[0].resolve(session(2, "host-a"));
  for (let k = 0; k < 10; k++) await Promise.resolve();
  reads[2].resolve(withConsent(1, "allowed"));
  for (let k = 0; k < 10; k++) await Promise.resolve();
  assert.equal(view.last("session")[1].consents[0].state, "allowed");
  assert.equal(view.drawn.filter((d) => d[0] === "session").length, 2, "the first and the reload");
  assert.equal(view.last("answered"), undefined, "not reported after leaving");
});

test("a failed reload after reopening does not let the older snapshot through", async () => {
  const { api, view, c } = await onHost("host-a");
  c.open(1, false);
  await api.answer_("session", 1, session(1, "host-a"));
  c.addResource("https://docs.example.org/", false);
  c.open(1, false);
  await api.answer_("addResource", 1, ok({ url: "https://docs.example.org/" }));
  const reads = api.pending.filter((p) => p.name === "session");
  reads[1].resolve({ ok: false, error: "offline" });
  for (let k = 0; k < 10; k++) await Promise.resolve();
  reads[0].resolve(session(1, "host-a"));
  for (let k = 0; k < 10; k++) await Promise.resolve();
  assert.equal(view.drawn.filter((d) => d[0] === "session").length, 1, "nothing drawn after the first");
});

// Review P74-C1: leaving for another host and coming back does not stop
// a change from being followed through.
const flush = async () => { for (let k = 0; k < 10; k++) await Promise.resolve(); };
/** Leaves host A for B and comes back: A's settings answer, its list and
 * session `id` (if given) are requested again and left pending. */
async function awayAndBack(api, c, id) {
  c.selectHost("host-b");
  c.selectHost("host-a");
  const loads = api.pending.filter((p) => p.name === "getHost" && p.args[0] === "host-a");
  loads.at(-1).resolve(settings("host-a"));
  await flush();
  if (id !== undefined) c.open(id, false);
}

test("End across A, B, A: the list and session read after returning but before End are not drawn", async () => {
  const { api, view, c } = await onHost("host-a");
  c.open(1, false);
  await api.answer_("session", 1, session(1, "host-a"));
  c.end();
  await awayAndBack(api, c, 1);
  const oldList = api.pending.filter((p) => p.name === "sessions").at(-1);
  const oldRead = api.pending.filter((p) => p.name === "session").at(-1);
  await api.answer_("end", 1, ok({ ended: true }));
  const newList = api.pending.filter((p) => p.name === "sessions").at(-1);
  const newRead = api.pending.filter((p) => p.name === "session").at(-1);
  assert.notEqual(newList, oldList, "the list read again");
  assert.notEqual(newRead, oldRead, "the session read again");
  const drawnLists = view.drawn.filter((d) => d[0] === "sessions").length;
  const drawnSessions = view.drawn.filter((d) => d[0] === "session").length;
  oldList.resolve(ok({ sessions: [row(1, "active")] }));
  oldRead.resolve(session(1, "host-a"));
  await flush();
  assert.equal(view.drawn.filter((d) => d[0] === "sessions").length, drawnLists);
  assert.equal(view.drawn.filter((d) => d[0] === "session").length, drawnSessions);
  newList.resolve(ok({ sessions: [row(1, "ended")] }));
  newRead.resolve(ended(1));
  await flush();
  assert.equal(view.last("sessions")[1][0].ended, true);
  assert.equal(view.last("session")[1].ended, true);
});

test("End completing while host B is on screen reads nothing for A", async () => {
  const { api, c } = await onHost("host-a");
  c.open(1, false);
  await api.answer_("session", 1, session(1, "host-a"));
  c.end();
  c.selectHost("host-b");
  await api.answer_("end", 1, ok({ ended: true }));
  assert.equal(api.pending.filter((p) => p.name === "sessions" || p.name === "session").length, 0);
});

test("an answer across A, B, A reloads the session, without reporting", async () => {
  const { api, view, c } = await onHost("host-a");
  c.open(1, false);
  await api.answer_("session", 1, withConsent(1, "requested"));
  c.answer("/p", true);
  await awayAndBack(api, c, 1);
  const oldRead = api.pending.filter((p) => p.name === "session").at(-1);
  await api.answer_("answer", 1, ok({}));
  const newRead = api.pending.filter((p) => p.name === "session").at(-1);
  assert.notEqual(newRead, oldRead);
  oldRead.resolve(withConsent(1, "requested"));
  await flush();
  newRead.resolve(withConsent(1, "allowed"));
  await flush();
  assert.equal(view.last("session")[1].consents[0].state, "allowed");
  assert.equal(view.last("answered"), undefined);
});

test("failed reloads across A, B, A do not let the older reads through", async () => {
  const { api, view, c } = await onHost("host-a");
  c.open(1, false);
  await api.answer_("session", 1, session(1, "host-a"));
  c.end();
  await awayAndBack(api, c, 1);
  const oldList = api.pending.filter((p) => p.name === "sessions").at(-1);
  const oldRead = api.pending.filter((p) => p.name === "session").at(-1);
  await api.answer_("end", 1, ok({ ended: true }));
  api.pending.filter((p) => p.name === "sessions").at(-1).resolve({ ok: false, error: "offline" });
  api.pending.filter((p) => p.name === "session").at(-1).resolve({ ok: false, error: "offline" });
  await flush();
  const lists = view.drawn.filter((d) => d[0] === "sessions").length;
  const sessions = view.drawn.filter((d) => d[0] === "session").length;
  oldList.resolve(ok({ sessions: [row(1, "active")] }));
  oldRead.resolve(session(1, "host-a"));
  await flush();
  assert.equal(view.drawn.filter((d) => d[0] === "sessions").length, lists);
  assert.equal(view.drawn.filter((d) => d[0] === "session").length, sessions);
});

test("a save across A, B, A: settings read before it completes are not drawn after it", async () => {
  const { api, view, c } = await onHost("host-a");
  c.save({ enabled: false, roots: ["/new"], denylist: [] });
  c.selectHost("host-b");
  c.selectHost("host-a");
  const before = api.pending.filter((p) => p.name === "getHost" && p.args[0] === "host-a").at(-1);
  await api.answer_("putHost", "host-a", ok({ enabled: false, roots: ["/new"] }));
  assert.equal(view.last("saved"), undefined, "not reported after leaving");
  const after = api.pending.filter((p) => p.name === "getHost" && p.args[0] === "host-a").at(-1);
  assert.notEqual(after, before, "settings read again");
  before.resolve(settings("host-a"));
  await flush();
  after.resolve(ok({ enabled: false, roots: ["/new"], denylist: [], saved: true }));
  await flush();
  assert.deepEqual(view.last("hostSettings")[1].roots, ["/new"]);
  assert.equal(view.drawn.filter((d) => d[0] === "hostSettings").length, 2, "the first load and the re-read");
  assert.equal(c.target(), "host-a");
  assert.ok(api.pending.some((p) => p.name === "sessions"), "the list follows the first draw");
});

test("a start across A, B, A re-reads the list, without reporting or opening", async () => {
  const { api, view, c } = await onHost("host-a");
  c.start("x");
  await awayAndBack(api, c);
  const oldList = api.pending.filter((p) => p.name === "sessions").at(-1);
  await api.answer_("start", "host-a", ok({ session_id: 9 }));
  assert.equal(view.last("started"), undefined);
  const newList = api.pending.filter((p) => p.name === "sessions").at(-1);
  assert.notEqual(newList, oldList);
  oldList.resolve(ok({ sessions: [] }));
  await flush();
  newList.resolve(ok({ sessions: [row(9, "active")] }));
  await flush();
  assert.deepEqual(view.last("sessions")[1].map((r) => r.session_id), [9]);
  assert.equal(api.pending.filter((p) => p.name === "session").length, 0, "not opened");
});

// Reviews P75-C1, P77-C1: a save reads back every field it saved, and the
// next save cannot start until it has.
test("a save is read back, and the next waits until it is", async () => {
  const { api, view, c } = await onHost("host-a");
  c.save({ enabled: false, roots: ["/first"], denylist: ["old"] });
  await api.answer_("putHost", "host-a", ok({ enabled: false, roots: ["/first"] }));
  assert.equal(view.last("saveEnabled")[1], false, "still saving: reading back");
  // A second save is refused while the read-back is pending.
  await c.save({ enabled: true, roots: ["/second"], denylist: ["new"] });
  assert.equal(api.pending.filter((p) => p.name === "putHost").length, 0);
  await api.answer_("getHost", "host-a", ok({ enabled: false, roots: ["/first"], denylist: ["old"], saved: true }));
  assert.equal(view.last("hostSettings")[2], true, "the save's message is kept");
  assert.equal(view.last("saveEnabled")[1], true);
  c.save({ enabled: true, roots: ["/second"], denylist: ["new"] });
  await api.answer_("putHost", "host-a", ok({ enabled: true, roots: ["/second"] }));
  await api.answer_("getHost", "host-a", ok({ enabled: true, roots: ["/second"], denylist: ["new"], saved: true }));
  const last = view.last("hostSettings")[1];
  assert.deepEqual([last.enabled, last.roots, last.denylist], [true, ["/second"], ["new"]]);
});

test("the review's ordering: a save after leaving and coming back, then another", async () => {
  const { api, view, c } = await onHost("host-a");
  c.save({ enabled: true, roots: ["/first"], denylist: ["old"] });
  await awayAndBack(api, c);
  await api.answer_("putHost", "host-a", ok({ enabled: true, roots: ["/first"] }));
  // Its read-back R1 is pending: the next save cannot start.
  const r1 = api.pending.filter((p) => p.name === "getHost").at(-1);
  await c.save({ enabled: false, roots: ["/first"], denylist: ["new"] });
  assert.equal(api.pending.filter((p) => p.name === "putHost").length, 0);
  r1.resolve(ok({ enabled: true, roots: ["/first"], denylist: ["old"], saved: true }));
  await flush();
  c.save({ enabled: false, roots: ["/first"], denylist: ["new"] });
  await api.answer_("putHost", "host-a", ok({ enabled: false, roots: ["/first"] }));
  await api.answer_("getHost", "host-a", ok({ enabled: false, roots: ["/first"], denylist: ["new"], saved: true }));
  const last = view.last("hostSettings")[1];
  assert.deepEqual([last.enabled, last.denylist], [false, ["new"]]);
});

test("a failed read-back releases Save, and no earlier read is drawn after it", async () => {
  const { api, view, c } = await onHost("host-a");
  c.save({ enabled: true, roots: ["/first"], denylist: [] });
  c.selectHost("host-b");
  c.selectHost("host-a");
  // The load sent on returning is still pending when the save completes.
  const returnLoad = api.pending.filter((p) => p.name === "getHost" && p.args[0] === "host-a").at(-1);
  await api.answer_("putHost", "host-a", ok({ enabled: true, roots: ["/first"] }));
  const readBack = api.pending.filter((p) => p.name === "getHost").at(-1);
  assert.notEqual(readBack, returnLoad);
  readBack.resolve({ ok: false, error: "offline" });
  await flush();
  assert.equal(c.saving.size, 0, "the guard is released");
  const drawn = view.drawn.filter((d) => d[0] === "hostSettings").length;
  returnLoad.resolve(settings("host-a"));
  await flush();
  assert.equal(view.drawn.filter((d) => d[0] === "hostSettings").length, drawn, "the older load is not drawn");
});

// Review P76-C1: one save at a time per host, so save answers cannot
// cross.
test("a second save waits for the first: answers cannot arrive reversed", async () => {
  const { api, view, c } = await onHost("host-a");
  assert.equal(view.last("saveEnabled")[1], true);
  c.save({ enabled: true, roots: ["/first"], denylist: [] });
  assert.equal(view.last("saveEnabled")[1], false, "Save disabled while saving");
  await c.save({ enabled: true, roots: ["/second"], denylist: [] });
  assert.equal(api.pending.filter((p) => p.name === "putHost").length, 1, "the second is refused");
  await api.answer_("putHost", "host-a", ok({ enabled: true, roots: ["/first"] }));
  await api.answer_("getHost", "host-a", ok({ enabled: true, roots: ["/first"], denylist: [], saved: true }));
  assert.equal(view.last("saveEnabled")[1], true);
  c.save({ enabled: true, roots: ["/second"], denylist: [] });
  await api.answer_("putHost", "host-a", ok({ enabled: true, roots: ["/second"] }));
  assert.deepEqual(view.last("saved")[1].data.roots, ["/second"]);
});

test("a save in flight blocks saving the same host after leaving and coming back", async () => {
  const { api, view, c } = await onHost("host-a");
  c.save({ enabled: true, roots: ["/first"], denylist: [] });
  await awayAndBack(api, c);
  assert.equal(c.target(), "host-a");
  assert.equal(view.last("saveEnabled")[1], false, "still saving host A");
  await c.save({ enabled: true, roots: ["/second"], denylist: [] });
  assert.equal(api.pending.filter((p) => p.name === "putHost").length, 1);
  await api.answer_("putHost", "host-a", ok({ enabled: true, roots: ["/first"] }));
  assert.equal(view.last("saveEnabled")[1], false, "until it is read back");
  await api.answer_("getHost", "host-a", settings("host-a"));
  assert.equal(view.last("saveEnabled")[1], true);
});

test("a failed save enables Save again and reads nothing", async () => {
  const { api, view, c } = await onHost("host-a");
  c.save({ enabled: true, roots: ["/x"], denylist: [] });
  await api.answer_("putHost", "host-a", { ok: false, error: "Enter your password again" });
  assert.equal(view.last("saveEnabled")[1], true);
  assert.equal(view.last("saved")[1].ok, false);
  assert.equal(api.pending.filter((p) => p.name === "getHost").length, 0);
});

// Review P78-C1: after a failed read-back, the settings on screen are not
// used until they read back.
test("a failed read-back after old settings were drawn: nothing saved or started from them", async () => {
  const { api, view, c } = await onHost("host-a");
  c.save({ enabled: false, roots: ["/new"], denylist: ["new"] });
  // Leave and come back; the load on returning draws the old settings.
  await awayAndBack(api, c);
  assert.deepEqual(view.last("hostSettings")[1].roots, ["/host-a"]);
  await api.answer_("putHost", "host-a", ok({ enabled: false, roots: ["/new"] }));
  api.pending.filter((p) => p.name === "getHost").at(-1).resolve({ ok: false, error: "offline" });
  await flush();
  assert.ok(view.last("settingsUnavailable"), "the owner is told");
  assert.equal(c.target(), null);
  assert.equal(c.canSave(), false);
  await c.save({ enabled: true, roots: ["/host-a"], denylist: [] });
  await c.start("x");
  assert.equal(api.pending.filter((p) => p.name === "putHost" || p.name === "start").length, 0);
  // Reloading recovers.
  c.reloadSettings();
  await api.answer_("getHost", "host-a", ok({ enabled: false, roots: ["/new"], denylist: ["new"], saved: true }));
  assert.deepEqual(view.last("hostSettings")[1].roots, ["/new"]);
  assert.equal(view.last("saveEnabled")[1], true);
  assert.equal(c.target(), "host-a");
});

test("a failed read-back without leaving also stops Save until a reload", async () => {
  const { api, view, c } = await onHost("host-a");
  c.save({ enabled: true, roots: ["/x"], denylist: [] });
  await api.answer_("putHost", "host-a", ok({ enabled: true, roots: ["/x"] }));
  await api.answer_("getHost", "host-a", { ok: false, error: "offline" });
  assert.ok(view.last("settingsUnavailable"));
  assert.equal(c.canSave(), false);
});

test("a save sends back the destination its settings were read for (review P412)", async () => {
  const { api, c } = await onHost("host-a");
  c.save({ enabled: true, roots: ["/x"], denylist: [] });
  await Promise.resolve();
  const put = api.pending.at(-1);
  assert.equal(put.name, "putHost");
  assert.deepEqual(put.args[1], { enabled: true, roots: ["/x"], denylist: [], destination: "d-host-a" });
});

test("Discover sends the destination its settings were read for (review P416)", async () => {
  const { api, c } = await onHost("host-a");
  c.start("find the tool");
  await Promise.resolve();
  const start = api.pending.at(-1);
  assert.equal(start.name, "start");
  assert.deepEqual(start.args, ["host-a", "find the tool", "d-host-a"]);
});

/** A timer the test runs: `schedule(fn, ms)` keeps `fn` until `tick()`. */
function manualTimer() {
  const due = [];
  const schedule = (fn, ms) => { due.push({ fn, ms }); };
  schedule.due = due;
  schedule.tick = async () => {
    const d = due.shift();
    assert.ok(d, "a read is scheduled");
    d.fn();
    for (let k = 0; k < 10; k++) await Promise.resolve();
    return d.ms;
  };
  return schedule;
}

const running = (id, host) => session(id, host);

test("a running session is followed to its end, and the list then shows it ended", async () => {
  const api = deferredApi();
  const view = recordingView();
  const schedule = manualTimer();
  const c = new DiscoveryController(api, view, schedule);
  c.selectHost("host-a");
  await api.answer_("getHost", "host-a", settings("host-a"));
  await api.answer_("sessions", "host-a", ok({ sessions: [] }));
  c.open(7, true);
  await api.answer_("session", 7, running(7, "host-a"));
  assert.equal(schedule.due.length, 1, "the running session is read again");
  assert.ok((await schedule.tick()) <= 5000);
  await api.answer_("session", 7, running(7, "host-a"));
  assert.equal(schedule.due.length, 1, "still running: read again");
  await schedule.tick();
  await api.answer_("session", 7, ended(7, "host-a"));
  assert.equal(view.last("session")[1].ended, true);
  assert.equal(schedule.due.length, 0, "an ended session is not read again");
  await api.answer_("sessions", "host-a", ok({ sessions: [{ session_id: 7, ended: true }] }));
  assert.equal(view.last("sessions")[1][0].ended, true);
});

test("a followed session whose reads fail is tried again, and the page says so", async () => {
  const api = deferredApi();
  const view = recordingView();
  const schedule = manualTimer();
  const c = new DiscoveryController(api, view, schedule);
  c.selectHost("host-a");
  await api.answer_("getHost", "host-a", settings("host-a"));
  await api.answer_("sessions", "host-a", ok({ sessions: [] }));
  c.open(7, true);
  await api.answer_("session", 7, running(7, "host-a"));
  for (let n = 1; n <= 3; n++) {
    await schedule.tick();
    await api.answer_("session", 7, { ok: false, error: "unreachable" });
    assert.equal(schedule.due.length, 1, `tried again after failure ${n}`);
  }
  assert.deepEqual(view.last("followStale").slice(1), [true]);
  await schedule.tick();
  await api.answer_("session", 7, running(7, "host-a"));
  assert.deepEqual(view.last("followStale").slice(1), [false]);
});

test("following stops when the owner leaves the session", async () => {
  const api = deferredApi();
  const view = recordingView();
  const schedule = manualTimer();
  const c = new DiscoveryController(api, view, schedule);
  c.selectHost("host-a");
  await api.answer_("getHost", "host-a", settings("host-a"));
  await api.answer_("sessions", "host-a", ok({ sessions: [] }));
  c.open(7, true);
  await api.answer_("session", 7, running(7, "host-a"));
  c.selectHost("host-b");
  await api.answer_("getHost", "host-b", settings("host-b"));
  await api.answer_("sessions", "host-b", ok({ sessions: [] }));
  await schedule.tick();
  assert.equal(api.pending.filter((p) => p.name === "session").length, 0);
  assert.equal(schedule.due.length, 0);
});

test("a followed read the same as the one drawn is not drawn again", async () => {
  const api = deferredApi();
  const view = recordingView();
  const schedule = manualTimer();
  const c = new DiscoveryController(api, view, schedule);
  c.selectHost("host-a");
  await api.answer_("getHost", "host-a", settings("host-a"));
  await api.answer_("sessions", "host-a", ok({ sessions: [] }));
  c.open(7, true);
  await api.answer_("session", 7, running(7, "host-a"));
  await schedule.tick();
  await api.answer_("session", 7, running(7, "host-a"));
  assert.equal(view.drawn.filter((d) => d[0] === "session").length, 1);
  assert.equal(schedule.due.length, 1, "still followed");
  await schedule.tick();
  await api.answer_("session", 7, ok({ ...running(7, "host-a").data, operations_left: 3 }));
  assert.equal(view.drawn.filter((d) => d[0] === "session").length, 2);
});

test("a followed read whose answer could not be read is a failed read, tried again (review P421 finding 4)", async () => {
  const api = deferredApi();
  const view = recordingView();
  const schedule = manualTimer();
  const c = new DiscoveryController(api, view, schedule);
  c.selectHost("host-a");
  await api.answer_("getHost", "host-a", settings("host-a"));
  await api.answer_("sessions", "host-a", ok({ sessions: [] }));
  c.open(7, true);
  await api.answer_("session", 7, running(7, "host-a"));
  for (let n = 1; n <= 3; n++) {
    await schedule.tick();
    await api.answer_("session", 7, ok(null));
    assert.equal(schedule.due.length, 1, `tried again after unreadable answer ${n}`);
  }
  assert.deepEqual(view.last("followStale").slice(1), [true]);
  await schedule.tick();
  await api.answer_("session", 7, running(7, "host-a"));
  assert.deepEqual(view.last("followStale").slice(1), [false]);
});

test("End discovery whose read fails keeps following until a read shows it ended (review P421 finding 6)", async () => {
  const api = deferredApi();
  const view = recordingView();
  const schedule = manualTimer();
  const c = new DiscoveryController(api, view, schedule);
  c.selectHost("host-a");
  await api.answer_("getHost", "host-a", settings("host-a"));
  await api.answer_("sessions", "host-a", ok({ sessions: [] }));
  c.open(7, true);
  await api.answer_("session", 7, running(7, "host-a"));
  c.end();
  await api.answer_("end", 7, ok({ ended: true }));
  await api.answer_("session", 7, { ok: false, error: "unreachable" });
  assert.equal(schedule.due.length, 1, "the ended session is read again");
  await schedule.tick();
  await api.answer_("session", 7, ended(7));
  assert.equal(view.last("session")[1].ended, true);
  assert.equal(schedule.due.length, 0, "an ended session is not read again");
  const relists = api.pending.filter((p) => p.name === "sessions").length;
  assert.ok(relists >= 1, "the list is read again");
});

test("End discovery read back as ended lists the host's sessions once", async () => {
  const api = deferredApi();
  const view = recordingView();
  const schedule = manualTimer();
  const c = new DiscoveryController(api, view, schedule);
  c.selectHost("host-a");
  await api.answer_("getHost", "host-a", settings("host-a"));
  await api.answer_("sessions", "host-a", ok({ sessions: [] }));
  c.open(7, true);
  await api.answer_("session", 7, running(7, "host-a"));
  c.end();
  await api.answer_("end", 7, ok({ ended: true }));
  await api.answer_("session", 7, ended(7));
  assert.equal(api.pending.filter((p) => p.name === "sessions").length, 1);
});

test("End discovery that fails before the desk lists the host again when a read later shows it ended (review P422 finding 6)", async () => {
  const api = deferredApi();
  const view = recordingView();
  const schedule = manualTimer();
  const c = new DiscoveryController(api, view, schedule);
  c.selectHost("host-a");
  await api.answer_("getHost", "host-a", settings("host-a"));
  await api.answer_("sessions", "host-a", ok({ sessions: [] }));
  c.open(7, true);
  await api.answer_("session", 7, running(7, "host-a"));
  c.end();
  await api.answer_("end", 7, { ok: false, error: "Update Desk could not be reached" });
  await api.answer_("sessions", "host-a", ok({ sessions: [{ session_id: 7, ended: false }] }));
  await api.answer_("session", 7, running(7, "host-a"));
  assert.equal(schedule.due.length, 1, "still running: followed");
  await schedule.tick();
  await api.answer_("session", 7, ended(7, "host-a"));
  assert.equal(
    api.pending.filter((p) => p.name === "sessions").length,
    1,
    "the list is read again once a read shows the session ended"
  );
});
