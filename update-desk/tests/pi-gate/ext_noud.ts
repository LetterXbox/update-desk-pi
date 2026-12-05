// Gate V9: an extension that registers no ud_* tool.
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { Type } from "typebox";
import fs from "node:fs";

export default function (pi: ExtensionAPI) {
  pi.registerTool({
    name: "zz_only", label: "ZZ", description: "Synthetic tool outside the ud_* pattern.",
    parameters: Type.Object({}),
    async execute() { return { content: [{ type: "text", text: "ok" }], details: {} }; },
  });
  pi.on("session_start", () => {
    if (process.env.UDX_HANDSHAKE) fs.writeFileSync(process.env.UDX_HANDSHAKE, JSON.stringify({ active: pi.getActiveTools() }));
  });
}
