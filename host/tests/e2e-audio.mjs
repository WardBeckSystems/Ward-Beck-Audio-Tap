#!/usr/bin/env node
// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
/**
 * e2e-audio.mjs: one signal through the whole Tap, end to end, measured at both ends.
 *
 *   POD-33 1 kilohertz tone flow (wbs-flow-ref-tone, MXL (Media eXchange Layer))
 *     → AES67 (Audio Engineering Society standard 67) transmitter (L24 / 48 kilohertz / 1 millisecond RTP (Real-time
 *       Transport Protocol), multicast, host only: TTL (time to live) 0)
 *     → network receiver (apps/receivers, slot "network", joined to that group)
 *     → M462 insert in the receiver's path (apps/inserts, the Plugin-Core DSP (Digital Signal Processing))
 *     → the receiver's MXL flow (wbs-network-rx), read back as PCM (Pulse-Code Modulation)
 *
 * Passes when, for the whole run:
 *   - the received 1 kilohertz level is within 0.1 decibels of the tone flow's own level (both read as PCM through
 *     /api/mxl/flow/<id>/pcm), on every channel;
 *   - there are no dropouts: no 10 millisecond block of the received audio more than 1 decibel below the level, the
 *     received frames keep up with the clock (≥ 99.5 % of wall time × 48 kilohertz), the receiver counts no lost
 *     packets and the transmitter no underruns in the measured window.
 *
 * The machine is watched too (Tap #48): on each CPU (Central Processing Unit) a plain process outside the Tap sleeps 5
 * milliseconds again and again and notes when it wakes late. The transmitter holds 40 milliseconds of audio, so when
 * the machine itself stands still for longer, a dropout says nothing about the Tap. Such a run is "not measured": not
 * passed, not failed (exit 3), run it again. A dropout that no stall of the machine explains is the Tap's, and the
 * test fails.
 *
 * The Tap runs beside anything else: dry run (no system audio touched), its own port, shared-memory folder, state and
 * log folder, no panel ports, NMOS (Networked Media Open Specifications) nodes on free ports; AES67 is host-only
 * (WBS_AES67_TTL=0: nothing leaves the machine), on its own group `239.199.77.x` port 5977 (WBS_AES67_NET /
 * WBS_AES67_PORT, away from the plant's `239.69.*:5004`), without SAP (Session Announcement Protocol, WBS_AES67_SAP=0)
 * and without Bonjour (dry run), so a live Tap on this machine never sees it.
 *
 * Reads:   the Tap binary (argument 1, default target/release/ward-beck-audio-tap)
 * Writes:  a temporary folder (shared memory, state, log), removed at the end (kept with E2E_KEEP=1); e2e-audio.json
 *          beside it with every second's levels when E2E_REPORT=<file> is set
 * Needs:   Node 22+, a host with multicast loopback (any Linux / macOS / Windows machine or CI (continuous integration)
 *          runner)
 * Usage:   node host/tests/e2e-audio.mjs [path/to/ward-beck-audio-tap] [--seconds 600]
 *          E2E_SECONDS=60 node host/tests/e2e-audio.mjs        (CI runs 60 seconds; the 10-minute run is --seconds 600)
 * Exit:    0 when every check passes, 1 when one fails (each check printed ✔ / ✘), 2 when it cannot start, 3 when the
 *          machine stalled: not measured
 */
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync, existsSync, readFileSync, writeFileSync, writeSync } from 'node:fs';
import { createServer, request } from 'node:http';
import { cpus, tmpdir } from 'node:os';
import { join } from 'node:path';
import { tapPortEnvironment } from './test-tap-ports.mjs';

const commandArguments = process.argv.slice(2);

