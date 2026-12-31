// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
// COMPANIONS: imports connection plugins written for Bitfocus Companion and runs them without Companion.
//
// Why: the user asked for it (user, 2026-12-24: "instantiate a companion device as written using their plugin protocol
// language and their wrapper"; "a module for importing and wrapping them"). The Audio Tap starts this file once and
// sends it one JSON (JavaScript Object Notation) request a line on standard input; each reply is one line on standard
// output. Nothing else may write to standard output: what a plugin prints goes to standard error.
//
// A plugin of module API (Application Programming Interface) 1 talks over the message channel of Node with the JSON
// messages of `@companion-module/base` 1. A plugin of module API 2 is loaded by wrapper.mjs, which speaks the same
// messages here. So this file has one protocol for both.

import { spawn } from 'node:child_process';
import { createHash, randomUUID } from 'node:crypto';
import dgram from 'node:dgram';
import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync, copyFileSync, renameSync } from 'node:fs';
import { dirname, join, normalize, sep } from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { gunzipSync } from 'node:zlib';

const CATALOGUE = 'https://developer.bitfocus.io/api/v1/companion/modules';
/** The two kinds of plugin: a connection drives a device; a surface is hardware that presses keys. */
const KINDS = ['connection', 'surface'];
/** The published wrapper of Bitfocus (MIT), pinned: its module API 2 is what wrapper.mjs is written against. */
const WRAPPER_PACKAGE = '@companion-module/host@1.2.1';
const HERE = dirname(fileURLToPath(import.meta.url));
const DATA = process.argv[2];
const PLUGINS = join(DATA, 'plugins');
const SAVED = join(DATA, 'instances.json');
const LARGEST_DOWNLOAD = 40 * 1024 * 1024;
const LARGEST_UNPACKED = 200 * 1024 * 1024;
// The longest time for one answer of the catalogue, and for one download, in milliseconds.
const LONGEST_ANSWER = 15_000;
const LONGEST_DOWNLOAD = 90_000;

mkdirSync(PLUGINS, { recursive: true });
const note = (...words) => process.stderr.write(`companions: ${words.join(' ')}\n`);

function readJson(path, fallback) {
  try { return JSON.parse(readFileSync(path, 'utf-8')); } catch { return fallback; }
}
const saved = readJson(SAVED, {});
const save = () => writeFileSync(SAVED, JSON.stringify(saved, null, 2), { mode: 0o600 });
const safeName = (name) => {
  if (!/^[a-z0-9][a-z0-9._-]*$/i.test(name ?? '')) throw new Error('not a plugin name');
  return name;
};

/** Unpacks a tar archive into `folder`. Links and paths that leave the folder are refused. */
function unpack(archive, folder) {
  const text = (start, length) => archive.toString('utf-8', start, start + length).replace(/\0.*$/s, '');
  let longName = '';
  for (let offset = 0; offset + 512 <= archive.length;) {
    if (archive[offset] === 0) break;
    const size = parseInt(text(offset + 124, 12).trim() || '0', 8);
    // a size below zero went back in the archive, for ever
    if (!(size >= 0)) throw new Error('a damaged archive');
    const kind = text(offset + 156, 1) || '0';
    const prefix = text(offset + 345, 155);
    const name = longName || (prefix ? `${prefix}/${text(offset, 100)}` : text(offset, 100));
    const body = archive.subarray(offset + 512, offset + 512 + size);
    offset += 512 + Math.ceil(size / 512) * 512;
    longName = '';
    if (kind === 'L') { longName = body.toString('utf-8').replace(/\0.*$/s, ''); continue; }
    if (kind === 'x' || kind === 'g') { longName = /\d+ path=([^\n]*)\n/.exec(body.toString('utf-8'))?.[1] ?? ''; continue; }
    // the archive has one top folder, which is left out
    const relative = normalize(name.split('/').slice(1).join('/') || '.');
    if (relative === '.') continue;
    if (relative.startsWith('..') || relative.startsWith(sep)) throw new Error(`unsafe path in the archive: ${name}`);
    const target = join(folder, relative);
    if (kind === '5') mkdirSync(target, { recursive: true });
    else if (kind === '0') { mkdirSync(dirname(target), { recursive: true }); writeFileSync(target, body); }
    // the links npm makes to programs are left out: nothing here starts them
    else if (!(kind === '2' && name.includes('node_modules/.bin/'))) throw new Error(`a link or a special file in the archive: ${name}`);
  }
}

