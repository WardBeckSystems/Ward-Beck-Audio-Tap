#!/usr/bin/env node
// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
/**
 * system-audio.mjs: real audio through the operating system's sound server and the Tap, played, recorded and measured.
 *
 * Where e2e-audio.mjs keeps to the Tap's own shared memory and network (a dry run), this one passes sound through
 * PipeWire itself, the way a sound card's and a player's would go. Two paths, one after the other:
 *
 *   A  a sound card in → the Tap's crosspoint → a sound card out
 *        this test (1 kilohertz left, 1.5 kilohertz right, -20 dBFS, float) → pacat → systest_play (null sink) →
 *        systest_mic, a capture source on its monitor (module-remap-source: the "sound card input"); played only once
 *        the Tap has built its graph (it moves every player when it does), and checked to stay there
 *        → the Tap's crosspoint POST /api/hw `{source: systest_mic, sink: systest_spk, on: true}`: a real PipeWire
 *          loopback the Tap makes (apps/hardware)
 *        → systest_spk (null sink: the "sound card output") → parec on its monitor, every sample kept
 *      and the Tap's own test point (POST /api/testpoint `{kind: pw}`) clipped on systest_mic: what the Tap hears.
 *   B  a player → the Tap → its speakers bus
 *        pacat plays (440 hertz left, 660 hertz right) to the default sink; the Tap takes every player into its input
 *        bus (wbs_input_bus, "apps play here") → its insert bus → wbs_hw1 (`HW 1 Speakers`) → parec on its monitor.
 *
 * Passes when, on each path:
 *   - each channel arrives at the level sent (±0.1 decibels), on the right side (the other side's tone ≥ 60 decibels
 *     down), clean (residual after the tone ≥ 80 decibels down) and unbroken (no 10 millisecond block more than 1
 *     decibel under the level; the frames recorded keep up with the clock);
 *   - A: the Tap's test point reads the input: running, taking packets, its meters (/api/mxl/rings) within 1 decibel
 *     of the level sent;
 *   - A: the Tap's crosspoint is what carries it: switched off the recording falls silent (≤ -90 dBFS), switched on
 *     the tone comes back;
 *   - B: the player's stream is in the Tap's input bus.
 *
 * Nothing touches this computer's own sound or network: the test runs in a user + network namespace of its own
 * (unshare -r -n -p -f --mount-proc: no network but its own loopback, so nothing the Tap announces leaves it) with a
 * private D-Bus (dbus-run-session) and a private PipeWire, wireplumber (sound card, Bluetooth and camera monitors off:
 * no device is opened) and pipewire-pulse in a folder of its own, at a fixed 4096-frame quantum (SYSTEST_QUANTUM):
 * without real-time scheduling a small one loses cycles on a busy machine, and a lost cycle is lost audio. The Tap
 * there is a real one (not a dry run: it changes that private graph), on its own port, shared memory, state and log.
 *
 * Reads:   the Tap binary (argument 1, default target/release/ward-beck-audio-tap)
 * Writes:  a temporary folder (runtime, configuration, shared memory, state, logs, the recording), removed at the end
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

const commandArguments = process.argv.slice(2);
const flag = (name) => { const position = commandArguments.indexOf(name); return position >= 0 ? commandArguments.splice(position, 2)[1] : undefined; };
const SECONDS = Number(flag('--seconds') || process.env.SYSTEST_SECONDS || 30);
const tapBinary = resolve(commandArguments[0] || 'target/release/ward-beck-audio-tap');

// ── outside: into a namespace of its own, with a private D-Bus ──
if (!process.env.SYSTEST_INNER) {
  if (process.platform !== 'linux') { console.error('system-audio: Linux only (PipeWire)'); process.exit(2); }
  if (!existsSync(tapBinary)) { console.error(`no Tap binary at ${tapBinary} (cargo build --release)`); process.exit(2); }
  for (const program of ['unshare', 'dbus-run-session', 'pipewire', 'pipewire-pulse', 'wireplumber', 'pactl', 'pacat', 'parec', 'pw-dump', 'ip']) {
    if (spawnSync('sh', ['-c', `command -v ${program}`]).status !== 0) { console.error(`system-audio: needs ${program}`); process.exit(2); }
  }
  const namespaceRun = spawnSync('unshare', ['-r', '-n', '-p', '-f', '--mount-proc', '--kill-child', 'dbus-run-session', '--', process.execPath, process.argv[1], tapBinary, '--seconds', String(SECONDS)],
    { stdio: 'inherit', env: { ...process.env, SYSTEST_INNER: '1', DBUS_SYSTEM_BUS_ADDRESS: 'unix:path=/nonexistent' } });
  process.exit(namespaceRun.status ?? 2);
}

// ── inside ──
const RATE = 48000;
const LEVEL_DECIBELS = -20;                   // each tone's peak, dBFS
const CARD_FREQUENCIES = [1000, 1500];        // path A: left, right
const PLAYER_FREQUENCIES = [440, 660];        // path B: left, right
const TOLERANCE_DECIBELS = 0.1, DROPOUT_DECIBELS = 1.0, CROSSTALK_DECIBELS = -60, RESIDUAL_DECIBELS = -80, SILENT_DECIBELS = -90;
const BLOCK = 480;                            // 10 milliseconds
const SETTLE_SECONDS = 1.0;

const temporaryFolder = mkdtempSync(join(tmpdir(), 'wbs-systest-'));
const runtimeFolder = join(temporaryFolder, 'run'), configurationFolder = join(temporaryFolder, 'cfg'), homeFolder = join(temporaryFolder, 'home');
for (const folder of [runtimeFolder, join(configurationFolder, 'pipewire/pipewire.conf.d'), join(configurationFolder, 'wireplumber/main.lua.d'), join(configurationFolder, 'wireplumber/bluetooth.lua.d'), homeFolder, join(temporaryFolder, 'shm'), join(temporaryFolder, 'state')]) mkdirSync(folder, { recursive: true });
chmodSync(runtimeFolder, 0o700);
// a large quantum (85 milliseconds a cycle): the private graph runs from a timer, without real-time scheduling, so
// fewer wake-ups keep it on time on a loaded machine (a lost cycle is lost audio)
const QUANTUM = Number(process.env.SYSTEST_QUANTUM || 4096);
writeFileSync(join(configurationFolder, 'pipewire/pipewire.conf.d/60-systest.conf'),
  `context.properties = {\n  default.clock.rate = ${RATE}\n  default.clock.quantum = ${QUANTUM}\n  default.clock.min-quantum = ${QUANTUM}\n  default.clock.max-quantum = ${QUANTUM}\n}\n`);
// wireplumber before 0.4.11 does not merge a user's main.lua.d / bluetooth.lua.d with the system's: the first found
// is the whole of it (two override files alone = no functions, no monitors, no policy, nothing linked). Copy the
// system's folders in first; newer ones merge, and a file of the same name in the user's folder wins either way.
for (const folderName of ['main.lua.d', 'bluetooth.lua.d']) {
  const from = ['/etc/wireplumber', '/usr/share/wireplumber'].map((base) => join(base, folderName)).find((candidate) => existsSync(candidate));
  if (from) cpSync(from, join(configurationFolder, 'wireplumber', folderName), { recursive: true });
}
writeFileSync(join(configurationFolder, 'wireplumber/main.lua.d/60-systest.lua'), 'alsa_monitor.enabled = false\nv4l2_monitor.enabled = false\nlibcamera_monitor.enabled = false\n');
writeFileSync(join(configurationFolder, 'wireplumber/bluetooth.lua.d/60-systest.lua'), 'bluez_monitor.enabled = false\nbluez_midi_monitor.enabled = false\n');
const soundEnvironment = { ...process.env, XDG_RUNTIME_DIR: runtimeFolder, PIPEWIRE_RUNTIME_DIR: runtimeFolder, XDG_CONFIG_HOME: configurationFolder, HOME: homeFolder };
delete soundEnvironment.PULSE_SERVER; delete soundEnvironment.PIPEWIRE_REMOTE; delete soundEnvironment.SYSTEST_INNER;

let failed = 0;
const check = (ok, what, detail = '') => { console.log(`${ok ? '✔' : '✘'} ${what}${detail ? `  (${detail})` : ''}`); if (!ok) failed++; return ok; };
const sleep = (milliseconds) => new Promise((wake) => setTimeout(wake, milliseconds));
const decibels = (amplitude) => (amplitude > 0 ? 20 * Math.log10(amplitude) : -Infinity);
const twoDecimals = (number) => (Number.isFinite(number) ? number.toFixed(2) : String(number));
const children = [];
let tapProcess = null;
const start = (command, argumentList, options = {}) => { const child = spawn(command, argumentList, { env: soundEnvironment, stdio: ['ignore', 'ignore', 'ignore'], ...options }); children.push(child); return child; };
// maxBuffer: pw-dump of the Tap's graph is over 1.5 megabytes, and spawnSync cuts at 1 megabyte (the whole answer was
// lost, Tap #55)
const sh = (command, argumentList) => spawnSync(command, argumentList, { env: soundEnvironment, encoding: 'utf8', maxBuffer: 256 << 20 });
async function cleanup() {
  for (const child of children.reverse()) { try { child.kill(child === tapProcess ? 'SIGINT' : 'SIGTERM'); } catch { /* gone */ } }
  if (tapProcess && tapProcess.exitCode === null) await Promise.race([new Promise((exited) => tapProcess.once('exit', exited)), sleep(5000)]);
  if (!process.env.SYSTEST_KEEP) rmSync(temporaryFolder, { recursive: true, force: true }); else console.log(`kept ${temporaryFolder}`);
}

