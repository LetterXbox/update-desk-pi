// Loopback fake provider for the Pi compatibility gate (PLAN Task 0b).
//
// Gate tooling, not product code. It speaks just enough of three streaming
// APIs for Pi to complete a turn, chosen by request path:
//   .../chat/completions  openai-completions
//   .../responses         openai-responses
//   .../messages          anthropic-messages
//
// Usage: node loopback_provider.mjs --host 127.0.0.1 --port 18080 \
//          --name primary --log <dir> --behavior <b> [--deltas N --delta-ms MS]
//          [--usage-input N]  (reported prompt tokens, for the cache-warming control)
//          [--slow-from N]    (only request N and later use --delta-ms)
//          [--behavior-only N] [--reply-bytes B]  (compaction control: large
//          ok replies, the behaviour on request N only)
//
//          [--script FILE]  (PLAN Task 28 Part C: request N is answered with
//          the file's turn N, a JSON array of {"tool": name, "args": {...}},
//          {"tool": name, "raw": "<the arguments text as sent>"} or
//          {"text": "..."}; past its end, text. openai-completions only)
//
// Behaviours: ok, tool (tool call until a tool result is present), err500,
// err429, overflow, length, redirect:<status>:<absolute-or-path-location>,
// and for the connection test (PLAN Task 18): err401 (the message echoes the
// bearer token, as a careless provider might), err404 (unknown model),
// quota (429 insufficient_quota) and hang (headers, then nothing).
//
// Every request is appended to <dir>/requests.jsonl without header values
// (header names, presence of auth headers, body size) and to
// <dir>/full.jsonl with raw headers, URL and body. full.jsonl may contain the
// synthetic key; it stays in the scratch run directory and is only searched
// by analyze.mjs, which reports booleans.

import http from "node:http";
import fs from "node:fs";
import path from "node:path";

const args = Object.fromEntries(
  process.argv.slice(2).reduce((acc, v, i, a) => (v.startsWith("--") ? [...acc, [v.slice(2), a[i + 1]]] : acc), []),
);
const host = args.host ?? "127.0.0.1";
const port = Number(args.port ?? 18080);
const name = args.name ?? "primary";
const logDir = args.log;
const behaviorArg = args.behavior ?? "ok";
const deltas = Number(args.deltas ?? 3);
const deltaMsArg = Number(args["delta-ms"] ?? 20);
const usageInput = Number(args["usage-input"] ?? 10);
const behaviorOnly = args["behavior-only"] ? Number(args["behavior-only"]) : null; // apply --behavior only to request N, answer others ok
const replyBytes = Number(args["reply-bytes"] ?? 0); // extra filler text in ok replies
const slowFrom = Number(args["slow-from"] ?? 1); // requests before this one stream at 20 ms
const script = args.script ? JSON.parse(fs.readFileSync(args.script, "utf8")) : null;
fs.mkdirSync(logDir, { recursive: true });

let seq = 0;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

function apiOf(url) {
  const p = url.split("?")[0];
  if (p.endsWith("/chat/completions")) return "openai-completions";
  if (p.endsWith("/responses")) return "openai-responses";
  if (p.endsWith("/messages")) return "anthropic-messages";
  return "unknown";
}

function hasToolResult(api, body) {
  try {
    const j = JSON.parse(body);
    if (api === "openai-completions") return (j.messages ?? []).some((m) => m.role === "tool");
    if (api === "openai-responses") return (j.input ?? []).some((m) => m.type === "function_call_output");
    if (api === "anthropic-messages")
      return (j.messages ?? []).some((m) => Array.isArray(m.content) && m.content.some((c) => c.type === "tool_result"));
  } catch {}
  return false;
}

const sse = (res, obj, event) => res.write((event ? `event: ${event}\n` : "") + `data: ${JSON.stringify(obj)}\n\n`);

// The script's turn for request n, as one model reply (openai-completions).
async function scriptedTurn(res, n) {
  const turn = script[n - 1] ?? { text: "done" };
  res.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-cache" });
  const base = { id: `chatcmpl-script-${n}`, object: "chat.completion.chunk", created: 0, model: "gate-model" };
  if (turn.tool) {
    const call = { index: 0, id: `call_s${n}`, type: "function", function: { name: turn.tool, arguments: turn.raw ?? JSON.stringify(turn.args ?? {}) } };
    sse(res, { ...base, choices: [{ index: 0, delta: { role: "assistant", tool_calls: [call] }, finish_reason: null }] });
    sse(res, { ...base, choices: [{ index: 0, delta: {}, finish_reason: "tool_calls" }] });
  } else {
    sse(res, { ...base, choices: [{ index: 0, delta: { role: "assistant", content: turn.text ?? "done" }, finish_reason: null }] });
    sse(res, { ...base, choices: [{ index: 0, delta: {}, finish_reason: "stop" }] });
  }
  sse(res, { ...base, choices: [], usage: { prompt_tokens: usageInput, completion_tokens: 1, total_tokens: usageInput + 1 } });
  res.end("data: [DONE]\n\n");
}