const manifestOf = (folder) => readJson(join(folder, 'companion', 'manifest.json'), null);
const majorOf = (version) => Number(String(version).split('.')[0]);

/** The plugins already imported. */
function imported() {
  return readdirSync(PLUGINS).flatMap((name) => {
    const manifest = manifestOf(join(PLUGINS, name));
    return manifest ? [{ module: name, version: manifest.version, programmingInterface: manifest.runtime.apiVersion, license: manifest.license, manufacturer: manifest.manufacturer }] : [];
  });
}

/** Installs the wrapper package of Bitfocus, once, for the plugins of module API 2. */
async function installWrapper() {
  const folder = join(DATA, 'wrapper');
  mkdirSync(folder, { recursive: true });
  copyFileSync(join(HERE, 'wrapper.mjs'), join(folder, 'wrapper.mjs'));
  if (existsSync(join(folder, 'node_modules', '@companion-module', 'host'))) return;
  writeFileSync(join(folder, 'package.json'), '{"private":true}');
  await new Promise((resolve, reject) => {
    const child = spawn('npm', ['install', '--ignore-scripts', '--no-audit', '--no-fund', WRAPPER_PACKAGE], { cwd: folder, stdio: ['ignore', 'ignore', 'inherit'], env: { ...process.env, PATH: `${dirname(process.execPath)}:${process.env.PATH}` } });
    child.on('error', reject);
    child.on('exit', (code) => (code === 0 ? resolve() : reject(new Error('the wrapper package did not install'))));
  });
}

const LIBRARY = join(DATA, 'library');
const HEADERS = { 'User-Agent': 'Ward-Beck-Audio-Tap' };

/** Gets one page of the catalogue of Bitfocus. */
async function catalogue(path) {
  const answer = await fetch(`${CATALOGUE}/${path}`, { headers: HEADERS, signal: AbortSignal.timeout(LONGEST_ANSWER) });
  if (!answer.ok) throw new Error(`the catalogue answers ${answer.status}`);
  return answer.json();
}

/** The newest release of a plugin that is not a pre-release; `runnable` keeps only those the wrapper can run. */
async function newestRelease(kind, module, runnable) {
  const releases = (await catalogue(`${kind}/${module}`)).versions.filter((release) => !release.isPrerelease && release.tarUrl && release.tarSha && (!runnable || [1, 2].includes(majorOf(release.apiVersion))));
  releases.sort((first, second) => (second.releasedAt ?? 0) - (first.releasedAt ?? 0));
  return releases[0];
}

/** Collects the parts of a download, and stops at the first part that is over the limit. */
async function gathered(parts, limit) {
  const chunks = [];
  let size = 0;
  for await (const chunk of parts) {
    size += chunk.length;
    if (size > limit) throw new Error('the plugin is too large');
    chunks.push(chunk);
  }
  return Buffer.concat(chunks);
}

/** Downloads one release and checks its SHA-256 (Secure Hash Algorithm). */
async function download(release) {
  const answer = await fetch(release.tarUrl, { headers: HEADERS, signal: AbortSignal.timeout(LONGEST_DOWNLOAD) });
  if (!answer.ok) throw new Error(`the download answers ${answer.status}`);
  const packed = await gathered(answer.body, LARGEST_DOWNLOAD);
  if (createHash('sha256').update(packed).digest('hex') !== release.tarSha) throw new Error('the checksum does not match');
  return packed;
}