// The watch of one CPU (this file again, started below): it writes a line `{at, late, queued}` for each sleep that
// ended 20 milliseconds late or more. `late` is the machine's part: the time that this process stood ready behind
// other work on the CPU (`queued`, the kernel's count in /proc/self/schedstat) is taken off, because in CI that other
// work is the Tap itself, and a Tap that fills the machine must not be excused by it.
const NOTED_MILLISECONDS = 20;   // a stall worth a line; it explains a dropout at the same moment
if (commandArguments[0] === '--stall-watch') {
  const cell = new Int32Array(new SharedArrayBuffer(4));
  const queuedMilliseconds = () => { try { return Number(readFileSync('/proc/self/schedstat', 'utf8').split(' ')[1]) / 1e6; } catch { return 0; } };
  for (;;) {
    const queuedBefore = queuedMilliseconds(), sleepStart = performance.now();
    Atomics.wait(cell, 0, 0, 5);
    const over = performance.now() - sleepStart - 5;
    if (over < NOTED_MILLISECONDS) continue;
    const queued = Math.min(over, queuedMilliseconds() - queuedBefore);
    writeSync(1, `${JSON.stringify({ at: Date.now(), late: Math.round(over - queued), queued: Math.round(queued) })}\n`);
  }
}
const flag = (name) => { const position = commandArguments.indexOf(name); return position >= 0 ? commandArguments.splice(position, 2)[1] : undefined; };
const SECONDS = Number(flag('--seconds') || process.env.E2E_SECONDS || 600);
const tapBinary = commandArguments[0] || (process.platform === 'win32' ? 'target/release/ward-beck-audio-tap.exe' : 'target/release/ward-beck-audio-tap');
if (!existsSync(tapBinary)) { console.error(`no Tap binary at ${tapBinary} (cargo build --release)`); process.exit(2); }

const TOLERANCE_DECIBELS = 0.1;      // received level versus the tone flow's
const DROPOUT_DECIBELS = 1.0;        // a 10 millisecond block this far under the level is a dropout
const BLOCK = 480;                   // 10 milliseconds at 48 kilohertz
const STALL_MILLISECONDS = 40;       // the transmitter's pre-roll (PREROLL_FRAMES, apps/aes67): a longer stall is past its margin
const SETTLE_MILLISECONDS = 3000;    // the receiver's jitter buffer fills, the insert's state settles
const SOURCE = 'wbs-flow-ref-tone';
const RECEIVER_FLOW = 'wbs-network-rx';
const NETWORK_PREFIX = process.env.E2E_NET || '239.199.77';   // two runs side by side: E2E_NET=239.199.78
const AES67_PORT = 5977;

const temporaryFolder = mkdtempSync(join(tmpdir(), 'wbs-e2e-'));
const logFile = join(temporaryFolder, 'tap.log');
let failed = 0;
const check = (ok, what, detail = '') => { console.log(`${ok ? '✔' : '✘'} ${what}${detail ? `  (${detail})` : ''}`); if (!ok) failed++; return ok; };
// a check of the unbroken audio: the one thing that a stall of the machine can fail without the Tap
let broken = 0;
const unbroken = (ok, what, detail) => { if (!check(ok, what, detail)) broken++; };
const sleep = (milliseconds) => new Promise((wake) => setTimeout(wake, milliseconds));
const freePort = () => new Promise((answer) => { const server = createServer(); server.listen(0, '127.0.0.1', () => { const assignedPort = server.address().port; server.close(() => answer(assignedPort)); }); });
const decibels = (amplitude) => (amplitude > 0 ? 20 * Math.log10(amplitude) : -Infinity);

/** One HTTP (Hypertext Transfer Protocol) request: `{status, headers, body (Buffer)}`. */
function http(port, method, path, json) {
  const body = json === undefined ? '' : JSON.stringify(json);
  return new Promise((answer) => {
    const outgoing = request({ host: '127.0.0.1', port, method, path, headers: { 'Content-Type': 'application/json', 'Content-Length': Buffer.byteLength(body) } }, (response) => {
      const parts = []; response.on('data', (chunk) => parts.push(chunk)); response.on('end', () => answer({ status: response.statusCode, headers: response.headers, body: Buffer.concat(parts) }));
    });
    outgoing.on('error', (requestError) => answer({ status: 0, headers: {}, body: Buffer.from(String(requestError)) }));
    outgoing.setTimeout(10000, () => outgoing.destroy(new Error('timeout')));
    outgoing.end(body);
  });
}
const getJson = async (port, path) => { const reply = await http(port, 'GET', path); try { return JSON.parse(reply.body); } catch { return null; } };
const postJson = async (port, path, payload) => { const reply = await http(port, 'POST', path, payload); let parsed = null; try { parsed = JSON.parse(reply.body); } catch {} return { status: reply.status, json: parsed, text: reply.body.toString() }; };

