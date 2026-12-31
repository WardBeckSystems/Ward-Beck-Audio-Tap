#!/usr/bin/env node
// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
/**
 * confirm-page.mjs: the page /tap/confirm (host/web/confirm.html) in headless Chrome, with real clicks.
 *
 * It starts no Tap. The test `the_confirm_page_in_a_browser` (host/src/http/confirm_page_tests.rs) serves the real routes
 * in the test process, with a stand-in for the applications that keeps each POST that runs, and calls this script:
 *   cargo test -p ward-beck-audio-tap --bins -- --ignored the_confirm_page_in_a_browser
 *
 * Checks: a held companion plugin (import, capture, remove), process upgrade, site update, rollback and settings file are
 * shown whole and as text; the Confirm key sleeps at first; Confirm runs the request one time and Refuse never; the page
 * says what the route answered; the asking page reads the outcome; the Tap page counts what waits.
 *
 * Chrome cannot reach port 8467, where the Tap of this computer runs: a page that talks to it would send it commands. The
 * script proves that first.
 *
 * Reads:   the server on the port of argument 1
 * Writes:  a temporary folder (the Chrome profile), removed at the end
 * Needs:   Node 22+, google-chrome or chromium (or CHROME=/path)
 * Usage:   node host/tests/confirm-page.mjs <port>
 * Exit:    0 when every check passes, 1 otherwise
 */
