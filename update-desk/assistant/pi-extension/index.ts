// Update Desk's Pi extension (DESIGN 7.4), loaded with `-e` and
// `--tools ud_*`. It registers Update Desk's bounded tools and nothing
// else, forwards each call to the desk's tool socket, and blocks any other
// tool. Pi supplies `Type`; the logic lives in `tools.ts`.
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { Type } from "@earendil-works/pi-ai";
import { install } from "./tools.ts";

export default function (pi: ExtensionAPI) {
  install(pi, Type, process.env);
}
