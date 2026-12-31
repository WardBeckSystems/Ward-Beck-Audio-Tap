#!/usr/bin/env node
// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
/**
 * hostile-origin.mjs: a web page that is not a Ward-Beck page cannot drive the Tap (utils/common/src/guard.rs).
 *
 * Starts the Tap given (dry run, its own port and shared-memory folder, no panel ports, so it can run beside a
 * live Tap), then:
 *   1. headers, from Node: an allowed origin gets its own origin echoed (never *), Vary: Origin and Private-Network;
 *      a hostile origin's preflight gets no CORS (Cross-Origin Resource Sharing) headers, its POST /api/abandon 403, a rebound Host 403, Origin null 403;
 *   2. a hostile page in headless Chrome (http://hostile.test, mapped to 127.0.0.1, the worst case: it is on this
 *      machine) sends POST /api/abandon as a no-cors simple request, reads /api/status, opens the meter stream and the
 *      ingest WebSocket: every one refused;
 *   3. an allowed page (http://127.0.0.1:<port>) reads /api/status and gets a POST answer;
 *   4. the remote procedure port (RPC (Remote Procedure Call), Tap #53): an unknown origin or a rebound host from a page 403 with no CORS headers,
 *      a program with no Origin answered on this machine's names and refused under a foreign one (Tap #72), a Ward-Beck page answered with its own origin;
 *   5. a listed page cannot run a destructive request, read its token or confirm it (host/src/confirm.rs): only the
 *      Tap's own page does; a confirmed module choice still gives its outcome;
 *   6. the Tap is still running (abandon was refused) and its log names the refusal;
 *   7. a confirmed ABANDON stops the Tap, after the asking page has read the outcome.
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
import { tapPortEnvironment } from './test-tap-ports.mjs';

const tapBin = process.argv[2] || 'target/release/ward-beck-audio-tap';
if (!existsSync(tapBin)) { console.error(`no Tap binary at ${tapBin} (cargo build --release)`); process.exit(2); }
const chromeBin = process.env.CHROME || ['google-chrome', 'chromium', 'chromium-browser', 'google-chrome-stable']
  .find((candidate) => { try { execFileSync('which', [candidate], { stdio: 'ignore' }); return true; } catch { return false; } });
if (!chromeBin) { console.error('no Chrome found (set CHROME=/path/to/chrome)'); process.exit(2); }

const temporaryFolder = mkdtempSync(join(tmpdir(), 'wbs-hostile-'));
const logFile = join(temporaryFolder, 'tap.log');
const children = [];
let failed = 0;
const check = (ok, what, detail = '') => { console.log(`${ok ? '✔' : '✘'} ${what}${ok || !detail ? '' : `  (${detail})`}`); if (!ok) failed++; };
const sleep = (milliseconds) => new Promise((resolve) => setTimeout(resolve, milliseconds));
const freePort = () => new Promise((resolve) => {
  const server = createServer();
  server.listen(0, '127.0.0.1', () => { const listeningPort = server.address().port; server.close(() => resolve(listeningPort)); });
});

/** One raw HTTP (HyperText Transfer Protocol) request (Node's own, so Origin and Host can be set): {status, headers, body}. */
function raw(port, method, path, headers = {}, body = '') {
  return new Promise((resolve) => {
    const outgoing = request({ host: '127.0.0.1', port, method, path, headers: { ...headers, 'Content-Length': Buffer.byteLength(body) } }, (response) => {
      let responseBody = '';
      response.on('data', (chunk) => (responseBody += chunk));
      response.on('end', () => resolve({ status: response.statusCode, headers: response.headers, body: responseBody }));
    });
    outgoing.on('error', (error) => resolve({ status: 0, headers: {}, body: String(error) }));
    outgoing.setTimeout(10000, () => outgoing.destroy(new Error('timeout')));
    outgoing.end(body);
  });
}

function cleanup() {
  for (const child of children) { try { child.kill('SIGINT'); } catch {} }
  setTimeout(() => {
    for (const child of children) { try { child.kill('SIGKILL'); } catch {} }
    try { rmSync(temporaryFolder, { recursive: true, force: true }); } catch {}
  }, 1500);
}

