#!/usr/bin/env node
// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
/**
 * hostile-origin.mjs: a web page that is not a Ward-Beck page cannot drive the Tap (utils/common/src/guard.rs).
 *
 * Starts the Tap given (dry run, its own port and shared-memory folder, no panel ports, so it can run beside a
 * live Tap), then:
 *   1. headers, from Node: an allowed origin gets its own origin echoed (never *), Vary: Origin and Private-Network;
 *      a hostile origin's preflight gets no CORS headers, its POST /api/abandon 403, a rebound Host 403, Origin null 403;
 *   2. a hostile page in headless Chrome (http://hostile.test, mapped to 127.0.0.1, the worst case: it is on this
 *      machine) sends POST /api/abandon as a no-cors simple request, reads /api/status, opens the meter stream and the
 *      ingest WebSocket: every one refused;
 *   3. an allowed page (http://127.0.0.1:<port>) reads /api/status and gets a POST answer;
 *   4. the remote procedure port (RPC, Tap #53): an unknown origin or a rebound host from a page 403 with no CORS headers,
 *      a program with no Origin answered on this machine's names and refused under a foreign one (Tap #72), a Ward-Beck page answered with its own origin;
 *   5. the Tap is still running (abandon was refused) and its log names the refusal.
 *
 * Reads:   the Tap binary (argument 1, default target/release/ward-beck-audio-tap)
 * Writes:  a temporary folder (shared memory, log, Chrome profile), removed at the end
 * Needs:   Node 22+, google-chrome or chromium (or CHROME=/path)
 * Usage:   node host/tests/hostile-origin.mjs [path/to/ward-beck-audio-tap]
 * Exit:    0 when every check passes, 1 otherwise (each check printed ✔ / ✘)
 */
import { spawn, execFileSync } from 'node:child_process';
import { mkdtempSync, rmSync, readFileSync, existsSync } from 'node:fs';
import { createServer, request } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { tapPortEnv } from './test-tap-ports.mjs';

const tapBin = process.argv[2] || 'target/release/ward-beck-audio-tap';
if (!existsSync(tapBin)) { console.error(`no Tap binary at ${tapBin} (cargo build --release)`); process.exit(2); }
const chromeBin = process.env.CHROME || ['google-chrome', 'chromium', 'chromium-browser', 'google-chrome-stable']
  .find((c) => { try { execFileSync('which', [c], { stdio: 'ignore' }); return true; } catch { return false; } });
if (!chromeBin) { console.error('no Chrome found (set CHROME=/path/to/chrome)'); process.exit(2); }

const tmp = mkdtempSync(join(tmpdir(), 'wbs-hostile-'));
const logFile = join(tmp, 'tap.log');
const procs = [];
let failed = 0;
const check = (ok, what, detail = '') => { console.log(`${ok ? '✔' : '✘'} ${what}${ok || !detail ? '' : `  (${detail})`}`); if (!ok) failed++; };
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const freePort = () => new Promise((res) => { const s = createServer(); s.listen(0, '127.0.0.1', () => { const p = s.address().port; s.close(() => res(p)); }); });

/** One raw HTTP request (Node's own, so Origin and Host can be set): {status, headers, body}. */
function raw(port, method, path, headers = {}, body = '') {
  return new Promise((res) => {
    const rq = request({ host: '127.0.0.1', port, method, path, headers: { ...headers, 'Content-Length': Buffer.byteLength(body) } }, (r) => {
      let b = ''; r.on('data', (c) => (b += c)); r.on('end', () => res({ status: r.statusCode, headers: r.headers, body: b }));
    });
    rq.on('error', (e) => res({ status: 0, headers: {}, body: String(e) }));
    rq.setTimeout(10000, () => rq.destroy(new Error('timeout')));
    rq.end(body);
  });
}

function cleanup() {
  for (const p of procs) { try { p.kill('SIGINT'); } catch {} }
  setTimeout(() => { for (const p of procs) { try { p.kill('SIGKILL'); } catch {} } try { rmSync(tmp, { recursive: true, force: true }); } catch {} }, 1500);
}

const tapPort = await freePort();
// every control port free (Ember+, NMOS, ST 2138, RPC, OSC, SNMP…: Tap #69), so the live Tap keeps its own
const ports = await tapPortEnv();
const rpcPort = Number(ports.WBS_RPC_PORT);
const tap = spawn(tapBin, ['--no-browser'], {
  env: { ...process.env, ...ports, WBS_PORT: String(tapPort), WBS_SHM_BASE: join(tmp, 'mxl'), WBS_DRY_RUN: '1', WBS_NO_BROWSER: '1',
    WBS_PANEL_PORTS: '0', WBS_LOG_FILE: logFile, WBS_RPC_FILE: join(tmp, 'rpc.json'), WBS_CONFIG: join(tmp, 'tap.json'),
    XDG_CONFIG_HOME: join(tmp, 'config'), XDG_DATA_HOME: join(tmp, 'data'), XDG_STATE_HOME: join(tmp, 'state') },
  stdio: ['ignore', 'ignore', 'ignore'],
});
procs.push(tap);
let up = false;
for (let i = 0; i < 90 && !up; i++) { up = (await raw(tapPort, 'GET', '/api/status')).status === 200; if (!up) await sleep(1000); }
check(up, `Tap answers a script (no Origin) on :${tapPort}`);
if (!up) { cleanup(); process.exit(1); }