/** Imports a plugin: from the captured library when it is there, else from the catalogue. */
async function importPlugin(module) {
  safeName(module);
  const captured = readJson(join(LIBRARY, 'index.json'), []).find((entry) => entry.kind === 'connection' && entry.module === module && entry.file);
  let packed;
  let programmingInterface;
  if (captured && [1, 2].includes(majorOf(captured.programmingInterface))) {
    packed = readFileSync(join(LIBRARY, captured.file));
    programmingInterface = captured.programmingInterface;
  } else {
    const release = await newestRelease('connection', module, true);
    if (!release) throw new Error('no release that this wrapper can run');
    packed = await download(release);
    programmingInterface = release.apiVersion;
  }
  const folder = join(PLUGINS, module);
  const fresh = `${folder}.new`;
  rmSync(fresh, { recursive: true, force: true });
  mkdirSync(fresh, { recursive: true });
  unpack(gunzipSync(packed, { maxOutputLength: LARGEST_UNPACKED }), fresh);
  if (manifestOf(fresh)?.id !== module) throw new Error('the archive is not this plugin');
  if (majorOf(programmingInterface) === 2) await installWrapper();
  await stop(module);
  rmSync(folder, { recursive: true, force: true });
  renameSync(fresh, folder);
}

/** How far a capture of the whole library is. */
const capture = { running: false, total: 0, done: 0, failed: 0 };

/** One table cell of Markdown. */
const cell = (value) => String(value ?? '').replace(/[|\r\n]+/g, ' ').trim();

/** Writes the index and the credits of the captured library. */
function writeLibrary(entries) {
  entries.sort((first, second) => first.kind.localeCompare(second.kind) || first.module.localeCompare(second.module));
  writeFileSync(join(LIBRARY, 'index.json'), JSON.stringify(entries, null, 1));
  const table = (kind) => entries.filter((entry) => entry.kind === kind).map((entry) => `| [${cell(entry.name)}](${entry.source}) | ${cell(entry.manufacturer)} | ${cell(entry.version)} | ${cell(entry.programmingInterface)} | ${cell(entry.license)} | ${cell(entry.authors.join(', ')) || 'see the repository'} |`).join('\n');
  const head = '| Plugin and source | Maker of the device | Version | Module API | Licence | Written by |\n|---|---|---|---|---|---|';
  writeFileSync(join(LIBRARY, 'CREDITS.md'), `# Credits

These plugins were written for [Bitfocus Companion](https://github.com/bitfocus/companion) (copyright Bitfocus AS and its
contributors) by the people named below. Each one stays under its own licence, which is inside its archive. They were
downloaded from the catalogue of Bitfocus (developer.bitfocus.io) to this computer. Ward-Beck did not write them and does
not speak for Bitfocus, the authors or the makers of the devices, whose names belong to them.

## Connections (${entries.filter((entry) => entry.kind === 'connection').length})

${head}
${table('connection')}

## Surfaces (${entries.filter((entry) => entry.kind === 'surface').length})

${head}
${table('surface')}
`);
}

/** Captures the newest release of every plugin of the catalogue into the library. What is there already stays. */
async function captureAll() {
  capture.running = true;
  Object.assign(capture, { total: 0, done: 0, failed: 0 });
  try {
    const known = new Map(readJson(join(LIBRARY, 'index.json'), []).map((entry) => [`${entry.kind}/${entry.module}`, entry]));
    const wanted = [];
    for (const kind of KINDS) {
      mkdirSync(join(LIBRARY, kind), { recursive: true });
      for (const listed of (await catalogue(kind)).modules) wanted.push({ kind, listed });
    }
    capture.total = wanted.length;
    const entries = [];
    const one = async ({ kind, listed }) => {
      const module = safeName(listed.id);
      const entry = { kind, module, name: listed.name, manufacturer: listed.manufacturer, license: listed.license, source: listed.githubUrl, version: listed.latestVersionNumber, programmingInterface: '', authors: [], file: '' };
      try {
        const before = known.get(`${kind}/${module}`);
        if (before?.file && before.listed === listed.latestVersionNumber && existsSync(join(LIBRARY, before.file))) { entries.push(before); return; }
        const release = await newestRelease(kind, module, false);
        if (release) {
          const packed = await download(release);
          const file = `${kind}/${module}-${release.id.replace(/[^a-z0-9._-]/gi, '_')}.tgz`;
          writeFileSync(join(LIBRARY, file), packed);
          const temporary = join(LIBRARY, `.${kind}-${module}`);
          rmSync(temporary, { recursive: true, force: true });
          mkdirSync(temporary);
          try {
            unpack(gunzipSync(packed, { maxOutputLength: LARGEST_UNPACKED }), temporary);
            entry.authors = (manifestOf(temporary)?.maintainers ?? []).map((person) => person.name).filter(Boolean);
          } finally { rmSync(temporary, { recursive: true, force: true }); }
          Object.assign(entry, { file, version: release.id, programmingInterface: release.apiVersion, license: release.license ?? listed.license, listed: listed.latestVersionNumber });
        }
      } catch (error) { capture.failed++; note(module, error.message); }
      entries.push(entry);
    };
    const queue = [...wanted];
    await Promise.all(Array.from({ length: 4 }, async () => {
      while (queue.length) { await one(queue.shift()); capture.done++; }
    }));
    writeLibrary(entries);
  } finally { capture.running = false; }
}