const tapPort = await freePort();
// every control port free (Ember+, NMOS (Networked Media Open Specifications), ST 2138, RPC, OSC (Open Sound Control),
// SNMP (Simple Network Management Protocol)…: Tap #69), so the live Tap keeps its own
const ports = await tapPortEnvironment();
const rpcPort = Number(ports.WBS_RPC_PORT);
const tap = spawn(tapBin, ['--no-browser'], {
  env: { ...process.env, ...ports, WBS_PORT: String(tapPort), WBS_SHM_BASE: join(temporaryFolder, 'mxl'), WBS_DRY_RUN: '1', WBS_NO_BROWSER: '1', WBS_PROFILE: 'full',
    WBS_PANEL_PORTS: '0', WBS_LOG_FILE: logFile, WBS_RPC_FILE: join(temporaryFolder, 'rpc.json'), WBS_CONFIG: join(temporaryFolder, 'tap.json'),
    XDG_CONFIG_HOME: join(temporaryFolder, 'config'), XDG_DATA_HOME: join(temporaryFolder, 'data'), XDG_STATE_HOME: join(temporaryFolder, 'state') },
  stdio: ['ignore', 'ignore', 'ignore'],
});
children.push(tap);
let up = false;
for (let attempt = 0; attempt < 90 && !up; attempt++) { up = (await raw(tapPort, 'GET', '/api/status')).status === 200; if (!up) await sleep(1000); }
check(up, `Tap answers a script (no Origin) on :${tapPort}`);
if (!up) { cleanup(); process.exit(1); }

// ── 1. headers ────────────────────────────────────────────────────────────────────────────────────────────────────
const good = 'https://xtm.wbsps.ca';
const evil = 'https://evil.example';
const unlisted = 'https://unlisted.wbsps.ca';
let reply = await raw(tapPort, 'OPTIONS', '/api/status', { Origin: good, 'Access-Control-Request-Method': 'GET', 'Access-Control-Request-Private-Network': 'true' });
check(reply.status === 204 && reply.headers['access-control-allow-origin'] === good && reply.headers['access-control-allow-private-network'] === 'true',
  'xtm.wbsps.ca preflight: its origin echoed, private network allowed', JSON.stringify(reply.headers));
reply = await raw(tapPort, 'GET', '/api/status', { Origin: good });
check(reply.status === 200 && reply.headers['access-control-allow-origin'] === good && /origin/i.test(reply.headers.vary || ''),
  'xtm.wbsps.ca GET: 200, origin echoed, Vary: Origin', `${reply.status} ${JSON.stringify(reply.headers)}`);
check(!Object.values(reply.headers).includes('*'), 'never Access-Control-Allow-Origin: *');
reply = await raw(tapPort, 'OPTIONS', '/api/abandon', { Origin: evil, 'Access-Control-Request-Method': 'POST' });
check(!reply.headers['access-control-allow-origin'] && !reply.headers['access-control-allow-private-network'], 'hostile preflight: no CORS headers', JSON.stringify(reply.headers));
reply = await raw(tapPort, 'POST', '/api/abandon', { Origin: evil, 'Content-Type': 'text/plain' }, '{}');
check(reply.status === 403, 'hostile POST /api/abandon: 403', String(reply.status));
reply = await raw(tapPort, 'POST', '/api/abandon', { Origin: unlisted, 'Content-Type': 'text/plain' }, '{}');
check(reply.status === 403, 'unlisted subdomain POST /api/abandon: 403', String(reply.status));
reply = await raw(tapPort, 'POST', '/api/abandon', { Host: `evil.example:${tapPort}` }, '{}');
check(reply.status === 403, 'rebound Host (DNS rebinding) POST /api/abandon: 403', String(reply.status));
reply = await raw(tapPort, 'GET', '/api/status', { Origin: 'null' });
check(reply.status === 403, 'Origin null (file://, sandboxed frame): 403', String(reply.status));

