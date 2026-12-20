#!/usr/bin/env python3
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""The audio matrix: no Tap / Tap `one` / Tap `racks` × the CPU and GPU kernels, matched runs, one Markdown table.

Purpose
    Measure what a running Tap costs the DSP (Digital Signal Processing) kernels of utils/gpu (CPU (Central Processing
    Unit) and GPU (Graphics Processing Unit) paths), and what each process mode (WBS_PROCESSES=one or racks) costs the
    Tap itself (dropouts, late passes, CPU, PSS (Proportional Set Size)), in runs that are matched:
    the same poller, the same bench, the same load window, the modes interleaved. docs/GPU.md §5,
    docs/PROCESSES.md §1 (the rule before `racks` becomes the default).

Function
    For each repeat, for each mode in a rotating order (none, one, racks; then one, racks, none; …):
      - `one` / `racks`: start a dry-run Tap on a spare port (a copy of the binary, scratch folders, a copy of the live
        state, WBS_DRY_RUN=1, WBS_AES67_TTL=0, nice 19), wait until it answers, warm up 40 s (`one`) or 60 s
        (`racks`), then measure 60 s: five APIs polled every 250 milliseconds (/api/racks, /api/coms, /api/router,
        /api/faders, /api/computer), `bench all --quick` inside the minute, /proc ticks of every process of the
        Tap, PSS from smaps_rollup, the `[dropouts]` lines of the Tap's own log (utils/rackio/src/dropouts.rs).
        Then stop it (SIGTERM, then SIGKILL after 10 s) and remove its folders.
      - `none`: the bench alone.
    Each run is one JSON (JavaScript Object Notation) file. The table is the median of the repeats with minimum–maximum
    for every cell, plus one row
    per repeat of `one` against `racks` and the verdict of the rule of docs/PROCESSES.md §1.

