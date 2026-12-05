// Synthetic gate extension: one ud_* tool and a handshake file written on
// session_start (the product sends its handshake over the tool socket).
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { Type } from "typebox";
import fs from "node:fs";

export default function (pi: ExtensionAPI) {
  pi.registerTool({
    name: "ud_probe", label: "UD probe", description: "Synthetic read-only probe. Returns ok.",
    parameters: Type.Object({}),
    async execute() { return { content: [{ type: "text", text: "ok" }], details: {} }; },
  });
  pi.on("session_start", () => {
    if (process.env.UDX_HANDSHAKE) fs.writeFileSync(process.env.UDX_HANDSHAKE, JSON.stringify({ active: pi.getActiveTools() }));
  });
}
