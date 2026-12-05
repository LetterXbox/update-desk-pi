// The extension without Pi: a fake ExtensionAPI and a fake tool socket.
// Run with `node --test test/` (PLAN Task 16).
import { test } from "node:test";
import assert from "node:assert/strict";
import http from "node:http";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { CARD_EXAMPLES, TOOLS, UPDATE_TOOLS, install } from "../tools.ts";

// TypeBox's shape, enough for registration.
const T: any = new Proxy({}, { get: (_t, k) => (...a: unknown[]) => ({ kind: String(k), a }) });

function fakePi() {
  const tools: any[] = [];
  const handlers: Record<string, (e: any) => unknown> = {};
  return {
    tools,
    handlers,
    api: {
      registerTool: (t: any) => tools.push(t),
      on: (e: string, h: (e: any) => unknown) => (handlers[e] = h),
      getActiveTools: () => tools.map((t) => t.name),
    },
  };
}

async function fakeSocket(reply = (_p: string, _b: any) => ({ status: 200, body: { ok: true } })) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "udx-"));
  const socketPath = path.join(dir, "tools.sock");
  const seen: { path: string; auth: string | undefined; body: any }[] = [];
  const server = http.createServer((req, res) => {
    const chunks: Buffer[] = [];
    req.on("data", (c) => chunks.push(c));
    req.on("end", () => {
      const body = JSON.parse(Buffer.concat(chunks).toString("utf8"));
      seen.push({ path: req.url ?? "", auth: req.headers.authorization, body });
      const r = reply(req.url ?? "", body);
      res.writeHead(r.status, { "content-type": "application/json" });
      res.end(JSON.stringify(r.body));
    });
  });
  await new Promise<void>((r) => server.listen(socketPath, r));
  return {
    socketPath,
    seen,
    close: () => {
      server.close();
      fs.rmSync(dir, { recursive: true, force: true });
    },
  };
}

test("registers_only_ud_tools", () => {
  const pi = fakePi();
  install(pi.api, T, { UD_TOOL_SOCKET: "/nonexistent", UD_TOOL_TOKEN: "t" });
  assert.deepEqual(
    pi.tools.map((t) => t.name),
    [...TOOLS],
  );
  assert.ok(pi.tools.every((t) => t.name.startsWith("ud_")));
  assert.equal(new Set(pi.tools.map((t) => t.name)).size, TOOLS.length);
});

test("refuses_to_start_without_socket_or_token", () => {
  assert.throws(() => install(fakePi().api, T, { UD_TOOL_TOKEN: "t" }));
  assert.throws(() => install(fakePi().api, T, { UD_TOOL_SOCKET: "/s" }));
});

test("guard_blocks_unlisted_tool", () => {
  const pi = fakePi();
  install(pi.api, T, { UD_TOOL_SOCKET: "/nonexistent", UD_TOOL_TOKEN: "t" });
  const guard = pi.handlers["tool_call"];
  for (const name of ["bash", "read", "write", "ud_approve", "zz_extra"]) {
    assert.deepEqual(guard({ toolName: name }), { block: true, reason: "Only Update Desk's tools are available" });
  }
  for (const name of TOOLS) {
    assert.equal(guard({ toolName: name }), undefined);
  }
});

test("forwards_token_and_request_id", async () => {
  const sock = await fakeSocket(() => ({ status: 200, body: { records: [] } }));
  try {
    const pi = fakePi();
    install(pi.api, T, { UD_TOOL_SOCKET: sock.socketPath, UD_TOOL_TOKEN: "synthetic-token" });
    const tool = pi.tools.find((t) => t.name === "ud_inventory_list");
    const out = await tool.execute("call-7", { host: "demo-local" });
    assert.deepEqual(sock.seen, [
      {
        path: "/tools/ud_inventory_list",
        auth: "Bearer synthetic-token",
        body: { tool: "ud_inventory_list", args: { host: "demo-local" }, request_id: "call-7" },
      },
    ]);
    assert.deepEqual(out.content, [{ type: "text", text: JSON.stringify({ records: [] }) }]);
  } finally {
    sock.close();
  }
});