/** Follows one flow's PCM (/api/mxl/flow/<id>/pcm): planar 32-bit float, little-endian, cursor in `X-Cursor`. */
class Follower {
  constructor(port, flow) { this.port = port; this.flow = flow; this.cursor = -1; this.frames = 0; this.channels = 0; }
  async poll() {
    const reply = await http(this.port, 'GET', `/api/mxl/flow/${this.flow}/pcm?since=${this.cursor}&max=24000`);
    if (reply.status !== 200) return null;
    this.cursor = Number(reply.headers['x-cursor']);
    const channelCount = Number(reply.headers['x-channels']); const frameCount = Number(reply.headers['x-frames']);
    this.channels = channelCount;
    if (!frameCount) return [];
    this.frames += frameCount;
    const samples = new Float32Array(reply.body.buffer.slice(reply.body.byteOffset, reply.body.byteOffset + channelCount * frameCount * 4));
    return Array.from({ length: channelCount }, (_, channelIndex) => samples.subarray(channelIndex * frameCount, (channelIndex + 1) * frameCount));
  }
}

/** Per channel: running sum of squares (whole run) and the quietest 10 millisecond block. */
class Meter {
  constructor() { this.sum = []; this.counts = []; this.carry = []; this.minimumBlock = []; this.blocks = 0; this.drops = []; }
  push(channels, counting = true) {
    channels.forEach((samples, channelIndex) => {
      this.sum[channelIndex] ??= 0; this.counts[channelIndex] ??= 0; this.carry[channelIndex] ??= []; this.minimumBlock[channelIndex] ??= Infinity;
      if (!counting) return;
      for (const sample of samples) { this.sum[channelIndex] += sample * sample; this.counts[channelIndex]++; }
      const carried = this.carry[channelIndex]; for (const sample of samples) carried.push(sample);
      while (carried.length >= BLOCK) {
        let sumOfSquares = 0; for (let sampleIndex = 0; sampleIndex < BLOCK; sampleIndex++) sumOfSquares += carried[sampleIndex] * carried[sampleIndex];
        carried.splice(0, BLOCK);
        this.minimumBlock[channelIndex] = Math.min(this.minimumBlock[channelIndex], Math.sqrt(sumOfSquares / BLOCK));
        // a block well under the level so far (after the first second): when, for the report
        if (channelIndex === 0 && this.blocks > 100 && decibels(Math.sqrt(sumOfSquares / BLOCK)) < this.rmsDecibels(0) - DROPOUT_DECIBELS && this.drops.length < 5000) {
          this.drops.push({ at_s: +(this.blocks * BLOCK / 48000).toFixed(2), db: +decibels(Math.sqrt(sumOfSquares / BLOCK)).toFixed(2), wall: new Date().toISOString() });
        }
        if (channelIndex === 0) this.blocks++;
      }
    });
  }
  rmsDecibels(channelIndex) { return decibels(Math.sqrt(this.sum[channelIndex] / Math.max(1, this.counts[channelIndex]))); }
  minimumDecibels(channelIndex) { return decibels(this.minimumBlock[channelIndex]); }
}

/** The stall watch: one plain process on each CPU (Linux: pinned with taskset). `{cpu, at (milliseconds, its end),
 *  late, queued}`: `stalls` the machine stood still, `waits` the CPU was only busy. */
