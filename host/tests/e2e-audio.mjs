#!/usr/bin/env node
// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
/**
 * e2e-audio.mjs: one signal through the whole Tap, end to end, measured at both ends.
 *
 *   POD-33 1 kHz tone flow (wbs-flow-ref-tone, MXL)
 *     → AES67 transmitter (L24 / 48 kHz / 1 ms RTP, multicast, host only: TTL 0)
 *     → network receiver (apps/receivers, slot "network", joined to that group)
 *     → M462 insert in the receiver's path (apps/inserts, the Plugin-Core DSP)
 *     → the receiver's MXL flow (wbs-network-rx), read back as PCM
 *
 * Passes when, for the whole run:
 *   - the received 1 kHz level is within 0.1 dB of the tone flow's own level (both read as PCM through
 *     /api/mxl/flow/<id>/pcm), on every channel;
 *   - there are no dropouts: no 10 ms block of the received audio more than 1 dB below the level, the received frames
 *     keep up with the clock (≥ 99.5 % of wall time × 48 kHz), the receiver counts no lost packets and the transmitter
 *     no underruns in the measured window.
 *
 * The machine is watched too (Tap #48): on each CPU a plain process outside the Tap sleeps 5 ms again and again and
 * notes when it wakes late. The transmitter holds 40 ms of audio, so when the machine itself stands still for longer,
 * a dropout says nothing about the Tap. Such a run is "not measured": not passed, not failed (exit 3), run it again.
 * A dropout that no stall of the machine explains is the Tap's, and the test fails.
 *
 * The Tap runs beside anything else: dry run (no system audio touched), its own port, shared-memory folder, state and
 * log folder, no panel ports, NMOS nodes on free ports; AES67 is host-only (WBS_AES67_TTL=0: nothing leaves the
 * machine), on its own group 239.199.77.x port 5977 (WBS_AES67_NET / WBS_AES67_PORT, away from the plant's 239.69.*
 * :5004), without SAP (WBS_AES67_SAP=0) and without Bonjour (dry run), so a live Tap on this machine never sees it.
 *
 * Reads:   the Tap binary (argument 1, default target/release/ward-beck-audio-tap)
 * Writes:  a temporary folder (shared memory, state, log), removed at the end (kept with E2E_KEEP=1); e2e-audio.json beside it with every
 *          second's levels when E2E_REPORT=<file> is set
 * Needs:   Node 22+, a host with multicast loopback (any Linux / macOS / Windows machine or CI runner)
 * Usage:   node host/tests/e2e-audio.mjs [path/to/ward-beck-audio-tap] [--seconds 600]
 *          E2E_SECONDS=60 node host/tests/e2e-audio.mjs        (CI runs 60 s; the 10-minute run is --seconds 600)
 * Exit:    0 when every check passes, 1 when one fails (each check printed ✔ / ✘), 2 when it cannot start, 3 when the
 *          machine stalled: not measured
 */
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync, existsSync, readFileSync, writeFileSync, writeSync } from 'node:fs';
import { createServer, request } from 'node:http';
import { cpus, tmpdir } from 'node:os';
import { join } from 'node:path';
import { tapPortEnv } from './test-tap-ports.mjs';

const args = process.argv.slice(2);

// The watch of one CPU (this file again, started below): it writes a line {at, late, queued} for each sleep that ended
// 20 ms late or more. `late` is the machine's part: the time that this process stood ready behind other work on the CPU
// (`queued`, the kernel's count in /proc/self/schedstat) is taken off, because in CI that other work is the Tap itself,
// and a Tap that fills the machine must not be excused by it.
const NOTED_MS = 20;           // a stall worth a line; it explains a dropout at the same moment
if (args[0] === '--stall-watch') {
  const cell = new Int32Array(new SharedArrayBuffer(4));
  const queuedMs = () => { try { return Number(readFileSync('/proc/self/schedstat', 'utf8').split(' ')[1]) / 1e6; } catch { return 0; } };
  for (;;) {
    const q = queuedMs(), t = performance.now();
    Atomics.wait(cell, 0, 0, 5);
    const over = performance.now() - t - 5;
    if (over < NOTED_MS) continue;
    const queued = Math.min(over, queuedMs() - q);
    writeSync(1, `${JSON.stringify({ at: Date.now(), late: Math.round(over - queued), queued: Math.round(queued) })}\n`);
  }
}
const flag = (name) => { const i = args.indexOf(name); return i >= 0 ? args.splice(i, 2)[1] : undefined; };
const SECONDS = Number(flag('--seconds') || process.env.E2E_SECONDS || 600);
const tapBin = args[0] || (process.platform === 'win32' ? 'target/release/ward-beck-audio-tap.exe' : 'target/release/ward-beck-audio-tap');
if (!existsSync(tapBin)) { console.error(`no Tap binary at ${tapBin} (cargo build --release)`); process.exit(2); }

