// The Discovery section's behaviour (DESIGN 7.8; PLAN Task 20b Part 3;
// reviews P68-C2 to P74-C1), apart from the page: `api` makes the requests
// and `view` draws. Answers can arrive out of order, and the owner can move
// on, and come back, while one is pending. Two rules follow:
// - Reads are ordered. The settings, the session list and a session are
//   each drawn only from their newest read, and never from one sent
//   before a change to what they show.
// - A change is followed through by identity. When an action completes,
//   what it changed is read again if it is on screen then: its host if
//   that host is selected, its session if the owner is on it, however
//   the owner got there. Only reporting the result, focus and opening a
//   new session need the owner never to have left.
// Settings are saved, and sessions started, only for the host whose
// settings loaded. A start also starts the assistant, which takes a while:
// one start at a time. The session the owner is on is read again every few
// seconds while it runs, until it ends; the list is then read again.
"use strict";

class DiscoveryController {
  /**
   * `api`: async methods answering `{ ok, data }` or `{ ok: false, error }`:
   * getHost(host), putHost(host, values), sessions(host), start(host,
   * request), session(id), answer(id, path, allow), addResource(id, url),
   * end(id).
   * `view`: hostLoading(host), hostFailed(error), hostSettings(data,
   * keepMessage), saveEnabled(enabled), settingsUnavailable(error),
   * saved(result), sessions(list), starting(pending), started(result),
   * session(data, focus), answered(result), added(result),
   * followStale(stale).
   * `schedule(fn, ms)`: runs `fn` once, `ms` later.
   */
  constructor(api, view, schedule = (fn, ms) => setTimeout(fn, ms)) {
    this.api = api;
    this.view = view;
    this.schedule = schedule;
    // Following the running session the owner is on: whether a read is
    // scheduled, whether the session drawn runs, the failed reads in a
    // row, the snapshot drawn last, and the session End listed the host
    // for.
    this.followPending = false;
    this.running = false;
    this.followFailures = 0;
    this.drawnSnapshot = null;
    this.relistedAtEnd = null;
    this.selected = null;
    this.loaded = null;
    // Navigation: the owner chose a host, or opened a session. A refresh
    // is not navigation (review P70-C1).
    this.hostGen = 0;
    this.nav = 0;
    // The session the owner navigated to, and the one shown.
    this.intended = null;
    this.session = null;
    // Reads of a session, in the order they were sent: a snapshot older
    // than one drawn, or than the reload after an action, is not drawn.
    this.readSeq = 0;
    this.drawnSeq = 0;
    this.floorSeq = 0;
    // The same for the host's session list (review P71-C2) and its
    // settings (review P74-C1).
    this.listSeq = 0;
    this.listDrawn = 0;
    this.listFloor = 0;
    this.settingsSeq = 0;
    this.settingsDrawn = 0;
    this.settingsFloor = 0;
    // Hosts with a save in flight: one save at a time per host, so their
    // answers cannot cross (review P76-C1).
    this.saving = new Set();
    this.starting = false;
  }

  /** Save is possible when the selected host's settings are on screen and
   * no save of that host is in flight. */
  canSave() {
    return this.target() !== null && !this.saving.has(this.selected);
  }

  /** The host whose settings are on screen, or null while none are. */
  target() {
    return this.loaded !== null && this.loaded === this.selected ? this.loaded : null;
  }

  async selectHost(host) {
    this.selected = host;
    this.loaded = null;
    this.intended = null;
    this.session = null;
    const hostGen = ++this.hostGen;
    this.nav++;
    // No read sent before this is drawn.
    this.floorSeq = this.readSeq + 1;
    this.listFloor = this.listSeq + 1;
    this.view.hostLoading(host);
    await this.loadSettings(hostGen, true);
  }