test("refusal_reaches_the_model_as_an_error", async () => {
  const sock = await fakeSocket(() => ({ status: 403, body: { error: "This batch is not delegated to this session" } }));
  try {
    const pi = fakePi();
    install(pi.api, T, { UD_TOOL_SOCKET: sock.socketPath, UD_TOOL_TOKEN: "t" });
    const tool = pi.tools.find((t) => t.name === "ud_item_report");
    await assert.rejects(tool.execute("c", {}), /not delegated/);
  } finally {
    sock.close();
  }
});

test("handshake_on_session_start", async () => {
  const sock = await fakeSocket();
  try {
    const pi = fakePi();
    install(pi.api, T, { UD_TOOL_SOCKET: sock.socketPath, UD_TOOL_TOKEN: "synthetic-token" });
    await pi.handlers["session_start"]({});
    assert.deepEqual(sock.seen, [
      { path: "/handshake", auth: "Bearer synthetic-token", body: { active_tools: [...TOOLS] } },
    ]);
  } finally {
    sock.close();
  }
});

// PLAN Task 28 Part C: the update launch mode.

const UPDATE_ENV = { UD_TOOL_SOCKET: "/nonexistent", UD_TOOL_TOKEN: "t", UD_TOOL_MODE: "update" };

test("update_mode_registers_exactly_its_three_tools", () => {
  const pi = fakePi();
  install(pi.api, T, UPDATE_ENV);
  assert.deepEqual(
    pi.tools.map((t) => t.name),
    ["ud_host_run", "ud_item_report", "ud_root"],
  );
  assert.deepEqual([...UPDATE_TOOLS], ["ud_host_run", "ud_item_report", "ud_root"]);
  // None of the assistant's other tools.
  for (const name of TOOLS) {
    if (name !== "ud_item_report") {
      assert.ok(!pi.tools.some((t) => t.name === name), name);
    }
  }
});

test("update_mode_guard_blocks_the_assistants_tools", () => {
  const pi = fakePi();
  install(pi.api, T, UPDATE_ENV);
  const guard = pi.handlers["tool_call"];
  for (const name of ["bash", "ud_inventory_list", "ud_step_next", "ud_request_approval", "ud_host_explore"]) {
    assert.deepEqual(guard({ toolName: name }), { block: true, reason: "Only Update Desk's tools are available" });
  }
  for (const name of UPDATE_TOOLS) {
    assert.equal(guard({ toolName: name }), undefined);
  }
});

test("unknown_mode_refuses_to_start", () => {
  for (const mode of ["", "assistant", "UPDATE", "update "]) {
    assert.throws(() => install(fakePi().api, T, { ...UPDATE_ENV, UD_TOOL_MODE: mode }), /UD_TOOL_MODE/);
  }
});

test("update_mode_forwards_and_handshakes_its_tools", async () => {
  const sock = await fakeSocket(() => ({ status: 200, body: { status: "finished" } }));
  try {
    const pi = fakePi();
    install(pi.api, T, { ...UPDATE_ENV, UD_TOOL_SOCKET: sock.socketPath, UD_TOOL_TOKEN: "synthetic-token" });
    await pi.handlers["session_start"]({});
    const tool = pi.tools.find((t) => t.name === "ud_host_run");
    await tool.execute("call-1", { item: "i1", command: "demo-agent --version" });
    assert.deepEqual(sock.seen, [
      { path: "/handshake", auth: "Bearer synthetic-token", body: { active_tools: [...UPDATE_TOOLS] } },
      {
        path: "/tools/ud_host_run",
        auth: "Bearer synthetic-token",
        body: { tool: "ud_host_run", args: { item: "i1", command: "demo-agent --version" }, request_id: "call-1" },
      },
    ]);
  } finally {
    sock.close();
  }
});