const TOLERANCE_DB = 0.1;      // received level vs the tone flow's
const DROPOUT_DB = 1.0;        // a 10 ms block this far under the level is a dropout
const BLOCK = 480;             // 10 ms at 48 kHz
const STALL_MS = 40;            // the transmitter's pre-roll (PREROLL_FRAMES, apps/aes67): a longer stall is past its margin
const SETTLE_MS = 3000;        // the receiver's jitter buffer fills, the insert's state settles
const SOURCE = 'wbs-flow-ref-tone';
const RX_FLOW = 'wbs-network-rx';
const NET = process.env.E2E_NET || '239.199.77';   // two runs side by side: E2E_NET=239.199.78
const AES_PORT = 5977;

const tmp = mkdtempSync(join(tmpdir(), 'wbs-e2e-'));
const logFile = join(tmp, 'tap.log');
let failed = 0;
const check = (ok, what, detail = '') => { console.log(`${ok ? '✔' : '✘'} ${what}${detail ? `  (${detail})` : ''}`); if (!ok) failed++; return ok; };
// a check of the unbroken audio: the one thing that a stall of the machine can fail without the Tap
let broken = 0;
const unbroken = (ok, what, detail) => { if (!check(ok, what, detail)) broken++; };
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const freePort = () => new Promise((res) => { const s = createServer(); s.listen(0, '127.0.0.1', () => { const p = s.address().port; s.close(() => res(p)); }); });
const db = (x) => (x > 0 ? 20 * Math.log10(x) : -Infinity);

/** One HTTP request: {status, headers, body (Buffer)}. */
function http(port, method, path, json) {
  const body = json === undefined ? '' : JSON.stringify(json);
  return new Promise((res) => {
    const rq = request({ host: '127.0.0.1', port, method, path, headers: { 'Content-Type': 'application/json', 'Content-Length': Buffer.byteLength(body) } }, (r) => {
      const parts = []; r.on('data', (c) => parts.push(c)); r.on('end', () => res({ status: r.statusCode, headers: r.headers, body: Buffer.concat(parts) }));
    });
    rq.on('error', (e) => res({ status: 0, headers: {}, body: Buffer.from(String(e)) }));
    rq.setTimeout(10000, () => rq.destroy(new Error('timeout')));
    rq.end(body);
  });
}
const getJson = async (port, path) => { const r = await http(port, 'GET', path); try { return JSON.parse(r.body); } catch { return null; } };
const postJson = async (port, path, obj) => { const r = await http(port, 'POST', path, obj); let j = null; try { j = JSON.parse(r.body); } catch {} return { status: r.status, json: j, text: r.body.toString() }; };

/** Follows one flow's PCM (/api/mxl/flow/<id>/pcm): planar f32 LE, cursor in X-Cursor. */
class Follower {
  constructor(port, flow) { this.port = port; this.flow = flow; this.cursor = -1; this.frames = 0; this.channels = 0; }
  async poll() {
    const r = await http(this.port, 'GET', `/api/mxl/flow/${this.flow}/pcm?since=${this.cursor}&max=24000`);
    if (r.status !== 200) return null;
    this.cursor = Number(r.headers['x-cursor']);
    const ch = Number(r.headers['x-channels']); const n = Number(r.headers['x-frames']);
    this.channels = ch;
    if (!n) return [];
    this.frames += n;
    const f = new Float32Array(r.body.buffer.slice(r.body.byteOffset, r.body.byteOffset + ch * n * 4));
    return Array.from({ length: ch }, (_, c) => f.subarray(c * n, (c + 1) * n));
  }
}