/** Gives the bytes of an Open Sound Control message. Why: some plugins ask their host to send it. */
function soundControl(path, values) {
  const padded = (text) => { const bytes = Buffer.from(`${text}\0`); return Buffer.concat([bytes, Buffer.alloc((4 - (bytes.length % 4)) % 4)]); };
  const list = (Array.isArray(values) ? values : values === undefined ? [] : [values]).map((value) => (typeof value === 'object' && value && 'type' in value ? value : { type: typeof value === 'number' ? (Number.isInteger(value) ? 'i' : 'f') : 's', value }));
  const bytes = list.map(({ type, value }) => {
    if (type === 'i' || type === 'f') { const four = Buffer.alloc(4); four[type === 'i' ? 'writeInt32BE' : 'writeFloatBE'](Number(value)); return four; }
    return type === 's' ? padded(String(value)) : Buffer.alloc(0);
  });
  return Buffer.concat([padded(path), padded(`,${list.map((entry) => entry.type).join('')}`), ...bytes]);
}
const socket = dgram.createSocket('udp4');
socket.on('error', (error) => note('open sound control', error.message));

/** The running plugins, by name. */
const running = new Map();

/** Sends a call to a plugin and waits for its answer. */
function call(instance, name, payload) {
  return new Promise((resolve, reject) => {
    const callbackId = instance.nextCall++;
    const timer = setTimeout(() => { instance.waiting.delete(callbackId); reject(new Error(`the plugin did not answer ${name}`)); }, 8000);
    instance.waiting.set(callbackId, { resolve, reject, timer });
    instance.child.send({ direction: 'call', name, payload: JSON.stringify(payload), callbackId });
  });
}

/** Handles one message of a plugin: an answer, its registration, or a report. */
function receive(instance, message) {
  const payload = message.payload ? JSON.parse(message.payload) : undefined;
  if (message.direction === 'response') {
    const waiting = instance.waiting.get(message.callbackId);
    if (!waiting) return;
    instance.waiting.delete(message.callbackId);
    clearTimeout(waiting.timer);
    if (message.success) waiting.resolve(payload);
    else waiting.reject(new Error(payload?.message ?? 'the plugin refused'));
    return;
  }
  let reply = {};
  // a plugin of module API 1 listens for one message only, the answer to its registration: `init` follows it
  if (message.name === 'register') setTimeout(() => void begin(instance), 300);
  else if (message.name === 'set-status') Object.assign(instance, { status: payload.status, message: payload.message });
  else if (message.name === 'setActionDefinitions') instance.actions = payload.actions;
  else if (message.name === 'setVariableDefinitions') {
    instance.variableNames = payload.variables;
    for (const entry of payload.newValues ?? []) instance.values[entry.id] = entry.value;
  } else if (message.name === 'setVariableValues') {
    for (const entry of payload.newValues) instance.values[entry.id] = entry.value;
  } else if (message.name === 'saveConfig') {
    if (payload.config) saved[instance.name].config = payload.config;
    if (payload.secrets) saved[instance.name].secrets = payload.secrets;
    save();
  } else if (message.name === 'log-message') {
    if (payload.level === 'error' || payload.level === 'warn') note(instance.name, payload.message);
  } else if (message.name === 'send-osc') socket.send(soundControl(payload.path, payload.args), payload.port, payload.host);
  else if (message.name === 'parseVariablesInString') reply = { text: payload.text, variableIds: [] };
  if (message.callbackId) instance.child.send({ direction: 'response', callbackId: message.callbackId, success: true, payload: JSON.stringify(reply) });
}

