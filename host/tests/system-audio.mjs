#!/usr/bin/env node
// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
/**
 * system-audio.mjs: real audio through the operating system's sound server and the Tap, played, recorded and measured.
 *
 * Where e2e-audio.mjs keeps to the Tap's own shared memory and network (a dry run), this one passes sound through
 * PipeWire itself, the way a sound card's and a player's would go. Two paths, one after the other:
 *
 *   A  a sound card in → the Tap's crosspoint → a sound card out
 *        this test (1 kHz left, 1.5 kHz right, -20 dBFS, float) → pacat → systest_play (null sink) → systest_mic,
 *        a capture source on its monitor (module-remap-source: the "sound card input"); played only once the Tap has
 *        built its graph (it moves every player when it does), and checked to stay there
 *        → the Tap's crosspoint POST /api/hw {source: systest_mic, sink: systest_spk, on: true}: a real PipeWire
 *          loopback the Tap makes (apps/hardware)
 *        → systest_spk (null sink: the "sound card output") → parec on its monitor, every sample kept
 *      and the Tap's own test point (POST /api/testpoint {kind: pw}) clipped on systest_mic: what the Tap hears.
 *   B  a player → the Tap → its speakers bus
 *        pacat plays (440 Hz left, 660 Hz right) to the default sink; the Tap takes every player into its input bus
 *        (wbs_input_bus, "apps play here") → its insert bus → wbs_hw1 (HW 1 Speakers) → parec on its monitor.
 *
 * Passes when, on each path:
 *   - each channel arrives at the level sent (±0.1 dB), on the right side (the other side's tone ≥ 60 dB down), clean
 *     (residual after the tone ≥ 80 dB down) and unbroken (no 10 ms block more than 1 dB under the level; the frames
 *     recorded keep up with the clock);
 *   - A: the Tap's test point reads the input: running, taking packets, its meters (/api/mxl/rings) within 1 dB of
 *     the level sent;
 *   - A: the Tap's crosspoint is what carries it: switched off the recording falls silent (≤ -90 dBFS), switched on
 *     the tone comes back;
 *   - B: the player's stream is in the Tap's input bus.
 *
 * Nothing touches this computer's own sound or network: the test runs in a user + network namespace of its own
 * (unshare -r -n -p -f --mount-proc: no network but its own loopback, so nothing the Tap announces leaves it) with a private D-Bus
 * (dbus-run-session) and a private PipeWire, wireplumber (sound card, Bluetooth and camera monitors off: no device is
 * opened) and pipewire-pulse in a folder of its own, at a fixed 4096-frame quantum (SYSTEST_QUANTUM): without
 * real-time scheduling a small one loses cycles on a busy machine, and a lost cycle is lost audio. The Tap there is a real one (not a dry run: it changes that
 * private graph), on its own port, shared memory, state and log.
 *
 * Reads:   the Tap binary (argument 1, default target/release/ward-beck-audio-tap)
 * Writes:  a temporary folder (runtime, config, shared memory, state, logs, the recording), removed at the end
 *          (kept with SYSTEST_KEEP=1)
 * Needs:   Linux, Node 22+, pipewire + pipewire-pulse + wireplumber, pulseaudio-utils (pactl / pacat / parec),
 *          dbus (dbus-run-session), iproute2, util-linux unshare with unprivileged user namespaces
 * Usage:   node host/tests/system-audio.mjs [path/to/ward-beck-audio-tap] [--seconds 30]
 * Exit:    0 when every check passes, 1 otherwise (each check printed ✔ / ✘), 2 when it cannot start
 */
