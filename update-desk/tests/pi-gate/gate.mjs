// One Pi gate run (PLAN Task 0b). Gate tooling, not product code.
//
// Run inside a fresh network namespace with loopback up (run_gate.sh does
// this): node gate.mjs <spec.json> <out-root> <pi-cli.js>
//
// It starts the loopback provider(s), builds a per-launch directory the way
// DESIGN 7.3 describes, spawns Pi with a cleared environment, drives one RPC
// scenario and records a timeline. Pi gets a Node preload (netlog.mjs) that
// logs network attempts; that and UDX_* variables are the only differences
// from the product launch environment.

import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const [specPath, outRoot, piCli] = process.argv.slice(2);
const harness = path.dirname(fileURLToPath(import.meta.url));
const spec = JSON.parse(fs.readFileSync(specPath, "utf8"));
const R = path.join(outRoot, spec.label);
fs.rmSync(R, { recursive: true, force: true });
const L = path.join(R, "launch");
for (const d of ["agent", "home", "cwd"]) fs.mkdirSync(path.join(L, d), { recursive: true, mode: 0o700 });
fs.mkdirSync(path.join(R, "provider"), { recursive: true });

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const timeline = fs.openSync(path.join(R, "timeline.jsonl"), "w");
const t0 = Date.now();
const note = (rec) => fs.writeSync(timeline, JSON.stringify({ ms: Date.now() - t0, ...rec }) + "\n");

// Synthetic key: never a real key. Stored outside the launch directory so the
// launch-directory search (V7) does not find the harness's own copy.
// A built-in provider run may set keyPrefix to give the key the provider's
// usual shape (for example "sk-").
const key = (spec.keyPrefix ?? "ud-test-") + randomBytes(16).toString("hex");
// Custom compatible provider (default) or a built-in provider whose baseUrl
// is overridden to the loopback provider (DESIGN 6.3); the key then travels
// in the built-in provider's own environment variable.
const providerId = spec.provider ?? "udgate";
const modelId = spec.modelId ?? "gate-model";
const keyEnv = spec.keyEnv ?? "UD_API_KEY";
fs.writeFileSync(path.join(R, "key.txt"), key, { mode: 0o600 });

fs.writeFileSync(path.join(L, "append.md"), "You are a synthetic assistant used by an automated compatibility test.\n");
if (spec.settings !== "default") {
  fs.writeFileSync(path.join(L, "agent", "settings.json"), JSON.stringify({
    defaultProjectTrust: "never",
    defaultTools: [],
    retry: { enabled: false, provider: { maxRetries: 0 } },
    compaction: { enabled: false },
    cacheWarming: "off",
    ...(spec.settingsOverride ?? {}),
  }, null, 2));
}
if (spec.api) {
  const baseUrl = spec.api === "anthropic-messages" ? "http://127.0.0.1:18080" : "http://127.0.0.1:18080/v1";
  const entry = spec.provider
    ? { baseUrl }
    : { baseUrl, api: spec.api, apiKey: "$UD_API_KEY", ...(spec.authHeader ? { authHeader: true } : {}), models: [{ id: modelId, ...(spec.model ?? {}) }] };
  fs.writeFileSync(path.join(L, "agent", "models.json"), JSON.stringify({ providers: { [providerId]: entry } }, null, 2));
}

// Providers.
const providers = [];
for (const p of spec.providers ?? []) {
  const a = [path.join(harness, "loopback_provider.mjs"), "--host", p.host ?? "127.0.0.1", "--port", String(p.port ?? 18080),
    "--name", p.name, "--log", path.join(R, "provider"), "--behavior", p.behavior ?? "ok"];
  for (const k of ["deltas", "delta-ms", "usage-input", "slow-from", "behavior-only", "reply-bytes"]) if (p[k] !== undefined) a.push("--" + k, String(p[k]));
  const err = fs.openSync(path.join(R, "provider", `${p.name}.stderr`), "w");
  providers.push(spawn(process.execPath, a, { stdio: ["ignore", "ignore", err] }));
}
for (const p of spec.providers ?? []) {
  const f = path.join(R, "provider", `ready-${p.name}`);
  for (let i = 0; i < 100 && !fs.existsSync(f); i++) await sleep(50);
  if (!fs.existsSync(f)) throw new Error(`provider ${p.name} not ready`);
}

// Pi command line (DESIGN 7.3).
const ext = { good: path.join(harness, "ext_gate.ts"), syntax: path.join(harness, "ext_syntax.ts"),
  noud: path.join(harness, "ext_noud.ts"), missing: path.join(R, "does-not-exist.ts") };
let piArgs;
if (spec.scenario === "version") {
  piArgs = ["--version"];
} else {
  piArgs = ["--mode", "rpc", "--no-session", "--no-approve", "--offline", "--no-extensions", "--no-mcp", "--no-skills",
    "--no-prompt-templates", "--no-context-files", "--no-themes", "--append-system-prompt", path.join(L, "append.md")];
  if (spec.api) piArgs.push("--provider", providerId, "--model", modelId);
  if (spec.profile === "assistant") piArgs.push("-e", ext[spec.ext ?? "good"], "--tools", "ud_*");
  if (spec.profile === "conntest") piArgs.push("--no-tools");
  piArgs.push(...(spec.extraFlags ?? []));
  piArgs = piArgs.filter((a) => !(spec.omitFlags ?? []).includes(a));
}
const env = {
  PATH: "/usr/bin:/bin", HOME: path.join(L, "home"), LANG: "C.UTF-8", PI_CODING_AGENT_DIR: path.join(L, "agent"),
  PI_OFFLINE: "1", PI_SKIP_VERSION_CHECK: "1",
  NODE_OPTIONS: `--import=${pathToFileURL(path.join(harness, "netlog.mjs")).href}`,
  UDX_NETLOG: path.join(R, "net.log"), UDX_HANDSHAKE: path.join(R, "handshake.json"),
};
if (spec.api) env[keyEnv] = key;
for (const k of spec.omitEnv ?? []) delete env[k];
fs.writeFileSync(path.join(R, "argv.json"), JSON.stringify({ argv: piArgs.map((a) => a.replace(R, "<run>").replace(harness, "<harness>")), env: Object.keys(env) }, null, 2));