/** Starts the plugin with its saved settings and reads its settings fields. */
async function begin(instance) {
  const entry = saved[instance.name];
  try {
    const first = !entry.config;
    const answer = await call(instance, 'init', { label: instance.name, isFirstInit: first, config: entry.config ?? {}, secrets: entry.secrets ?? {}, lastUpgradeIndex: entry.upgradeIndex ?? -1, feedbacks: {}, actions: {} });
    if (answer.updatedConfig) entry.config = answer.updatedConfig;
    if (answer.updatedSecrets) entry.secrets = answer.updatedSecrets;
    entry.upgradeIndex = answer.newUpgradeIndex;
    save();
    instance.fields = (await call(instance, 'getConfigFields', {})).fields;
  } catch (error) { Object.assign(instance, { status: 'error', message: error.message }); }
}

/**
 * Runs a plugin in a child process. The permission model of Node lets it read its own folder (and, for module API 2, the
 * wrapper) and write nothing; it may not start programs, workers or native code. The network stays open: it is its job.
 * Only the Audio Tap itself is closed to it (guard.mjs, loaded before the plugin).
 */
function start(module) {
  safeName(module);
  if (running.has(module)) return;
  const folder = join(PLUGINS, module);
  const manifest = manifestOf(folder);
  if (!manifest) throw new Error('import the plugin first');
  const second = majorOf(manifest.runtime.apiVersion) === 2;
  const manifestPath = join(folder, 'companion', 'manifest.json');
  const entry = join(folder, 'companion', manifest.runtime.entrypoint);
  const wrapper = join(DATA, 'wrapper');
  const reads = [folder, ...(second ? [wrapper] : [])].flatMap((path) => [`--allow-fs-read=${path}`, `--allow-fs-read=${path}${sep}*`]);
  const guard = join(HERE, 'guard.mjs');
  const child = spawn(process.execPath, ['--permission', ...reads, `--allow-fs-read=${guard}`, '--import', pathToFileURL(guard).href, second ? join(wrapper, 'wrapper.mjs') : entry], {
    cwd: folder,
    stdio: ['ignore', 2, 2, 'ipc'],
    // nothing of this process's environment goes to the plugin
    env: { PATH: '/usr/bin:/bin', CONNECTION_ID: module, VERIFICATION_TOKEN: randomUUID(), MODULE_MANIFEST: manifestPath, MODULE_ENTRYPOINT: entry, MODULE_API_VERSION: manifest.runtime.apiVersion, WBS_COMPANIONS_REFUSED_PORTS: process.env.WBS_COMPANIONS_REFUSED_PORTS ?? '' }, // empty: the guard takes the installed ports
  });
  const instance = { name: module, child, nextCall: 1, waiting: new Map(), status: 'starting', message: null, actions: [], variableNames: [], values: {}, fields: [] };
  running.set(module, instance);
  child.on('message', (message) => {
    // Why: an error here ended this process, and with it every plugin
    try { receive(instance, message); } catch (error) { note(module, `a message that is not understood: ${error.message}`); }
  });
  child.on('error', (error) => note(module, error.message));
  child.on('exit', (code) => { Object.assign(instance, { status: 'stopped', message: `the plugin ended (${code})`, child: null }); });
  saved[module] = { ...saved[module], running: true };
  save();
}

async function stop(module) {
  const instance = running.get(module);
  if (!instance) return;
  if (instance.child) {
    await call(instance, 'destroy', {}).catch(() => {});
    instance.child?.kill();
  }
  running.delete(module);
}