// ── 2 + 3. pages in headless Chrome ──────────────────────────────────────────────────────────────────────────────
const reports = {};
const pagePort = await freePort();
const page = (kind) => `<!doctype html><meta charset="utf-8"><title>${kind}</title><script>
const tap = 'http://127.0.0.1:${tapPort}', out = {};
const send = () => fetch('/report?kind=${kind}', { method: 'POST', body: JSON.stringify(out) });
(async () => {
  if ('${kind}' === 'hostile') {
    // a simple request: no preflight, the browser sends it whatever the CORS answer
    try { await fetch(tap + '/api/abandon', { method: 'POST', mode: 'no-cors', body: '{}' }); out.abandonSent = true; } catch (error) { out.abandonSent = 'blocked: ' + error; }
    try { const response = await fetch(tap + '/api/status'); out.status = response.status; } catch (error) { out.status = 'refused'; }
    out.ws = await new Promise((resolve) => { try { const socket = new WebSocket('ws://127.0.0.1:${tapPort}/api/ingest/hostile');
      socket.onopen = () => { socket.close(); resolve('open'); }; socket.onerror = () => resolve('refused'); } catch (error) { resolve('refused'); } setTimeout(() => resolve('timeout'), 4000); });
    out.sse = await new Promise((resolve) => { const source = new EventSource(tap + '/api/stream/meters');
      source.onmessage = () => { source.close(); resolve('data'); }; source.onerror = () => { source.close(); resolve('refused'); }; setTimeout(() => { source.close(); resolve('timeout'); }, 4000); });
  } else {
    try { const response = await fetch(tap + '/api/status'); const parsed = await response.json(); out.status = response.status; out.json = typeof parsed === 'object'; } catch (error) { out.status = 'refused: ' + error; }
    try { const response = await fetch(tap + '/api/stream/want', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: '{"id":"hostile-origin-test","want":[]}' }); out.post = response.status; } catch (error) { out.post = 'refused: ' + error; }
  }
  await send();
})();
</script>`;
const pages = createServer((incoming, outgoing) => {
  const requestUrl = new URL(incoming.url, 'http://x');
  if (requestUrl.pathname === '/report') {
    let body = '';
    incoming.on('data', (chunk) => (body += chunk));
    incoming.on('end', () => { try { reports[requestUrl.searchParams.get('kind')] = JSON.parse(body); } catch {} outgoing.end('ok'); });
    return;
  }
  const kind = requestUrl.pathname.slice(1).replace('.html', '');
  outgoing.writeHead(200, { 'Content-Type': 'text/html' }); outgoing.end(page(kind));
});
await new Promise((resolve) => pages.listen(pagePort, '127.0.0.1', resolve));