const child = spawn(process.execPath, [piCli, ...piArgs], { cwd: path.join(L, "cwd"), env, stdio: ["pipe", "pipe", "pipe"] });
const stderr = fs.openSync(path.join(R, "stderr.txt"), "w");
child.stderr.on("data", (d) => fs.writeSync(stderr, d));
const records = [];
const waiters = [];
let buf = "";
child.stdout.on("data", (d) => {
  buf += d.toString("utf8");
  let i;
  while ((i = buf.indexOf("\n")) >= 0) {
    const line = buf.slice(0, i); buf = buf.slice(i + 1);
    let obj = null; try { obj = JSON.parse(line); } catch {}
    note(obj ? { dir: "in", rec: obj } : { dir: "in", raw: line.slice(0, 500) });
    if (obj) { records.push(obj); for (const w of [...waiters]) if (w.pred(obj)) { waiters.splice(waiters.indexOf(w), 1); w.resolve(obj); } }
  }
});
let exited = null;
const exitP = new Promise((r) => child.on("exit", (code, signal) => { exited = { code, signal }; note({ dir: "exit", code, signal }); r(exited); }));
child.stdin.on("error", () => {});
const send = (obj) => { note({ dir: "out", rec: obj }); if (!exited) child.stdin.write(JSON.stringify(obj) + "\n"); };
const waitFor = (pred, ms) => {
  const hit = records.find(pred); if (hit) return Promise.resolve(hit);
  return new Promise((resolve) => {
    const w = { pred, resolve }; waiters.push(w);
    setTimeout(() => { const i = waiters.indexOf(w); if (i >= 0) { waiters.splice(i, 1); resolve(null); } }, ms);
    exitP.then(() => { const i = waiters.indexOf(w); if (i >= 0) { waiters.splice(i, 1); resolve(null); } });
  });
};
const resp = (id) => (r) => r.type === "response" && r.id === id;
const settled = (r) => r.type === "agent_settled";
const hold = (spec.hold ?? 2) * 1000;
const settleMs = (spec.settleTimeout ?? 60) * 1000;

const sc = spec.scenario;
if (sc === "version") {
  child.stdin.end();
} else if (sc === "startup") {
  send({ id: "s1", type: "get_state" });
  await waitFor(resp("s1"), 15000);
  await sleep(hold);
  child.stdin.end();
} else if (sc === "idle") {
  send({ id: "s1", type: "get_state" }); send({ id: "m1", type: "get_available_models" });
  await waitFor(resp("m1"), 15000);
  await sleep(hold);
  child.stdin.end();
} else if (sc === "prompt") {
  send({ id: "s1", type: "get_state" }); send({ id: "m1", type: "get_available_models" });
  await waitFor(resp("m1"), 15000);
  send({ id: "p1", type: "prompt", message: spec.message ?? "Reply with a short greeting." });
  const s = await waitFor(settled, settleMs);
  note({ dir: "mark", settled: !!s });
  send({ id: "st1", type: "get_session_stats" });
  await waitFor(resp("st1"), 5000);
  await sleep(hold);
  child.stdin.end();
} else if (sc === "prompt2") {
  // Several prompts in one session (cache-warming and compaction controls).
  for (const id of Array.from({ length: spec.prompts ?? 2 }, (_, i) => `p${i + 1}`)) {
    send({ id, type: "prompt", message: "Reply with a short greeting." });
    // Each agent_settled record is consumed once, so p2 waits for its own.
    const s = await waitFor((r) => r.type === "agent_settled" && !r.__seen && (r.__seen = true), settleMs);
    note({ dir: "mark", settled: !!s, prompt: id });
  }
  send({ id: "st1", type: "get_session_stats" });
  await waitFor(resp("st1"), 5000);
  await sleep(hold);
  child.stdin.end();
} else if (sc === "double") {
  send({ id: "p1", type: "prompt", message: "Reply with a long answer." });
  const first = await waitFor((r) => r.type === "message_update", 15000);
  note({ dir: "mark", streaming_seen: !!first });
  send({ id: "p2", type: "prompt", message: "Second prompt while streaming." });
  await waitFor(resp("p2"), 5000);
  await sleep(1000);
  send({ id: "a1", type: "abort" });
  const s = await waitFor(settled, settleMs);
  note({ dir: "mark", settled: !!s });
  send({ id: "s1", type: "get_state" });
  await waitFor(resp("s1"), 5000);
  await sleep(hold);
  child.stdin.end();
}

const done = await Promise.race([exitP, sleep(15000).then(() => null)]);
if (!done) { note({ dir: "mark", kill: "SIGTERM" }); child.kill("SIGTERM"); if (!(await Promise.race([exitP, sleep(5000).then(() => null)]))) child.kill("SIGKILL"); }
await exitP;
for (const p of providers) p.kill("SIGTERM");
await sleep(200);
fs.writeFileSync(path.join(R, "result.json"), JSON.stringify({ label: spec.label, exit: exited, duration_ms: Date.now() - t0 }, null, 2));
process.exit(0);
