// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
// The manager with archives and plugins that are made here. Run: node --test apps/x-companions/node/manager.test.mjs
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createServer } from 'node:http';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { createInterface } from 'node:readline';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { gzipSync } from 'node:zlib';

const MANAGER = join(dirname(fileURLToPath(import.meta.url)), 'manager.mjs');

/** One file of a tar archive; `size` replaces the size that its header says. */
function archived(name, text, size) {
  const head = Buffer.alloc(512);
  head.write(name, 0);
  head.write(size ?? text.length.toString(8).padStart(11, '0'), 124);
  head.write('0', 156);
  const body = Buffer.alloc(Math.ceil(text.length / 512) * 512);
  body.write(text);
  return Buffer.concat([head, body]);
}

/** Starts a manager whose library has one plugin; `ask` sends a request and gives the reply, or an error after 5 seconds. */
function manager(context, module, archive, environment = {}) {
  const folder = mkdtempSync(join(tmpdir(), 'wbs-companions-'));
  mkdirSync(join(folder, 'library'));
  writeFileSync(join(folder, 'library', 'plugin.tgz'), gzipSync(archive));
  writeFileSync(join(folder, 'library', 'index.json'), JSON.stringify([{ kind: 'connection', module, file: 'plugin.tgz', programmingInterface: '1.0.0' }]));
  const child = spawn(process.execPath, [MANAGER, folder], { stdio: ['pipe', 'pipe', 'ignore'], env: { ...process.env, ...environment } });
  context.after(() => { child.kill('SIGKILL'); rmSync(folder, { recursive: true, force: true }); });
  const replies = createInterface({ input: child.stdout });
  return (request) => new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error('no reply')), 5000);
    replies.once('line', (line) => { clearTimeout(timer); resolve(JSON.parse(line)); });
    child.once('exit', () => reject(new Error('the manager ended')));
    child.stdin.write(`${JSON.stringify({ number: 1, ...request })}\n`);
  });
}

test('an archive with a size below zero is refused', async (context) => {
  const ask = manager(context, 'damaged', archived('top/file', 'text', '-1000'));
  assert.match((await ask({ do: 'import', module: 'damaged' })).error, /damaged archive/);
});

test('a plugin that sends nonsense does not end the manager', async (context) => {
  const manifest = JSON.stringify({ id: 'nonsense', version: '1.0.0', runtime: { apiVersion: '1.0.0', entrypoint: '../main.js' } });
  const archive = Buffer.concat([archived('top/companion/manifest.json', manifest), archived('top/main.js', "process.send({ direction: 'call', name: 'set-status', payload: 'no JSON' }); setInterval(() => {}, 1000);")]);
  const ask = manager(context, 'nonsense', archive);
  assert.equal((await ask({ do: 'import', module: 'nonsense' })).error, '');
  assert.equal((await ask({ do: 'start', module: 'nonsense' })).error, '');
  await new Promise((resolve) => setTimeout(resolve, 1500));
  assert.equal((await ask({ do: 'status' })).instances[0].status, 'starting');
  // its fields are not known: a password in the settings could be kept as a plain setting
  assert.match((await ask({ do: 'configure', module: 'nonsense', settings: { password: 'secret' } })).error, /not named its settings/);
});

/** Starts a web server of this computer that counts its requests, and gives it with its port. */
async function countingServer(context) {
  const server = createServer((request, response) => { server.requests += 1; response.end('answered'); });
  server.requests = 0;
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  context.after(() => server.close());
  return server;
}

