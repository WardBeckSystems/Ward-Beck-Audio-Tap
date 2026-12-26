#!/usr/bin/env python3
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""Reads what a running Tap costs: one table from /proc (Ward-Beck-Audio-Tap#38).

Purpose:  a reading that can be repeated, to record one idle figure for each release.
Function: finds the Tap's supervisor and every process below it, samples them twice and prints the processes, the
          processor time (percent of one core), the wakes each second, the threads and the memory. Wakes are the
          voluntary context switches of the threads that live for the whole sample.
Reads:    /proc only. It sends the Tap nothing, so it does not wake it.
Writes:   the table to the standard output.
Needs:    Linux; for an idle figure a quiet machine, nothing routed and no page open.
Usage:    python3 linux/tap-idle-reading.py [--seconds 30] [--supervisor NUMBER] [--top 10] [--self-test]
Related:  linux/tap-modules-measure.py (the cost of each module, on a throwaway Tap).
"""

import argparse
import os
import pathlib
import sys
import time

PROCESS_FOLDER = pathlib.Path("/proc")
NAME_PREFIX = "ward-beck"


def parse_process_line(text):
    """Gives (name, parent, processor ticks) of one process line of /proc. A name can hold spaces and brackets."""
    name = text[text.index("(") + 1:text.rindex(")")]
    fields = text[text.rindex(")") + 1:].split()
    return name, int(fields[1]), int(fields[11]) + int(fields[12])


def parse_status(text):
    """Gives the numbers of one /proc status file by their names (memory in kilobytes)."""
    numbers = {}
    for line in text.splitlines():
        name, _, value = line.partition(":")
        words = value.split()
        if words and words[0].isdigit():
            numbers[name] = int(words[0])
    return numbers


def tree(parents, names, supervisor=None):
    """Gives the processes of the Tap: the supervisor (or each topmost process named ward-beck…) and all below it."""
    roots = {supervisor} if supervisor else {
        process for process, name in names.items()
        if name.startswith(NAME_PREFIX) and not names.get(parents.get(process), "").startswith(NAME_PREFIX)}
    found = set(root for root in roots if root in names)
    grown = True
    while grown:
        below = {process for process, parent in parents.items() if parent in found} - found
        grown = bool(below)
        found |= below
    return found


def read(path):
    """Gives the text of a /proc file, or "" when its process is gone."""
    try:
        return path.read_text()
    except OSError:
        return ""


def sample(supervisor):
    """Gives {process: (name, ticks, {thread: wakes}, status numbers)} of the Tap now."""
    names, parents, ticks = {}, {}, {}
    for folder in PROCESS_FOLDER.iterdir():
        if folder.name.isdigit() and (text := read(folder / "stat")):
            process = int(folder.name)
            names[process], parents[process], ticks[process] = parse_process_line(text)
    taken = {}
    for process in tree(parents, names, supervisor):
        folder = PROCESS_FOLDER / str(process)
        try:
            threads = list((folder / "task").iterdir())
        except OSError:
            continue
        wakes = {thread.name: parse_status(read(thread / "status")).get("voluntary_ctxt_switches", 0) for thread in threads}
        taken[process] = (names[process], ticks[process], wakes, parse_status(read(folder / "status")))
    return taken


def reading(before, after, seconds, ticks_each_second):
    """Gives one row for each process that lived for the whole sample."""
    rows = []
    for process, (name, ticks, wakes, status) in after.items():
        if process not in before:
            continue
        _, ticks_before, wakes_before, _ = before[process]
        rows.append({
            "process": process,
            "name": name,
            "percent": 100 * (ticks - ticks_before) / ticks_each_second / seconds,
            "wakes": sum(count - wakes_before[thread] for thread, count in wakes.items() if thread in wakes_before) / seconds,
            "threads": len(wakes),
            "anonymous": status.get("RssAnon", 0) / 1000,
            "shared": status.get("RssShmem", 0) / 1000,
        })
    return rows


def table(rows, seconds, top):
    """Gives the printed table: the totals, then the `top` processes by processor time."""
    total = {key: sum(row[key] for row in rows) for key in ("percent", "wakes", "threads", "anonymous", "shared")}
    lines = [
        f"sample {seconds:.0f} s: {len(rows)} processes, {total['threads']} threads",
        f"processor {total['percent']:.1f} % of one core, {total['wakes']:.0f} wakes/s",
        f"memory {total['anonymous']:.0f} MB anonymous, {total['shared']:.0f} MB shared (summed over processes)",
        "",
        "  percent   wakes/s  threads  anonymous MB  shared MB  process",
    ]
    for row in sorted(rows, key=lambda row: row["percent"], reverse=True)[:top]:
        lines.append(f"  {row['percent']:7.1f}  {row['wakes']:8.0f}  {row['threads']:7}  {row['anonymous']:12.0f}  "
                     f"{row['shared']:9.0f}  {row['name']} ({row['process']})")
    return "\n".join(lines)


def self_test():
    """Checks the parsing and the sums on made-up /proc text."""
    name, parent, ticks = parse_process_line("7 (ward beck) x) S 3 7 7 0 -1 0 0 0 0 0 250 50 0 0 20 0 1 0")
    assert (name, parent, ticks) == ("ward beck) x", 3, 300), (name, parent, ticks)
    assert parse_status("Name:\tward\nRssAnon:\t  2000 kB\nvoluntary_ctxt_switches:\t9\n") == {"RssAnon": 2000, "voluntary_ctxt_switches": 9}
    names = {1: "init", 2: "ward-beck-audio", 3: "ward-beck-coms", 4: "pactl", 5: "bash"}
    parents = {1: 0, 2: 1, 3: 2, 4: 3, 5: 1}
    assert tree(parents, names) == {2, 3, 4}
    assert tree(parents, names, 3) == {3, 4}
    before = {2: ("a", 100, {"2": 10}, {})}
    after = {2: ("a", 400, {"2": 40, "9": 1000}, {"RssAnon": 3000}), 3: ("new", 1, {}, {})}
    rows = reading(before, after, 10.0, 100)
    assert len(rows) == 1 and rows[0]["percent"] == 30.0 and rows[0]["wakes"] == 3.0 and rows[0]["anonymous"] == 3.0, rows
    assert "1 processes, 2 threads" in table(rows, 10.0, 5)
    print("tap-idle-reading: ok")


def main():
    """Reads the arguments and prints one reading."""
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--seconds", type=float, default=30, help="length of the sample")
    parser.add_argument("--supervisor", type=int, help="the process number of the supervisor (when two Taps run)")
    parser.add_argument("--top", type=int, default=10, help="the number of processes listed")
    parser.add_argument("--self-test", action="store_true", help="check the parsing and stop")
    arguments = parser.parse_args()
    if arguments.self_test:
        return self_test()
    before, start = sample(arguments.supervisor), time.monotonic()
    if not before:
        sys.exit("no Tap is running")
    time.sleep(arguments.seconds)
    after, seconds = sample(arguments.supervisor), time.monotonic() - start
    print(table(reading(before, after, seconds, os.sysconf("SC_CLK_TCK")), seconds, arguments.top))


if __name__ == "__main__":
    main()
