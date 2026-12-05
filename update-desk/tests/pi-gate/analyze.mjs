// Summarizes gate runs without printing the synthetic key.
// Usage: node analyze.mjs <run-dir>...   (one JSON object per run on stdout)

import fs from "node:fs";
import path from "node:path";

const readLines = (f) => (fs.existsSync(f) ? fs.readFileSync(f, "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l)) : []);

function walk(dir, out = []) {
  if (!fs.existsSync(dir)) return out;
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, e.name);
    if (e.isDirectory()) walk(p, out); else out.push(p);
  }
  return out;
}

for (const R of process.argv.slice(2)) {
  const key = fs.existsSync(path.join(R, "key.txt")) ? fs.readFileSync(path.join(R, "key.txt"), "utf8") : null;
  const forms = key ? {
    raw: key, bearer: "Bearer " + key, base64: Buffer.from(key).toString("base64"),
    base64_bearer: Buffer.from("Bearer " + key).toString("base64"), percent: encodeURIComponent(key),
  } : {};
  const scrub = (s) => (key ? String(s).split(key).join("<KEY>") : String(s));
  const result = JSON.parse(fs.readFileSync(path.join(R, "result.json"), "utf8"));

  const requests = readLines(path.join(R, "provider", "requests.jsonl")).map((r) => ({
    server: r.server, method: r.method, url: r.url, api: r.api,
    authorization: r.authorization_present, x_api_key: r.x_api_key_present, body_bytes: r.body_bytes,
  }));
  const keySearch = readLines(path.join(R, "provider", "full.jsonl")).map((r) => {
    const hits = [];
    for (let i = 0; i < r.raw_headers.length; i += 2) {
      const name = r.raw_headers[i].toLowerCase(), value = r.raw_headers[i + 1];
      for (const [f, v] of Object.entries(forms)) if (value.includes(v)) hits.push(`header:${name}:${f}`);
      if (name === "authorization" && value === "Bearer " + key) hits.push("authorization_equals_bearer_key");
      if (name === "x-api-key" && value === key) hits.push("x_api_key_equals_key");
    }
    for (const [f, v] of Object.entries(forms)) {
      if (r.url.includes(v)) hits.push(`url:${f}`);
      if (r.body.includes(v)) hits.push(`body:${f}`);
    }
    return { server: r.server, n: r.n, method: r.method, url: r.url, key_found: [...new Set(hits)] };
  });

  const tl = readLines(path.join(R, "timeline.jsonl"));
  const types = [];
  for (const e of tl) {
    const label = e.dir === "in" ? (e.rec ? (e.rec.type === "response" ? `resp:${e.rec.id ?? "?"}:${e.rec.command}:${e.rec.success}` : e.rec.type) : "nonjson")
      : e.dir === "out" ? `SEND:${e.rec.type}:${e.rec.id ?? ""}` : e.dir === "mark" ? `MARK:${JSON.stringify({ ...e, ms: undefined, dir: undefined })}` : `EXIT:${e.code}`;
    if (types.length && types[types.length - 1].label === label) types[types.length - 1].n++;
    else types.push({ label, n: 1, ms: e.ms });
  }
  const responses = tl.filter((e) => e.dir === "in" && e.rec?.type === "response").map((e) => ({
    id: e.rec.id, command: e.rec.command, success: e.rec.success, ms: e.ms,
    data: e.rec.command === "prompt" ? e.rec.data : e.rec.command === "get_state" ? { model: e.rec.data?.model?.id, provider: e.rec.data?.model?.provider, baseUrl: e.rec.data?.model?.baseUrl } : undefined,
    models: e.rec.command === "get_available_models" ? (e.rec.data?.models ?? []).map((m) => `${m.provider}/${m.id}`) : undefined,
    error: e.rec.success === false ? scrub(e.rec.error) : undefined,
  }));
  const settled = tl.filter((e) => e.dir === "in" && e.rec?.type === "agent_settled").map((e) => ({ ms: e.ms, ...e.rec }));
  const assistantEnds = tl.filter((e) => e.dir === "in" && e.rec?.type === "message_end" && e.rec.message?.role === "assistant")
    .map((e) => ({ ms: e.ms, stopReason: e.rec.message.stopReason, errorMessage: e.rec.message.errorMessage ? scrub(e.rec.message.errorMessage).slice(0, 200) : undefined }));
  const otherEvents = [...new Set(tl.filter((e) => e.dir === "in" && e.rec && !["response", "message_update"].includes(e.rec.type)).map((e) => e.rec.type))];

  const net = readLines(path.join(R, "net.log")).map((e) => `${e.k}:${e.a}`);
  const L = path.join(R, "launch");
  const files = walk(L).map((f) => {
    const rel = path.relative(L, f);
    const content = fs.readFileSync(f);
    const s = content.toString("utf8");
    return { file: rel, bytes: content.length, mode: (fs.statSync(f).mode & 0o777).toString(8),
      key_found: key ? Object.entries(forms).filter(([, v]) => s.includes(v)).map(([k]) => k) : [],
      ...(rel === "agent/auth.json" || rel === "agent/models-store.json" ? { content: s.trim() } : {}) };
  });
  const handshake = fs.existsSync(path.join(R, "handshake.json")) ? JSON.parse(fs.readFileSync(path.join(R, "handshake.json"), "utf8")) : null;
  const stderr = fs.existsSync(path.join(R, "stderr.txt")) ? scrub(fs.readFileSync(path.join(R, "stderr.txt"), "utf8")).slice(0, 600) : "";
  const stdoutNonJson = tl.filter((e) => e.dir === "in" && !e.rec).map((e) => scrub(e.raw).slice(0, 200));

  console.log(JSON.stringify({ label: result.label, exit: result.exit, duration_ms: result.duration_ms,
    provider_requests: requests.length, requests, key_search: keySearch, responses, settled, assistant_ends: assistantEnds,
    event_types: otherEvents, sequence: types.map((t) => `${t.label}${t.n > 1 ? "×" + t.n : ""}@${t.ms}`),
    net, files, handshake, stderr, stdout_non_json: stdoutNonJson }, null, 1));
}