/** Per channel: running sum of squares (whole run) and the quietest 10 ms block. */
class Meter {
  constructor() { this.sum = []; this.n = []; this.carry = []; this.minBlock = []; this.blocks = 0; this.drops = []; }
  push(chans, counting = true) {
    chans.forEach((x, c) => {
      this.sum[c] ??= 0; this.n[c] ??= 0; this.carry[c] ??= []; this.minBlock[c] ??= Infinity;
      if (!counting) return;
      for (const v of x) { this.sum[c] += v * v; this.n[c]++; }
      const buf = this.carry[c]; for (const v of x) buf.push(v);
      while (buf.length >= BLOCK) {
        let s = 0; for (let i = 0; i < BLOCK; i++) s += buf[i] * buf[i];
        buf.splice(0, BLOCK);
        this.minBlock[c] = Math.min(this.minBlock[c], Math.sqrt(s / BLOCK));
        // a block well under the level so far (after the first second): when, for the report
        if (c === 0 && this.blocks > 100 && db(Math.sqrt(s / BLOCK)) < this.rmsDb(0) - DROPOUT_DB && this.drops.length < 5000) {
          this.drops.push({ at_s: +(this.blocks * BLOCK / 48000).toFixed(2), db: +db(Math.sqrt(s / BLOCK)).toFixed(2), wall: new Date().toISOString() });
        }
        if (c === 0) this.blocks++;
      }
    });
  }
  rmsDb(c) { return db(Math.sqrt(this.sum[c] / Math.max(1, this.n[c]))); }
  minDb(c) { return db(this.minBlock[c]); }
}

/** The stall watch: one plain process on each CPU (Linux: pinned with taskset). {cpu, at (ms, its end), late, queued}:
 *  `stalls` the machine stood still, `waits` the CPU was only busy. */
const stalls = [], waits = [];
const watchers = [];
function watchMachine() {
  const self = [process.execPath, process.argv[1], '--stall-watch'];
  cpus().forEach((_, cpu) => {
    const argv = process.platform === 'linux' ? ['taskset', '-c', String(cpu), ...self] : self;
    const w = spawn(argv[0], argv.slice(1), { stdio: ['ignore', 'pipe', 'ignore'] });
    let rest = '';
    w.on('error', () => {});
    w.stdout.on('data', (d) => {
      const lines = (rest + d).split('\n'); rest = lines.pop();
      for (const l of lines) { const s = { cpu, ...JSON.parse(l) }; (s.late >= NOTED_MS ? stalls : waits).push(s); }
    });
    watchers.push(w);
  });
}
/** The time that the hypervisor took from this machine so far, ms over all CPUs (Linux /proc/stat "steal"), or null. */
const stealMs = () => { try { return Number(readFileSync('/proc/stat', 'utf8').split('\n')[0].split(/\s+/)[8]) * 10; } catch { return null; } };

let tap;
function cleanup() {
  for (const w of watchers) try { w.kill('SIGKILL'); } catch {}
  try { tap?.kill('SIGINT'); } catch {}
  return new Promise((r) => setTimeout(() => { try { tap?.kill('SIGKILL'); } catch {} if (process.env.E2E_KEEP) console.log(`kept ${tmp}`); else try { rmSync(tmp, { recursive: true, force: true }); } catch {} r(); }, 1500));
}
const bail = async (code) => { console.log(`--- Tap log (last 40 lines) ---\n${existsSync(logFile) ? readFileSync(logFile, 'utf8').split('\n').slice(-40).join('\n') : '(none)'}`); await cleanup(); process.exit(code); };
process.on('SIGINT', () => bail(1));