  /** Reads the selected host's settings and draws them if they are the
   * newest; the first time, the session list follows. Answers `drawn`,
   * `failed` (the read failed while still current) or `stale`. */
  async loadSettings(hostGen, report, keepMessage) {
    const host = this.selected;
    const seq = ++this.settingsSeq;
    const r = await this.api.getHost(host);
    if (hostGen !== this.hostGen) return "stale";
    if (seq < this.settingsFloor || seq <= this.settingsDrawn) return "stale";
    if (!r.ok) {
      if (report) this.view.hostFailed(r.error);
      return "failed";
    }
    this.settingsDrawn = seq;
    const first = this.loaded === null;
    this.loaded = host;
    this.destination = r.data.destination ?? null;
    this.view.hostSettings(r.data, keepMessage);
    this.view.saveEnabled(this.canSave());
    if (first) await this.listSessions(hostGen);
    return "drawn";
  }

  /** Reads the selected host's settings again: the recovery when they are
   * not known to be current. Any older read is already kept from drawing,
   * by the floor a save raised or by drawing only the newest. */
  reloadSettings() {
    if (this.selected === null) return;
    return this.loadSettings(this.hostGen, true, false);
  }

  /** Reads the host's session list and draws it if it is the newest; a
   * failed read leaves the list shown. */
  async listSessions(hostGen) {
    const host = this.selected;
    const seq = ++this.listSeq;
    const r = await this.api.sessions(host);
    if (hostGen !== this.hostGen) return;
    if (seq < this.listFloor || seq <= this.listDrawn || !r.ok) return;
    this.listDrawn = seq;
    this.view.sessions(r.data.sessions);
  }

  /** The list changed (a session started or ended): lists read before
   * now are not drawn, and it is read again. */
  relist(hostGen) {
    if (hostGen !== this.hostGen) return;
    this.listFloor = this.listSeq + 1;
    this.listSessions(hostGen);
  }

  /** The owner opens session `id` of the host on screen. */
  open(id, focus) {
    this.nav++;
    this.intended = id;
    return this.read(focus);
  }

  /** Reads the session the owner navigated to again, without navigating. */
  refresh() {
    if (this.intended !== null) return this.read(false);
  }

  /** Reads the intended session and draws it, if it is still the one the
   * owner is on, belongs to the host on screen, and is the newest
   * snapshot. A `followed` read the same as the one drawn is not drawn
   * again. */
  async read(focus, followed = false) {
    const nav = this.nav;
    const id = this.intended;
    const host = this.selected;
    const seq = ++this.readSeq;
    const r = await this.api.session(id);
    if (nav !== this.nav) return false;
    if (seq < this.floorSeq || seq <= this.drawnSeq) return false;
    if (!r.ok || !r.data) {
      if (this.session === id && this.running) {
        this.followFailures++;
        if (this.followFailures === 3) this.view.followStale(true);
        this.follow();
      }
      return false;
    }
    if (r.data.host_id !== host) return false;
    this.drawnSeq = seq;
    const wasRunning = this.session === id && this.running;
    const snapshot = JSON.stringify(r.data);
    const unchanged = followed && this.session === id && snapshot === this.drawnSnapshot;
    this.session = id;
    this.running = !r.data.ended;
    if (this.followFailures >= 3) this.view.followStale(false);
    this.followFailures = 0;
    this.drawnSnapshot = snapshot;
    if (!unchanged) this.view.session(r.data, focus);
    if (this.running) this.follow();
    else if (wasRunning && this.relistedAtEnd !== id) this.relist(this.hostGen);
    return true;
  }

  /** Reads the session the owner is on again, a few seconds from now,
   * longer after failed reads; one read is scheduled at a time, and none
   * once the owner has left the session (review P416). */
  follow() {
    if (this.followPending) return;
    this.followPending = true;
    const wait = Math.min(3000 * 2 ** this.followFailures, 30000);
    this.schedule(() => {
      this.followPending = false;
      if (this.intended === null || !this.running) return;
      this.read(false, true);
    }, wait);
  }