import { spawn, execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { request } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const port = Number(process.argv[2]);
if (!port || port === 8467) { console.error('usage: confirm-page.mjs <port>, never 8467'); process.exit(2); }
const chromeProgram = process.env.CHROME || ['google-chrome', 'chromium', 'chromium-browser', 'google-chrome-stable']
  .find((candidate) => { try { execFileSync('which', [candidate], { stdio: 'ignore' }); return true; } catch { return false; } });
if (!chromeProgram) { console.error('no Chrome found (set CHROME=/path/to/chrome)'); process.exit(2); }

const own = `http://127.0.0.1:${port}`;
const asker = 'https://xtm.wbsps.ca';
let failed = 0;
const check = (passed, what, detail = '') => { console.log(`${passed ? '✔' : '✘'} ${what}${passed ? '' : `  (${detail})`}`); if (!passed) failed += 1; };
const sleep = (milliseconds) => new Promise((resolve) => setTimeout(resolve, milliseconds));
/** Reads `probe` until it gives a true value, at most ten seconds. */
async function until(probe) {
  let value;
  for (let attempt = 0; attempt < 100 && !(value = await probe()); attempt += 1) await sleep(100);
  return value;
}

/** One request from the asking page or a script (Node, so that the Origin can be set): {status, body}. */
const call = (method, path, body = '', origin = asker) => new Promise((resolve, reject) => {
  const outgoing = request({ host: '127.0.0.1', port, method, path, headers: { ...(origin && { Origin: origin }), 'Content-Length': Buffer.byteLength(body) } }, (response) => {
    let text = '';
    response.on('data', (chunk) => { text += chunk; });
    response.on('end', () => { let parsed; try { parsed = JSON.parse(text); } catch { parsed = text; } resolve({ status: response.statusCode, body: parsed }); });
  });
  outgoing.on('error', reject);
  outgoing.end(body);
});
/** The POSTs that ran, as the stand-in kept them: [{path, body}]. */
const ran = async () => (await call('GET', '/api/stand-in', '', '')).body;
const outcome = async (identifier) => (await call('GET', `/api/confirm/${identifier}`)).body;
/** Asks for a destructive action as the hosted page does; gives the identifier of the held request. */
async function ask(path, fields) {
  const before = (await ran()).length;
  const held = await call('POST', path, JSON.stringify(fields));
  check(held.status === 428 && !!held.body.confirm?.identifier && (await ran()).length === before, `POST ${path} ${JSON.stringify(fields).slice(0, 50)} is held`, JSON.stringify(held));
  return held.body.confirm?.identifier;
}

const folder = mkdtempSync(join(tmpdir(), 'wbs-confirm-'));
const chrome = spawn(chromeProgram, ['--headless=new', '--disable-gpu', '--no-first-run', '--no-default-browser-check', `--user-data-dir=${folder}`,
  '--remote-debugging-port=0', '--host-resolver-rules=MAP *:8467 ~NOTFOUND', ...(process.env.CI ? ['--no-sandbox'] : []), 'about:blank'], { stdio: 'ignore' });
const chromeGone = new Promise((resolve) => chrome.on('exit', resolve));
process.on('exit', () => { chrome.kill('SIGKILL'); });

/** Opens the debugging socket of the one tab. Gives `send(method, parameters)`. */
async function connect() {
  const debuggingPort = await until(() => { try { return Number(readFileSync(join(folder, 'DevToolsActivePort'), 'utf8').split('\n')[0]); } catch { return 0; } });
  const tab = await until(async () => { try { return (await (await fetch(`http://127.0.0.1:${debuggingPort}/json`)).json()).find((target) => target.type === 'page'); } catch { return undefined; } });
  const socket = new WebSocket(tab.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => { socket.onopen = resolve; socket.onerror = reject; });
  const waiting = new Map();
  let last = 0;
  socket.onmessage = (message) => {
    const { id, result, error } = JSON.parse(message.data);
    const settle = waiting.get(id);
    waiting.delete(id);
    if (error) settle?.reject(new Error(error.message)); else settle?.resolve(result);
  };
  return (method, parameters = {}) => new Promise((resolve, reject) => {
    last += 1;
    waiting.set(last, { resolve, reject });
    socket.send(JSON.stringify({ id: last, method, params: parameters }));
  });
}

async function run() {
  const send = await connect();
  for (const live of ['http://127.0.0.1:8467/', 'http://localhost:8467/', 'http://[::1]:8467/']) {
    const { errorText } = await send('Page.navigate', { url: live });
    if (errorText !== 'net::ERR_NAME_NOT_RESOLVED') throw new Error(`Chrome can reach ${live} (${errorText ?? 'loaded'}): nothing is tested`);
  }
  check(true, 'Chrome cannot reach port 8467');
  const evaluate = async (expression) => (await send('Runtime.evaluate', { expression, returnByValue: true })).result.value;
  const says = () => evaluate(`document.getElementById('says')?.textContent`);
  /** The card that names `path`: its text, whether Confirm sleeps, and the middle of a key. */
  const cardOf = (path) => evaluate(`(() => {
    const card = [...document.querySelectorAll('article')].find((candidate) => candidate.textContent.includes(${JSON.stringify(path)}));
    if (!card) return null;
    card.scrollIntoView({ block: 'center' });
    const middle = (name) => { const box = [...card.querySelectorAll('button')].find((key) => key.textContent === name).getBoundingClientRect(); return { x: box.x + box.width / 2, y: box.y + box.height / 2 }; };
    return { text: card.textContent, whole: card.querySelector('pre')?.textContent, asleep: card.querySelector('.confirm').disabled, Confirm: middle('Confirm'), Refuse: middle('Refuse') };
  })()`);
  const click = async (point) => { for (const type of ['mousePressed', 'mouseReleased']) await send('Input.dispatchMouseEvent', { type, ...point, button: 'left', clickCount: 1 }); };
  /** Waits for the card of `path`, clicks `key` when it is awake, and gives what the page then says. */
  async function press(path, key) {
    const card = await until(async () => { const found = await cardOf(path); return found && !(key === 'Confirm' && found.asleep) && found; });
    if (!card) return 'no card';
    await click(card[key]);
    return until(async () => { const said = await says(); return said !== 'Working…' && !(await cardOf(path)) && said; });
  }

  await send('Page.navigate', { url: `${own}/tap/confirm` });
  check(await until(async () => (await evaluate(`document.getElementById('requests')?.textContent`)) === 'Nothing waits.'), 'with nothing held, the page says so');

  // a card: what is asked, by whom, all of it, and as text
  const remove = { do: 'remove', module: '<img src=x onerror="document.title=\'run\'">' };
  let identifier = await ask('/api/companions', remove);
  let card = await until(() => cardOf('/api/companions'));
  check(card?.text.includes('Remove a companion plugin') && card.text.includes(asker) && card.text.includes(JSON.stringify(remove)), 'the card names the action, the asking page and the whole request', JSON.stringify(card));
  check(await evaluate('document.images.length') === 0 && await evaluate('document.title') === 'Confirm on the Tap', 'what the request holds is text, not a part of the page');
  check(card?.asleep, 'the Confirm key of a new card sleeps');
  await click(card.Confirm);
  check((await outcome(identifier)).state === 'waiting', 'a click on the sleeping key does nothing');
  let said = await press('/api/companions', 'Confirm');
  let calls = await ran();
  check(said === 'Done.' && calls.length === 1 && calls[0].path === '/api/companions' && calls[0].body === JSON.stringify(remove), 'Confirm runs the request one time, as it was asked', `${said} ${JSON.stringify(calls)}`);
  let result = await outcome(identifier);
  check(result.state === 'done' && result.status === 200 && result.body.stand_in === true, 'the asking page reads the answer of the route', JSON.stringify(result));

  // each other action, confirmed
  for (const [path, fields] of [['/api/companions', { do: 'import', module: 'generic-http' }], ['/api/companions', { do: 'capture' }], ['/api/site/update', { do: 'now' }], ['/api/site/update', { do: 'rollback' }]]) {
    identifier = await ask(path, fields);
    said = await press(path, 'Confirm');
    calls = await ran();
    check(said === 'Done.' && calls.at(-1).body === JSON.stringify(fields) && (await outcome(identifier)).state === 'done', `${path} ${fields.do}: confirmed, it runs`, `${said} ${JSON.stringify(calls.at(-1))}`);
  }

  // refused: nothing runs, and the other card stays
  let count = (await ran()).length;
  identifier = await ask('/api/site/update', { do: 'now' });
  const other = await ask('/api/profile', { test_mode: true });
  await until(() => cardOf('/api/profile'));
  said = await press('/api/site/update', 'Refuse');
  check(said === 'Refused. Nothing changed.' && (await outcome(identifier)).state === 'refused' && (await ran()).length === count, 'Refuse runs nothing, and the asking page reads it', said);
  check(!!(await cardOf('/api/profile')) && (await outcome(other)).state === 'waiting', 'the other request still waits');
  await press('/api/profile', 'Refuse');

  // a route that cannot do it: the page says why
  identifier = await ask('/api/processes/upgrade', {});
  said = await press('/api/processes/upgrade', 'Confirm');
  check(said === 'The Tap could not do it: the Tap runs as one process: restart it' && (await outcome(identifier)).status === 409, 'a confirmed upgrade reaches its route, and the page says why it is not done', said);

  // a console file: its names, then all of it to open
  const files = { files: { 'faders.json': { note: 'n'.repeat(20000) }, 'router.json': {} } };
  identifier = await ask('/api/settings', files);
  card = await until(() => cardOf('/api/settings'));
  check(card?.text.includes('writes: faders.json, router.json') && card.whole === JSON.stringify(files), 'a console file shows its names and all that it writes', card?.text.slice(0, 200));
  count = (await ran()).length;
  said = await press('/api/settings', 'Confirm');
  check(said === 'Done.' && (await ran()).length === count + 1 && (await ran()).at(-1).body === JSON.stringify(files), 'the whole console file runs', said);

  // the Tap page counts what waits
  identifier = await ask('/api/companions', { do: 'capture' });
  await send('Page.navigate', { url: `${own}/tap` });
  const link = await until(() => evaluate(`(() => { const link = document.getElementById('linkConfirm'); return link?.textContent === 'Confirm (1 waiting)' && link.href; })()`));
  check(link === `${own}/tap/confirm`, 'the link on the Tap page counts what waits', String(link));
  await evaluate(`document.getElementById('linkConfirm').click()`);
  said = await press('/api/companions', 'Refuse');
  check(said === 'Refused. Nothing changed.', 'the link opens the confirm page', said);
}

try { await run(); } catch (error) { check(false, 'the script ran to its end', String(error)); }
chrome.kill('SIGKILL');
await chromeGone;
try { rmSync(folder, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }); } catch {}
process.exit(failed ? 1 : 0);