async function streamText(res, api, { stop = "stop", tool = false, n = 1 } = {}) {
  const deltaMs = n >= slowFrom ? deltaMsArg : 20;
  res.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-cache" });
  const words = Array.from({ length: deltas }, (_, i) => `w${i} `);
  if (replyBytes > 0) words.push("filler ".repeat(Math.ceil(replyBytes / 7)));
  if (api === "openai-completions") {
    const base = { id: "chatcmpl-gate", object: "chat.completion.chunk", created: 0, model: "gate-model" };
    if (tool) {
      sse(res, { ...base, choices: [{ index: 0, delta: { role: "assistant", tool_calls: [{ index: 0, id: "call_gate1", type: "function", function: { name: "ud_probe", arguments: "{}" } }] }, finish_reason: null }] });
      sse(res, { ...base, choices: [{ index: 0, delta: {}, finish_reason: "tool_calls" }] });
    } else {
      sse(res, { ...base, choices: [{ index: 0, delta: { role: "assistant", content: "" }, finish_reason: null }] });
      for (const w of words) { await sleep(deltaMs); sse(res, { ...base, choices: [{ index: 0, delta: { content: w }, finish_reason: null }] }); }
      sse(res, { ...base, choices: [{ index: 0, delta: {}, finish_reason: stop === "length" ? "length" : "stop" }] });
    }
    sse(res, { ...base, choices: [], usage: { prompt_tokens: usageInput, completion_tokens: deltas, total_tokens: usageInput + deltas } });
    res.end("data: [DONE]\n\n");
  } else if (api === "openai-responses") {
    const resp = { id: "resp_gate", object: "response", status: "in_progress", model: "gate-model", output: [] };
    sse(res, { type: "response.created", sequence_number: 0, response: resp }, "response.created");
    if (tool) {
      const item = { type: "function_call", id: "fc_gate1", call_id: "call_gate1", name: "ud_probe", arguments: "", status: "in_progress" };
      sse(res, { type: "response.output_item.added", output_index: 0, item }, "response.output_item.added");
      sse(res, { type: "response.function_call_arguments.delta", output_index: 0, item_id: "fc_gate1", delta: "{}" }, "response.function_call_arguments.delta");
      sse(res, { type: "response.function_call_arguments.done", output_index: 0, item_id: "fc_gate1", arguments: "{}" }, "response.function_call_arguments.done");
      sse(res, { type: "response.output_item.done", output_index: 0, item: { ...item, arguments: "{}", status: "completed" } }, "response.output_item.done");
      sse(res, { type: "response.completed", response: { ...resp, status: "completed", usage: { input_tokens: 10, output_tokens: 1, total_tokens: 11 } } }, "response.completed");
    } else {
      const item = { type: "message", id: "msg_gate1", role: "assistant", status: "in_progress", content: [] };
      sse(res, { type: "response.output_item.added", output_index: 0, item }, "response.output_item.added");
      sse(res, { type: "response.content_part.added", output_index: 0, item_id: "msg_gate1", content_index: 0, part: { type: "output_text", text: "", annotations: [] } }, "response.content_part.added");
      for (const w of words) { await sleep(deltaMs); sse(res, { type: "response.output_text.delta", output_index: 0, item_id: "msg_gate1", content_index: 0, delta: w }, "response.output_text.delta"); }
      const text = words.join("");
      sse(res, { type: "response.output_item.done", output_index: 0, item: { ...item, status: "completed", content: [{ type: "output_text", text, annotations: [] }] } }, "response.output_item.done");
      const final = stop === "length"
        ? { ...resp, status: "incomplete", incomplete_details: { reason: "max_output_tokens" }, usage: { input_tokens: usageInput, output_tokens: deltas, total_tokens: usageInput + deltas } }
        : { ...resp, status: "completed", usage: { input_tokens: usageInput, output_tokens: deltas, total_tokens: usageInput + deltas } };
      const ev = stop === "length" ? "response.incomplete" : "response.completed";
      sse(res, { type: ev, response: final }, ev);
    }
    res.end();
  } else if (api === "anthropic-messages") {
    sse(res, { type: "message_start", message: { id: "msg_gate", type: "message", role: "assistant", model: "gate-model", content: [], stop_reason: null, usage: { input_tokens: usageInput, output_tokens: 0 } } }, "message_start");
    if (tool) {
      sse(res, { type: "content_block_start", index: 0, content_block: { type: "tool_use", id: "toolu_gate1", name: "ud_probe", input: {} } }, "content_block_start");
      sse(res, { type: "content_block_delta", index: 0, delta: { type: "input_json_delta", partial_json: "{}" } }, "content_block_delta");
      sse(res, { type: "content_block_stop", index: 0 }, "content_block_stop");
      sse(res, { type: "message_delta", delta: { stop_reason: "tool_use" }, usage: { output_tokens: 1 } }, "message_delta");
    } else {
      sse(res, { type: "content_block_start", index: 0, content_block: { type: "text", text: "" } }, "content_block_start");
      for (const w of words) { await sleep(deltaMs); sse(res, { type: "content_block_delta", index: 0, delta: { type: "text_delta", text: w } }, "content_block_delta"); }
      sse(res, { type: "content_block_stop", index: 0 }, "content_block_stop");
      sse(res, { type: "message_delta", delta: { stop_reason: stop === "length" ? "max_tokens" : "end_turn" }, usage: { output_tokens: deltas } }, "message_delta");
    }
    sse(res, { type: "message_stop" }, "message_stop");
    res.end();
  } else {
    res.writeHead(404, { "content-type": "application/json" });
    res.end(JSON.stringify({ error: { message: "unknown path" } }));
  }
}