  /** Saves the selected host's settings, with the destination they were
   * read for (review P412): a host moved since is refused, saving nothing.
   * One save of a host at a time,
   * from its request until what it saved is read back (reviews P76-C1,
   * P77-C1). When it completes on the selected host, no settings read sent
   * before is drawn, and every field is read back, so the next save
   * starts from what is stored. If the read-back fails, the settings on
   * screen are not used until they read back (review P78-C1). A read sent
   * before the save, such as a Reload, may still draw while the save is in
   * flight; its completion makes every such read out of date, and the
   * guard holds until the read-back is done (review P79-C1). */
  async save(values) {
    if (!this.canSave()) return;
    const host = this.target();
    const hostGen = this.hostGen;
    this.saving.add(host);
    this.view.saveEnabled(false);
    try {
      const r = await this.api.putHost(host, { ...values, destination: this.destination });
      const stayed = hostGen === this.hostGen;
      if (stayed) this.view.saved(r);
      if (!r.ok || host !== this.selected) return;
      this.settingsFloor = this.settingsSeq + 1;
      const hostGen2 = this.hostGen;
      if ((await this.loadSettings(hostGen2, false, stayed)) === "failed" && hostGen2 === this.hostGen) {
        // What is on screen may predate the save: nothing is saved or
        // started from it until the settings read back (review P78-C1).
        this.loaded = null;
        this.view.settingsUnavailable("Saved, but the settings could not be read back. Reload them before changing anything.");
      }
    } finally {
      this.saving.delete(host);
      if (host === this.selected) this.view.saveEnabled(this.canSave());
    }
  }

  async start(request) {
    const host = this.target();
    if (host === null || this.starting) return;
    const hostGen = this.hostGen;
    const nav = this.nav;
    this.starting = true;
    this.view.starting(true);
    let r;
    try {
      r = await this.api.start(host, request, this.destination);
    } finally {
      this.starting = false;
      this.view.starting(false);
    }
    if (hostGen === this.hostGen) this.view.started(r);
    if (host === this.selected) this.relist(this.hostGen);
    if (!r.ok) return;
    // Opened only if the owner has not gone elsewhere meanwhile.
    if (nav !== this.nav) return;
    await this.open(r.data.session_id, true);
  }

  /** Runs `act` on the session shown. Then the result is reported, with
   * focus, only if the owner never left; and the session is read again if
   * its host is selected and the owner is on it now, even after leaving
   * and coming back (reviews P73-C1, P74-C1). */
  async onSession(act, report, focus) {
    const id = this.session;
    if (id === null || id !== this.intended) return;
    const nav = this.nav;
    const host = this.selected;
    const r = await act(id);
    const stayed = nav === this.nav;
    if (stayed) report(r);
    if (host === this.selected) await this.changed(id, stayed && focus);
  }

  /** Session `id` changed: no read sent before now is drawn, and it is read
   * again if it is the session the owner is on. */
  changed(id, focus) {
    if (id !== this.intended) return;
    this.floorSeq = this.readSeq + 1;
    return this.read(focus);
  }

  /** Answers request `request` to read `path` (review P421 finding 4): the
   * desk takes it only while that request is the one waiting. */
  answer(path, request, allow) {
    return this.onSession((id) => this.api.answer(id, path, request, allow), (r) => this.view.answered(r), true);
  }

  addResource(url, focus) {
    return this.onSession((id) => this.api.addResource(id, url), (r) => this.view.added(r), focus);
  }

  /** Ends the session shown. The host's list changed whatever the owner
   * looks at now, so it is read again if the host is selected (reviews
   * P72-C1, P74-C1); the session is read again at once if the owner is on
   * it now (reviews P71-C1, P73-C1). A followed session stays followed
   * until a read shows it ended (review P421 finding 6); a read that fails
   * is tried again. Once the desk answered that it ended the session, the
   * read that shows it ended does not list the host again; after an End
   * that failed, it does (review P422 finding 6). */
  async end() {
    const id = this.session;
    if (id === null || id !== this.intended) return;
    const host = this.selected;
    const nav = this.nav;
    const r = await this.api.end(id);
    if (host !== this.selected) return;
    this.relist(this.hostGen);
    if (r?.ok) this.relistedAtEnd = id;
    await this.changed(id, nav === this.nav);
  }
}

if (typeof module === "object") module.exports = { DiscoveryController };