import { spawn, spawnSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, rmSync, existsSync, writeFileSync, readFileSync, chmodSync, cpSync, openSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { request } from 'node:http';

const args = process.argv.slice(2);
const flag = (name) => { const i = args.indexOf(name); return i >= 0 ? args.splice(i, 2)[1] : undefined; };
const SECONDS = Number(flag('--seconds') || process.env.SYSTEST_SECONDS || 30);
const tapBin = resolve(args[0] || 'target/release/ward-beck-audio-tap');

// ── outside: into a namespace of its own, with a private D-Bus ──
if (!process.env.SYSTEST_INNER) {
  if (process.platform !== 'linux') { console.error('system-audio: Linux only (PipeWire)'); process.exit(2); }
  if (!existsSync(tapBin)) { console.error(`no Tap binary at ${tapBin} (cargo build --release)`); process.exit(2); }
  for (const b of ['unshare', 'dbus-run-session', 'pipewire', 'pipewire-pulse', 'wireplumber', 'pactl', 'pacat', 'parec', 'pw-dump', 'ip']) {
    if (spawnSync('sh', ['-c', `command -v ${b}`]).status !== 0) { console.error(`system-audio: needs ${b}`); process.exit(2); }
  }
  const r = spawnSync('unshare', ['-r', '-n', '-p', '-f', '--mount-proc', '--kill-child', 'dbus-run-session', '--', process.execPath, process.argv[1], tapBin, '--seconds', String(SECONDS)],
    { stdio: 'inherit', env: { ...process.env, SYSTEST_INNER: '1', DBUS_SYSTEM_BUS_ADDRESS: 'unix:path=/nonexistent' } });
  process.exit(r.status ?? 2);
}

// ── inside ──
const RATE = 48000;
const LEVEL_DB = -20;                 // each tone's peak, dBFS
const FREQ = [1000, 1500];            // path A: left, right
const FREQ_B = [440, 660];            // path B: left, right
const TOL_DB = 0.1, DROPOUT_DB = 1.0, XTALK_DB = -60, RESIDUAL_DB = -80, SILENT_DB = -90;
const BLOCK = 480;                    // 10 ms
const SETTLE_S = 1.0;

const tmp = mkdtempSync(join(tmpdir(), 'wbs-systest-'));
const run = join(tmp, 'run'), cfg = join(tmp, 'cfg'), home = join(tmp, 'home');
for (const d of [run, join(cfg, 'pipewire/pipewire.conf.d'), join(cfg, 'wireplumber/main.lua.d'), join(cfg, 'wireplumber/bluetooth.lua.d'), home, join(tmp, 'shm'), join(tmp, 'state')]) mkdirSync(d, { recursive: true });
chmodSync(run, 0o700);
// a large quantum (85 ms a cycle): the private graph runs from a timer, without real-time scheduling, so fewer
// wake-ups keep it on time on a loaded machine (a lost cycle is lost audio)
const QUANTUM = Number(process.env.SYSTEST_QUANTUM || 4096);
writeFileSync(join(cfg, 'pipewire/pipewire.conf.d/60-systest.conf'),
  `context.properties = {\n  default.clock.rate = ${RATE}\n  default.clock.quantum = ${QUANTUM}\n  default.clock.min-quantum = ${QUANTUM}\n  default.clock.max-quantum = ${QUANTUM}\n}\n`);
// wireplumber before 0.4.11 does not merge a user's main.lua.d / bluetooth.lua.d with the system's: the first found
// is the whole of it (two override files alone = no functions, no monitors, no policy, nothing linked). Copy the
// system's folders in first; newer ones merge, and a file of the same name in the user's folder wins either way.
for (const d of ['main.lua.d', 'bluetooth.lua.d']) {
  const from = ['/etc/wireplumber', '/usr/share/wireplumber'].map((b) => join(b, d)).find((x) => existsSync(x));
  if (from) cpSync(from, join(cfg, 'wireplumber', d), { recursive: true });
}
writeFileSync(join(cfg, 'wireplumber/main.lua.d/60-systest.lua'), 'alsa_monitor.enabled = false\nv4l2_monitor.enabled = false\nlibcamera_monitor.enabled = false\n');
writeFileSync(join(cfg, 'wireplumber/bluetooth.lua.d/60-systest.lua'), 'bluez_monitor.enabled = false\nbluez_midi_monitor.enabled = false\n');
const env = { ...process.env, XDG_RUNTIME_DIR: run, PIPEWIRE_RUNTIME_DIR: run, XDG_CONFIG_HOME: cfg, HOME: home };
delete env.PULSE_SERVER; delete env.PIPEWIRE_REMOTE; delete env.SYSTEST_INNER;

let failed = 0;
const check = (ok, what, detail = '') => { console.log(`${ok ? '✔' : '✘'} ${what}${detail ? `  (${detail})` : ''}`); if (!ok) failed++; return ok; };
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const db = (x) => (x > 0 ? 20 * Math.log10(x) : -Infinity);
const f1 = (x) => (Number.isFinite(x) ? x.toFixed(2) : String(x));
const children = [];
let tapProc = null;
const start = (cmd, argv, opts = {}) => { const c = spawn(cmd, argv, { env, stdio: ['ignore', 'ignore', 'ignore'], ...opts }); children.push(c); return c; };
// maxBuffer: pw-dump of the Tap's graph is over 1.5 MB, and spawnSync cuts at 1 MB (the whole answer was lost, Tap #55)
const sh = (cmd, argv) => spawnSync(cmd, argv, { env, encoding: 'utf8', maxBuffer: 256 << 20 });
async function cleanup() {
  for (const c of children.reverse()) { try { c.kill(c === tapProc ? 'SIGINT' : 'SIGTERM'); } catch { /* gone */ } }
  if (tapProc && tapProc.exitCode === null) await Promise.race([new Promise((r) => tapProc.once('exit', r)), sleep(5000)]);
  if (!process.env.SYSTEST_KEEP) rmSync(tmp, { recursive: true, force: true }); else console.log(`kept ${tmp}`);
}

// the private sound server
sh('ip', ['link', 'set', 'lo', 'up']);
// each server's log in the folder, printed when a check fails
const logOf = (name) => ['ignore', openSync(join(tmp, `${name}.log`), 'w'), openSync(join(tmp, `${name}.log`), 'a')];
start('pipewire', [], { stdio: logOf('pipewire') });
await sleep(400);
start('wireplumber', [], { stdio: logOf('wireplumber') });
start('pipewire-pulse', [], { stdio: logOf('pipewire-pulse') });
let up = false;
for (let i = 0; i < 100 && !up; i++) { up = sh('pactl', ['info']).status === 0; if (!up) await sleep(100); }
if (!up) { console.error('system-audio: the private PipeWire did not start'); await cleanup(); process.exit(2); }
check(!/alsa_/.test(sh('pactl', ['list', 'short', 'sinks']).stdout + sh('pactl', ['list', 'short', 'sources']).stdout),
  'the private sound server opened no sound card');
for (const a of [['module-null-sink', 'sink_name=systest_play', 'sink_properties=device.description=SYSTEST-PLAY'],
  ['module-remap-source', 'master=systest_play.monitor', 'source_name=systest_mic', 'source_properties=device.description=SYSTEST-MIC'],
  ['module-null-sink', 'sink_name=systest_spk', 'sink_properties=device.description=SYSTEST-SPK']]) {
  if (sh('pactl', ['load-module', ...a]).status !== 0) { console.error(`system-audio: pactl load-module ${a.join(' ')} failed`); await cleanup(); process.exit(2); }
}

// the Tap, real, in here
const PORT = 18900 + Math.floor(Math.random() * 500);
const TAP = `http://127.0.0.1:${PORT}`;
const tapEnv = { ...env, WBS_PORT: String(PORT), WBS_SHM_BASE: join(tmp, 'shm'), XDG_STATE_HOME: join(tmp, 'state'), WBS_PANEL_PORTS: '0',
  WBS_IS07_PORT: String(PORT + 1), WBS_IS12_PORT: String(PORT + 2), WBS_LOGIC_FILE: join(tmp, 'logic.json'), WBS_AES67_SAP: '0', WBS_AES67_TTL: '0', WBS_IDLE_SECS: '0' };
const tap = spawn(tapBin, ['--no-browser'], { env: tapEnv, stdio: ['ignore', 'ignore', 'pipe'], cwd: tmp });
children.push(tap);
tapProc = tap;
let tapErr = '';
tap.stderr.on('data', (d) => { tapErr = (tapErr + d).slice(-4000); });

const http = (method, path, body) => new Promise((res) => {
  const data = body === undefined ? undefined : JSON.stringify(body);
  const q = request(`${TAP}${path}`, { method, headers: data ? { 'Content-Type': 'application/json', 'Content-Length': Buffer.byteLength(data) } : {}, timeout: 5000 }, (r) => {
    let b = ''; r.on('data', (c) => { b += c; }); r.on('end', () => { try { res({ status: r.statusCode, json: JSON.parse(b) }); } catch { res({ status: r.statusCode, json: null }); } });
  });
  q.on('error', () => res({ status: 0, json: null }));
  q.on('timeout', () => { q.destroy(); res({ status: 0, json: null }); });
  if (data) q.write(data);
  q.end();
});
let answered = false;
for (let i = 0; i < 300 && !answered; i++) { answered = (await http('GET', '/api/hw')).status === 200; if (!answered) await sleep(100); }
if (!check(answered, 'the Tap answers in the private sound server')) { console.error(tapErr); await cleanup(); process.exit(1); }

// the Tap sees the "sound card": systest_mic as an input, systest_spk as an output
let hw = null;
for (let i = 0; i < 50; i++) {
  hw = (await http('GET', '/api/hw')).json;
  const names = JSON.stringify(hw ?? {});
  if (names.includes('systest_mic') && names.includes('systest_spk')) break;
  await sleep(200);
}
const hwNames = JSON.stringify(hw ?? {});
check(hwNames.includes('systest_mic') && hwNames.includes('systest_spk'), 'the Tap lists systest_mic as an input and systest_spk as an output');

/** A parec recording of `device`, every sample kept, with marks at moments of the test. */
function recorder(device) {
  const r = { chunks: [], frames: 0, marks: [] };
  const p = start('parec', [`--device=${device}`, '--format=float32le', `--rate=${RATE}`, '--channels=2', '--latency-msec=200', '--raw'], { stdio: ['ignore', 'pipe', 'ignore'] });
  p.stdout.on('data', (b) => { r.chunks.push(b); r.frames += b.length / 8; });
  r.mark = (what) => r.marks.push([r.frames, what, Date.now()]);
  r.when = (what) => r.marks.find((m) => m[1] === what)?.[2] ?? 0;
  r.at = (what) => r.marks.find((m) => m[1] === what)?.[0] ?? 0;
  r.stop = () => p.kill('SIGTERM');
  r.pcm = () => {
    const pcm = Buffer.concat(r.chunks), n = Math.floor(pcm.length / 8);
    const ch = [new Float64Array(n), new Float64Array(n)];
    for (let i = 0; i < n; i++) { ch[0][i] = pcm.readFloatLE(i * 8); ch[1][i] = pcm.readFloatLE(i * 8 + 4); }
    return ch;
  };
  return r;
}
/** A stereo tone (`freqs`, LEVEL_DB) of `seconds`, handed to the player whole: the sound server takes it at its own
 *  clock, so the player never runs dry (a tone fed at the wall clock's pace from here glitched before any Tap). */
function feeder(out, freqs, seconds) {
  const amp = 10 ** (LEVEL_DB / 20), n = Math.ceil(seconds * RATE);
  const buf = Buffer.alloc(n * 8);
  for (let i = 0; i < n; i++) {
    buf.writeFloatLE(amp * Math.sin(2 * Math.PI * freqs[0] * i / RATE), i * 8);
    buf.writeFloatLE(amp * Math.sin(2 * Math.PI * freqs[1] * i / RATE), i * 8 + 4);
  }
  out.on('error', () => { /* the player closed */ });
  out.write(buf);
  const t0 = Date.now();
  return { stop: () => out.destroy(), seconds: () => (Date.now() - t0) / 1000 };
}

/** Least-squares fit of sin + cos at `f` over [a, b): the tone's peak amplitude and the residual's RMS. */
function fit(x, f, a, b) {
  let ss = 0, cc = 0, sc = 0, xs = 0, xc = 0;
  for (let i = a; i < b; i++) {
    const s = Math.sin(2 * Math.PI * f * i / RATE), c = Math.cos(2 * Math.PI * f * i / RATE);
    ss += s * s; cc += c * c; sc += s * c; xs += x[i] * s; xc += x[i] * c;
  }
  const det = ss * cc - sc * sc;
  const A = (xs * cc - xc * sc) / det, B = (xc * ss - xs * sc) / det;
  let r = 0;
  for (let i = a; i < b; i++) {
    const e = x[i] - A * Math.sin(2 * Math.PI * f * i / RATE) - B * Math.cos(2 * Math.PI * f * i / RATE);
    r += e * e;
  }
  return { amp: Math.hypot(A, B), resid: Math.sqrt(r / Math.max(1, b - a)) };
}
const rms = (x, a, b) => { let s = 0; for (let i = a; i < b; i++) s += x[i] * x[i]; return Math.sqrt(s / Math.max(1, b - a)); };

/** The steady-run checks of one path: level, the other side out, clean, unbroken, keeping up with the clock. */
/** 100 ms windows whose own fit leaves a residual more than RESIDUAL_DB + 20 dB over the tone (a jump, a gap). */
function glitches(x, f, a, b) {
  const W = RATE / 10; let count = 0, first = -1;
  for (let i = a; i + W <= b; i += W) {
    const g = fit(x, f, i, i + W);
    if (db(g.resid) - db(g.amp / Math.SQRT2) > RESIDUAL_DB + 20) { count++; if (first < 0) first = (i - a) / RATE; }
  }
  return { count, first };
}

/** The strongest tones in [a, a + 1 s): [Hz, dBFS] (a 10 Hz scan, for reports). */
function peaksOf(x, a) {
  const n = Math.min(RATE, x.length - a), out = [];
  for (let f = 20; f < 20000; f += 10) {
    let re = 0, im = 0;
    for (let i = 0; i < n; i += 1) { const w = 2 * Math.PI * f * i / RATE; re += x[a + i] * Math.cos(w); im += x[a + i] * Math.sin(w); }
    out.push([f, db(2 * Math.hypot(re, im) / n)]);
  }
  return out.sort((p, q) => q[1] - p[1]).filter((p, i, all) => !all.slice(0, i).some((o) => Math.abs(o[0] - p[0]) < 40)).slice(0, 5);
}

function steady(name, rec, freqs, wall) {
  const ch = rec.pcm();
  const [a, b] = [rec.at('steady'), rec.at('steady-end')];
  if (process.env.SYSTEST_DEBUG) for (const c of [0, 1]) { const g = glitches(ch[c], freqs[c], a, b); console.log(`  ${name} ${c ? 'R' : 'L'}: ${g.count} glitchy 100 ms windows${g.first >= 0 ? ` (first at ${g.first.toFixed(2)} s)` : ''}; strongest: ${peaksOf(ch[c], a).map(([f, d]) => `${f} Hz ${f1(d)}`).join(' · ')}`); }
  check(b - a > RATE * (SECONDS - 1), `${name}: the recording covers the steady run`, `${((b - a) / RATE).toFixed(1)} s`);
  // the frames recorded between the marks against the time between them (a recorder or a path losing audio). parec
  // hands them over in blocks of its 200 ms latency, so each count can miss up to one block that is not here yet
  const secs = (rec.when('steady-end') - rec.when('steady')) / 1000;
  check((b - a) >= (0.99 * secs - 0.2) * RATE, `${name}: the recording keeps up with the clock`, `${(b - a)} frames in ${secs.toFixed(2)} s = ${Math.round((b - a) / secs)} /s`);
  for (const c of [0, 1]) {
    const side = `${name} ${c ? 'right' : 'left'}`;
    const own = fit(ch[c], freqs[c], a, b), other = fit(ch[c], freqs[1 - c], a, b);
    const level = db(own.amp);
    check(Math.abs(level - LEVEL_DB) <= TOL_DB, `${side}: ${freqs[c]} Hz arrives at the level sent`, `${f1(level)} dBFS, sent ${LEVEL_DB}`);
    check(db(other.amp) - level <= XTALK_DB, `${side}: the other side's tone stays out`, `${f1(db(other.amp) - level)} dB`);
    const clean = db(own.resid) - db(own.amp / Math.SQRT2);
    check(clean <= RESIDUAL_DB, `${side}: clean (residual after the tone)`, `${f1(clean)} dB`);
    const want = Math.max(own.amp / Math.SQRT2, 1e-9);
    let worst = 0, drops = 0, firstDrop = -1;
    for (let i = a; i + BLOCK <= b; i += BLOCK) {
      const d = db(rms(ch[c], i, i + BLOCK)) - db(want);
      if (d < worst) worst = d;
      if (d < -DROPOUT_DB) { drops++; if (firstDrop < 0) firstDrop = (i - a) / RATE; }
    }
    check(drops === 0, `${side}: no dropouts over ${SECONDS} s`, drops ? `${drops} blocks, first at ${firstDrop.toFixed(2)} s, worst ${f1(worst)} dB` : `worst 10 ms block ${f1(worst)} dB`);
  }
  return ch;
}

// the Tap builds its graph after it answers (its buses, then every player moved to its input bus): wait for it to
// settle, so the test's own player is not moved away from systest_play
const graph = () => sh('pactl', ['list', 'short', 'modules']).stdout.split('\n').filter((l) => /wbs_/.test(l)).length;
let built = 0;
for (let i = 0, last = -1, same = 0; i < 300 && same < 15; i++) { await sleep(200); built = graph(); same = built === last && built > 0 ? same + 1 : 0; last = built; }
check(built > 0, 'the Tap built its graph in the private sound server', `${built} modules of its own`);
const streamSink = (name) => {
  const sinks = Object.fromEntries(sh('pactl', ['list', 'short', 'sinks']).stdout.split('\n').map((l) => l.split('\t')).filter((p) => p.length > 1).map((p) => [p[0], p[1]]));
  const blocks = sh('pactl', ['list', 'sink-inputs']).stdout.split(/\n(?=Sink Input #)/);
  const b = blocks.find((x) => x.includes(`media.name = "${name}"`));
  const m = b?.match(/\n\s*Sink: (\d+)/);
  return m ? sinks[m[1]] ?? m[1] : null;
};

// ── path A: a sound card in → the Tap's crosspoint → a sound card out ──
console.log('\nA  sound card in (systest_mic) → the Tap\'s crosspoint → sound card out (systest_spk)');
const playA = start('pacat', ['--playback', '--device=systest_play', '--format=float32le', `--rate=${RATE}`, '--channels=2', '--latency-msec=20', '--raw', '--stream-name=systest card'], { stdio: ['pipe', 'ignore', 'ignore'] });
const feedA = feeder(playA.stdin, FREQ, SETTLE_S + SECONDS + 15);
const recA = recorder('systest_spk.monitor');
const recA0 = process.env.SYSTEST_DEBUG ? recorder('systest_play.monitor') : null;   // the signal as played, before the Tap
let node = '';
for (let i = 0; i < 20 && !node; i++) {
  const dump = (() => { try { return JSON.parse(sh('pw-dump', []).stdout || '[]'); } catch { return []; } })();
  node = String(dump.find((o) => o.type === 'PipeWire:Interface:Node' && o.info?.props?.['node.name'] === 'systest_mic')?.id ?? '');
  if (!node) await sleep(250);
}
const on = await http('POST', '/api/hw', { source: 'systest_mic', sink: 'systest_spk', on: true });
check(on.status === 200, 'A: the Tap makes the crosspoint systest_mic → systest_spk', `HTTP ${on.status}`);
const tpOn = await http('POST', '/api/testpoint', { kind: 'pw', ref: node, label: 'SYSTEST MIC' });
check(tpOn.status === 200 && node !== '', 'A: the Tap clips its test point on systest_mic', node ? `PipeWire node ${node}` : 'pw-dump does not show systest_mic');
await sleep(SETTLE_S * 1000);
recA.mark('steady'); recA0?.mark('steady');
const tpReads = [];
const endA = Date.now() + SECONDS * 1000;
const tpRings = [];
while (Date.now() < endA) {
  await sleep(1000);
  tpReads.push((await http('GET', '/api/testpoint')).json);
  tpRings.push((await http('GET', '/api/mxl/rings?bins=60')).json?.flows?.find((f) => f.slot === 'testpoint'));
}
recA.mark('steady-end'); recA0?.mark('steady-end');
check(streamSink('systest card') === 'systest_play', 'A: the test\'s card signal stayed on systest_play', String(streamSink('systest card')));
const off = await http('POST', '/api/hw', { source: 'systest_mic', sink: 'systest_spk', on: false });
check(off.status === 200, 'A: the Tap takes the crosspoint off', `HTTP ${off.status}`);
await sleep(1000); recA.mark('off'); await sleep(1000); recA.mark('off-end');
await http('POST', '/api/hw', { source: 'systest_mic', sink: 'systest_spk', on: true });
await sleep(1000); recA.mark('again'); await sleep(1000); recA.mark('again-end');
const wallA = feedA.seconds();
await http('POST', '/api/testpoint', { stop: true });
await http('POST', '/api/hw', { source: 'systest_mic', sink: 'systest_spk', on: false });
feedA.stop(); recA.stop(); playA.kill('SIGTERM');

if (recA0) { recA0.stop(); console.log('  control (systest_play.monitor, before the Tap):'); const c0 = recA0.pcm(); for (const c of [0, 1]) { const g = glitches(c0[c], FREQ[c], recA0.at('steady'), recA0.at('steady-end')); console.log(`   ${c ? 'R' : 'L'} ${f1(db(fit(c0[c], FREQ[c], recA0.at('steady'), recA0.at('steady-end')).amp))} dBFS, ${g.count} glitchy 100 ms windows${g.first >= 0 ? ` (first at ${g.first.toFixed(2)} s)` : ''}`); } }
const chA = steady('A', recA, FREQ, wallA);
const skip = Math.floor(RATE * 0.2);   // the first 200 ms of a window: the change lands
const offDb = Math.max(db(rms(chA[0], recA.at('off') + skip, recA.at('off-end'))), db(rms(chA[1], recA.at('off') + skip, recA.at('off-end'))));
check(offDb <= SILENT_DB, 'A: crosspoint off → silence (it is the Tap that carries it)', `${f1(offDb)} dBFS`);
const again = db(fit(chA[0], FREQ[0], recA.at('again') + skip, recA.at('again-end')).amp);
check(Math.abs(again - LEVEL_DB) <= TOL_DB, 'A: crosspoint on again → the tone comes back', `${f1(again)} dBFS`);
const last = tpReads.filter(Boolean).at(-1);
if (process.env.SYSTEST_DEBUG) console.log('  test point:', JSON.stringify(last).slice(0, 1500));
const point = last?.point ?? {};
check(point.status === 'running', 'A: the Tap\'s test point runs on systest_mic', `${point.status ?? 'no status'}${point.error ? `: ${point.error}` : ''}`);
// the test point's own meters (its ring, as the XTM reads it): peak dBFS per channel, the last read
const ring = tpRings.filter(Boolean).at(-1);
const peaks = (ring?.channels ?? []).map((m) => Number(m.peak_db));
check(peaks.length >= 2 && peaks.slice(0, 2).every((p) => Math.abs(p - LEVEL_DB) <= 1), 'A: the Tap\'s test point meters the level sent',
  peaks.length ? peaks.slice(0, 2).map(f1).join(' / ') + ' dBFS peak' : `no test point ring in /api/mxl/rings`);
check((ring?.write_seq ?? 0) > 0 && ring.write_seq > (tpRings.filter(Boolean)[0]?.write_seq ?? Infinity) - 1 && ring.write_seq !== tpRings.filter(Boolean)[0]?.write_seq,
  'A: the Tap\'s test point keeps taking packets', `${tpRings.filter(Boolean)[0]?.write_seq} → ${ring?.write_seq}`);

// ── path B: a player → the Tap → its speakers bus ──
console.log('\nB  a player (pacat) → the Tap\'s input bus → insert bus → HW 1 Speakers (wbs_hw1)');
const recB = recorder('wbs_hw1.monitor');
const play = start('pacat', ['--playback', '--format=float32le', `--rate=${RATE}`, '--channels=2', '--latency-msec=20', '--raw', '--stream-name=systest player'], { stdio: ['pipe', 'ignore', 'ignore'] });
const feedB = feeder(play.stdin, FREQ_B, SETTLE_S + SECONDS + 15);
// the Tap takes the player in: the default sink is its input bus
let inBus = false;
for (let i = 0; i < 50 && !inBus; i++) { await sleep(200); inBus = streamSink('systest player') === 'wbs_input_bus'; }
check(inBus, 'B: the player\'s stream is in the Tap\'s input bus (wbs_input_bus)');
await sleep(SETTLE_S * 1000 + 1000);
recB.mark('steady');
await sleep(SECONDS * 1000);
recB.mark('steady-end');
const wallB = feedB.seconds();
feedB.stop(); recB.stop(); play.kill('SIGTERM');
steady('B', recB, FREQ_B, wallB);

if (process.env.SYSTEST_DEBUG) console.log(sh('sh', ['-c', "pactl list sinks | grep -E '^\\s*(Name|Volume):'; pactl list sink-inputs | grep -E '^\\s*(Sink|Volume):|media.name'"]).stdout);
if (process.env.SYSTEST_DEBUG) for (const what of [['list', 'short', 'sinks'], ['list', 'short', 'sources'], ['list', 'short', 'modules'], ['list', 'sink-inputs'], ['list', 'source-outputs']]) {
  console.log(`\n$ pactl ${what.join(' ')}\n${sh('pactl', what).stdout.split('\n').filter((l) => !/^\s*(Properties|Format|Buffer|Latency|Owner|Resample|Channel Map|Volume|balance|Mute|Corked|Driver|Client|Sample Spec|Owner Module)/.test(l)).join('\n').slice(0, 6000)}`);
}
console.log(failed ? `\n${failed} check(s) failed` : '\nsystem audio: every check passed');
if (failed && tapErr) console.log(`\nTap stderr (last lines):\n${tapErr.split('\n').slice(-15).join('\n')}`);
if (failed) for (const n of ['pipewire', 'wireplumber', 'pipewire-pulse']) {
  const t = existsSync(join(tmp, `${n}.log`)) ? readFileSync(join(tmp, `${n}.log`), 'utf8').trim() : '';
  if (t) console.log(`\n${n} (last lines):\n${t.split('\n').slice(-12).join('\n')}`);
}
await cleanup();
process.exit(failed ? 1 : 0);