/** The requests of the Tap, by their `do`. */
const requests = {
  async status() {},
  // the capture runs on its own; every reply says how far it is
  async capture() { if (!capture.running) captureAll().catch((error) => note('capture', error.message)); },
  async import({ module }) { await importPlugin(module); },
  async start({ module }) { start(module); },
  async stop({ module }) { await stop(safeName(module)); if (saved[module]) { saved[module].running = false; save(); } },
  async remove({ module }) { await stop(safeName(module)); rmSync(join(PLUGINS, module), { recursive: true, force: true }); delete saved[module]; save(); },
  async configure({ module, settings }) {
    const instance = running.get(safeName(module));
    if (!instance?.child) throw new Error('start the plugin first');
    // until the plugin has named its fields, nobody can tell which one is a password
    if (instance.fields.length === 0 && Object.keys(settings ?? {}).length > 0) throw new Error('the plugin has not named its settings yet');
    // a secret field is kept and sent with the plugin's secrets, not its settings
    for (const [name, value] of Object.entries(settings ?? {})) {
      const secret = instance.fields.find((field) => field.id === name)?.type.startsWith('secret');
      const place = secret ? 'secrets' : 'config';
      saved[module][place] = { ...saved[module][place], [name]: value };
    }
    save();
    await call(instance, 'updateConfigAndLabel', { label: module, config: saved[module].config, secrets: saved[module].secrets ?? {} });
  },
  async action({ module, action, options }) {
    const instance = running.get(safeName(module));
    if (!instance?.child) throw new Error('start the plugin first');
    const definition = instance.actions.find((candidate) => candidate.id === action);
    if (!definition) throw new Error('the plugin has no such action');
    const defaults = Object.fromEntries((definition.options ?? []).filter((option) => 'default' in option).map((option) => [option.id, option.default]));
    const answer = await call(instance, 'executeAction', { action: { id: randomUUID(), controlId: 'xtm', actionId: action, options: { ...defaults, ...options } }, surfaceId: 'xtm' });
    if (answer && answer.success === false) throw new Error(answer.errorMessage ?? 'the action failed');
  },
};

/** The state of every plugin: what each reply carries. Passwords are not sent back. */
function state(wanted) {
  return {
    imported: imported(),
    library: { ...capture, captured: readJson(join(LIBRARY, 'index.json'), []).filter((entry) => entry.file).length },
    instances: [...running.values()].map((instance) => ({
      module: instance.name, status: instance.status, message: instance.message,
      actions: instance.name === wanted ? instance.actions.map(({ id, name, options }) => ({ id, name, options })) : instance.actions.length,
      variables: instance.name === wanted ? instance.variableNames.map(({ id, name }) => ({ id, name, value: instance.values[id] })) : instance.variableNames.length,
      fields: instance.name === wanted ? instance.fields : [],
      settings: instance.name === wanted ? { ...saved[instance.name]?.config, ...Object.fromEntries(Object.entries(saved[instance.name]?.secrets ?? {}).map(([name, value]) => [name, Boolean(value)])) } : {},
    })),
  };
}

for (const [module, entry] of Object.entries(process.argv[3] ? {} : saved)) {
  if (entry.running) { try { start(module); } catch (error) { note(module, error.message); } }
}

// `node manager.mjs <folder> capture` captures the library and ends: the optional step of the installer
if (process.argv[3] === 'capture') {
  const watch = setInterval(() => note(`${capture.done} of ${capture.total}`), 5000);
  await captureAll();
  clearInterval(watch);
  note(`captured into ${LIBRARY}: ${capture.total - capture.failed} of ${capture.total}; credits in ${join(LIBRARY, 'CREDITS.md')}`);
  process.exit(capture.failed ? 1 : 0);
}

const lines = createInterface({ input: process.stdin });
lines.on('line', async (line) => {
  let number = 0;
  let reply;
  try {
    const request = JSON.parse(line);
    number = request.number;
    const handler = Object.hasOwn(requests, request.do) ? requests[request.do] : null;
    if (!handler) throw new Error('unknown request');
    await handler(request);
    reply = { number, error: '', ...state(request.module) };
  } catch (error) { reply = { number, error: error.message, ...state() }; }
  process.stdout.write(`${JSON.stringify(reply)}\n`);
});
// the Tap has closed the pipe: the plugins end with it
lines.on('close', () => { for (const instance of running.values()) instance.child?.kill(); process.exit(0); });
