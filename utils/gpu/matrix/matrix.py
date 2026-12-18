#!/usr/bin/env python3
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""The audio matrix: no Tap / Tap `one` / Tap `racks` × the CPU and GPU kernels, matched runs, one Markdown table.

Purpose
    Measure what a running Tap costs the DSP kernels of utils/gpu (CPU and GPU paths), and what each process mode
    (WBS_PROCESSES=one or racks) costs the Tap itself (dropouts, late passes, CPU, PSS), in runs that are matched:
    the same poller, the same bench, the same load window, the modes interleaved. docs/GPU.md §5,
    docs/PROCESSES.md §1 (the rule before `racks` becomes the default).

Function
    For each repeat, for each mode in a rotating order (none, one, racks; then one, racks, none; …):
      - `one` / `racks`: start a dry-run Tap on a spare port (a copy of the binary, scratch folders, a copy of the live
        state, WBS_DRY_RUN=1, WBS_AES67_TTL=0, nice 19), wait until it answers, warm up 40 s (`one`) or 60 s
        (`racks`), then measure 60 s: five APIs polled every 250 ms (/api/racks, /api/coms, /api/router,
        /api/faders, /api/computer), `bench all --quick` inside the minute, /proc ticks of every process of the
        Tap, PSS from smaps_rollup, the `[dropouts]` lines of the Tap's own log (utils/rackio/src/dropouts.rs).
        Then stop it (SIGTERM, then SIGKILL after 10 s) and remove its folders.
      - `none`: the bench alone.
    Each run is one JSON file. The table is the median of the repeats with min–max for every cell, plus one row
    per repeat of `one` against `racks` and the verdict of the rule of docs/PROCESSES.md §1.

