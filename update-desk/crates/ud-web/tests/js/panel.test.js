// The assistant panel's state model (static/panel.js; PLAN Task 19, review
// P57-C3, C4, C7). Run with `node --test crates/ud-web/tests/js/panel.test.js`.
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const { PanelModel } = require("../../static/panel.js");

const snap = (o) => ({
  seq: 0, phase: "none", conversation: null, ended: true, context_full: false, rows: [], ...o,
});

test("controls follow the snapshot's phase, on any page", () => {
  const m = new PanelModel();
  assert.equal(m.canSend(), false, "nothing before a snapshot");
  m.snapshot(snap({ seq: 7, phase: "running", conversation: 3, ended: false }));
  assert.equal(m.canSend(), false);
  assert.equal(m.canStop(), true);
  m.snapshot(snap({ seq: 9, phase: "idle", conversation: 3, ended: false }));
  assert.equal(m.canSend(), true);
  assert.equal(m.canStop(), false);
});

test("a missed event asks for a snapshot, which restores the phase", () => {
  const m = new PanelModel();
  m.snapshot(snap({ seq: 1, phase: "idle", conversation: 1, ended: false }));
  assert.equal(m.event({ seq: 2, t: "state", phase: "running", conversation: 1 }), false);
  assert.equal(m.canSend(), false);
  // seq 3 (`idle`) is lost.
  assert.equal(m.event({ seq: 4, t: "row", role: "notice", text: "x", conversation: 1 }), true);
  assert.equal(m.canSend(), false, "held until the snapshot");
  assert.equal(m.snapshot(snap({ seq: 4, phase: "idle", conversation: 1, ended: false,
    rows: [{ role: "notice", text: "x" }] })), false);
  assert.equal(m.canSend(), true);
  assert.deepEqual(m.rows.map((r) => r.text), ["x"], "not applied twice");
});

test("events held while loading are applied after the snapshot, once", () => {
  const m = new PanelModel();
  m.event({ seq: 5, t: "row", role: "user", text: "a", conversation: 2 });
  m.event({ seq: 6, t: "row", role: "notice", text: "b", conversation: 2 });
  m.snapshot(snap({ seq: 5, phase: "running", conversation: 2, ended: false,
    rows: [{ role: "user", text: "a" }] }));
  assert.deepEqual(m.rows.map((r) => r.text), ["a", "b"]);
  assert.equal(m.seq, 6);
});

test("an earlier conversation's events do not change the newer one", () => {
  const m = new PanelModel();
  m.snapshot(snap({ seq: 10, phase: "running", conversation: 5, ended: false }));
  m.event({ seq: 11, t: "state", phase: "none", conversation: 4 });
  m.event({ seq: 12, t: "row", role: "notice", text: "old", conversation: 4 });
  assert.equal(m.canStop(), true);
  assert.equal(m.rows.length, 0);
});

test("an ended conversation stays shown; a new one replaces it", () => {
  const m = new PanelModel();
  m.snapshot(snap({ seq: 3, phase: "none", conversation: 1, ended: true,
    rows: [{ role: "user", text: "q" }, { role: "assistant", text: "a" }, { role: "notice", text: "Session ended" }] }));
  assert.equal(m.rows.length, 3);
  assert.equal(m.canSend(), true);
  m.event({ seq: 4, t: "state", phase: "starting", conversation: null });
  assert.equal(m.rows.length, 3, "still the old one while starting");
  m.event({ seq: 5, t: "conversation", conversation: 2 });
  m.event({ seq: 6, t: "row", role: "notice", text: "disclosure", conversation: 2 });
  assert.deepEqual(m.rows.map((r) => r.text), ["disclosure"]);
  assert.equal(m.ended, false);
});

test("streamed text is replaced by the recorded reply", () => {
  const m = new PanelModel();
  m.snapshot(snap({ seq: 0, phase: "running", conversation: 1, ended: false }));
  m.event({ seq: 1, t: "start", conversation: 1 });
  m.event({ seq: 2, t: "delta", text: "he", conversation: 1 });
  m.event({ seq: 3, t: "delta", text: "llo", conversation: 1 });
  assert.equal(m.rows[0].text, "hello");
  m.event({ seq: 4, t: "row", role: "assistant", text: "hello.", conversation: 1 });
  m.event({ seq: 5, t: "state", phase: "idle", conversation: 1 });
  assert.deepEqual(m.rows.map((r) => r.text), ["hello."]);
  assert.equal(m.canSend(), true);
});

test("context full offers a new conversation from the snapshot too", () => {
  const m = new PanelModel();
  m.snapshot(snap({ seq: 2, phase: "idle", conversation: 1, ended: false, context_full: true }));
  assert.equal(m.contextFull, true);
  const n = new PanelModel();
  n.snapshot(snap({ seq: 2, phase: "idle", conversation: 1, ended: false }));
  n.event({ seq: 3, t: "context_full", conversation: 1 });
  assert.equal(n.contextFull, true);
});

test("a session ending keeps its rows shown, marked ended", () => {
  const m = new PanelModel();
  m.snapshot(snap({ seq: 1, phase: "idle", conversation: 1, ended: false,
    rows: [{ role: "user", text: "q" }, { role: "assistant", text: "a" }] }));
  m.event({ seq: 2, t: "row", role: "notice", text: "Session ended by the owner", conversation: 1 });
  m.event({ seq: 3, t: "state", phase: "none", conversation: 1 });
  assert.equal(m.ended, true);
  assert.deepEqual(m.rows.map((r) => r.text), ["q", "a", "Session ended by the owner"]);
  assert.equal(m.canSend(), true);
});

test("conversation numbers reused after removal are still a new conversation", () => {
  // Showing conversation 8, ended; every conversation is then removed, and
  // the next one is numbered 1 again.
  const m = new PanelModel();
  m.snapshot(snap({ seq: 20, phase: "none", conversation: 8, ended: true,
    rows: [{ role: "assistant", text: "old" }] }));
  m.event({ seq: 21, t: "state", phase: "starting", conversation: null });
  m.event({ seq: 22, t: "conversation", conversation: 1 });
  m.event({ seq: 23, t: "row", role: "notice", text: "disclosure", conversation: 1 });
  m.event({ seq: 24, t: "state", phase: "running", conversation: 1 });
  assert.deepEqual(m.rows.map((r) => r.text), ["disclosure"]);
  assert.equal(m.canStop(), true);
  // And when the same number comes back for the conversation shown.
  const n = new PanelModel();
  n.snapshot(snap({ seq: 5, phase: "none", conversation: 1, ended: true,
    rows: [{ role: "assistant", text: "old" }] }));
  n.event({ seq: 6, t: "conversation", conversation: 1 });
  n.event({ seq: 7, t: "row", role: "notice", text: "disclosure", conversation: 1 });
  assert.deepEqual(n.rows.map((r) => r.text), ["disclosure"]);
  assert.equal(n.ended, false);
});