// the private sound server
sh('ip', ['link', 'set', 'lo', 'up']);
// each server's log in the folder, printed when a check fails
const logOf = (name) => ['ignore', openSync(join(temporaryFolder, `${name}.log`), 'w'), openSync(join(temporaryFolder, `${name}.log`), 'a')];
start('pipewire', [], { stdio: logOf('pipewire') });
await sleep(400);
start('wireplumber', [], { stdio: logOf('wireplumber') });
start('pipewire-pulse', [], { stdio: logOf('pipewire-pulse') });
let up = false;
for (let attempt = 0; attempt < 100 && !up; attempt++) { up = sh('pactl', ['info']).status === 0; if (!up) await sleep(100); }
if (!up) { console.error('system-audio: the private PipeWire did not start'); await cleanup(); process.exit(2); }
check(!/alsa_/.test(sh('pactl', ['list', 'short', 'sinks']).stdout + sh('pactl', ['list', 'short', 'sources']).stdout),
  'the private sound server opened no sound card');
for (const moduleArguments of [['module-null-sink', 'sink_name=systest_play', 'sink_properties=device.description=SYSTEST-PLAY'],
  ['module-remap-source', 'master=systest_play.monitor', 'source_name=systest_mic', 'source_properties=device.description=SYSTEST-MIC'],
  ['module-null-sink', 'sink_name=systest_spk', 'sink_properties=device.description=SYSTEST-SPK']]) {
  if (sh('pactl', ['load-module', ...moduleArguments]).status !== 0) { console.error(`system-audio: pactl load-module ${moduleArguments.join(' ')} failed`); await cleanup(); process.exit(2); }
}