Reads
    The Tap binary (--bin; default: <repository>/target/release/ward-beck-audio-tap, else ~/.local/bin/…), the live state
    (~/.local/state/ward-beck-audio-tap/*.json, default_sink.txt, sdp/) as a read-only copy, the bench
    (utils/gpu/target/release/examples/bench, built with `--features gpu` when missing), /proc.

Writes
    --dir (default utils/gpu/target/matrix/<UTC (Coordinated Universal Time) time>; give the folder of a broken pass to
    finish it: the runs it holds are kept): run-<repeat>-<mode>.json, bench-<repeat>-<mode>.md,
    tap-<repeat>-<mode>.log, matrix.md (the table; also printed). The dry-run Tap's folders live under --dir while it
    runs and are removed after.

Status
    Linux only (/proc, the hard-link names of `racks`). Never touches the installed Tap or port 8467: the ports are
    checked free, and only the processes this script started are stopped (by their process ids).

Rerun
    Any time; each run takes about 2 minutes (`one`), 2.5 minutes (`racks`), 15 s (`none`). `--table DIR` rebuilds the table
    from the JSON files of an earlier run without running anything.

Needs
    python3 (standard library), cargo for the first bench build, a GPU with Vulkan / Metal / DX12 for the GPU rows
    (without one the bench prints the CPU rows only).

Usage
    python3 -I utils/gpu/matrix/matrix.py                        # 3 repeats, all three modes, about 15 minutes
    python3 -I utils/gpu/matrix/matrix.py --repeat 1 --modes one,racks
    python3 -I utils/gpu/matrix/matrix.py --table utils/gpu/target/matrix/20261213T160000Z
    python3 -I utils/gpu/matrix/matrix.py --dry-run              # print the plan only

Tutorial
    1. From the Tap's repository, run it with no options. It prints each run as it ends and the table at the end.
    2. Read only matched numbers: the columns of one table, not numbers of two tables taken at other loads.
       The p50 values are fair; p99 and single runs swing 2–10× on a loaded machine.
    3. The "one against racks" rows are the evidence of docs/PROCESSES.md §1: copy them there with the date.

Related
    utils/gpu/examples/bench.rs (the kernels), docs/GPU.md §5, docs/PROCESSES.md §1 and §9,
    XTM.WBSps.ca tools/perf-launch.mjs --matrix (the page half of the same audit item).
"""
import argparse
import collections
import json
import os
import re
import shutil
import signal
import socket
import statistics
import subprocess
import sys
import threading
import time
import urllib.request

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..', '..', '..', 'host', 'tests'))
from test_tap_ports import tap_port_env  # noqa: E402  every control port free, the live Tap keeps its own (Tap #69)

HERE = os.path.dirname(os.path.abspath(__file__))
GPU = os.path.dirname(HERE)
REPOSITORY = os.path.dirname(os.path.dirname(GPU))
LIVE_PORT = 8467
POLLED = ['/api/racks', '/api/coms', '/api/router', '/api/faders', '/api/computer']
MODES = ['none', 'one', 'racks']
LABEL = {'none': 'No Tap', 'one': 'Tap `one`', 'racks': 'Tap `racks`'}


def default_bin():
    for candidate in [os.path.join(REPOSITORY, 'target/release/ward-beck-audio-tap'),
                      os.path.expanduser('~/.local/bin/ward-beck-audio-tap')]:
        if os.path.exists(candidate):
            return candidate
    return None


def bench_path():
    return os.path.join(GPU, 'target/release/examples/bench')


def build_bench():
    if not os.path.exists(bench_path()):
        subprocess.run(['nice', '-n', '19', 'cargo', 'build', '--release', '--features', 'gpu', '--example', 'bench'],
                       cwd=GPU, check=True)


def port_free(port, wait=30):
    """True when nothing listens on the port. SO_REUSEADDR, as the Tap binds: the poller's own closed
    connections (TIME_WAIT) do not count. Waits up to `wait` s for a port the last run is still letting go."""
    end = time.time() + wait
    while True:
        if _bindable(port):
            return True
        if time.time() > end:
            return False
        time.sleep(2)


def _bindable(port):
    with socket.socket() as probe_socket:
        probe_socket.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        try:
            probe_socket.bind(('127.0.0.1', port))
            return True
        except OSError:
            return False


def descendants(root):
    """The root process id and every process below it (by parent process id), plus its process group."""
    children = collections.defaultdict(list)
    for process_entry in os.listdir('/proc'):
        if not process_entry.isdigit():
            continue
        try:
            status_line = open(f'/proc/{process_entry}/stat').read()
            fields = status_line[status_line.rindex(')') + 2:].split()
            children[int(fields[1])].append(int(process_entry))
            if int(fields[2]) == root:
                children[-1].append(int(process_entry))
        except (OSError, ValueError):
            pass
    found, to_visit = set(), [root] + children[-1]
    while to_visit:
        process_id = to_visit.pop()
        if process_id in found:
            continue
        found.add(process_id)
        to_visit += children[process_id]
    return [process_id for process_id in found if os.path.exists(f'/proc/{process_id}')]


def ticks(process_ids):
    """The CPU ticks (user + system) of each thread of `process_ids`: (process id, thread id) -> (thread name, ticks)."""
    by_thread = {}
    for process_id in process_ids:
        try:
            for thread_id in os.listdir(f'/proc/{process_id}/task'):
                status_line = open(f'/proc/{process_id}/task/{thread_id}/stat').read()
                thread_name = status_line[status_line.index('(') + 1:status_line.rindex(')')]
                fields = status_line[status_line.rindex(')') + 2:].split()
                by_thread[(process_id, thread_id)] = (thread_name, int(fields[11]) + int(fields[12]))
        except OSError:
            pass
    return by_thread


def pss_megabytes(process_ids):
    """The proportional set size of `process_ids` together, in megabytes."""
    total_kilobytes = 0
    for process_id in process_ids:
        try:
            for line in open(f'/proc/{process_id}/smaps_rollup'):
                if line.startswith('Pss:'):
                    total_kilobytes += int(line.split()[1])
        except OSError:
            pass
    return total_kilobytes / 1024


DROP = re.compile(r'\[dropouts\] (\S+): (\d+) dropout\(s\).*?and (\d+) late')


def dropouts(log, since):
    """Sums the `[dropouts]` lines written at or after `since` (UTC, ISO (International Organization for
    Standardization) 8601), by job."""
    dropout_count = late = 0
    by_job = collections.Counter()
    late_by = collections.Counter()
    try:
        for line in open(log, errors='replace'):
            if '[dropouts]' in line and line[:23] >= since:
                match = DROP.search(line)
                if match:
                    dropout_count += int(match.group(2))
                    late += int(match.group(3))
                    by_job[match.group(1)] += int(match.group(2))
                    late_by[match.group(1)] += int(match.group(3))
    except FileNotFoundError:
        pass
    return dropout_count, late, dict(by_job), dict(late_by)


def run_bench(arguments):
    start_time = time.time()
    result = subprocess.run(['nice', '-n', '19', bench_path(), 'all'] + (['--quick'] if not arguments.full_bench else []),
                            capture_output=True, text=True, cwd=GPU)
    return result.stdout, time.time() - start_time


def run_tap(mode, port, repeat, arguments):
    """One measured minute of a dry-run Tap in `mode` on `port`, with the bench inside the minute."""
    assert port != LIVE_PORT and mode in ('one', 'racks')
    if not port_free(port):
        raise SystemExit(f'port {port} is in use; pick other spare ports with --port')
    run_folder = os.path.join(arguments.dir, f'tap-{repeat}-{mode}')
    shutil.rmtree(run_folder, ignore_errors=True)
    for subfolder in ['bin', 'shm', 'log', 'carts', 'config/ward-beck-audio-tap', 'data', 'state/ward-beck-audio-tap']:
        os.makedirs(os.path.join(run_folder, subfolder))
    live = os.path.expanduser('~/.local/state/ward-beck-audio-tap')
    if os.path.isdir(live):
        for file_name in os.listdir(live):
            live_path = os.path.join(live, file_name)
            if file_name.endswith('.json') or file_name == 'default_sink.txt':
                shutil.copy(live_path, f'{run_folder}/state/ward-beck-audio-tap/{file_name}')
            elif file_name == 'sdp' and os.path.isdir(live_path):
                shutil.copytree(live_path, f'{run_folder}/state/ward-beck-audio-tap/sdp')
    with open(f'{run_folder}/config/ward-beck-audio-tap/tap.json', 'w') as settings_file:
        json.dump({'snmp': False, 'profile': 'full', 'test_mode': False}, settings_file)
    # a copy of the binary, so that `racks` makes its hard-link names here and not beside the installed one
    executable = f'{run_folder}/bin/ward-beck-audio-tap'
    shutil.copy2(arguments.bin, executable)
    environment = dict(os.environ, **tap_port_env(), WBS_PROCESSES=mode, WBS_PORT=str(port), WBS_SHM_BASE=f'{run_folder}/shm',
                       WBS_LOG_FILE=f'{run_folder}/log/tap.log', WBS_CARTS_DIR=f'{run_folder}/carts',
                       WBS_CONFIG=f'{run_folder}/config/ward-beck-audio-tap/tap.json', XDG_CONFIG_HOME=f'{run_folder}/config',
                       XDG_DATA_HOME=f'{run_folder}/data', XDG_STATE_HOME=f'{run_folder}/state', WBS_DRY_RUN='1', WBS_AES67_TTL='0',
                       WBS_NO_BROWSER='1', WBS_PANEL_PORTS='0')
    tap_process = subprocess.Popen(['nice', '-n', '19', executable, '--headless', '--site', 'off'], env=environment,
                                   stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                   start_new_session=True)
    root = tap_process.pid
    ticks_per_second = os.sysconf('SC_CLK_TCK')
    started = time.time()
    try:
        # up: the port answers (up to 120 s), then the warm-up
        while time.time() - started < 120:
            try:
                urllib.request.urlopen(f'http://127.0.0.1:{port}/api/racks', timeout=5).read()
                break
            except Exception:
                time.sleep(1)
        up = time.time() - started
        time.sleep(arguments.warm_one if mode == 'one' else arguments.warm_racks)
        start_stamp = time.strftime('%Y-%m-%dT%H:%M:%S', time.gmtime())
        load_at_start = os.getloadavg()[0]
        stop = threading.Event()
        polls = [0, 0]

        def poll():
            while not stop.is_set():
                for polled_path in POLLED:
                    try:
                        urllib.request.urlopen(f'http://127.0.0.1:{port}{polled_path}', timeout=5).read()
                        polls[0] += 1
                    except Exception:
                        polls[1] += 1
                stop.wait(0.25)
        poll_thread = threading.Thread(target=poll, daemon=True)
        poll_thread.start()
        process_ids = descendants(root)
        ticks_before = ticks(process_ids)
        measure_start = time.time()
        bench_output, bench_seconds = run_bench(arguments)
        rest = arguments.secs - (time.time() - measure_start)
        if rest > 0:
            time.sleep(rest)
        process_ids = descendants(root)
        ticks_after = ticks(process_ids)
        elapsed_seconds = time.time() - measure_start
        stop.set()
        poll_thread.join(10)
        by_group = collections.Counter()
        total_percent = 0.0
        for thread_key, (thread_name, thread_ticks) in ticks_after.items():
            cpu_percent = (thread_ticks - ticks_before.get(thread_key, (thread_name, thread_ticks))[1]) / ticks_per_second / elapsed_seconds * 100
            total_percent += cpu_percent
            by_group[re.sub(r'[.\-]?\d+$', '', thread_name)] += cpu_percent
        dropout_jumps, dropout_lates, dropouts_by_job, late_by = dropouts(f'{run_folder}/log/tap.log', start_stamp)
        per_minute = 60.0 / elapsed_seconds
        return dict(mode=mode, rep=repeat, port=port, start=start_stamp, load=round(load_at_start, 1), up_secs=round(up, 1),
                    secs=round(elapsed_seconds, 1), bench_secs=round(bench_seconds, 1), processes=len(process_ids),
                    threads=len(ticks_after),
                    cpu_pct=round(total_percent, 1), pss_mb=round(pss_megabytes(process_ids)),
                    dropouts_min=round(dropout_jumps * per_minute), late_min=round(dropout_lates * per_minute),
                    dropouts_by={job: round(count * per_minute) for job, count in dropouts_by_job.items()},
                    late_by={job: round(count * per_minute) for job, count in late_by.items()},
                    polls_min=round(polls[0] * per_minute), poll_fail_min=round(polls[1] * per_minute),
                    groups={group: round(percent, 1) for group, percent in by_group.most_common(25)}), bench_output
    finally:
        process_ids = descendants(root)
        try:
            os.kill(root, signal.SIGTERM)
        except ProcessLookupError:
            pass
        try:
            tap_process.wait(10)
        except subprocess.TimeoutExpired:
            pass
        for process_id in set(process_ids + descendants(root)):
            try:
                os.kill(process_id, signal.SIGKILL)
            except (ProcessLookupError, PermissionError):
                pass
        try:
            tap_process.wait(5)
        except subprocess.TimeoutExpired:
            pass
        time.sleep(1)
        left = [process_id for process_id in process_ids if os.path.exists(f'/proc/{process_id}')]
        if left:
            print(f'warning: left running {left}', file=sys.stderr)
        if os.path.exists(f'{run_folder}/log/tap.log'):
            shutil.copy(f'{run_folder}/log/tap.log', os.path.join(arguments.dir, f'tap-{repeat}-{mode}.log'))
        shutil.rmtree(run_folder, ignore_errors=True)


ROW = re.compile(r'^\| *(mix|stft|meter|M466S NR) *\| *([^|]+?) *\| *([^|]+?) *\| *([\d.]+) *\| *([\d.]+) *\| *([\d.]+) *\|')


def parse_bench(markdown):
    """The kernel rows of the bench: (kernel, size, path) -> (median milliseconds, 99th percentile milliseconds,
    CPU %)."""
    out = {}
    for line in markdown.splitlines():
        match = ROW.match(line)
        if match:
            out[(match.group(1), match.group(2), match.group(3))] = tuple(float(match.group(group)) for group in (4, 5, 6))
    return out


def median_cell(values, decimals=1):
    """The median of `values` with their range, as a table cell (`decimals` places; 0: whole numbers)."""
    values = [value for value in values if value is not None]
    if not values:
        return '—'
    formatted = (lambda value: f'{value:.{decimals}f}') if decimals else (lambda value: f'{round(value)}')
    if len(values) == 1:
        return formatted(values[0])
    return f'{formatted(statistics.median(values))} ({formatted(min(values))}–{formatted(max(values))})'


def table(folder):
    runs = []
    for file_name in sorted(os.listdir(folder)):
        if file_name.startswith('run-') and file_name.endswith('.json'):
            with open(os.path.join(folder, file_name)) as run_file:
                runs.append(json.load(run_file))
    modes = [mode for mode in MODES if any(run['mode'] == mode for run in runs)]
    by_mode = {mode: [run for run in runs if run['mode'] == mode] for mode in modes}
    repeats = sorted({run['rep'] for run in runs})
    lines = []
    starts = [run.get('start') for run in runs if run.get('start')]
    loads = [run['load'] for run in runs if run.get('load') is not None]
    lines.append(f'Audio matrix: {len(repeats)} repeat(s), {", ".join(modes)}; {min(starts) if starts else "?"} … {max(starts) if starts else "?"} '
                 f'UTC; load {min(loads) if loads else "?"}–{max(loads) if loads else "?"}. '
                 f'Each cell: median (min–max) of the repeats.')
    lines.append('')
    tap_modes = [mode for mode in modes if mode != 'none']
    if tap_modes:
        seconds = round(statistics.median(run['secs'] for mode in tap_modes for run in by_mode[mode]))
        lines.append(f'### The Tap in each mode ({seconds} s measured, bench inside it, five APIs polled every 250 ms; '
                     f'counts per minute)')
        lines.append('')
        lines.append('| Measure | ' + ' | '.join(LABEL[mode] for mode in tap_modes) + ' |')
        lines.append('|---|' + '---|' * len(tap_modes))
        jobs = sorted({job for mode in tap_modes for run in by_mode[mode] for job in run['dropouts_by']})
        rows = [('Processes', lambda run: run['processes'], 0), ('Threads', lambda run: run['threads'], 0),
                ('CPU % (all processes)', lambda run: run['cpu_pct'], 1), ('PSS MB', lambda run: run['pss_mb'], 0),
                ('**Dropouts / min, total**', lambda run: run['dropouts_min'], 0)]
        rows += [(f'Dropouts / min, {job}', (lambda job: lambda run: run['dropouts_by'].get(job, 0))(job), 0) for job in jobs]
        rows += [('Late passes / min', lambda run: run['late_min'], 0), ('Polls answered / min', lambda run: run['polls_min'], 0),
                 ('Polls failed / min', lambda run: run.get('poll_fail_min', 0), 0),
                 ('Load (1 min) at the start', lambda run: run['load'], 1)]
        for name, value_of, decimals in rows:
            lines.append(f'| {name} | ' + ' | '.join(median_cell([value_of(run) for run in by_mode[mode]], decimals) for mode in tap_modes) + ' |')
        lines.append('')
    kernels = {}
    for mode in modes:
        for run in by_mode[mode]:
            for key, value in run.get('kernels', {}).items():
                kernels.setdefault(tuple(key.split('\t')), {}).setdefault(mode, []).append(value)
    if kernels:
        lines.append('### The kernels, CPU and GPU (`bench all --quick`; p50 ms (min–max), median p99 ms, median CPU % of one core)')
        lines.append('')
        lines.append('| Kernel | Size | Path | ' + ' | '.join(LABEL[mode] for mode in modes) + ' |')
        lines.append('|---|---|---|' + '---|' * len(modes))
        order = {'mix': 0, 'stft': 1, 'M466S NR': 2, 'meter': 3}
        numbers_in = lambda text: [float(number) for number in re.findall(r'[\d.]+', text)]
        for kernel in sorted(kernels, key=lambda kernel: (order.get(kernel[0], 9), numbers_in(kernel[1])[::-1], kernel[2])):
            cells = []
            for mode in modes:
                values = kernels[kernel].get(mode, [])
                if not values:
                    cells.append('—')
                    continue
                cells.append(f'{median_cell([value[0] for value in values], 3)}; p99 {statistics.median(value[1] for value in values):.3f}; '
                             f'{statistics.median(value[2] for value in values):.1f} %')
            lines.append(f'| {kernel[0]} | {kernel[1]} | {kernel[2]} | ' + ' | '.join(cells) + ' |')
        lines.append('')
    if 'one' in by_mode and 'racks' in by_mode:
        lines.append('### `one` against `racks`, each repeat (the rule of docs/PROCESSES.md §1)')
        lines.append('')
        lines.append('| Repeat | Start (UTC) one / racks | Load | Dropouts / min `one` (router, late) | '
                     'Dropouts / min `racks` (router, late) | racks ÷ one, total | racks ÷ one, router |')
        lines.append('|---|---|---|---|---|---|---|')
        pairs = []
        for repeat in repeats:
            one_run = next((run for run in by_mode['one'] if run['rep'] == repeat), None)
            racks_run = next((run for run in by_mode['racks'] if run['rep'] == repeat), None)
            if not one_run or not racks_run:
                continue
            router_one, router_racks = one_run['dropouts_by'].get('router', 0), racks_run['dropouts_by'].get('router', 0)
            pairs.append((one_run['dropouts_min'], racks_run['dropouts_min'], router_one, router_racks))
            ratio = lambda numerator, denominator: f'{numerator / denominator:.2f}' if denominator else ('—' if not numerator else '∞')
            lines.append(f'| {repeat} | {one_run["start"][11:]} / {racks_run["start"][11:]} | {one_run["load"]} / {racks_run["load"]} | '
                         f'{one_run["dropouts_min"]} ({router_one}, {one_run["late_min"]}) | '
                         f'{racks_run["dropouts_min"]} ({router_racks}, {racks_run["late_min"]}) | '
                         f'{ratio(racks_run["dropouts_min"], one_run["dropouts_min"])} | {ratio(router_racks, router_one)} |')
        if pairs:
            median_one = statistics.median(pair[0] for pair in pairs)
            median_racks = statistics.median(pair[1] for pair in pairs)
            median_router_one = statistics.median(pair[2] for pair in pairs)
            median_router_racks = statistics.median(pair[3] for pair in pairs)
            total_rule = median_racks <= median_one
            router_rule = median_router_racks <= 2 * median_router_one
            lines.append('')
            lines.append(f'Rule: median total dropouts / min of `racks` ≤ `one`: {median_racks:g} ≤ {median_one:g} → '
                         f'{"yes" if total_rule else "no"}; '
                         f'median router dropouts / min of `racks` ≤ 2 × `one`: {median_router_racks:g} ≤ {2 * median_router_one:g} → '
                         f'{"yes" if router_rule else "no"}. '
                         + (f'**Met** ({len(pairs)} matched runs).' if total_rule and router_rule and len(pairs) >= 3 else
                            f'**Not met** ({len(pairs)} matched run(s); 3 needed).' if total_rule and router_rule else '**Not met.**'))
        lines.append('')
    return '\n'.join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__.split('\n')[0],
                                 formatter_class=argparse.RawDescriptionHelpFormatter,
                                 epilog='See the module docstring (Usage, Tutorial) and docs/GPU.md §5.')
    parser.add_argument('--repeat', type=int, default=3, help='repeats of every mode (default 3)')
    parser.add_argument('--modes', default='none,one,racks', help='comma list of none, one, racks')
    parser.add_argument('--bin', default=default_bin(), help='the Tap binary (copied for each run)')
    parser.add_argument('--port', type=int, default=18571, help='first spare port; `racks` uses the next (default 18571)')
    parser.add_argument('--warm-one', type=float, default=40, help='warm-up of `one`, s (default 40)')
    parser.add_argument('--warm-racks', type=float, default=60, help='warm-up of `racks`, s (default 60)')
    parser.add_argument('--secs', type=float, default=60, help='measured window, s (default 60)')
    parser.add_argument('--full-bench', action='store_true', help='run `bench all` instead of `bench all --quick`')
    parser.add_argument('--dir', help='output folder (default utils/gpu/target/matrix/<UTC time>)')
    parser.add_argument('--table', metavar='DIR', help='only rebuild the table from the run-*.json of DIR')
    parser.add_argument('--dry-run', action='store_true', help='print the plan and stop')
    arguments = parser.parse_args()
    if arguments.table:
        print(table(arguments.table))
        return
    modes = [mode.strip() for mode in arguments.modes.split(',') if mode.strip()]
    for mode in modes:
        if mode not in MODES:
            parser.error(f'unknown mode {mode}')
    if any(mode != 'none' for mode in modes) and not (arguments.bin and os.path.exists(arguments.bin)):
        parser.error('no Tap binary: build it (cargo build --release) or give --bin')
    if arguments.port <= LIVE_PORT + 1 and arguments.port + 1 >= LIVE_PORT:
        parser.error('--port must stay clear of the live Tap (8467)')
    arguments.dir = arguments.dir or os.path.join(GPU, 'target/matrix', time.strftime('%Y%m%dT%H%M%SZ', time.gmtime()))
    plan = []
    for repeat in range(1, arguments.repeat + 1):
        first_mode = (repeat - 1) % len(modes)
        plan += [(repeat, mode) for mode in modes[first_mode:] + modes[:first_mode]]   # a rotating order: no mode always runs first
    print(f'plan ({len(plan)} runs, about {sum(15 if mode == "none" else 110 + (arguments.warm_one if mode == "one" else arguments.warm_racks) for _, mode in plan) / 60:.0f} min): '
          + ', '.join(f'{repeat}:{mode}' for repeat, mode in plan), file=sys.stderr)
    print(f'bin {arguments.bin}; ports {arguments.port} (one), {arguments.port + 1} (racks); out {arguments.dir}', file=sys.stderr)
    if arguments.dry_run:
        return
    os.makedirs(arguments.dir, exist_ok=True)
    build_bench()
    for repeat, mode in plan:
        if os.path.exists(os.path.join(arguments.dir, f'run-{repeat}-{mode}.json')):
            print(f'run {repeat} {mode}: kept from an earlier pass (same --dir)', file=sys.stderr)
            continue
        if mode == 'none':
            start_stamp = time.strftime('%Y-%m-%dT%H:%M:%S', time.gmtime())
            load = round(os.getloadavg()[0], 1)
            bench_output, bench_seconds = run_bench(arguments)
            result = dict(mode='none', rep=repeat, start=start_stamp, load=load, bench_secs=round(bench_seconds, 1))
        else:
            result, bench_output = run_tap(mode, arguments.port + (0 if mode == 'one' else 1), repeat, arguments)
        result['kernels'] = {'\t'.join(key): value for key, value in parse_bench(bench_output).items()}
        with open(os.path.join(arguments.dir, f'bench-{repeat}-{mode}.md'), 'w') as bench_file:
            bench_file.write(bench_output)
        with open(os.path.join(arguments.dir, f'run-{repeat}-{mode}.json'), 'w') as run_file:
            json.dump(result, run_file, indent=1)
        print(f'run {repeat} {mode}: load {result["load"]}' + (f', dropouts/min {result["dropouts_min"]} '
              f'(router {result["dropouts_by"].get("router", 0)}), late {result["late_min"]}, polls {result["polls_min"]}, '
              f'CPU {result["cpu_pct"]} %, PSS {result["pss_mb"]} MB, {result["processes"]} processes' if mode != 'none' else '')
              + f', {len(result["kernels"])} kernel rows', file=sys.stderr, flush=True)
    markdown = table(arguments.dir)
    with open(os.path.join(arguments.dir, 'matrix.md'), 'w') as matrix_file:
        matrix_file.write(markdown + '\n')
    print(markdown)


if __name__ == '__main__':
    main()