const stalls = [], waits = [];
const watchers = [];
function watchMachine() {
  const self = [process.execPath, process.argv[1], '--stall-watch'];
  cpus().forEach((_, cpu) => {
    const commandLine = process.platform === 'linux' ? ['taskset', '-c', String(cpu), ...self] : self;
    const watcher = spawn(commandLine[0], commandLine.slice(1), { stdio: ['ignore', 'pipe', 'ignore'] });
    let rest = '';
    watcher.on('error', () => {});
    watcher.stdout.on('data', (chunk) => {
      const lines = (rest + chunk).split('\n'); rest = lines.pop();
      for (const line of lines) { const stall = { cpu, ...JSON.parse(line) }; (stall.late >= NOTED_MILLISECONDS ? stalls : waits).push(stall); }
    });
    watchers.push(watcher);
  });
}
/** The time that the hypervisor took from this machine so far, milliseconds over all CPUs (Linux /proc/stat
 *  "steal"), or null. */
const stealMilliseconds = () => { try { return Number(readFileSync('/proc/stat', 'utf8').split('\n')[0].split(/\s+/)[8]) * 10; } catch { return null; } };

let tap;
function cleanup() {
  for (const watcher of watchers) try { watcher.kill('SIGKILL'); } catch {}
  try { tap?.kill('SIGINT'); } catch {}
  return new Promise((done) => setTimeout(() => { try { tap?.kill('SIGKILL'); } catch {} if (process.env.E2E_KEEP) console.log(`kept ${temporaryFolder}`); else try { rmSync(temporaryFolder, { recursive: true, force: true }); } catch {} done(); }, 1500));
}
const bail = async (code) => { console.log(`--- Tap log (last 40 lines) ---\n${existsSync(logFile) ? readFileSync(logFile, 'utf8').split('\n').slice(-40).join('\n') : '(none)'}`); await cleanup(); process.exit(code); };
process.on('SIGINT', () => bail(1));

const port = await freePort();
// every control port free (Ember+, NMOS, ST 2138, RPC (Remote Procedure Call), OSC (Open Sound Control), SNMP (Simple
// Network Management Protocol) and the rest: Tap #69), so the live Tap keeps its own
const ports = await tapPortEnvironment();
tap = spawn(tapBinary, ['--no-browser'], {
  env: {
    ...process.env, ...ports, WBS_PORT: String(port), WBS_SHM_BASE: join(temporaryFolder, 'shm'), WBS_DRY_RUN: '1', WBS_NO_BROWSER: '1',
    WBS_PANEL_PORTS: '0', WBS_LOG_FILE: logFile,
    // the default profile is listen: this test transmits, so it asks for the full profile
    WBS_PROFILE: 'full',
    WBS_LOGIC_FILE: join(temporaryFolder, 'logic.json'), XDG_STATE_HOME: join(temporaryFolder, 'state'),
    WBS_AES67_TTL: '0', WBS_AES67_NET: NETWORK_PREFIX, WBS_AES67_PORT: String(AES67_PORT), WBS_AES67_SAP: '0',
    // The reference tone is a test transmitter: TEST MODE holds it (Tap #10), so the test Tap runs with TEST MODE on
    // and its own tap.json (the runner's settings file is neither read nor written).
    WBS_TEST_MODE: '1', WBS_CONFIG: join(temporaryFolder, 'tap.json'),
  },
  stdio: ['ignore', 'ignore', 'ignore'],
});
let up = false;
for (let attempt = 0; attempt < 90 && !up; attempt++) { up = (await http(port, 'GET', '/api/status')).status === 200; if (!up) await sleep(1000); }
if (!check(up, `Tap answers on :${port} (pid ${tap.pid})`)) await bail(2);

// ── the chain ────────────────────────────────────────────────────────────────────────────────────────────────────────
watchMachine();
await sleep(1000);
stalls.length = waits.length = 0;             // the watchers' own start
const stealAtStart = stealMilliseconds();
let reply = await postJson(port, '/api/aes67', { flow_id: SOURCE, enabled: true });
const transmitter = reply.json?.transmitters?.find((candidate) => candidate.flow_id === SOURCE);
if (!check(reply.status === 200 && transmitter?.running, `AES67 TX ${SOURCE} running`, transmitter ? `${transmitter.multicast_ip}:${transmitter.port}, ${transmitter.channels} ch, ttl ${transmitter.ttl}` : reply.text.slice(0, 200))) await bail(1);
check(transmitter.multicast_ip.startsWith(`${NETWORK_PREFIX}.`) && transmitter.port === AES67_PORT && transmitter.ttl === 0, `TX on its own host-only group ${NETWORK_PREFIX}.x:${AES67_PORT}, TTL 0`);