// the Tap, real, in here
const PORT = 18900 + Math.floor(Math.random() * 500);
const TAP = `http://127.0.0.1:${PORT}`;
const tapEnvironment = { ...soundEnvironment, WBS_PORT: String(PORT), WBS_SHM_BASE: join(temporaryFolder, 'shm'), XDG_STATE_HOME: join(temporaryFolder, 'state'), WBS_PANEL_PORTS: '0', WBS_PROFILE: 'full',
  WBS_IS07_PORT: String(PORT + 1), WBS_IS12_PORT: String(PORT + 2), WBS_LOGIC_FILE: join(temporaryFolder, 'logic.json'), WBS_AES67_SAP: '0', WBS_AES67_TTL: '0', WBS_IDLE_SECS: '0' };
const tap = spawn(tapBinary, ['--no-browser'], { env: tapEnvironment, stdio: ['ignore', 'ignore', 'pipe'], cwd: temporaryFolder });
children.push(tap);
tapProcess = tap;
let tapStandardError = '';
tap.stderr.on('data', (chunk) => { tapStandardError = (tapStandardError + chunk).slice(-4000); });

const http = (method, path, body) => new Promise((answer) => {
  const data = body === undefined ? undefined : JSON.stringify(body);
  const outgoing = request(`${TAP}${path}`, { method, headers: data ? { 'Content-Type': 'application/json', 'Content-Length': Buffer.byteLength(data) } : {}, timeout: 5000 }, (response) => {
    let responseText = ''; response.on('data', (chunk) => { responseText += chunk; }); response.on('end', () => { try { answer({ status: response.statusCode, json: JSON.parse(responseText) }); } catch { answer({ status: response.statusCode, json: null }); } });
  });
  outgoing.on('error', () => answer({ status: 0, json: null }));
  outgoing.on('timeout', () => { outgoing.destroy(); answer({ status: 0, json: null }); });
  if (data) outgoing.write(data);
  outgoing.end();
});
let answered = false;
for (let attempt = 0; attempt < 300 && !answered; attempt++) { answered = (await http('GET', '/api/hw')).status === 200; if (!answered) await sleep(100); }
if (!check(answered, 'the Tap answers in the private sound server')) { console.error(tapStandardError); await cleanup(); process.exit(1); }

