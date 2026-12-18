# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""The spectrolith's measurement (Tap #36, GPU audit R.1; docs/GPU.md §5.6). Prints one JSON result.

Modes:
  worker <gpu|cpu> [secs]        synth 1000 stereo rings + the worker alone; CPU of the worker process over `secs`
  tap <gpu|cpu> [secs]           synth rings + a dry-run Tap (one, spare port) with WBS_SPECTROLITH=1; CPU of the
                                 worker (the Tap's child) and of the Tap's spectrolith thread
  late [secs]                    the worker with --stall 50:70 (70 ms inside every 50th grain): drops vs queue
Reads: the worker (apps/spectrolith/worker/target/release/ward-beck-spectrolith) and, for `tap`, the Tap
(target/release/ward-beck-audio-tap). Writes: /dev/shm/spectrolith-measure-<mode>-<path>/ (removed at the end).
The dry-run Tap has its own port (18581, never 8467), shm, log, config and data folders, WBS_DRY_RUN=1: the live Tap
is not touched. Everything runs at nice 19. When other measurements share the machine, run each mode under one lock:
    flock /tmp/perf.lock python3 -I apps/spectrolith/worker/measure.py tap gpu 60
"""
import json, os, shutil, signal, struct, subprocess, sys, time, urllib.request

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..', '..', '..', 'host', 'tests'))
from test_tap_ports import tap_port_env  # noqa: E402  every control port free, the live Tap keeps its own (Tap #69)

HERE = os.path.dirname(os.path.abspath(__file__))
W = os.path.join(HERE, 'target/release/ward-beck-spectrolith')
TAP = os.path.join(HERE, '../../../target/release/ward-beck-audio-tap')
HZ = os.sysconf('SC_CLK_TCK')
PORT = 18581


def ticks(pid):
    with open(f'/proc/{pid}/stat') as f:
        s = f.read().rsplit(')', 1)[1].split()
    return int(s[11]) + int(s[12])


def thread_ticks(pid, name):
    t = 0
    for tid in os.listdir(f'/proc/{pid}/task'):
        try:
            with open(f'/proc/{pid}/task/{tid}/comm') as f:
                if f.read().strip() != name:
                    continue
            with open(f'/proc/{pid}/task/{tid}/stat') as f:
                s = f.read().rsplit(')', 1)[1].split()
            t += int(s[11]) + int(s[12])
        except OSError:
            pass
    return t


def header(out):
    with open(os.path.join(out, 'spectrolith.ring'), 'rb') as f:
        h = f.read(256)
    u64 = lambda o: struct.unpack_from('<Q', h, o)[0]
    u32 = lambda o: struct.unpack_from('<I', h, o)[0]
    return dict(flows=u32(8), spectra=u32(12), gpu=u32(28), seq=u64(32), grains=u64(40), drops=u64(48), late=u64(56),
                busy_max_ms=u64(72) / 1e6, busy_sum_ms=u64(120) / 1e6, lag_max_ms=u64(112) / 1e3, skipped=u64(96),
                name=h[128:].rstrip(b'\0').decode())


def delta(a, b, secs):
    g = b['grains'] - a['grains']
    return dict(grains=g, drops=b['drops'] - a['drops'], late=b['late'] - a['late'],
                work_mean_ms=round((b['busy_sum_ms'] - a['busy_sum_ms']) / max(g, 1), 3),
                ticks_expected=round(secs * 50), grains_plus_drops=g + b['drops'] - a['drops'])


def main():
    mode = sys.argv[1]
    path = sys.argv[2] if mode != 'late' else 'gpu'
    secs = float(sys.argv[3] if mode != 'late' else (sys.argv[2] if len(sys.argv) > 2 else 30))
    d = f'/dev/shm/spectrolith-measure-{mode}-{path}'
    shutil.rmtree(d, ignore_errors=True)
    os.makedirs(d)
    procs = []
    try:
        procs.append(subprocess.Popen(['nice', '-n', '19', W, 'synth', '--dir', f'{d}/rings', '--flows', '1000'],
                                      stderr=subprocess.DEVNULL, start_new_session=True))
        time.sleep(3)
        load0 = os.getloadavg()[0]
        res = dict(mode=mode, path=path, secs=secs, start=time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime()))
        if mode in ('worker', 'late'):
            args = ['nice', '-n', '19', W, '--shm', f'{d}/rings', '--out', f'{d}/out']
            if path == 'cpu':
                args.append('--cpu')
            if mode == 'late':
                args += ['--stall', '50:70']
            p = subprocess.Popen(args, stderr=open(f'{d}/worker.log', 'w'), start_new_session=True)
            procs.append(p)
            time.sleep(10)
            wpid = p.pid
            # nice is exec'd into the worker: same pid
            out = f'{d}/out'
        else:
            for x in ['shm', 'log', 'carts', 'config/ward-beck-audio-tap', 'data', 'state/ward-beck-audio-tap', 'bin']:
                os.makedirs(f'{d}/tap/{x}', exist_ok=True)
            with open(f'{d}/tap/config/ward-beck-audio-tap/tap.json', 'w') as fh:
                json.dump({'snmp': False, 'profile': 'full', 'test_mode': False, 'spectrolith': True}, fh)
            exe = f'{d}/tap/bin/ward-beck-audio-tap'
            shutil.copy2(TAP, exe)
            shutil.copy2(W, f'{d}/tap/bin/ward-beck-spectrolith')
            env = dict(os.environ, **tap_port_env(), WBS_PROCESSES='one', WBS_PORT=str(PORT), WBS_SHM_BASE=f'{d}/tap/shm',
                       WBS_LOG_FILE=f'{d}/tap/log/tap.log', WBS_CARTS_DIR=f'{d}/tap/carts',
                       WBS_CONFIG=f'{d}/tap/config/ward-beck-audio-tap/tap.json', XDG_CONFIG_HOME=f'{d}/tap/config',
                       XDG_DATA_HOME=f'{d}/tap/data', XDG_STATE_HOME=f'{d}/tap/state', WBS_DRY_RUN='1',
                       WBS_AES67_TTL='0', WBS_NO_BROWSER='1', WBS_PANEL_PORTS='0',
                       WBS_SPECTROLITH_SHM=f'{d}/rings', WBS_SPECTROLITH_OUT=f'{d}/out')
            if path == 'cpu':
                env['WBS_SPECTROLITH_CPU'] = '1'
            tp = subprocess.Popen(['nice', '-n', '19', exe, '--headless', '--site', 'off'], env=env,
                                  stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                  start_new_session=True)
            procs.append(tp)
            api = None
            for _ in range(120):
                try:
                    api = json.load(urllib.request.urlopen(f'http://127.0.0.1:{PORT}/api/spectrolith?flows=0', timeout=5))
                    if api.get('worker', {}).get('pid') and api.get('ring') is not False and api.get('grains'):
                        break
                except Exception:
                    pass
                time.sleep(1)
            res['api_up'] = api
            time.sleep(15)
            api = json.load(urllib.request.urlopen(f'http://127.0.0.1:{PORT}/api/spectrolith?flows=0', timeout=5))
            wpid = api['worker']['pid']
            out = f'{d}/out'
            res['tap_pid'] = tp.pid
            t_thread0 = thread_ticks(tp.pid, 'spectrolith')
        h0, c0, t0 = header(out), ticks(wpid), time.time()
        time.sleep(secs)
        h1, c1, t1 = header(out), ticks(wpid), time.time()
        el = t1 - t0
        res.update(name=h1['name'], gpu=bool(h1['gpu']), flows=h1['flows'], spectra=h1['spectra'],
                   worker_cpu_pct=round((c1 - c0) / HZ / el * 100, 2), elapsed=round(el, 1),
                   load=[round(load0, 1), round(os.getloadavg()[0], 1)], lag_max_ms=h1['lag_max_ms'],
                   skipped=h1['skipped'], **delta(h0, h1, el))
        if mode == 'tap':
            res['tap_thread_cpu_pct'] = round((thread_ticks(tp.pid, 'spectrolith') - t_thread0) / HZ / el * 100, 3)
            one = json.load(urllib.request.urlopen(f'http://127.0.0.1:{PORT}/api/spectrolith?flow=synth-0000', timeout=5))
            res['api_flow0'] = {k: one['flow'][k] for k in ('id', 'm', 's', 'i', 'peak')}
            res['api_flow0_spectrum_peak_bin'] = max(range(len(one['flow']['spectrum_db'])), key=lambda k: one['flow']['spectrum_db'][k])
            res['api_bin_hz'] = one['flow']['bin_hz']
            all_ = json.load(urllib.request.urlopen(f'http://127.0.0.1:{PORT}/api/spectrolith', timeout=10))
            res['api_flows'] = len(all_['flows'])
            res['api_flow39'] = all_['flows'][39]
            raw = urllib.request.urlopen(f'http://127.0.0.1:{PORT}/api/spectrolith/ring', timeout=5)
            res['api_ring_bytes'] = len(raw.read())
            res['api_ring_headers'] = {k: v for k, v in raw.headers.items() if k.lower().startswith('x-spectrolith')}
        print(json.dumps(res, indent=1))
    finally:
        for p in procs:
            try:
                os.killpg(p.pid, signal.SIGTERM)
            except Exception:
                pass
        time.sleep(2)
        for p in procs:
            try:
                os.killpg(p.pid, signal.SIGKILL)
            except Exception:
                pass
        if os.path.exists(f'{d}/worker.log'):
            with open(f'{d}/worker.log') as f:
                sys.stderr.write(f.read())
        shutil.rmtree(d, ignore_errors=True)


main()
