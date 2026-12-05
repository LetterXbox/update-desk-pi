// The assistant panel's state (DESIGN 7.6; PLAN Task 19): a snapshot of the
// latest conversation, then the server's events in sequence order. No DOM
// here, so it is tested in Node (tests/js/panel.test.js).
"use strict";

class PanelModel {
  constructor() {
    // The last event applied; null until a snapshot is loaded.
    this.seq = null;
    // Events that arrived while no snapshot was loaded.
    this.pending = [];
    this.conversation = null;
    this.ended = true;
    this.phase = "none";
    this.rows = [];
    // The assistant row being streamed.
    this.live = null;
    this.contextFull = false;
  }

  // Forgets the sequence: events are held until the next snapshot.
  unsync() {
    this.seq = null;
    this.pending = [];
  }

  // Loads a snapshot, then the events held meanwhile. Returns true if
  // another snapshot is needed.
  snapshot(s) {
    this.seq = s.seq;
    this.conversation = s.conversation;
    this.ended = s.ended;
    this.phase = s.phase;
    this.rows = s.rows.map((r) => ({ role: r.role, text: r.text }));
    this.live = null;
    this.contextFull = s.context_full;
    const held = this.pending;
    this.pending = [];
    for (const e of held) if (this.event(e)) return true;
    return false;
  }

  // Applies one event. Returns true if events were missed and a snapshot
  // is needed.
  event(e) {
    if (this.seq === null) {
      this.pending.push(e);
      return false;
    }
    // Already in the snapshot.
    if (e.seq <= this.seq) return false;
    if (e.seq !== this.seq + 1) {
      this.unsync();
      this.pending.push(e);
      return true;
    }
    this.seq = e.seq;
    // A new conversation is announced; its number says nothing about its
    // age, since numbers can be reused (review P58-C4).
    if (e.t === "conversation") {
      this.conversation = e.conversation;
      this.rows = [];
      this.live = null;
      this.ended = false;
      this.contextFull = false;
      return false;
    }
    // Another conversation's: an earlier one's, not shown.
    if (e.conversation !== null && e.conversation !== this.conversation) return false;
    switch (e.t) {
      case "state":
        this.phase = e.phase;
        if (e.phase === "none") {
          this.ended = true;
          this.live = null;
        }
        break;
      case "start":
        this.live = { role: "assistant", text: "" };
        this.rows.push(this.live);
        break;
      case "delta":
        if (!this.live) {
          this.live = { role: "assistant", text: "" };
          this.rows.push(this.live);
        }
        this.live.text += e.text;
        break;
      case "row":
        if (e.role === "assistant" && this.live) {
          this.live.text = e.text;
          this.live = null;
        } else {
          this.rows.push({ role: e.role, text: e.text });
        }
        break;
      case "context_full":
        this.contextFull = true;
        break;
    }
    return false;
  }

  canSend() {
    return this.seq !== null && (this.phase === "none" || this.phase === "idle");
  }

  canStop() {
    return this.seq !== null && this.phase === "running";
  }

  canEnd() {
    return this.seq !== null && (this.phase === "idle" || this.phase === "running");
  }
}

if (typeof module === "object") module.exports = { PanelModel };