const port = await freePort();
// every control port free (Ember+, NMOS, ST 2138, RPC, OSC, SNMP…: Tap #69), so the live Tap keeps its own
const ports = await tapPortEnv();
tap = spawn(tapBin, ['--no-browser'], {
  env: {
    ...process.env, ...ports, WBS_PORT: String(port), WBS_SHM_BASE: join(tmp, 'shm'), WBS_DRY_RUN: '1', WBS_NO_BROWSER: '1',
    WBS_PANEL_PORTS: '0', WBS_LOG_FILE: logFile,
    WBS_LOGIC_FILE: join(tmp, 'logic.json'), XDG_STATE_HOME: join(tmp, 'state'),
    WBS_AES67_TTL: '0', WBS_AES67_NET: NET, WBS_AES67_PORT: String(AES_PORT), WBS_AES67_SAP: '0',
    // The ref tone is a test transmitter: TEST MODE holds it (Tap #10), so the test Tap runs with TEST MODE on and its
    // own tap.json (the runner's settings file is neither read nor written).
    WBS_TEST_MODE: '1', WBS_CONFIG: join(tmp, 'tap.json'),
  },
  stdio: ['ignore', 'ignore', 'ignore'],
});
let up = false;
for (let i = 0; i < 90 && !up; i++) { up = (await http(port, 'GET', '/api/status')).status === 200; if (!up) await sleep(1000); }
if (!check(up, `Tap answers on :${port} (pid ${tap.pid})`)) await bail(2);

// ── the chain ────────────────────────────────────────────────────────────────────────────────────────────────────────
watchMachine();
await sleep(1000);
stalls.length = waits.length = 0;             // the watchers' own start
const steal0 = stealMs();
let r = await postJson(port, '/api/aes67', { flow_id: SOURCE, enabled: true });
const tx = r.json?.transmitters?.find((t) => t.flow_id === SOURCE);
if (!check(r.status === 200 && tx?.running, `AES67 TX ${SOURCE} running`, tx ? `${tx.multicast_ip}:${tx.port}, ${tx.channels} ch, ttl ${tx.ttl}` : r.text.slice(0, 200))) await bail(1);
check(tx.multicast_ip.startsWith(`${NET}.`) && tx.port === AES_PORT && tx.ttl === 0, `TX on its own host-only group ${NET}.x:${AES_PORT}, TTL 0`);

r = await postJson(port, '/api/inserts', { slot: 'network', add: 'M462' });
const chain = r.json?.slots?.network ?? r.json?.chains?.network ?? r.json?.network;
check(r.status === 200, 'M462 inserted in the network receiver', JSON.stringify(chain ?? r.json ?? r.text).slice(0, 160));

r = await postJson(port, '/api/receiver', { slot: 'network', kind: 'aoip', ref: tx.sdp, label: 'e2e' });
check(r.status === 200, 'network receiver set to the TX\'s SDP', r.status === 200 ? '' : r.text.slice(0, 200));

const src = new Follower(port, SOURCE);
const rx = new Follower(port, RX_FLOW);
await src.poll(); await rx.poll();
const deadline = Date.now() + 15000;
let heard = false;
while (!heard && Date.now() < deadline) { await sleep(250); const a = await rx.poll(); heard = !!a && a.length > 0 && a[0].length > 0 && a[0].some((v) => Math.abs(v) > 1e-4); }
if (!check(heard, 'receiver hears the tone')) await bail(1);