// the Tap sees the "sound card": systest_mic as an input, systest_spk as an output
let hardware = null;
for (let attempt = 0; attempt < 50; attempt++) {
  hardware = (await http('GET', '/api/hw')).json;
  const names = JSON.stringify(hardware ?? {});
  if (names.includes('systest_mic') && names.includes('systest_spk')) break;
  await sleep(200);
}
const hardwareNames = JSON.stringify(hardware ?? {});
check(hardwareNames.includes('systest_mic') && hardwareNames.includes('systest_spk'), 'the Tap lists systest_mic as an input and systest_spk as an output');

/** A parec recording of `device`, every sample kept, with marks at moments of the test. */
function recorder(device) {
  const recording = { chunks: [], frames: 0, marks: [] };
  const recorderProcess = start('parec', [`--device=${device}`, '--format=float32le', `--rate=${RATE}`, '--channels=2', '--latency-msec=200', '--raw'], { stdio: ['ignore', 'pipe', 'ignore'] });
  recorderProcess.stdout.on('data', (chunk) => { recording.chunks.push(chunk); recording.frames += chunk.length / 8; });
  recording.mark = (what) => recording.marks.push([recording.frames, what, Date.now()]);
  recording.when = (what) => recording.marks.find((mark) => mark[1] === what)?.[2] ?? 0;
  recording.at = (what) => recording.marks.find((mark) => mark[1] === what)?.[0] ?? 0;
  recording.stop = () => recorderProcess.kill('SIGTERM');
  recording.pcm = () => {
    const pcm = Buffer.concat(recording.chunks), frameCount = Math.floor(pcm.length / 8);
    const channels = [new Float64Array(frameCount), new Float64Array(frameCount)];
    for (let frameIndex = 0; frameIndex < frameCount; frameIndex++) { channels[0][frameIndex] = pcm.readFloatLE(frameIndex * 8); channels[1][frameIndex] = pcm.readFloatLE(frameIndex * 8 + 4); }
    return channels;
  };
  return recording;
}
/** A stereo tone (`frequencies`, LEVEL_DECIBELS) of `seconds`, handed to the player whole: the sound server takes it
 *  at its own clock, so the player never runs dry (a tone fed at the wall clock's pace from here glitched before any
 *  Tap). */
function feeder(out, frequencies, seconds) {
  const amplitude = 10 ** (LEVEL_DECIBELS / 20), frameCount = Math.ceil(seconds * RATE);
  const samples = Buffer.alloc(frameCount * 8);
  for (let frameIndex = 0; frameIndex < frameCount; frameIndex++) {
    samples.writeFloatLE(amplitude * Math.sin(2 * Math.PI * frequencies[0] * frameIndex / RATE), frameIndex * 8);
    samples.writeFloatLE(amplitude * Math.sin(2 * Math.PI * frequencies[1] * frameIndex / RATE), frameIndex * 8 + 4);
  }
  out.on('error', () => { /* the player closed */ });
  out.write(samples);
  const startTime = Date.now();
  return { stop: () => out.destroy(), seconds: () => (Date.now() - startTime) / 1000 };
}

/** Least-squares fit of sine + cosine at `frequency` over [startFrame, endFrame): the tone's peak amplitude and the
 *  residual's RMS (Root Mean Square). */