// ── 1. headers ────────────────────────────────────────────────────────────────────────────────────────────────────
const good = 'https://xtm.wbsps.ca';
const evil = 'https://evil.example';
let r = await raw(tapPort, 'OPTIONS', '/api/status', { Origin: good, 'Access-Control-Request-Method': 'GET', 'Access-Control-Request-Private-Network': 'true' });
check(r.status === 204 && r.headers['access-control-allow-origin'] === good && r.headers['access-control-allow-private-network'] === 'true',
  'xtm.wbsps.ca preflight: its origin echoed, private network allowed', JSON.stringify(r.headers));
r = await raw(tapPort, 'GET', '/api/status', { Origin: good });
check(r.status === 200 && r.headers['access-control-allow-origin'] === good && /origin/i.test(r.headers.vary || ''),
  'xtm.wbsps.ca GET: 200, origin echoed, Vary: Origin', `${r.status} ${JSON.stringify(r.headers)}`);
check(!Object.values(r.headers).includes('*'), 'never Access-Control-Allow-Origin: *');
r = await raw(tapPort, 'OPTIONS', '/api/abandon', { Origin: evil, 'Access-Control-Request-Method': 'POST' });
check(!r.headers['access-control-allow-origin'] && !r.headers['access-control-allow-private-network'], 'hostile preflight: no CORS headers', JSON.stringify(r.headers));
r = await raw(tapPort, 'POST', '/api/abandon', { Origin: evil, 'Content-Type': 'text/plain' }, '{}');
check(r.status === 403, 'hostile POST /api/abandon: 403', String(r.status));
r = await raw(tapPort, 'POST', '/api/abandon', { Host: `evil.example:${tapPort}` }, '{}');
check(r.status === 403, 'rebound Host (DNS rebinding) POST /api/abandon: 403', String(r.status));
r = await raw(tapPort, 'GET', '/api/status', { Origin: 'null' });
check(r.status === 403, 'Origin null (file://, sandboxed frame): 403', String(r.status));

// ── 2 + 3. pages in headless Chrome ──────────────────────────────────────────────────────────────────────────────
const reports = {};
const pagePort = await freePort();
const page = (kind) => `<!doctype html><meta charset="utf-8"><title>${kind}</title><script>
const tap = 'http://127.0.0.1:${tapPort}', out = {};
const send = () => fetch('/report?kind=${kind}', { method: 'POST', body: JSON.stringify(out) });
(async () => {
  if ('${kind}' === 'hostile') {
    // a simple request: no preflight, the browser sends it whatever the CORS answer
    try { await fetch(tap + '/api/abandon', { method: 'POST', mode: 'no-cors', body: '{}' }); out.abandonSent = true; } catch (e) { out.abandonSent = 'blocked: ' + e; }
    try { const r = await fetch(tap + '/api/status'); out.status = r.status; } catch (e) { out.status = 'refused'; }
    out.ws = await new Promise((res) => { try { const w = new WebSocket('ws://127.0.0.1:${tapPort}/api/ingest/hostile');
      w.onopen = () => { w.close(); res('open'); }; w.onerror = () => res('refused'); } catch (e) { res('refused'); } setTimeout(() => res('timeout'), 4000); });
    out.sse = await new Promise((res) => { const s = new EventSource(tap + '/api/stream/meters');
      s.onmessage = () => { s.close(); res('data'); }; s.onerror = () => { s.close(); res('refused'); }; setTimeout(() => { s.close(); res('timeout'); }, 4000); });
  } else {
    try { const r = await fetch(tap + '/api/status'); const j = await r.json(); out.status = r.status; out.json = typeof j === 'object'; } catch (e) { out.status = 'refused: ' + e; }
    try { const r = await fetch(tap + '/api/stream/want', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: '{"id":"hostile-origin-test","want":[]}' }); out.post = r.status; } catch (e) { out.post = 'refused: ' + e; }
  }
  await send();
})();
</script>`;
const pages = createServer((rq, rs) => {
  const u = new URL(rq.url, 'http://x');
  if (u.pathname === '/report') {
    let b = ''; rq.on('data', (c) => (b += c)); rq.on('end', () => { try { reports[u.searchParams.get('kind')] = JSON.parse(b); } catch {} rs.end('ok'); });
    return;
  }
  const kind = u.pathname.slice(1).replace('.html', '');
  rs.writeHead(200, { 'Content-Type': 'text/html' }); rs.end(page(kind));
});
await new Promise((res) => pages.listen(pagePort, '127.0.0.1', res));