// ── the run ──────────────────────────────────────────────────────────────────────────────────────────────────────────
await sleep(SETTLE_MS);
await src.poll(); await rx.poll();
src.frames = 0; rx.frames = 0;
const mSrc = new Meter(); const mRx = new Meter();
const rx0 = (await getJson(port, '/api/receiver'))?.network?.point ?? {};
const lost0 = Number(rx0.lost_packets ?? 0);
// the TX's underruns counted from here, as the receiver's lost packets are: a TX that starts before its tone writer
// has filled its 40 ms counts a few underruns at boot (CI 2026-12-18: 173 before the 20 s line, while the received
// tone had no 10 ms block down in the whole window). Those are shown, not judged; the window's own must be 0.
const tx0 = (await getJson(port, '/api/aes67'))?.transmitters?.find((t) => t.flow_id === SOURCE) ?? {};
const under0 = Number(tx0.underruns ?? 0);
const t0 = Date.now();
const seconds = [];
let lastReport = t0;
let txUnderruns = '?';
console.log(`… ${SECONDS} s of tone through the chain`);
while (Date.now() - t0 < SECONDS * 1000) {
  await sleep(100);
  const a = await src.poll(); if (a) mSrc.push(a);
  const b = await rx.poll(); if (b) mRx.push(b);
  if (Date.now() - lastReport >= 10000) {
    lastReport = Date.now();
    // the TX's counters asked on the side (GET /api/aes67 can take a second): the PCM polling never waits for it
    getJson(port, '/api/aes67').then((j) => { txUnderruns = j?.transmitters?.find((t) => t.flow_id === SOURCE)?.underruns ?? txUnderruns; });
    const line = { t: Math.round((lastReport - t0) / 1000), src: mSrc.rmsDb(0), rx: mRx.rmsDb(0), src_min_block: mSrc.minDb(0), rx_min_block: mRx.minDb(0), rx_frames: rx.frames, tx_underruns: txUnderruns };
    seconds.push(line);
    console.log(`  ${String(line.t).padStart(4)} s  tone ${line.src.toFixed(3)} dBFS  received ${line.rx.toFixed(3)} dBFS  quietest 10 ms ${line.rx_min_block.toFixed(3)} dBFS (tone's ${line.src_min_block.toFixed(3)})  TX underruns ${line.tx_underruns}`);
  }
}
const elapsed = (Date.now() - t0) / 1000;
const steal = stealMs() - steal0;
const watched = watchers.filter((w) => w.pid && w.exitCode === null && w.signalCode === null).length;
const rxEnd = (await getJson(port, '/api/receiver'))?.network?.point ?? {};
const txEnd = (await getJson(port, '/api/aes67'))?.transmitters?.find((t) => t.flow_id === SOURCE) ?? {};

// ── the verdict ──────────────────────────────────────────────────────────────────────────────────────────────────────
const chans = Math.min(mSrc.sum.length, mRx.sum.length);
check(chans > 0, `${chans} channel(s) measured at both ends`);
for (let c = 0; c < chans; c++) {
  const s = mSrc.rmsDb(c); const x = mRx.rmsDb(c); const d = x - s;
  check(Number.isFinite(d) && Math.abs(d) <= TOLERANCE_DB, `ch ${c + 1}: received level within ${TOLERANCE_DB} dB of the tone`, `tone ${s.toFixed(3)}, received ${x.toFixed(3)}, Δ ${d.toFixed(3)} dB`);
  unbroken(mRx.minDb(c) >= x - DROPOUT_DB, `ch ${c + 1}: no dropouts (no 10 ms block over ${DROPOUT_DB} dB down)`, `quietest ${mRx.minDb(c).toFixed(3)} dBFS over ${mRx.blocks} blocks`);
}
if (mRx.drops.length) console.log(`  received dropouts (first 20 of ${mRx.drops.length}): ${mRx.drops.slice(0, 20).map((d) => `${d.wall} (${d.at_s} s, ${d.db} dBFS)`).join(', ')}`);
if (mSrc.drops.length) console.log(`  dropouts in the tone flow itself (first 20 of ${mSrc.drops.length}): ${mSrc.drops.slice(0, 20).map((d) => `${d.wall} (${d.at_s} s, ${d.db} dBFS)`).join(', ')}`);
unbroken(mSrc.minDb(0) >= mSrc.rmsDb(0) - DROPOUT_DB, 'the tone flow itself has no gaps', `quietest ${mSrc.minDb(0).toFixed(3)} dBFS`);
const want = elapsed * 48000;
unbroken(rx.frames >= want * 0.995, 'received frames keep up with the clock', `${rx.frames} of ${Math.round(want)} (${(100 * rx.frames / want).toFixed(2)} %)`);
const lost = Number(rxEnd.lost_packets ?? 0) - lost0;
check(rxEnd.packets !== undefined && txEnd.packets !== undefined, 'the receiver and the transmitter gave their counters');
unbroken(lost === 0, 'receiver lost no packets', `lost ${lost}, packets ${rxEnd.packets}`);
if (under0) console.log(`  transmitter underruns before the measured window (its start): ${under0}`);
unbroken(tx0.underruns !== undefined && Number(txEnd.underruns ?? 0) - under0 === 0, 'transmitter had no underruns in the measured window', `underruns ${Number(txEnd.underruns ?? 0) - under0} (${txEnd.underruns} since its start), packets ${txEnd.packets}`);