reply = await postJson(port, '/api/inserts', { slot: 'network', add: 'M462' });
const chain = reply.json?.slots?.network ?? reply.json?.chains?.network ?? reply.json?.network;
check(reply.status === 200, 'M462 inserted in the network receiver', JSON.stringify(chain ?? reply.json ?? reply.text).slice(0, 160));

reply = await postJson(port, '/api/receiver', { slot: 'network', kind: 'aoip', ref: transmitter.sdp, label: 'e2e' });
check(reply.status === 200, 'network receiver set to the TX\'s SDP', reply.status === 200 ? '' : reply.text.slice(0, 200));

const sourceFollower = new Follower(port, SOURCE);
const receiverFollower = new Follower(port, RECEIVER_FLOW);
await sourceFollower.poll(); await receiverFollower.poll();
const deadline = Date.now() + 15000;
let heard = false;
while (!heard && Date.now() < deadline) { await sleep(250); const received = await receiverFollower.poll(); heard = !!received && received.length > 0 && received[0].length > 0 && received[0].some((sample) => Math.abs(sample) > 1e-4); }
if (!check(heard, 'receiver hears the tone')) await bail(1);

// ── the run ──────────────────────────────────────────────────────────────────────────────────────────────────────────
await sleep(SETTLE_MILLISECONDS);
await sourceFollower.poll(); await receiverFollower.poll();
sourceFollower.frames = 0; receiverFollower.frames = 0;
const sourceMeter = new Meter(); const receiverMeter = new Meter();
const receiverAtStart = (await getJson(port, '/api/receiver'))?.network?.point ?? {};
const lostAtStart = Number(receiverAtStart.lost_packets ?? 0);
// the transmitter's underruns counted from here, as the receiver's lost packets are: a transmitter that starts before
// its tone writer has filled its 40 milliseconds counts a few underruns at boot (CI 2026-12-18: 173 before the 20
// second line, while the received tone had no 10 millisecond block down in the whole window). Those are shown, not
// judged; the window's own must be 0.
const transmitterAtStart = (await getJson(port, '/api/aes67'))?.transmitters?.find((candidate) => candidate.flow_id === SOURCE) ?? {};
const underrunsAtStart = Number(transmitterAtStart.underruns ?? 0);
const runStart = Date.now();
const seconds = [];
let lastReport = runStart;
let transmitterUnderruns = '?';
console.log(`… ${SECONDS} s of tone through the chain`);
while (Date.now() - runStart < SECONDS * 1000) {
  await sleep(100);
  const sourceChunk = await sourceFollower.poll(); if (sourceChunk) sourceMeter.push(sourceChunk);
  const receiverChunk = await receiverFollower.poll(); if (receiverChunk) receiverMeter.push(receiverChunk);
  if (Date.now() - lastReport >= 10000) {
    lastReport = Date.now();
    // the transmitter's counters asked on the side (GET /api/aes67 can take a second): the PCM polling never waits
    // for it
    getJson(port, '/api/aes67').then((transmitters) => { transmitterUnderruns = transmitters?.transmitters?.find((candidate) => candidate.flow_id === SOURCE)?.underruns ?? transmitterUnderruns; });
    const line = { t: Math.round((lastReport - runStart) / 1000), src: sourceMeter.rmsDecibels(0), rx: receiverMeter.rmsDecibels(0), src_min_block: sourceMeter.minimumDecibels(0), rx_min_block: receiverMeter.minimumDecibels(0), rx_frames: receiverFollower.frames, tx_underruns: transmitterUnderruns };
    seconds.push(line);
    console.log(`  ${String(line.t).padStart(4)} s  tone ${line.src.toFixed(3)} dBFS  received ${line.rx.toFixed(3)} dBFS  quietest 10 ms ${line.rx_min_block.toFixed(3)} dBFS (tone's ${line.src_min_block.toFixed(3)})  TX underruns ${line.tx_underruns}`);
  }
}
const elapsed = (Date.now() - runStart) / 1000;
const steal = stealMilliseconds() - stealAtStart;
const watched = watchers.filter((watcher) => watcher.pid && watcher.exitCode === null && watcher.signalCode === null).length;
const receiverAtEnd = (await getJson(port, '/api/receiver'))?.network?.point ?? {};
const transmitterAtEnd = (await getJson(port, '/api/aes67'))?.transmitters?.find((candidate) => candidate.flow_id === SOURCE) ?? {};