function fit(signal, frequency, startFrame, endFrame) {
  let sineSquares = 0, cosineSquares = 0, sineCosine = 0, signalSine = 0, signalCosine = 0;
  for (let frameIndex = startFrame; frameIndex < endFrame; frameIndex++) {
    const sine = Math.sin(2 * Math.PI * frequency * frameIndex / RATE), cosine = Math.cos(2 * Math.PI * frequency * frameIndex / RATE);
    sineSquares += sine * sine; cosineSquares += cosine * cosine; sineCosine += sine * cosine; signalSine += signal[frameIndex] * sine; signalCosine += signal[frameIndex] * cosine;
  }
  const determinant = sineSquares * cosineSquares - sineCosine * sineCosine;
  const sineAmplitude = (signalSine * cosineSquares - signalCosine * sineCosine) / determinant, cosineAmplitude = (signalCosine * sineSquares - signalSine * sineCosine) / determinant;
  let residualSquares = 0;
  for (let frameIndex = startFrame; frameIndex < endFrame; frameIndex++) {
    const residualSample = signal[frameIndex] - sineAmplitude * Math.sin(2 * Math.PI * frequency * frameIndex / RATE) - cosineAmplitude * Math.cos(2 * Math.PI * frequency * frameIndex / RATE);
    residualSquares += residualSample * residualSample;
  }
  return { amplitude: Math.hypot(sineAmplitude, cosineAmplitude), residual: Math.sqrt(residualSquares / Math.max(1, endFrame - startFrame)) };
}
const rms = (signal, startFrame, endFrame) => { let sumOfSquares = 0; for (let frameIndex = startFrame; frameIndex < endFrame; frameIndex++) sumOfSquares += signal[frameIndex] * signal[frameIndex]; return Math.sqrt(sumOfSquares / Math.max(1, endFrame - startFrame)); };

/** The steady-run checks of one path: level, the other side out, clean, unbroken, keeping up with the clock. */
/** 100 millisecond windows whose own fit leaves a residual more than RESIDUAL_DECIBELS + 20 decibels over the tone (a
 *  jump, a gap). */
function glitches(signal, frequency, startFrame, endFrame) {
  const windowLength = RATE / 10; let count = 0, first = -1;
  for (let windowStart = startFrame; windowStart + windowLength <= endFrame; windowStart += windowLength) {
    const windowFit = fit(signal, frequency, windowStart, windowStart + windowLength);
    if (decibels(windowFit.residual) - decibels(windowFit.amplitude / Math.SQRT2) > RESIDUAL_DECIBELS + 20) { count++; if (first < 0) first = (windowStart - startFrame) / RATE; }
  }
  return { count, first };
}

/** The strongest tones in [startFrame, startFrame + 1 second): [hertz, dBFS] (a 10 hertz scan, for reports). */
function peaksOf(signal, startFrame) {
  const frameCount = Math.min(RATE, signal.length - startFrame), out = [];
  for (let frequency = 20; frequency < 20000; frequency += 10) {
    let real = 0, imaginary = 0;
    for (let frameIndex = 0; frameIndex < frameCount; frameIndex += 1) { const phase = 2 * Math.PI * frequency * frameIndex / RATE; real += signal[startFrame + frameIndex] * Math.cos(phase); imaginary += signal[startFrame + frameIndex] * Math.sin(phase); }
    out.push([frequency, decibels(2 * Math.hypot(real, imaginary) / frameCount)]);
  }
  return out.sort((left, right) => right[1] - left[1]).filter((peak, peakIndex, allPeaks) => !allPeaks.slice(0, peakIndex).some((earlier) => Math.abs(earlier[0] - peak[0]) < 40)).slice(0, 5);
}