async function visit(url, kind) {
  const profile = join(temporaryFolder, `chrome-${kind}`);
  const chrome = spawn(chromeBin, ['--headless=new', '--disable-gpu', '--no-first-run', '--no-default-browser-check', `--user-data-dir=${profile}`,
    '--remote-debugging-port=0', `--host-resolver-rules=MAP hostile.test 127.0.0.1`, ...(process.env.CI ? ['--no-sandbox'] : []), url], { stdio: 'ignore' });
  children.push(chrome);
  for (let attempt = 0; attempt < 60 && !reports[kind]; attempt++) await sleep(500);
  try { chrome.kill('SIGKILL'); } catch {}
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
const answered = (rpcReply) => { try { return rpcReply.status === 200 && JSON.parse(rpcReply.body).result.Alive === true; } catch { return false; } };
const cors = (rpcReply) => Object.keys(rpcReply.headers).filter((headerName) => headerName.startsWith('access-control-allow-'));
reply = await raw(rpcPort, 'POST', '/', {}, alive);
check(answered(reply), 'RPC: a program with no Origin is answered', `${reply.status} ${reply.body}`);
reply = await raw(rpcPort, 'POST', '/', { Host: `studio-pc.example:${rpcPort}` }, alive);
// Tap #72: the Host is checked with or without an Origin (a page under a rebound name sends no Origin on a simple GET)
check(reply.status === 403 && !/Alive/.test(reply.body), 'RPC: a program with no Origin under a foreign host name: 403', `${reply.status} ${reply.body}`);
reply = await raw(rpcPort, 'POST', '/', { Origin: evil, 'Content-Type': 'text/plain' }, alive);
check(reply.status === 403 && !cors(reply).length && !/Alive/.test(reply.body), 'RPC: unknown origin 403, no CORS headers', `${reply.status} ${JSON.stringify(reply.headers)}`);
reply = await raw(rpcPort, 'POST', '/', { Origin: unlisted }, alive);
check(reply.status === 403 && !cors(reply).length, 'RPC: unlisted subdomain 403, no CORS headers', `${reply.status} ${JSON.stringify(reply.headers)}`);
reply = await raw(rpcPort, 'OPTIONS', '/', { Origin: evil, 'Access-Control-Request-Method': 'POST' });
check(!cors(reply).length, 'RPC: hostile preflight: no CORS headers', JSON.stringify(reply.headers));
reply = await raw(rpcPort, 'POST', '/', { Origin: `http://rebound.example:${rpcPort}`, Host: `rebound.example:${rpcPort}` }, alive);
check(reply.status === 403 && !cors(reply).length, 'RPC: a page on a rebound name: 403', `${reply.status} ${JSON.stringify(reply.headers)}`);
reply = await raw(rpcPort, 'POST', '/', { Origin: good, Host: `rebound.example:${rpcPort}` }, alive);
check(reply.status === 403 && !cors(reply).length, 'RPC: an allowed origin under a rebound host: 403', `${reply.status} ${JSON.stringify(reply.headers)}`);
reply = await raw(rpcPort, 'POST', '/', { Origin: good }, alive);
check(answered(reply) && reply.headers['access-control-allow-origin'] === good, 'RPC: xtm.wbsps.ca is answered, its origin echoed', `${reply.status} ${JSON.stringify(reply.headers)}`);

// ── 5. confirm on the Tap: a listed page asks, only the Tap's own page confirms ──────────────────────────────────
const own = `http://127.0.0.1:${tapPort}`;
const json = (text) => { try { return JSON.parse(text); } catch { return {}; } };
const testMode = async () => json((await raw(tapPort, 'GET', '/api/profile')).body).test_mode;
const before = await testMode();
reply = await raw(tapPort, 'POST', '/api/profile', { Origin: good, 'Content-Type': 'application/json' }, JSON.stringify({ test_mode: !before }));
const held = json(reply.body).confirm;
check(reply.status === 428 && !!held?.identifier && await testMode() === before, 'listed page: POST /api/profile is held (428), nothing changed', `${reply.status} ${reply.body}`);
reply = await raw(tapPort, 'POST', '/api/abandon', { Origin: good }, '{}');
check(reply.status === 428, 'listed page: POST /api/abandon is held (428)', `${reply.status} ${reply.body}`);
reply = await raw(tapPort, 'GET', '/api/confirm', { Origin: good });
check(reply.status === 403 && !/token/.test(reply.body), 'listed page cannot read the waiting list', `${reply.status} ${reply.body}`);
reply = await raw(tapPort, 'GET', '/api/confirm', { Origin: own });
const entry = json(reply.body).waiting?.find((waiting) => waiting.identifier === held?.identifier);
check(entry?.origin === good && !!entry?.token, "the Tap's own page reads the waiting list", `${reply.status} ${reply.body}`);
const decision = JSON.stringify({ identifier: entry?.identifier, token: entry?.token, approve: true });
reply = await raw(tapPort, 'POST', '/api/confirm', { Origin: good }, decision);
check(reply.status === 403, 'listed page cannot confirm for itself, even with the token', `${reply.status} ${reply.body}`);
reply = await raw(tapPort, 'POST', '/api/confirm', {}, decision);
check(reply.status === 403, 'a decision with no Origin is refused', `${reply.status} ${reply.body}`);
reply = await raw(tapPort, 'POST', '/api/confirm', { Origin: own }, JSON.stringify({ identifier: entry?.identifier, token: 'guess', approve: true }));
check(reply.status === 403 && await testMode() === before, 'a wrong token is refused', `${reply.status} ${reply.body}`);
reply = await raw(tapPort, 'GET', '/tap/confirm');
check(reply.status === 200 && reply.headers['x-frame-options'] === 'DENY' && /frame-ancestors 'none'/.test(reply.headers['content-security-policy'] || ''),
  '/tap/confirm cannot be put in a frame', `${reply.status} ${JSON.stringify(reply.headers)}`);
reply = await raw(tapPort, 'POST', '/api/confirm', { Origin: own }, decision);
check(reply.status === 200 && json(reply.body).status === 200 && await testMode() === !before, "confirmed on the Tap's own page: the change is made", `${reply.status} ${reply.body}`);
reply = await raw(tapPort, 'GET', `/api/confirm/${held?.identifier}`, { Origin: good });
check(json(reply.body).state === 'done' && json(reply.body).status === 200, 'the asking page reads the outcome', `${reply.status} ${reply.body}`);
reply = await raw(tapPort, 'POST', '/api/profile', { Origin: own, 'Content-Type': 'application/json' }, JSON.stringify({ test_mode: before }));
// a Tap split into processes tells the other processes after its answer: read until they have it
let seen = await testMode();
for (let attempt = 0; attempt < 50 && seen !== before; attempt += 1) { await sleep(100); seen = await testMode(); }
check(reply.status === 200 && seen === before, "the Tap's own page is not held", `${reply.status} ${reply.body}`);

// every other held route: 428 that the hosted page can read, and a refusal on the Tap's own page runs nothing
const waitingList = async () => json((await raw(tapPort, 'GET', '/api/confirm', { Origin: own })).body).waiting ?? [];
const decide = async (identifier, approve) => {
  const waiting = (await waitingList()).find((candidate) => candidate.identifier === identifier);
  return raw(tapPort, 'POST', '/api/confirm', { Origin: own }, JSON.stringify({ identifier, token: waiting?.token, approve }));
};
// the abandon held above is refused first: at most 8 requests wait
for (const waiting of await waitingList()) await decide(waiting.identifier, false);
for (const [path, body] of [['/api/processes/upgrade', {}], ['/api/modules', { modules: [] }], ['/api/companions', { do: 'remove', module: 'none' }],
  ['/api/site/update', { do: 'rollback' }], ['/api/site/update', { channel: 'nightly' }]]) {
  reply = await raw(tapPort, 'POST', path, { Origin: good, 'Content-Type': 'application/json' }, JSON.stringify(body));
  const identifier = json(reply.body).confirm?.identifier;
  check(reply.status === 428 && reply.headers['access-control-allow-origin'] === good, `listed page: POST ${path} ${JSON.stringify(body)} is held, and the page can read it`, `${reply.status} ${reply.body}`);
  await decide(identifier, false);
  reply = await raw(tapPort, 'GET', `/api/confirm/${identifier}`, { Origin: good });
  check(json(reply.body).state === 'refused', `${path}: refused on the Tap's own page`, `${reply.status} ${reply.body}`);
}
// a confirmed module choice runs the Tap's processes again: the asking page, which asks each second, still reads "done"
const asked = json((await raw(tapPort, 'GET', '/api/modules')).body).asked ?? [];
reply = await raw(tapPort, 'POST', '/api/modules', { Origin: good, 'Content-Type': 'application/json' }, JSON.stringify({ modules: asked }));
const choice = json(reply.body).confirm?.identifier;
reply = await decide(choice, true);
check(json(reply.body).status === 200, 'a module choice is confirmed', `${reply.status} ${reply.body}`);
await sleep(1000);
reply = await raw(tapPort, 'GET', `/api/confirm/${choice}`, { Origin: good });
check(json(reply.body).state === 'done', 'the asking page reads the outcome of a module choice 1 s later', `${reply.status} ${reply.body}`);
// the new process has no held requests: wait until the outcome is gone and the Tap answers again
const restarted = async () => (await raw(tapPort, 'GET', `/api/confirm/${choice}`, { Origin: good })).status === 404 && (await raw(tapPort, 'GET', '/api/status')).status === 200;
for (let attempt = 0; attempt < 90 && !await restarted(); attempt += 1) await sleep(1000);

// a restore of the settings is held too; confirmed, it writes the file and starts the Tap again, and the asking page
// still reads "done". The state files of this Tap are beside its log, in the temporary folder.
const restoredFile = join(temporaryFolder, 'hostile-restore-check.json');
const restore = JSON.stringify({ files: { 'hostile-restore-check.json': { note: 'x'.repeat(20000) } } });
const askRestore = async () => {
  reply = await raw(tapPort, 'POST', '/api/settings', { Origin: good, 'Content-Type': 'application/json' }, restore);
  return json(reply.body).confirm?.identifier;
};
let restoreRequest = await askRestore();
check(reply.status === 428 && !!restoreRequest && !existsSync(restoredFile), 'listed page: POST /api/settings is held (428), nothing written', `${reply.status} ${reply.body}`);
check((await waitingList()).find((waiting) => waiting.identifier === restoreRequest)?.files?.[0] === 'hostile-restore-check.json', "the Tap's own page lists the files that a restore writes");
await decide(restoreRequest, false);
check(!existsSync(restoredFile), 'a refused restore writes nothing');
restoreRequest = await askRestore();
reply = await decide(restoreRequest, true);
check(json(reply.body).status === 200 && existsSync(restoredFile), 'a confirmed restore writes the file', `${reply.status} ${reply.body}`);
await sleep(1000);
reply = await raw(tapPort, 'GET', `/api/confirm/${restoreRequest}`, { Origin: good });
check(json(reply.body).state === 'done' && json(reply.body).body?.restarting === true, 'the asking page reads the outcome of a restore 1 s later', `${reply.status} ${reply.body}`);
const restartedAfterRestore = async () => (await raw(tapPort, 'GET', `/api/confirm/${restoreRequest}`, { Origin: good })).status === 404 && (await raw(tapPort, 'GET', '/api/status')).status === 200;
let restoreRestarted = false;
for (let attempt = 0; attempt < 90 && !(restoreRestarted = await restartedAfterRestore()); attempt += 1) await sleep(1000);

// ── 6. the Tap survived, and said why ────────────────────────────────────────────────────────────────────────────
await sleep(500);
reply = await raw(tapPort, 'GET', '/api/status');
check(reply.status === 200, 'Tap still running: every abandon was refused', String(reply.status));
const log = existsSync(logFile) ? readFileSync(logFile, 'utf8') : '';
check(/refused POST \/api\/abandon .*origin https:\/\/evil\.example/.test(log), 'log names the hostile origin and path');
check(/refused POST \/api\/abandon .*origin http:\/\/hostile\.test/.test(log), 'log names the hostile page from the browser (its request reached the Tap and was refused)');
check(/refused POST \/api\/abandon .*host evil\.example/.test(log), 'log names the rebound host');
// RPC runs in its own process of the split Tap, so each port logs an origin for itself
const evilLines = (log.match(/refused .*origin https:\/\/evil\.example is not a Ward-Beck page/g) || []);
const evilCounts = [
  ['the Tap port', evilLines.filter((line) => !/on the RPC port/.test(line)).length],
  ['the RPC port', evilLines.filter((line) => /on the RPC port/.test(line)).length],
];
for (const [port, loggedCount] of evilCounts) {
  check(loggedCount === 1, `${port}: the refused origin logged once`, String(loggedCount));
}

// ── 7. a confirmed ABANDON stops the Tap, after the asking page has read the outcome ─────────────────────────────
const stopped = new Promise((resolve) => { if (tap.exitCode !== null) resolve(tap.exitCode); else tap.once('exit', resolve); });
reply = await raw(tapPort, 'POST', '/api/abandon', { Origin: good }, '{}');
const abandon = json(reply.body).confirm?.identifier;
reply = await decide(abandon, true);
check(json(reply.body).status === 200, 'an ABANDON is confirmed', `${reply.status} ${reply.body}`);
await sleep(1000);
reply = await raw(tapPort, 'GET', `/api/confirm/${abandon}`, { Origin: good });
check(json(reply.body).state === 'done', 'the asking page reads the outcome of the ABANDON 1 s later', `${reply.status} ${reply.body}`);
const code = await Promise.race([stopped, sleep(30000).then(() => 'still running')]);
check(code === 75, 'the confirmed ABANDON stops the Tap with exit 75', String(code));

cleanup();
console.log(failed ? `\n${failed} check(s) failed` : '\nevery check passed');
setTimeout(() => process.exit(failed ? 1 : 0), 1800);