// The plugin of the test: it calls the port that stands for the Tap in four ways, then a port of another program, and
// gives what happened as its status. Its name carries the two ports, because a plugin gets nothing else from outside.
const CALLER = `
const http = require('node:http');
const net = require('node:net');
const [tapPort, otherPort] = process.env.CONNECTION_ID.split('-').slice(1).map(Number);
const codeOf = (error) => error.code ?? error.cause?.code ?? error.message;
const bySocket = (socket) => new Promise((resolve) => { socket.on('connect', () => resolve('connected')); socket.on('error', (error) => resolve(codeOf(error))); });
(async () => {
  const outcome = {};
  outcome.fetch = await fetch('http://127.0.0.1:' + tapPort + '/api/abandon', { method: 'POST' }).then((answer) => answer.status, codeOf);
  outcome.name = await new Promise((resolve) => { http.request({ host: 'localhost', port: tapPort, path: '/api/abandon', method: 'POST' }, (answer) => resolve(answer.statusCode)).on('error', (error) => resolve(codeOf(error))).end(); });
  outcome.socket = await bySocket(net.connect(tapPort, '127.0.0.1'));
  outcome.options = await bySocket(net.createConnection({ port: String(tapPort), host: '127.0.0.2' }));
  outcome.other = await fetch('http://127.0.0.1:' + otherPort + '/').then((answer) => answer.status, codeOf);
  process.send({ direction: 'call', name: 'set-status', payload: JSON.stringify({ status: 'ok', message: JSON.stringify(outcome) }) });
})();
setInterval(() => {}, 1000);
`;

test('a plugin cannot call the Tap that runs it, and can call another program', async (context) => {
  const tap = await countingServer(context);
  const other = await countingServer(context);
  const module = `caller-${tap.address().port}-${other.address().port}`;
  const manifest = JSON.stringify({ id: module, version: '1.0.0', runtime: { apiVersion: '1.0.0', entrypoint: '../main.js' } });
  const archive = Buffer.concat([archived('top/companion/manifest.json', manifest), archived('top/main.js', CALLER)]);
  const ask = manager(context, module, archive, { WBS_COMPANIONS_REFUSED_PORTS: String(tap.address().port) });
  assert.equal((await ask({ do: 'import', module })).error, '');
  assert.equal((await ask({ do: 'start', module })).error, '');
  let instance;
  for (let attempt = 0; attempt < 40 && instance?.status !== 'ok'; attempt += 1) {
    await new Promise((resolve) => setTimeout(resolve, 250));
    [instance] = (await ask({ do: 'status' })).instances;
  }
  assert.equal(instance.status, 'ok', `the plugin gave no outcome: ${instance.message}`);
  assert.deepEqual(JSON.parse(instance.message), { fetch: 'EACCES', name: 'EACCES', socket: 'EACCES', options: 'EACCES', other: 200 });
  assert.deepEqual([tap.requests, other.requests], [0, 1]);
});

test('the guard refuses this computer and what is no plain address, on the ports of the Tap only', async () => {
  const { addressOfAnotherComputer, destinationOf, refused } = await import('./guard.mjs');
  const ports = new Set([8467]);
  for (const host of ['127.0.0.1', '127.8.9.1', '0.0.0.0', 'localhost', 'tap.example', '::1', '::ffff:127.0.0.1', '2130706433', '127.1', '0x7f.0.0.1', '']) {
    assert.equal(refused(8467, host, ports), true, host);
    assert.equal(refused(4455, host, ports), false, `${host} on another port`);
  }
  assert.equal(refused(8467, '192.0.2.7', ports), false, 'a Tap on another computer');
  const own = Object.values((await import('node:os')).networkInterfaces()).flat().find((adapter) => adapter.family === 'IPv4' && !adapter.internal);
  if (own) assert.equal(addressOfAnotherComputer(own.address), false, 'an adapter of this computer');
  assert.deepEqual(destinationOf([8467, '127.0.0.1']), { port: 8467, host: '127.0.0.1' });
  assert.deepEqual(destinationOf(['8467']), { port: 8467, host: 'localhost' });
  assert.deepEqual(destinationOf([{ port: '8467', host: 'tap.example' }]), { port: 8467, host: 'tap.example' });
  assert.deepEqual(destinationOf([[{ port: 8467 }, null]]), { port: 8467, host: 'localhost' });
  assert.deepEqual(destinationOf(['/run/a.socket']), {});
  assert.deepEqual(destinationOf([{ path: '/run/a.socket' }]), {});
});