function steady(name, recording, frequencies, wall) {
  const channels = recording.pcm();
  const [startFrame, endFrame] = [recording.at('steady'), recording.at('steady-end')];
  if (process.env.SYSTEST_DEBUG) for (const channelIndex of [0, 1]) { const glitchReport = glitches(channels[channelIndex], frequencies[channelIndex], startFrame, endFrame); console.log(`  ${name} ${channelIndex ? 'R' : 'L'}: ${glitchReport.count} glitchy 100 ms windows${glitchReport.first >= 0 ? ` (first at ${glitchReport.first.toFixed(2)} s)` : ''}; strongest: ${peaksOf(channels[channelIndex], startFrame).map(([frequency, level]) => `${frequency} Hz ${twoDecimals(level)}`).join(' · ')}`); }
  check(endFrame - startFrame > RATE * (SECONDS - 1), `${name}: the recording covers the steady run`, `${((endFrame - startFrame) / RATE).toFixed(1)} s`);
  // the frames recorded between the marks against the time between them (a recorder or a path losing audio). parec
  // hands them over in blocks of its 200 millisecond latency, so each count can miss up to one block that is not here
  // yet
  const elapsedSeconds = (recording.when('steady-end') - recording.when('steady')) / 1000;
  check((endFrame - startFrame) >= (0.99 * elapsedSeconds - 0.2) * RATE, `${name}: the recording keeps up with the clock`, `${(endFrame - startFrame)} frames in ${elapsedSeconds.toFixed(2)} s = ${Math.round((endFrame - startFrame) / elapsedSeconds)} /s`);
  for (const channelIndex of [0, 1]) {
    const side = `${name} ${channelIndex ? 'right' : 'left'}`;
    const own = fit(channels[channelIndex], frequencies[channelIndex], startFrame, endFrame), other = fit(channels[channelIndex], frequencies[1 - channelIndex], startFrame, endFrame);
    const level = decibels(own.amplitude);
    check(Math.abs(level - LEVEL_DECIBELS) <= TOLERANCE_DECIBELS, `${side}: ${frequencies[channelIndex]} Hz arrives at the level sent`, `${twoDecimals(level)} dBFS, sent ${LEVEL_DECIBELS}`);
    check(decibels(other.amplitude) - level <= CROSSTALK_DECIBELS, `${side}: the other side's tone stays out`, `${twoDecimals(decibels(other.amplitude) - level)} dB`);
    const clean = decibels(own.residual) - decibels(own.amplitude / Math.SQRT2);
    check(clean <= RESIDUAL_DECIBELS, `${side}: clean (residual after the tone)`, `${twoDecimals(clean)} dB`);
    const want = Math.max(own.amplitude / Math.SQRT2, 1e-9);
    let worst = 0, drops = 0, firstDrop = -1;
    for (let blockStart = startFrame; blockStart + BLOCK <= endFrame; blockStart += BLOCK) {
      const blockLevel = decibels(rms(channels[channelIndex], blockStart, blockStart + BLOCK)) - decibels(want);
      if (blockLevel < worst) worst = blockLevel;
      if (blockLevel < -DROPOUT_DECIBELS) { drops++; if (firstDrop < 0) firstDrop = (blockStart - startFrame) / RATE; }
    }
    check(drops === 0, `${side}: no dropouts over ${SECONDS} s`, drops ? `${drops} blocks, first at ${firstDrop.toFixed(2)} s, worst ${twoDecimals(worst)} dB` : `worst 10 ms block ${twoDecimals(worst)} dB`);
  }
  return channels;
}