// ── the verdict ──────────────────────────────────────────────────────────────────────────────────────────────────────
const channelCount = Math.min(sourceMeter.sum.length, receiverMeter.sum.length);
check(channelCount > 0, `${channelCount} channel(s) measured at both ends`);
for (let channelIndex = 0; channelIndex < channelCount; channelIndex++) {
  const toneLevel = sourceMeter.rmsDecibels(channelIndex); const receivedLevel = receiverMeter.rmsDecibels(channelIndex); const difference = receivedLevel - toneLevel;
  check(Number.isFinite(difference) && Math.abs(difference) <= TOLERANCE_DECIBELS, `ch ${channelIndex + 1}: received level within ${TOLERANCE_DECIBELS} dB of the tone`, `tone ${toneLevel.toFixed(3)}, received ${receivedLevel.toFixed(3)}, Δ ${difference.toFixed(3)} dB`);
  unbroken(receiverMeter.minimumDecibels(channelIndex) >= receivedLevel - DROPOUT_DECIBELS, `ch ${channelIndex + 1}: no dropouts (no 10 ms block over ${DROPOUT_DECIBELS} dB down)`, `quietest ${receiverMeter.minimumDecibels(channelIndex).toFixed(3)} dBFS over ${receiverMeter.blocks} blocks`);
}
if (receiverMeter.drops.length) console.log(`  received dropouts (first 20 of ${receiverMeter.drops.length}): ${receiverMeter.drops.slice(0, 20).map((drop) => `${drop.wall} (${drop.at_s} s, ${drop.db} dBFS)`).join(', ')}`);
if (sourceMeter.drops.length) console.log(`  dropouts in the tone flow itself (first 20 of ${sourceMeter.drops.length}): ${sourceMeter.drops.slice(0, 20).map((drop) => `${drop.wall} (${drop.at_s} s, ${drop.db} dBFS)`).join(', ')}`);
unbroken(sourceMeter.minimumDecibels(0) >= sourceMeter.rmsDecibels(0) - DROPOUT_DECIBELS, 'the tone flow itself has no gaps', `quietest ${sourceMeter.minimumDecibels(0).toFixed(3)} dBFS`);
const want = elapsed * 48000;
unbroken(receiverFollower.frames >= want * 0.995, 'received frames keep up with the clock', `${receiverFollower.frames} of ${Math.round(want)} (${(100 * receiverFollower.frames / want).toFixed(2)} %)`);
const lost = Number(receiverAtEnd.lost_packets ?? 0) - lostAtStart;
check(receiverAtEnd.packets !== undefined && transmitterAtEnd.packets !== undefined, 'the receiver and the transmitter gave their counters');
unbroken(lost === 0, 'receiver lost no packets', `lost ${lost}, packets ${receiverAtEnd.packets}`);
if (underrunsAtStart) console.log(`  transmitter underruns before the measured window (its start): ${underrunsAtStart}`);
unbroken(transmitterAtStart.underruns !== undefined && Number(transmitterAtEnd.underruns ?? 0) - underrunsAtStart === 0, 'transmitter had no underruns in the measured window', `underruns ${Number(transmitterAtEnd.underruns ?? 0) - underrunsAtStart} (${transmitterAtEnd.underruns} since its start), packets ${transmitterAtEnd.packets}`);

