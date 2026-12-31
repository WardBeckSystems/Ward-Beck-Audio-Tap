// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
// The manager with archives and plugins that are made here. Run: node --test apps/x-companions/node/manager.test.mjs
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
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
function manager(context, module, archive) {
  const folder = mkdtempSync(join(tmpdir(), 'wbs-companions-'));
  mkdirSync(join(folder, 'library'));
  writeFileSync(join(folder, 'library', 'plugin.tgz'), gzipSync(archive));
  writeFileSync(join(folder, 'library', 'index.json'), JSON.stringify([{ kind: 'connection', module, file: 'plugin.tgz', programmingInterface: '1.0.0' }]));
  const child = spawn(process.execPath, [MANAGER, folder], { stdio: ['pipe', 'pipe', 'ignore'] });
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