// the Tap builds its graph after it answers (its buses, then every player moved to its input bus): wait for it to
// settle, so the test's own player is not moved away from systest_play
const graph = () => sh('pactl', ['list', 'short', 'modules']).stdout.split('\n').filter((line) => /wbs_/.test(line)).length;
let built = 0;
for (let attempt = 0, last = -1, same = 0; attempt < 300 && same < 15; attempt++) { await sleep(200); built = graph(); same = built === last && built > 0 ? same + 1 : 0; last = built; }
check(built > 0, 'the Tap built its graph in the private sound server', `${built} modules of its own`);
const streamSink = (name) => {
  const sinks = Object.fromEntries(sh('pactl', ['list', 'short', 'sinks']).stdout.split('\n').map((line) => line.split('\t')).filter((columns) => columns.length > 1).map((columns) => [columns[0], columns[1]]));
  const blocks = sh('pactl', ['list', 'sink-inputs']).stdout.split(/\n(?=Sink Input #)/);
  const block = blocks.find((candidate) => candidate.includes(`media.name = "${name}"`));
  const sinkMatch = block?.match(/\n\s*Sink: (\d+)/);
  return sinkMatch ? sinks[sinkMatch[1]] ?? sinkMatch[1] : null;
};

// ── path A: a sound card in → the Tap's crosspoint → a sound card out ──
console.log('\nA  sound card in (systest_mic) → the Tap\'s crosspoint → sound card out (systest_spk)');
const cardPlayer = start('pacat', ['--playback', '--device=systest_play', '--format=float32le', `--rate=${RATE}`, '--channels=2', '--latency-msec=20', '--raw', '--stream-name=systest card'], { stdio: ['pipe', 'ignore', 'ignore'] });
const cardFeed = feeder(cardPlayer.stdin, CARD_FREQUENCIES, SETTLE_SECONDS + SECONDS + 15);
const cardRecording = recorder('systest_spk.monitor');
const controlRecording = process.env.SYSTEST_DEBUG ? recorder('systest_play.monitor') : null;   // the signal as played, before the Tap
let microphoneNode = '';
for (let attempt = 0; attempt < 20 && !microphoneNode; attempt++) {
  const dump = (() => { try { return JSON.parse(sh('pw-dump', []).stdout || '[]'); } catch { return []; } })();
  microphoneNode = String(dump.find((pipewireObject) => pipewireObject.type === 'PipeWire:Interface:Node' && pipewireObject.info?.props?.['node.name'] === 'systest_mic')?.id ?? '');
  if (!microphoneNode) await sleep(250);
}
const crosspointOn = await http('POST', '/api/hw', { source: 'systest_mic', sink: 'systest_spk', on: true });
check(crosspointOn.status === 200, 'A: the Tap makes the crosspoint systest_mic → systest_spk', `HTTP ${crosspointOn.status}`);
const testPointOn = await http('POST', '/api/testpoint', { kind: 'pw', ref: microphoneNode, label: 'SYSTEST MIC' });
check(testPointOn.status === 200 && microphoneNode !== '', 'A: the Tap clips its test point on systest_mic', microphoneNode ? `PipeWire node ${microphoneNode}` : 'pw-dump does not show systest_mic');
await sleep(SETTLE_SECONDS * 1000);
cardRecording.mark('steady'); controlRecording?.mark('steady');
const testPointReads = [];
const cardEnd = Date.now() + SECONDS * 1000;
const testPointRings = [];
while (Date.now() < cardEnd) {
  await sleep(1000);
  testPointReads.push((await http('GET', '/api/testpoint')).json);
  testPointRings.push((await http('GET', '/api/mxl/rings?bins=60')).json?.flows?.find((flow) => flow.slot === 'testpoint'));
}
cardRecording.mark('steady-end'); controlRecording?.mark('steady-end');
check(streamSink('systest card') === 'systest_play', 'A: the test\'s card signal stayed on systest_play', String(streamSink('systest card')));
const crosspointOff = await http('POST', '/api/hw', { source: 'systest_mic', sink: 'systest_spk', on: false });
check(crosspointOff.status === 200, 'A: the Tap takes the crosspoint off', `HTTP ${crosspointOff.status}`);
await sleep(1000); cardRecording.mark('off'); await sleep(1000); cardRecording.mark('off-end');
await http('POST', '/api/hw', { source: 'systest_mic', sink: 'systest_spk', on: true });
await sleep(1000); cardRecording.mark('again'); await sleep(1000); cardRecording.mark('again-end');
const cardWall = cardFeed.seconds();
await http('POST', '/api/testpoint', { stop: true });
await http('POST', '/api/hw', { source: 'systest_mic', sink: 'systest_spk', on: false });
cardFeed.stop(); cardRecording.stop(); cardPlayer.kill('SIGTERM');

if (controlRecording) { controlRecording.stop(); console.log('  control (systest_play.monitor, before the Tap):'); const controlChannels = controlRecording.pcm(); for (const channelIndex of [0, 1]) { const glitchReport = glitches(controlChannels[channelIndex], CARD_FREQUENCIES[channelIndex], controlRecording.at('steady'), controlRecording.at('steady-end')); console.log(`   ${channelIndex ? 'R' : 'L'} ${twoDecimals(decibels(fit(controlChannels[channelIndex], CARD_FREQUENCIES[channelIndex], controlRecording.at('steady'), controlRecording.at('steady-end')).amplitude))} dBFS, ${glitchReport.count} glitchy 100 ms windows${glitchReport.first >= 0 ? ` (first at ${glitchReport.first.toFixed(2)} s)` : ''}`); } }
const cardChannels = steady('A', cardRecording, CARD_FREQUENCIES, cardWall);
const skip = Math.floor(RATE * 0.2);   // the first 200 milliseconds of a window: the change lands
const offDecibels = Math.max(decibels(rms(cardChannels[0], cardRecording.at('off') + skip, cardRecording.at('off-end'))), decibels(rms(cardChannels[1], cardRecording.at('off') + skip, cardRecording.at('off-end'))));
check(offDecibels <= SILENT_DECIBELS, 'A: crosspoint off → silence (it is the Tap that carries it)', `${twoDecimals(offDecibels)} dBFS`);
const again = decibels(fit(cardChannels[0], CARD_FREQUENCIES[0], cardRecording.at('again') + skip, cardRecording.at('again-end')).amplitude);
check(Math.abs(again - LEVEL_DECIBELS) <= TOLERANCE_DECIBELS, 'A: crosspoint on again → the tone comes back', `${twoDecimals(again)} dBFS`);
const lastRead = testPointReads.filter(Boolean).at(-1);
if (process.env.SYSTEST_DEBUG) console.log('  test point:', JSON.stringify(lastRead).slice(0, 1500));
const point = lastRead?.point ?? {};
check(point.status === 'running', 'A: the Tap\'s test point runs on systest_mic', `${point.status ?? 'no status'}${point.error ? `: ${point.error}` : ''}`);
// the test point's own meters (its ring, as the XTM (Ward-Beck XTM console) reads it): peak dBFS per channel, the
// last read
const ring = testPointRings.filter(Boolean).at(-1);
const peaks = (ring?.channels ?? []).map((channel) => Number(channel.peak_db));
check(peaks.length >= 2 && peaks.slice(0, 2).every((peak) => Math.abs(peak - LEVEL_DECIBELS) <= 1), 'A: the Tap\'s test point meters the level sent',
  peaks.length ? peaks.slice(0, 2).map(twoDecimals).join(' / ') + ' dBFS peak' : `no test point ring in /api/mxl/rings`);
check((ring?.write_seq ?? 0) > 0 && ring.write_seq > (testPointRings.filter(Boolean)[0]?.write_seq ?? Infinity) - 1 && ring.write_seq !== testPointRings.filter(Boolean)[0]?.write_seq,
  'A: the Tap\'s test point keeps taking packets', `${testPointRings.filter(Boolean)[0]?.write_seq} → ${ring?.write_seq}`);

// ── path B: a player → the Tap → its speakers bus ──
console.log('\nB  a player (pacat) → the Tap\'s input bus → insert bus → HW 1 Speakers (wbs_hw1)');
const playerRecording = recorder('wbs_hw1.monitor');
const player = start('pacat', ['--playback', '--format=float32le', `--rate=${RATE}`, '--channels=2', '--latency-msec=20', '--raw', '--stream-name=systest player'], { stdio: ['pipe', 'ignore', 'ignore'] });
const playerFeed = feeder(player.stdin, PLAYER_FREQUENCIES, SETTLE_SECONDS + SECONDS + 15);
// the Tap takes the player in: the default sink is its input bus
let inBus = false;
for (let attempt = 0; attempt < 50 && !inBus; attempt++) { await sleep(200); inBus = streamSink('systest player') === 'wbs_input_bus'; }
check(inBus, 'B: the player\'s stream is in the Tap\'s input bus (wbs_input_bus)');
await sleep(SETTLE_SECONDS * 1000 + 1000);
playerRecording.mark('steady');
await sleep(SECONDS * 1000);
playerRecording.mark('steady-end');
const playerWall = playerFeed.seconds();
playerFeed.stop(); playerRecording.stop(); player.kill('SIGTERM');
steady('B', playerRecording, PLAYER_FREQUENCIES, playerWall);

if (process.env.SYSTEST_DEBUG) console.log(sh('sh', ['-c', "pactl list sinks | grep -E '^\\s*(Name|Volume):'; pactl list sink-inputs | grep -E '^\\s*(Sink|Volume):|media.name'"]).stdout);
if (process.env.SYSTEST_DEBUG) for (const what of [['list', 'short', 'sinks'], ['list', 'short', 'sources'], ['list', 'short', 'modules'], ['list', 'sink-inputs'], ['list', 'source-outputs']]) {
  console.log(`\n$ pactl ${what.join(' ')}\n${sh('pactl', what).stdout.split('\n').filter((line) => !/^\s*(Properties|Format|Buffer|Latency|Owner|Resample|Channel Map|Volume|balance|Mute|Corked|Driver|Client|Sample Spec|Owner Module)/.test(line)).join('\n').slice(0, 6000)}`);
}
console.log(failed ? `\n${failed} check(s) failed` : '\nsystem audio: every check passed');
if (failed && tapStandardError) console.log(`\nTap stderr (last lines):\n${tapStandardError.split('\n').slice(-15).join('\n')}`);
if (failed) for (const serverName of ['pipewire', 'wireplumber', 'pipewire-pulse']) {
  const logText = existsSync(join(temporaryFolder, `${serverName}.log`)) ? readFileSync(join(temporaryFolder, `${serverName}.log`), 'utf8').trim() : '';
  if (logText) console.log(`\n${serverName} (last lines):\n${logText.split('\n').slice(-12).join('\n')}`);
}
await cleanup();
process.exit(failed ? 1 : 0);
