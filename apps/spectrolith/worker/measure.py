# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""The spectrolith's measurement (Tap #36, GPU (Graphics Processing Unit) audit R.1; docs/GPU.md §5.6). Prints one
JSON (JavaScript Object Notation) result.

Modes:
  worker <gpu|cpu> [seconds]     makes 1000 synthetic stereo rings + runs the worker alone; the CPU (Central Processing
                                 Unit) use of the worker process over that many seconds
  tap <gpu|cpu> [seconds]        synthetic rings + a dry-run Tap (one, spare port) with WBS_SPECTROLITH=1; the CPU use
                                 of the worker (the Tap's child) and of the Tap's spectrolith thread
  late [seconds]                 the worker with `--stall 50:70` (70 milliseconds inside every 50th grain): drops
                                 against a queue
Reads: the worker (apps/spectrolith/worker/target/release/ward-beck-spectrolith) and, for `tap`, the Tap
(target/release/ward-beck-audio-tap). Writes: /dev/shm/spectrolith-measure-<mode>-<path>/ (removed at the end).
The dry-run Tap has its own port (18581, never 8467), shared memory, log, configuration and data folders,
WBS_DRY_RUN=1: the live Tap is not touched. Everything runs at nice 19. When other measurements share the machine,
run each mode under one lock:
    `flock /tmp/perf.lock python3 -I apps/spectrolith/worker/measure.py tap gpu 60`
"""
import json, os, shutil, signal, struct, subprocess, sys, time, urllib.request

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..', '..', '..', 'host', 'tests'))
from test_tap_ports import tap_port_env  # noqa: E402  every control port free, the live Tap keeps its own (Tap #69)

HERE = os.path.dirname(os.path.abspath(__file__))
WORKER = os.path.join(HERE, 'target/release/ward-beck-spectrolith')
TAP = os.path.join(HERE, '../../../target/release/ward-beck-audio-tap')
CLOCK_TICKS_PER_SECOND = os.sysconf('SC_CLK_TCK')
PORT = 18581


def ticks(process_id):
    with open(f'/proc/{process_id}/stat') as file:
        fields = file.read().rsplit(')', 1)[1].split()
    return int(fields[11]) + int(fields[12])


def thread_ticks(process_id, name):
    total = 0
    for thread_id in os.listdir(f'/proc/{process_id}/task'):
        try:
            with open(f'/proc/{process_id}/task/{thread_id}/comm') as file:
                if file.read().strip() != name:
                    continue
            with open(f'/proc/{process_id}/task/{thread_id}/stat') as file:
                fields = file.read().rsplit(')', 1)[1].split()
            total += int(fields[11]) + int(fields[12])
        except OSError:
            pass
    return total


def header(out):
    with open(os.path.join(out, 'spectrolith.ring'), 'rb') as file:
        header_bytes = file.read(256)
    unsigned_64 = lambda offset: struct.unpack_from('<Q', header_bytes, offset)[0]
    unsigned_32 = lambda offset: struct.unpack_from('<I', header_bytes, offset)[0]
    return dict(flows=unsigned_32(8), spectra=unsigned_32(12), gpu=unsigned_32(28), seq=unsigned_64(32), grains=unsigned_64(40), drops=unsigned_64(48), late=unsigned_64(56),
                busy_max_ms=unsigned_64(72) / 1e6, busy_sum_ms=unsigned_64(120) / 1e6, lag_max_ms=unsigned_64(112) / 1e3, skipped=unsigned_64(96),
                name=header_bytes[128:].rstrip(b'\0').decode())


def delta(before, after, seconds):
    grains = after['grains'] - before['grains']
    return dict(grains=grains, drops=after['drops'] - before['drops'], late=after['late'] - before['late'],
                work_mean_ms=round((after['busy_sum_ms'] - before['busy_sum_ms']) / max(grains, 1), 3),
                ticks_expected=round(seconds * 50), grains_plus_drops=grains + after['drops'] - before['drops'])


def main():
    mode = sys.argv[1]
    path = sys.argv[2] if mode != 'late' else 'gpu'
    seconds = float(sys.argv[3] if mode != 'late' else (sys.argv[2] if len(sys.argv) > 2 else 30))
    directory = f'/dev/shm/spectrolith-measure-{mode}-{path}'
    shutil.rmtree(directory, ignore_errors=True)
    os.makedirs(directory)
    processes = []
    try:
        processes.append(subprocess.Popen(['nice', '-n', '19', WORKER, 'synth', '--dir', f'{directory}/rings', '--flows', '1000'],
                                      stderr=subprocess.DEVNULL, start_new_session=True))
        time.sleep(3)
        load_before = os.getloadavg()[0]
        result = dict(mode=mode, path=path, secs=seconds, start=time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime()))
        if mode in ('worker', 'late'):
            arguments = ['nice', '-n', '19', WORKER, '--shm', f'{directory}/rings', '--out', f'{directory}/out']
            if path == 'cpu':
                arguments.append('--cpu')
            if mode == 'late':
                arguments += ['--stall', '50:70']
            process = subprocess.Popen(arguments, stderr=open(f'{directory}/worker.log', 'w'), start_new_session=True)
            processes.append(process)
            time.sleep(10)
            worker_process_id = process.pid
            # nice runs the worker in its own place (it executes the worker): the same process identifier
            out = f'{directory}/out'
        else:
            for folder in ['shm', 'log', 'carts', 'config/ward-beck-audio-tap', 'data', 'state/ward-beck-audio-tap', 'bin']:
                os.makedirs(f'{directory}/tap/{folder}', exist_ok=True)
            with open(f'{directory}/tap/config/ward-beck-audio-tap/tap.json', 'w') as file:
                json.dump({'snmp': False, 'profile': 'full', 'test_mode': False, 'spectrolith': True}, file)
            executable = f'{directory}/tap/bin/ward-beck-audio-tap'
            shutil.copy2(TAP, executable)
            shutil.copy2(WORKER, f'{directory}/tap/bin/ward-beck-spectrolith')
            environment = dict(os.environ, **tap_port_env(), WBS_PROCESSES='one', WBS_PORT=str(PORT), WBS_SHM_BASE=f'{directory}/tap/shm',
                       WBS_LOG_FILE=f'{directory}/tap/log/tap.log', WBS_CARTS_DIR=f'{directory}/tap/carts',
                       WBS_CONFIG=f'{directory}/tap/config/ward-beck-audio-tap/tap.json', XDG_CONFIG_HOME=f'{directory}/tap/config',
                       XDG_DATA_HOME=f'{directory}/tap/data', XDG_STATE_HOME=f'{directory}/tap/state', WBS_DRY_RUN='1',
                       WBS_AES67_TTL='0', WBS_NO_BROWSER='1', WBS_PANEL_PORTS='0',
                       WBS_SPECTROLITH_SHM=f'{directory}/rings', WBS_SPECTROLITH_OUT=f'{directory}/out')
            if path == 'cpu':
                environment['WBS_SPECTROLITH_CPU'] = '1'
            tap_process = subprocess.Popen(['nice', '-n', '19', executable, '--headless', '--site', 'off'], env=environment,
                                  stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                  start_new_session=True)
            processes.append(tap_process)
            api = None
            for _ in range(120):
                try:
                    api = json.load(urllib.request.urlopen(f'http://127.0.0.1:{PORT}/api/spectrolith?flows=0', timeout=5))
                    if api.get('worker', {}).get('pid') and api.get('ring') is not False and api.get('grains'):
                        break
                except Exception:
                    pass
                time.sleep(1)
            result['api_up'] = api
            time.sleep(15)
            api = json.load(urllib.request.urlopen(f'http://127.0.0.1:{PORT}/api/spectrolith?flows=0', timeout=5))
            worker_process_id = api['worker']['pid']
            out = f'{directory}/out'
            result['tap_pid'] = tap_process.pid
            thread_ticks_before = thread_ticks(tap_process.pid, 'spectrolith')
        header_before, ticks_before, time_before = header(out), ticks(worker_process_id), time.time()
        time.sleep(seconds)
        header_after, ticks_after, time_after = header(out), ticks(worker_process_id), time.time()
        elapsed_seconds = time_after - time_before
        result.update(name=header_after['name'], gpu=bool(header_after['gpu']), flows=header_after['flows'], spectra=header_after['spectra'],
                   worker_cpu_pct=round((ticks_after - ticks_before) / CLOCK_TICKS_PER_SECOND / elapsed_seconds * 100, 2), elapsed=round(elapsed_seconds, 1),
                   load=[round(load_before, 1), round(os.getloadavg()[0], 1)], lag_max_ms=header_after['lag_max_ms'],
                   skipped=header_after['skipped'], **delta(header_before, header_after, elapsed_seconds))
        if mode == 'tap':
            result['tap_thread_cpu_pct'] = round((thread_ticks(tap_process.pid, 'spectrolith') - thread_ticks_before) / CLOCK_TICKS_PER_SECOND / elapsed_seconds * 100, 3)
            one = json.load(urllib.request.urlopen(f'http://127.0.0.1:{PORT}/api/spectrolith?flow=synth-0000', timeout=5))
            result['api_flow0'] = {key: one['flow'][key] for key in ('id', 'm', 's', 'i', 'peak')}
            result['api_flow0_spectrum_peak_bin'] = max(range(len(one['flow']['spectrum_db'])), key=lambda key: one['flow']['spectrum_db'][key])
            result['api_bin_hz'] = one['flow']['bin_hz']
            all_flows = json.load(urllib.request.urlopen(f'http://127.0.0.1:{PORT}/api/spectrolith', timeout=10))
            result['api_flows'] = len(all_flows['flows'])
            result['api_flow39'] = all_flows['flows'][39]
            raw = urllib.request.urlopen(f'http://127.0.0.1:{PORT}/api/spectrolith/ring', timeout=5)
            result['api_ring_bytes'] = len(raw.read())
            result['api_ring_headers'] = {key: value for key, value in raw.headers.items() if key.lower().startswith('x-spectrolith')}
        print(json.dumps(result, indent=1))
    finally:
        for process in processes:
            try:
                os.killpg(process.pid, signal.SIGTERM)
            except Exception:
                pass
        time.sleep(2)
        for process in processes:
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except Exception:
                pass
        if os.path.exists(f'{directory}/worker.log'):
            with open(f'{directory}/worker.log') as file:
                sys.stderr.write(file.read())
        shutil.rmtree(directory, ignore_errors=True)


main()