async function visit(url, kind) {
  const profile = join(tmp, `chrome-${kind}`);
  const c = spawn(chromeBin, ['--headless=new', '--disable-gpu', '--no-first-run', '--no-default-browser-check', `--user-data-dir=${profile}`,
    '--remote-debugging-port=0', `--host-resolver-rules=MAP hostile.test 127.0.0.1`, ...(process.env.CI ? ['--no-sandbox'] : []), url], { stdio: 'ignore' });
  procs.push(c);
  for (let i = 0; i < 60 && !reports[kind]; i++) await sleep(500);
  try { c.kill('SIGKILL'); } catch {}
  return reports[kind];
}

const hostile = await visit(`http://hostile.test:${pagePort}/hostile.html`, 'hostile');
check(!!hostile, 'hostile page ran and reported', 'no report');
if (hostile) {
  check(hostile.status === 'refused', 'hostile page cannot read /api/status', JSON.stringify(hostile.status));
  check(hostile.ws !== 'open', 'hostile page cannot open the ingest WebSocket', hostile.ws);
  check(hostile.sse !== 'data', 'hostile page cannot read the meter stream', hostile.sse);
}
const allowed = await visit(`http://127.0.0.1:${pagePort}/allowed.html`, 'allowed');
check(allowed?.status === 200 && allowed?.json === true, 'allowed page (this machine) reads /api/status', JSON.stringify(allowed));
check(allowed?.post === 404, 'allowed page gets its POST answered (/api/stream/want: no such flow, 404)', JSON.stringify(allowed?.post));
pages.close();

// ── 4. the remote procedure port ─────────────────────────────────────────────────────────────────────────────────
const alive = JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'GetAlive', params: ['T1'] });
const answered = (x) => { try { return x.status === 200 && JSON.parse(x.body).result.Alive === true; } catch { return false; } };
const cors = (x) => Object.keys(x.headers).filter((k) => k.startsWith('access-control-allow-'));
r = await raw(rpcPort, 'POST', '/', {}, alive);
check(answered(r), 'RPC: a program with no Origin is answered', `${r.status} ${r.body}`);
r = await raw(rpcPort, 'POST', '/', { Host: `studio-pc.example:${rpcPort}` }, alive);
// Tap #72: the Host is checked with or without an Origin (a page under a rebound name sends no Origin on a simple GET)
check(r.status === 403 && !/Alive/.test(r.body), 'RPC: a program with no Origin under a foreign host name: 403', `${r.status} ${r.body}`);
r = await raw(rpcPort, 'POST', '/', { Origin: evil, 'Content-Type': 'text/plain' }, alive);
check(r.status === 403 && !cors(r).length && !/Alive/.test(r.body), 'RPC: unknown origin 403, no CORS headers', `${r.status} ${JSON.stringify(r.headers)}`);
r = await raw(rpcPort, 'OPTIONS', '/', { Origin: evil, 'Access-Control-Request-Method': 'POST' });
check(!cors(r).length, 'RPC: hostile preflight: no CORS headers', JSON.stringify(r.headers));
r = await raw(rpcPort, 'POST', '/', { Origin: `http://rebound.example:${rpcPort}`, Host: `rebound.example:${rpcPort}` }, alive);
check(r.status === 403 && !cors(r).length, 'RPC: a page on a rebound name: 403', `${r.status} ${JSON.stringify(r.headers)}`);
r = await raw(rpcPort, 'POST', '/', { Origin: good, Host: `rebound.example:${rpcPort}` }, alive);
check(r.status === 403 && !cors(r).length, 'RPC: an allowed origin under a rebound host: 403', `${r.status} ${JSON.stringify(r.headers)}`);
r = await raw(rpcPort, 'POST', '/', { Origin: good }, alive);
check(answered(r) && r.headers['access-control-allow-origin'] === good, 'RPC: xtm.wbsps.ca is answered, its origin echoed', `${r.status} ${JSON.stringify(r.headers)}`);

// ── 5. the Tap survived, and said why ────────────────────────────────────────────────────────────────────────────
await sleep(500);
r = await raw(tapPort, 'GET', '/api/status');
check(r.status === 200, 'Tap still running: every abandon was refused', String(r.status));
const log = existsSync(logFile) ? readFileSync(logFile, 'utf8') : '';
check(/refused POST \/api\/abandon .*origin https:\/\/evil\.example/.test(log), 'log names the hostile origin and path');
check(/refused POST \/api\/abandon .*origin http:\/\/hostile\.test/.test(log), 'log names the hostile page from the browser (its request reached the Tap and was refused)');
check(/refused POST \/api\/abandon .*host evil\.example/.test(log), 'log names the rebound host');
// RPC runs in its own process of the split Tap, so each port logs an origin for itself
const evilLines = (log.match(/refused .*origin https:\/\/evil\.example is not a Ward-Beck page/g) || []);
for (const [port, n] of [['the Tap port', evilLines.filter((l) => !/on the RPC port/.test(l)).length], ['the RPC port', evilLines.filter((l) => /on the RPC port/.test(l)).length]]) {
  check(n === 1, `${port}: the refused origin logged once`, String(n));
}

cleanup();
console.log(failed ? `\n${failed} check(s) failed` : '\nevery check passed');
setTimeout(() => process.exit(failed ? 1 : 0), 1800);