Reads
    The Tap binary (--bin; default: <repo>/target/release/ward-beck-audio-tap, else ~/.local/bin/…), the live state
    (~/.local/state/ward-beck-audio-tap/*.json, default_sink.txt, sdp/) as a read-only copy, the bench
    (utils/gpu/target/release/examples/bench, built with `--features gpu` when missing), /proc.

Writes
    --dir (default utils/gpu/target/matrix/<UTC time>; give the folder of a broken pass to finish it: the runs it
    holds are kept): run-<rep>-<mode>.json, bench-<rep>-<mode>.md,
    tap-<rep>-<mode>.log, matrix.md (the table; also printed). The dry-run Tap's folders live under --dir while it
    runs and are removed after.

Status
    Linux only (/proc, the hard-link names of `racks`). Never touches the installed Tap or port 8467: the ports are
    checked free, and only the processes this script started are stopped (by their pids).

Rerun
    Any time; each run takes about 2 min (`one`), 2.5 min (`racks`), 15 s (`none`). `--table DIR` rebuilds the table
    from the JSON files of an earlier run without running anything.

Needs
    python3 (standard library), cargo for the first bench build, a GPU with Vulkan / Metal / DX12 for the GPU rows
    (without one the bench prints the CPU rows only).

Usage
    python3 -I utils/gpu/matrix/matrix.py                        # 3 repeats, all three modes, about 15 min
    python3 -I utils/gpu/matrix/matrix.py --repeat 1 --modes one,racks
    python3 -I utils/gpu/matrix/matrix.py --table utils/gpu/target/matrix/20261213T160000Z
    python3 -I utils/gpu/matrix/matrix.py --dry-run              # print the plan only

Tutorial
    1. From the Tap's repo, run it with no options. It prints each run as it ends and the table at the end.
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
REPO = os.path.dirname(os.path.dirname(GPU))
LIVE_PORT = 8467
POLLED = ['/api/racks', '/api/coms', '/api/router', '/api/faders', '/api/computer']
MODES = ['none', 'one', 'racks']
LABEL = {'none': 'No Tap', 'one': 'Tap `one`', 'racks': 'Tap `racks`'}


def default_bin():
    for b in [os.path.join(REPO, 'target/release/ward-beck-audio-tap'),
              os.path.expanduser('~/.local/bin/ward-beck-audio-tap')]:
        if os.path.exists(b):
            return b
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
    with socket.socket() as s:
        s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        try:
            s.bind(('127.0.0.1', port))
            return True
        except OSError:
            return False


def descendants(root):
    """The root pid and every process below it (by ppid), plus its process group."""
    kids = collections.defaultdict(list)
    for q in os.listdir('/proc'):
        if not q.isdigit():
            continue
        try:
            s = open(f'/proc/{q}/stat').read()
            f = s[s.rindex(')') + 2:].split()
            kids[int(f[1])].append(int(q))
            if int(f[2]) == root:
                kids[-1].append(int(q))
        except (OSError, ValueError):
            pass
    out, todo = set(), [root] + kids[-1]
    while todo:
        p = todo.pop()
        if p in out:
            continue
        out.add(p)
        todo += kids[p]
    return [p for p in out if os.path.exists(f'/proc/{p}')]


def ticks(pids):
    o = {}
    for q in pids:
        try:
            for t in os.listdir(f'/proc/{q}/task'):
                s = open(f'/proc/{q}/task/{t}/stat').read()
                n = s[s.index('(') + 1:s.rindex(')')]
                f = s[s.rindex(')') + 2:].split()
                o[(q, t)] = (n, int(f[11]) + int(f[12]))
        except OSError:
            pass
    return o


def pss_mb(pids):
    tot = 0
    for q in pids:
        try:
            for line in open(f'/proc/{q}/smaps_rollup'):
                if line.startswith('Pss:'):
                    tot += int(line.split()[1])
        except OSError:
            pass
    return tot / 1024


DROP = re.compile(r'\[dropouts\] (\S+): (\d+) dropout\(s\).*?and (\d+) late')


def dropouts(log, since):
    """Sums the `[dropouts]` lines written at or after `since` (UTC, ISO), by job."""
    d = late = 0
    by = collections.Counter()
    late_by = collections.Counter()
    try:
        for line in open(log, errors='replace'):
            if '[dropouts]' in line and line[:23] >= since:
                m = DROP.search(line)
                if m:
                    d += int(m.group(2))
                    late += int(m.group(3))
                    by[m.group(1)] += int(m.group(2))
                    late_by[m.group(1)] += int(m.group(3))
    except FileNotFoundError:
        pass
    return d, late, dict(by), dict(late_by)


def run_bench(args):
    t = time.time()
    r = subprocess.run(['nice', '-n', '19', bench_path(), 'all'] + (['--quick'] if not args.full_bench else []),
                       capture_output=True, text=True, cwd=GPU)
    return r.stdout, time.time() - t


def run_tap(mode, port, rep, args):
    """One measured minute of a dry-run Tap in `mode` on `port`, with the bench inside the minute."""
    assert port != LIVE_PORT and mode in ('one', 'racks')
    if not port_free(port):
        raise SystemExit(f'port {port} is in use; pick other spare ports with --port')
    d = os.path.join(args.dir, f'tap-{rep}-{mode}')
    shutil.rmtree(d, ignore_errors=True)
    for x in ['bin', 'shm', 'log', 'carts', 'config/ward-beck-audio-tap', 'data', 'state/ward-beck-audio-tap']:
        os.makedirs(os.path.join(d, x))
    live = os.path.expanduser('~/.local/state/ward-beck-audio-tap')
    if os.path.isdir(live):
        for f in os.listdir(live):
            p = os.path.join(live, f)
            if f.endswith('.json') or f == 'default_sink.txt':
                shutil.copy(p, f'{d}/state/ward-beck-audio-tap/{f}')
            elif f == 'sdp' and os.path.isdir(p):
                shutil.copytree(p, f'{d}/state/ward-beck-audio-tap/sdp')
    with open(f'{d}/config/ward-beck-audio-tap/tap.json', 'w') as fh:
        json.dump({'snmp': False, 'profile': 'full', 'test_mode': False}, fh)
    # a copy of the binary, so that `racks` makes its hard-link names here and not beside the installed one
    exe = f'{d}/bin/ward-beck-audio-tap'
    shutil.copy2(args.bin, exe)
    env = dict(os.environ, **tap_port_env(), WBS_PROCESSES=mode, WBS_PORT=str(port), WBS_SHM_BASE=f'{d}/shm',
               WBS_LOG_FILE=f'{d}/log/tap.log', WBS_CARTS_DIR=f'{d}/carts',
               WBS_CONFIG=f'{d}/config/ward-beck-audio-tap/tap.json', XDG_CONFIG_HOME=f'{d}/config',
               XDG_DATA_HOME=f'{d}/data', XDG_STATE_HOME=f'{d}/state', WBS_DRY_RUN='1', WBS_AES67_TTL='0',
               WBS_NO_BROWSER='1', WBS_PANEL_PORTS='0')
    p = subprocess.Popen(['nice', '-n', '19', exe, '--headless', '--site', 'off'], env=env, stdin=subprocess.DEVNULL,
                         stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
    root = p.pid
    hz = os.sysconf('SC_CLK_TCK')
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
        time.sleep(args.warm_one if mode == 'one' else args.warm_racks)
        t0 = time.strftime('%Y-%m-%dT%H:%M:%S', time.gmtime())
        load0 = os.getloadavg()[0]
        stop = threading.Event()
        polls = [0, 0]

        def poll():
            while not stop.is_set():
                for u in POLLED:
                    try:
                        urllib.request.urlopen(f'http://127.0.0.1:{port}{u}', timeout=5).read()
                        polls[0] += 1
                    except Exception:
                        polls[1] += 1
                stop.wait(0.25)
        th = threading.Thread(target=poll, daemon=True)
        th.start()
        pids = descendants(root)
        a = ticks(pids)
        ta = time.time()
        bout, bsecs = run_bench(args)
        rest = args.secs - (time.time() - ta)
        if rest > 0:
            time.sleep(rest)
        pids = descendants(root)
        b = ticks(pids)
        T = time.time() - ta
        stop.set()
        th.join(10)
        grp = collections.Counter()
        tot = 0.0
        for k, (n, v) in b.items():
            dv = (v - a.get(k, (n, v))[1]) / hz / T * 100
            tot += dv
            grp[re.sub(r'[.\-]?\d+$', '', n)] += dv
        dj, dl, by, late_by = dropouts(f'{d}/log/tap.log', t0)
        per_min = 60.0 / T
        return dict(mode=mode, rep=rep, port=port, start=t0, load=round(load0, 1), up_secs=round(up, 1),
                    secs=round(T, 1), bench_secs=round(bsecs, 1), processes=len(pids), threads=len(b),
                    cpu_pct=round(tot, 1), pss_mb=round(pss_mb(pids)),
                    dropouts_min=round(dj * per_min), late_min=round(dl * per_min),
                    dropouts_by={k: round(v * per_min) for k, v in by.items()},
                    late_by={k: round(v * per_min) for k, v in late_by.items()},
                    polls_min=round(polls[0] * per_min), poll_fail_min=round(polls[1] * per_min),
                    groups={g: round(v, 1) for g, v in grp.most_common(25)}), bout
    finally:
        pids = descendants(root)
        try:
            os.kill(root, signal.SIGTERM)
        except ProcessLookupError:
            pass
        try:
            p.wait(10)
        except subprocess.TimeoutExpired:
            pass
        for q in set(pids + descendants(root)):
            try:
                os.kill(q, signal.SIGKILL)
            except (ProcessLookupError, PermissionError):
                pass
        try:
            p.wait(5)
        except subprocess.TimeoutExpired:
            pass
        time.sleep(1)
        left = [q for q in pids if os.path.exists(f'/proc/{q}')]
        if left:
            print(f'warning: left running {left}', file=sys.stderr)
        if os.path.exists(f'{d}/log/tap.log'):
            shutil.copy(f'{d}/log/tap.log', os.path.join(args.dir, f'tap-{rep}-{mode}.log'))
        shutil.rmtree(d, ignore_errors=True)


ROW = re.compile(r'^\| *(mix|stft|meter|M466S NR) *\| *([^|]+?) *\| *([^|]+?) *\| *([\d.]+) *\| *([\d.]+) *\| *([\d.]+) *\|')


def parse_bench(md):
    """The kernel rows of the bench: (kernel, size, path) -> (p50 ms, p99 ms, CPU %)."""
    out = {}
    for line in md.splitlines():
        m = ROW.match(line)
        if m:
            out[(m.group(1), m.group(2), m.group(3))] = tuple(float(m.group(i)) for i in (4, 5, 6))
    return out


def med(xs, nd=1):
    xs = [x for x in xs if x is not None]
    if not xs:
        return '—'
    f = (lambda v: f'{v:.{nd}f}') if nd else (lambda v: f'{round(v)}')
    if len(xs) == 1:
        return f(xs[0])
    return f'{f(statistics.median(xs))} ({f(min(xs))}–{f(max(xs))})'


def table(dirpath):
    runs = []
    for f in sorted(os.listdir(dirpath)):
        if f.startswith('run-') and f.endswith('.json'):
            with open(os.path.join(dirpath, f)) as fh:
                runs.append(json.load(fh))
    modes = [m for m in MODES if any(r['mode'] == m for r in runs)]
    by = {m: [r for r in runs if r['mode'] == m] for m in modes}
    reps = sorted({r['rep'] for r in runs})
    L = []
    t = [r.get('start') for r in runs if r.get('start')]
    loads = [r['load'] for r in runs if r.get('load') is not None]
    L.append(f'Audio matrix: {len(reps)} repeat(s), {", ".join(modes)}; {min(t) if t else "?"} … {max(t) if t else "?"} '
             f'UTC; load {min(loads) if loads else "?"}–{max(loads) if loads else "?"}. '
             f'Each cell: median (min–max) of the repeats.')
    L.append('')
    tap_modes = [m for m in modes if m != 'none']
    if tap_modes:
        secs = round(statistics.median(r['secs'] for m in tap_modes for r in by[m]))
        L.append(f'### The Tap in each mode ({secs} s measured, bench inside it, five APIs polled every 250 ms; '
                 f'counts per minute)')
        L.append('')
        L.append('| Measure | ' + ' | '.join(LABEL[m] for m in tap_modes) + ' |')
        L.append('|---|' + '---|' * len(tap_modes))
        jobs = sorted({j for m in tap_modes for r in by[m] for j in r['dropouts_by']})
        rows = [('Processes', lambda r: r['processes'], 0), ('Threads', lambda r: r['threads'], 0),
                ('CPU % (all processes)', lambda r: r['cpu_pct'], 1), ('PSS MB', lambda r: r['pss_mb'], 0),
                ('**Dropouts / min, total**', lambda r: r['dropouts_min'], 0)]
        rows += [(f'Dropouts / min, {j}', (lambda j: lambda r: r['dropouts_by'].get(j, 0))(j), 0) for j in jobs]
        rows += [('Late passes / min', lambda r: r['late_min'], 0), ('Polls answered / min', lambda r: r['polls_min'], 0),
                 ('Polls failed / min', lambda r: r.get('poll_fail_min', 0), 0),
                 ('Load (1 min) at the start', lambda r: r['load'], 1)]
        for name, fn, nd in rows:
            L.append(f'| {name} | ' + ' | '.join(med([fn(r) for r in by[m]], nd) for m in tap_modes) + ' |')
        L.append('')
    kern = {}
    for m in modes:
        for r in by[m]:
            for k, v in r.get('kernels', {}).items():
                kern.setdefault(tuple(k.split('\t')), {}).setdefault(m, []).append(v)
    if kern:
        L.append('### The kernels, CPU and GPU (`bench all --quick`; p50 ms (min–max), median p99 ms, median CPU % of one core)')
        L.append('')
        L.append('| Kernel | Size | Path | ' + ' | '.join(LABEL[m] for m in modes) + ' |')
        L.append('|---|---|---|' + '---|' * len(modes))
        order = {'mix': 0, 'stft': 1, 'M466S NR': 2, 'meter': 3}
        num = lambda t: [float(x) for x in re.findall(r'[\d.]+', t)]
        for k in sorted(kern, key=lambda k: (order.get(k[0], 9), num(k[1])[::-1], k[2])):
            cells = []
            for m in modes:
                vs = kern[k].get(m, [])
                if not vs:
                    cells.append('—')
                    continue
                cells.append(f'{med([v[0] for v in vs], 3)}; p99 {statistics.median(v[1] for v in vs):.3f}; '
                             f'{statistics.median(v[2] for v in vs):.1f} %')
            L.append(f'| {k[0]} | {k[1]} | {k[2]} | ' + ' | '.join(cells) + ' |')
        L.append('')
    if 'one' in by and 'racks' in by:
        L.append('### `one` against `racks`, each repeat (the rule of docs/PROCESSES.md §1)')
        L.append('')
        L.append('| Repeat | Start (UTC) one / racks | Load | Dropouts / min `one` (router, late) | '
                 'Dropouts / min `racks` (router, late) | racks ÷ one, total | racks ÷ one, router |')
        L.append('|---|---|---|---|---|---|---|')
        pairs = []
        for rep in reps:
            o = next((r for r in by['one'] if r['rep'] == rep), None)
            k = next((r for r in by['racks'] if r['rep'] == rep), None)
            if not o or not k:
                continue
            ro, rk = o['dropouts_by'].get('router', 0), k['dropouts_by'].get('router', 0)
            pairs.append((o['dropouts_min'], k['dropouts_min'], ro, rk))
            q = lambda a, b: f'{a / b:.2f}' if b else ('—' if not a else '∞')
            L.append(f'| {rep} | {o["start"][11:]} / {k["start"][11:]} | {o["load"]} / {k["load"]} | '
                     f'{o["dropouts_min"]} ({ro}, {o["late_min"]}) | {k["dropouts_min"]} ({rk}, {k["late_min"]}) | '
                     f'{q(k["dropouts_min"], o["dropouts_min"])} | {q(rk, ro)} |')
        if pairs:
            mo = statistics.median(p[0] for p in pairs)
            mk = statistics.median(p[1] for p in pairs)
            mro = statistics.median(p[2] for p in pairs)
            mrk = statistics.median(p[3] for p in pairs)
            a = mk <= mo
            b = mrk <= 2 * mro
            L.append('')
            L.append(f'Rule: median total dropouts / min of `racks` ≤ `one`: {mk:g} ≤ {mo:g} → {"yes" if a else "no"}; '
                     f'median router dropouts / min of `racks` ≤ 2 × `one`: {mrk:g} ≤ {2 * mro:g} → '
                     f'{"yes" if b else "no"}. '
                     + (f'**Met** ({len(pairs)} matched runs).' if a and b and len(pairs) >= 3 else
                        f'**Not met** ({len(pairs)} matched run(s); 3 needed).' if a and b else '**Not met.**'))
        L.append('')
    return '\n'.join(L)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split('\n')[0],
                                 formatter_class=argparse.RawDescriptionHelpFormatter,
                                 epilog='See the module docstring (Usage, Tutorial) and docs/GPU.md §5.')
    ap.add_argument('--repeat', type=int, default=3, help='repeats of every mode (default 3)')
    ap.add_argument('--modes', default='none,one,racks', help='comma list of none, one, racks')
    ap.add_argument('--bin', default=default_bin(), help='the Tap binary (copied for each run)')
    ap.add_argument('--port', type=int, default=18571, help='first spare port; `racks` uses the next (default 18571)')
    ap.add_argument('--warm-one', type=float, default=40, help='warm-up of `one`, s (default 40)')
    ap.add_argument('--warm-racks', type=float, default=60, help='warm-up of `racks`, s (default 60)')
    ap.add_argument('--secs', type=float, default=60, help='measured window, s (default 60)')
    ap.add_argument('--full-bench', action='store_true', help='run `bench all` instead of `bench all --quick`')
    ap.add_argument('--dir', help='output folder (default utils/gpu/target/matrix/<UTC time>)')
    ap.add_argument('--table', metavar='DIR', help='only rebuild the table from the run-*.json of DIR')
    ap.add_argument('--dry-run', action='store_true', help='print the plan and stop')
    args = ap.parse_args()
    if args.table:
        print(table(args.table))
        return
    modes = [m.strip() for m in args.modes.split(',') if m.strip()]
    for m in modes:
        if m not in MODES:
            ap.error(f'unknown mode {m}')
    if any(m != 'none' for m in modes) and not (args.bin and os.path.exists(args.bin)):
        ap.error('no Tap binary: build it (cargo build --release) or give --bin')
    if args.port <= LIVE_PORT + 1 and args.port + 1 >= LIVE_PORT:
        ap.error('--port must stay clear of the live Tap (8467)')
    args.dir = args.dir or os.path.join(GPU, 'target/matrix', time.strftime('%Y%m%dT%H%M%SZ', time.gmtime()))
    plan = []
    for rep in range(1, args.repeat + 1):
        k = (rep - 1) % len(modes)
        plan += [(rep, m) for m in modes[k:] + modes[:k]]   # a rotating order: no mode always runs first
    print(f'plan ({len(plan)} runs, about {sum(15 if m == "none" else 110 + (args.warm_one if m == "one" else args.warm_racks) for _, m in plan) / 60:.0f} min): '
          + ', '.join(f'{r}:{m}' for r, m in plan), file=sys.stderr)
    print(f'bin {args.bin}; ports {args.port} (one), {args.port + 1} (racks); out {args.dir}', file=sys.stderr)
    if args.dry_run:
        return
    os.makedirs(args.dir, exist_ok=True)
    build_bench()
    for rep, m in plan:
        if os.path.exists(os.path.join(args.dir, f'run-{rep}-{m}.json')):
            print(f'run {rep} {m}: kept from an earlier pass (same --dir)', file=sys.stderr)
            continue
        if m == 'none':
            t0 = time.strftime('%Y-%m-%dT%H:%M:%S', time.gmtime())
            load = round(os.getloadavg()[0], 1)
            bout, bsecs = run_bench(args)
            res = dict(mode='none', rep=rep, start=t0, load=load, bench_secs=round(bsecs, 1))
        else:
            res, bout = run_tap(m, args.port + (0 if m == 'one' else 1), rep, args)
        res['kernels'] = {'\t'.join(k): v for k, v in parse_bench(bout).items()}
        with open(os.path.join(args.dir, f'bench-{rep}-{m}.md'), 'w') as fh:
            fh.write(bout)
        with open(os.path.join(args.dir, f'run-{rep}-{m}.json'), 'w') as fh:
            json.dump(res, fh, indent=1)
        print(f'run {rep} {m}: load {res["load"]}' + (f', dropouts/min {res["dropouts_min"]} '
              f'(router {res["dropouts_by"].get("router", 0)}), late {res["late_min"]}, polls {res["polls_min"]}, '
              f'CPU {res["cpu_pct"]} %, PSS {res["pss_mb"]} MB, {res["processes"]} processes' if m != 'none' else '')
              + f', {len(res["kernels"])} kernel rows', file=sys.stderr, flush=True)
    md = table(args.dir)
    with open(os.path.join(args.dir, 'matrix.md'), 'w') as fh:
        fh.write(md + '\n')
    print(md)


if __name__ == '__main__':
    main()