// Pi 1.7.0 answers a call its schema rejects with the call's arguments
// appended, so ud_record_suggest's schema only describes: below the top
// level, descriptions, properties and items. It still names the five
// sections, their selectors' closed lists and the evidence form, and gives
// one minimal valid card per kind.
test("record_suggest_schema_only_describes", () => {
  const pi = fakePi();
  install(pi.api, T, { UD_TOOL_SOCKET: "/nonexistent", UD_TOOL_TOKEN: "t" });
  const tool = pi.tools.find((t) => t.name === "ud_record_suggest");
  const p = tool.parameters;
  assert.deepEqual(Object.keys(p).sort(), ["properties", "type"]);
  assert.equal(p.type, "object");
  const walk = (node: any, at: string) => {
    for (const k of Object.keys(node)) {
      assert.ok(["description", "properties", "items"].includes(k), `${at}: ${k}`);
    }
    assert.equal(typeof node.description, "string", at);
    for (const [k, v] of Object.entries(node.properties ?? {})) walk(v, `${at}.${k}`);
    if (node.items) walk(node.items, `${at}[]`);
  };
  for (const [k, v] of Object.entries(p.properties)) walk(v, k);
  const props = p.properties;
  const sections = props.card.properties;
  assert.deepEqual(Object.keys(sections).sort(), ["backup", "health", "installed", "update", "upstream"]);
  for (const s of Object.values(sections) as any[]) {
    assert.match(s.description, /^Required object/);
  }
  for (const kind of ["apt", "brew", "container", "npm", "pip", "script", "self_update"]) {
    assert.ok(sections.update.properties.kind.description.includes(kind), kind);
  }
  assert.ok(sections.upstream.properties.adapter.description.includes("apt_candidate"));
  assert.ok(sections.upstream.properties.scheme.description.includes("debian"));
  assert.match(props.evidence.description, /sha256:<64 hex>/);
  assert.match(props.session_id.description, /^Leave out/);
  assert.match(props.host.description, /^Required string/);
  assert.match(props.name.description, /^Required string/);
  for (const example of Object.values(CARD_EXAMPLES)) {
    assert.ok(tool.description.includes(JSON.stringify(example)));
  }
});

test("pis_own_argument_errors_never_repeat_the_call", async () => {
  const pi = fakePi();
  install(pi.api, T, { UD_TOOL_SOCKET: "/nonexistent", UD_TOOL_TOKEN: "t" });
  const end = pi.handlers["message_end"];
  assert.ok(end, "a message_end handler is registered");
  const result = (toolName: string, text: string, isError = true) => ({
    message: { role: "toolResult", toolCallId: "c1", toolName, content: [{ type: "text", text }], isError },
  });
  const planted = "planted-host-text";
  const echoes = [
    `Invalid arguments for tool "ud_record_suggest": Unexpected end of JSON input\n\nReceived arguments:\n{"host": "${planted}"`,
    `Invalid arguments for tool "ud_record_suggest": Tool arguments must be a JSON object\n\nReceived arguments:\n["${planted}"]`,
    `Validation failed for tool "ud_record_get":\n  - record_id: must be string\n  - ${planted}: unexpected\n\nReceived arguments:\n{"record_id": {"x": "${planted}"}}`,
  ];
  for (const text of echoes) {
    const r: any = await end(result("ud_record_suggest", text));
    assert.ok(r?.message, text);
    assert.equal(r.message.role, "toolResult");
    assert.equal(r.message.isError, true);
    const out = JSON.stringify(r.message.content);
    assert.ok(!out.includes(planted), out);
    assert.ok(!out.includes("Received arguments"), out);
  }
  assert.equal(await end(result("ud_record_get", "Not found: the record's id is unknown")), undefined);
  assert.equal(await end(result("ud_record_get", echoes[0], false)), undefined);
  assert.equal(await end({ message: { role: "assistant", content: [{ type: "text", text: echoes[0] }] } }), undefined);
});
