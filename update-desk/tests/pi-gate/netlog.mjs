// Node preload for the Pi gate: logs fetch, dns.lookup and net.Socket.connect
// attempts to $UDX_NETLOG. It does not see native code that bypasses Node's
// net module. (E1 used an earlier version that did not unwrap Node's
// internally normalized connect arguments, so its connect entries lacked
// host and port.)
import net from 'node:net'; import dns from 'node:dns'; import fs from 'node:fs';
const out = process.env.UDX_NETLOG;
const log = (k, a) => { try { fs.appendFileSync(out, JSON.stringify({ k, a: String(a).slice(0, 200) }) + '\n'); } catch {} };
const oc = net.Socket.prototype.connect;
net.Socket.prototype.connect = function (...args) {
  let o = args[0];
  if (Array.isArray(o)) o = o[0];
  log('connect', typeof o === 'object' && o !== null ? JSON.stringify({ host: o.host, port: o.port, path: o.path }) : JSON.stringify(args.slice(0, 2)));
  return oc.apply(this, args);
};
const ol = dns.lookup; dns.lookup = function (h, ...r) { log('dns', h); return ol.call(this, h, ...r); };
if (globalThis.fetch) { const of = globalThis.fetch; globalThis.fetch = (u, ...r) => { log('fetch', u && u.url ? u.url : u); return of(u, ...r); }; }
