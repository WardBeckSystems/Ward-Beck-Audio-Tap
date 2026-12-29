#!/usr/bin/env python3
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""Measures what each process of the Tap costs at rest, for the install choice (Ward-Beck-Audio-Tap#84).

Purpose:  the checklists (installer, SETTINGS -> TAP) show what each pick costs.
Function: starts a throwaway split Tap with every module, in a network and process namespace of its own (no sound
          server, no page, nothing routed), samples /proc while it is awake (a request every 5 seconds) and asleep,
          and writes one line for each process. A worker process (turret-1 ...) counts with the process of its plugin.
          The supervisor itself is in every choice and is not listed.
Reads:    the Tap binary; /proc.
Writes:   linux/tap-modules-cost.tsv (--output), which the Tap embeds when it is built: build again to show new figures.
Needs:    Linux with unshare and ip; a machine that is otherwise quiet.
Usage:    python3 linux/tap-modules-measure.py target/release/ward-beck-audio-tap [--seconds 30] [--dry-run]
Related:  linux/tap-modules.tsv, docs/INSTALL-PROFILES.md 2a.
"""

import argparse
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import time
import urllib.request

INSIDE = "WBS_MEASURE_INSIDE"
PORT = 8499


def get(path):
    """Gives the JSON (JavaScript Object Notation) of one GET of the throwaway Tap, or None."""
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:{PORT}{path}", timeout=10) as answer:
            return json.load(answer)
    except (OSError, ValueError):
        return None


def processor_seconds(process_identifier):
    """Gives the processor time that the process has used, in seconds."""
    fields = pathlib.Path(f"/proc/{process_identifier}/stat").read_text().rsplit(")", 1)[1].split()
    return (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK")


def resident_megabytes(process_identifier):
    """Gives the resident memory of the process in megabytes."""
    pages = int(pathlib.Path(f"/proc/{process_identifier}/statm").read_text().split()[1])
    return pages * os.sysconf("SC_PAGE_SIZE") / 1e6


def sample(processes, seconds, awake):
    """Gives {name: percent of one core} over `seconds`."""
    before = {identifier: processor_seconds(identifier) for identifier in processes}
    start = time.monotonic()
    while time.monotonic() - start < seconds:
        if awake:
            get("/api/status")
        time.sleep(min(5.0, max(0.0, seconds - (time.monotonic() - start))))
    elapsed = time.monotonic() - start
    percent = {}
    for identifier, name in processes.items():
        percent[name] = percent.get(name, 0.0) + 100 * (processor_seconds(identifier) - before[identifier]) / elapsed
    return percent


def measure(binary, seconds, output):
    """Starts the throwaway Tap (we are inside the namespace now), samples it and writes the table."""
    subprocess.run(["ip", "link", "set", "lo", "up"], check=True)
    with tempfile.TemporaryDirectory(prefix="wbs-measure-") as folder:
        environment = {name: value for name, value in os.environ.items() if not name.startswith(("WBS_", "PIPEWIRE", "PULSE"))}
        environment.update(
            WBS_PROCESSES="racks", WBS_PORT=str(PORT), WBS_SHM_BASE=f"{folder}/shm", WBS_LOG_FILE=f"{folder}/tap.log",
            WBS_CARTS_DIR=f"{folder}/carts", WBS_CONFIG=f"{folder}/tap.json", XDG_CONFIG_HOME=f"{folder}/config",
            XDG_DATA_HOME=f"{folder}/data", XDG_RUNTIME_DIR=f"{folder}/run", WBS_DRY_RUN="1", WBS_AES67_TTL="0",
            WBS_NO_BROWSER="1", WBS_PANEL_PORTS="0",
        )
        os.mkdir(f"{folder}/run", 0o700)
        tap = subprocess.Popen([str(binary)], env=environment, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            listed = []
            for _ in range(180):
                time.sleep(1)
                listed = (get("/api/processes") or {}).get("racks", [])
                if listed and all(entry["up"] or entry["asleep"] for entry in listed):
                    break
            else:
                sys.exit("the Tap did not start every process in 180 s")
            # A worker process goes with the process of its plugin, as in the install choice.
            owner = {crate: entry["name"] for entry in listed if not entry["worker"] for crate in entry["crates"]}
            processes = {entry["pid"]: owner[entry["crates"][0]] if entry["worker"] else entry["name"] for entry in listed if entry["pid"]}
            print(f"{len(processes)} processes up; awake for {seconds} s ...", flush=True)
            time.sleep(20)
            awake = sample(processes, seconds, True)
            print(f"asleep in 90 s, then {seconds} s ...", flush=True)
            time.sleep(90)
            asleep = sample(processes, seconds, False)
            memory = {}
            for identifier, name in processes.items():
                memory[name] = memory.get(name, 0.0) + resident_megabytes(identifier)
        finally:
            tap.terminate()
            try:
                tap.wait(30)
            except subprocess.TimeoutExpired:
                tap.kill()
    lines = [
        "# Measured cost of each process of the Tap at rest (linux/tap-modules-measure.py). Columns, separated by tabs:",
        "# process, percent of one core awake, percent of one core asleep, resident megabytes.",
        f"# Measured {time.strftime('%Y-%m-%d')}: {seconds} s samples, nothing routed, no page, no PipeWire.",
    ]
    lines += [f"{name}\t{awake[name]:.2f}\t{asleep[name]:.2f}\t{memory[name]:.0f}" for name in sorted(memory)]
    text = "\n".join(lines) + "\n"
    if output:
        output.write_text(text)
    else:
        print(text, end="")


def main():
    """Reads the arguments, then runs itself again inside a namespace of its own."""
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("binary", type=pathlib.Path, help="the built ward-beck-audio-tap")
    parser.add_argument("--seconds", type=int, default=30, help="length of each sample")
    parser.add_argument("--output", type=pathlib.Path, default=pathlib.Path(__file__).resolve().parent.parent / "SUB MODULE - core/linux/tap-modules-cost.tsv")
    parser.add_argument("--dry-run", action="store_true", help="print the table and write nothing")
    arguments = parser.parse_args()
    if not arguments.binary.is_file():
        sys.exit(f"{arguments.binary}: no such file")
    if os.environ.get(INSIDE) != "1":
        os.environ[INSIDE] = "1"
        os.execvp("unshare", ["unshare", "--map-root-user", "--net", "--pid", "--fork", "--mount-proc", "--kill-child",
                              sys.executable, *sys.argv])
    measure(arguments.binary.resolve(), arguments.seconds, None if arguments.dry_run else arguments.output)


if __name__ == "__main__":
    main()