function errorBody(api, status, message, code) {
  return api === "anthropic-messages"
    ? { type: "error", error: { type: status === 429 ? "rate_limit_error" : status >= 500 ? "api_error" : "invalid_request_error", message } }
    : { error: { message, type: status === 429 ? "rate_limit_error" : status >= 500 ? "server_error" : "invalid_request_error", code } };
}

const server = http.createServer((req, res) => {
  const chunks = [];
  req.on("data", (c) => chunks.push(c));
  req.on("end", async () => {
    const body = Buffer.concat(chunks).toString("utf8");
    const api = apiOf(req.url);
    const n = ++seq;
    const behavior = behaviorOnly === null || n === behaviorOnly ? behaviorArg : "ok";
    const names = [];
    for (let i = 0; i < req.rawHeaders.length; i += 2) names.push(req.rawHeaders[i].toLowerCase());
    const rec = {
      t: Date.now(), server: name, n, method: req.method, url: req.url, api, behavior,
      header_names: names, authorization_present: names.includes("authorization"),
      x_api_key_present: names.includes("x-api-key"), api_key_present: names.includes("api-key"),
      body_bytes: Buffer.byteLength(body),
    };
    fs.appendFileSync(path.join(logDir, "requests.jsonl"), JSON.stringify(rec) + "\n");
    fs.appendFileSync(path.join(logDir, "full.jsonl"), JSON.stringify({ server: name, n, method: req.method, url: req.url, raw_headers: req.rawHeaders, body }) + "\n");
    try {
      if (behavior.startsWith("redirect:")) {
        // The location is a prefix ("/redirected" or "http://host:port/redirected")
        // followed by the original path; a /redirected path is answered normally,
        // so a same-origin redirect is served by this server.
        if (req.url.startsWith("/redirected")) return await streamText(res, api);
        const [, status, ...loc] = behavior.split(":");
        const location = loc.join(":").replace(/\/$/, "") + req.url;
        res.writeHead(Number(status), { location, "content-type": "text/plain" });
        return res.end("moved");
      }
      if (behavior === "err500" || behavior === "err429") {
        const status = behavior === "err500" ? 500 : 429;
        res.writeHead(status, { "content-type": "application/json" });
        return res.end(JSON.stringify(errorBody(api, status, status === 500 ? "The server had an internal error" : "Rate limit reached for requests", null)));
      }
      if (behavior === "err401") {
        const auth = req.headers["authorization"] ?? req.headers["x-api-key"] ?? "";
        res.writeHead(401, { "content-type": "application/json" });
        return res.end(JSON.stringify(errorBody(api, 401, `Incorrect API key provided: ${String(auth).replace(/^Bearer /, "")}.`, "invalid_api_key")));
      }
      if (behavior === "err404") {
        res.writeHead(404, { "content-type": "application/json" });
        return res.end(JSON.stringify(errorBody(api, 404, "The model `test-model` does not exist or you do not have access to it.", "model_not_found")));
      }
      if (behavior === "quota") {
        res.writeHead(429, { "content-type": "application/json" });
        return res.end(JSON.stringify(errorBody(api, 429, "You exceeded your current quota, please check your plan and billing details.", "insufficient_quota")));
      }
      if (behavior === "hang") {
        res.writeHead(200, { "content-type": "text/event-stream" });
        return;
      }
      if (behavior === "overflow") {
        res.writeHead(400, { "content-type": "application/json" });
        return res.end(JSON.stringify(errorBody(api, 400, "Your input exceeds the context window of this model.", "context_length_exceeded")));
      }
      if (behavior === "length") return await streamText(res, api, { stop: "length", n });
      if (behavior === "tool") return await streamText(res, api, { tool: !hasToolResult(api, body), n });
      if (script && api === "openai-completions") return await scriptedTurn(res, n);
      return await streamText(res, api, { n });
    } catch (e) {
      try { res.destroy(); } catch {}
    }
  });
});
server.listen(port, host, () => {
  fs.writeFileSync(path.join(logDir, `ready-${name}`), `${host}:${port}\n`);
});