// the M462 is really in the path: its mid band +6 dB at 1.2 kHz lifts the received 1 kHz tone (the tone itself not)
r = await postJson(port, '/api/inserts', { slot: 'network', index: 0, settings: { mf_gain_db: 6 } });
await sleep(2000); await src.poll(); await rx.poll();
const lift = new Meter(); const liftSrc = new Meter();
for (let i = 0; i < 10; i++) { await sleep(100); const a = await src.poll(); if (a) liftSrc.push(a); const b = await rx.poll(); if (b) lift.push(b); }
const rise = lift.rmsDb(0) - liftSrc.rmsDb(0);
check(r.status === 200 && rise > 1, 'M462 is in the path: mid band +6 dB lifts the received tone', `+${rise.toFixed(2)} dB`);
check(tap.exitCode === null, 'Tap still running');

// ── the machine (Tap #48) ────────────────────────────────────────────────────────────────────────────────────────────
// A dropout is read up to 100 ms after the receiver played it, and the stall before it ended just before: 1 s is ample.
check(watched === watchers.length && watched > 0, 'the machine was watched for the whole run', `${watched} of ${watchers.length} CPUs`);
const worst = stalls.reduce((m, s) => Math.max(m, s.late), 0);
const explained = (d) => stalls.some((s) => s.at <= Date.parse(d.wall) + 100 && s.at >= Date.parse(d.wall) - 1000);
const alone = [...mRx.drops, ...mSrc.drops].filter((d) => !explained(d));
console.log(`  machine: ${stalls.length} stall(s) of ${NOTED_MS} ms or more, worst ${worst} ms; ${waits.length} wait(s) behind other work on a busy CPU, worst ${waits.reduce((m, s) => Math.max(m, s.queued), 0)} ms${Number.isFinite(steal) ? `; the hypervisor took ${steal} ms of CPU time` : ''}`);
for (const s of stalls.slice(0, 40)) console.log(`    ${new Date(s.at).toISOString()} (${((s.at - t0) / 1000).toFixed(2)} s) CPU ${s.cpu}: stood still ${s.late} ms`);
if (alone.length) console.log(`  ${alone.length} dropout(s) with no stall of the machine beside them, first ${alone[0].wall}: the Tap's own`);
// failed for another reason, or the audio broke and the machine does not explain all of it → failed (1);
// else the machine stalled past the transmitter's margin, or explains each dropout → not measured (3)
const stalled = worst >= STALL_MS || (broken > 0 && stalls.length > 0 && mRx.drops.length > 0);
const verdict = failed > broken || alone.length || (broken && !stalled) ? 'failed' : stalled ? 'not measured' : 'passed';

if (process.env.E2E_REPORT) writeFileSync(process.env.E2E_REPORT, JSON.stringify({ verdict, stalls, waits, steal_ms: steal, dropouts: mRx.drops, seconds: SECONDS, elapsed, tone_db: mSrc.rmsDb(0), received_db: mRx.rmsDb(0), lost, tx: txEnd, rx: rxEnd, every_10s: seconds }, null, 2));
if (verdict === 'not measured') {
  console.log(`○ not measured: the machine stalled for ${worst} ms (the transmitter holds ${STALL_MS} ms); this run says nothing about the Tap, run it again`);
  await bail(3);
}
console.log(verdict === 'failed' ? `✘ ${failed} check(s) failed` : `✔ end to end: ${elapsed.toFixed(0)} s, tone → AES67 → receiver → M462 → level`);
if (verdict === 'failed') await bail(1);
await cleanup();
process.exit(0);