// the M462 is really in the path: its mid band +6 decibels at 1.2 kilohertz lifts the received 1 kilohertz tone (the
// tone itself not)
reply = await postJson(port, '/api/inserts', { slot: 'network', index: 0, settings: { mf_gain_db: 6 } });
await sleep(2000); await sourceFollower.poll(); await receiverFollower.poll();
const liftReceiverMeter = new Meter(); const liftSourceMeter = new Meter();
for (let attempt = 0; attempt < 10; attempt++) { await sleep(100); const sourceChunk = await sourceFollower.poll(); if (sourceChunk) liftSourceMeter.push(sourceChunk); const receiverChunk = await receiverFollower.poll(); if (receiverChunk) liftReceiverMeter.push(receiverChunk); }
const rise = liftReceiverMeter.rmsDecibels(0) - liftSourceMeter.rmsDecibels(0);
check(reply.status === 200 && rise > 1, 'M462 is in the path: mid band +6 dB lifts the received tone', `+${rise.toFixed(2)} dB`);
check(tap.exitCode === null, 'Tap still running');

// ── the machine (Tap #48) ────────────────────────────────────────────────────────────────────────────────────────────
// A dropout is read up to 100 milliseconds after the receiver played it, and the stall before it ended just before: 1
// second is ample.
check(watched === watchers.length && watched > 0, 'the machine was watched for the whole run', `${watched} of ${watchers.length} CPUs`);
const worst = stalls.reduce((most, stall) => Math.max(most, stall.late), 0);
const explained = (drop) => stalls.some((stall) => stall.at <= Date.parse(drop.wall) + 100 && stall.at >= Date.parse(drop.wall) - 1000);
const alone = [...receiverMeter.drops, ...sourceMeter.drops].filter((drop) => !explained(drop));
console.log(`  machine: ${stalls.length} stall(s) of ${NOTED_MILLISECONDS} ms or more, worst ${worst} ms; ${waits.length} wait(s) behind other work on a busy CPU, worst ${waits.reduce((most, wait) => Math.max(most, wait.queued), 0)} ms${Number.isFinite(steal) ? `; the hypervisor took ${steal} ms of CPU time` : ''}`);
for (const stall of stalls.slice(0, 40)) console.log(`    ${new Date(stall.at).toISOString()} (${((stall.at - runStart) / 1000).toFixed(2)} s) CPU ${stall.cpu}: stood still ${stall.late} ms`);
if (alone.length) console.log(`  ${alone.length} dropout(s) with no stall of the machine beside them, first ${alone[0].wall}: the Tap's own`);
// failed for another reason, or the audio broke and the machine does not explain all of it → failed (1);
// else the machine stalled past the transmitter's margin, or explains each dropout → not measured (3)
const stalled = worst >= STALL_MILLISECONDS || (broken > 0 && stalls.length > 0 && receiverMeter.drops.length > 0);
const verdict = failed > broken || alone.length || (broken && !stalled) ? 'failed' : stalled ? 'not measured' : 'passed';

if (process.env.E2E_REPORT) writeFileSync(process.env.E2E_REPORT, JSON.stringify({ verdict, stalls, waits, steal_ms: steal, dropouts: receiverMeter.drops, seconds: SECONDS, elapsed, tone_db: sourceMeter.rmsDecibels(0), received_db: receiverMeter.rmsDecibels(0), lost, tx: transmitterAtEnd, rx: receiverAtEnd, every_10s: seconds }, null, 2));
if (verdict === 'not measured') {
  console.log(`○ not measured: the machine stalled for ${worst} ms (the transmitter holds ${STALL_MILLISECONDS} ms); this run says nothing about the Tap, run it again`);
  await bail(3);
}
console.log(verdict === 'failed' ? `✘ ${failed} check(s) failed` : `✔ end to end: ${elapsed.toFixed(0)} s, tone → AES67 → receiver → M462 → level`);
if (verdict === 'failed') await bail(1);
await cleanup();
process.exit(0);
