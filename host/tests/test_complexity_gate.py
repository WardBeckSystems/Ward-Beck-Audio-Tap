#!/usr/bin/env python3
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""Tests of complexity-gate.py: what it has to refuse. No Clippy, no ruff and no network: their answers are given.

Why: on a tree with nothing new the gate passes, so CI (Continuous Integration) alone does not see it stop working.

Usage: python3 -I host/tests/test_complexity_gate.py
"""
import contextlib
import importlib.util
import io
import json
import pathlib
import unittest
from unittest import mock

SOURCE = pathlib.Path(__file__).with_name("complexity-gate.py")
SPECIFICATION = importlib.util.spec_from_file_location("complexity_gate", SOURCE)
gate = importlib.util.module_from_spec(SPECIFICATION)
SPECIFICATION.loader.exec_module(gate)

TRACKED = {"utils/gpu/src/gpu.rs", "host/tests/listeners.py"}


def clippy_line(file_name, level="warning", code="clippy::cognitive_complexity", message="too complex (41/25)"):
    """Gives one line of `cargo clippy --message-format=json`."""
    return json.dumps({"message": {"code": {"code": code}, "level": level, "message": message, "rendered": message,
                                   "spans": [{"is_primary": True, "file_name": file_name, "line_start": 7}]}})


def python_answer(code, items):
    """Runs python_findings with a ruff that exits `code` and writes `items`."""
    output = items if isinstance(items, str) else json.dumps(items)
    with mock.patch.object(gate, "run", return_value=(code, output, "")), contextlib.redirect_stdout(io.StringIO()):
        return gate.python_findings(TRACKED)


def ruff_item(message):
    return {"filename": str(gate.ROOT / "host/tests/listeners.py"), "location": {"row": 3}, "message": message}


class Comparison(unittest.TestCase):
    def test_new_grown_and_second_of_a_name_fail(self):
        self.assertEqual(len(gate.worse({"new": [30]}, {})), 1)
        self.assertEqual(len(gate.worse({"grown": [31]}, {"grown": [30]})), 1)
        self.assertEqual(len(gate.worse({"second": [30, 26]}, {"second": [30]})), 1)

    def test_the_same_and_a_lower_score_pass(self):
        self.assertEqual(gate.worse({"same": [30], "lower": [27]}, {"same": [30], "lower": [30]}), [])


class Rust(unittest.TestCase):
    def test_a_file_is_named_from_the_folder_of_its_workspace(self):
        expected = {("clippy::cognitive_complexity", "utils/gpu/src/gpu.rs", 7, 41)}
        self.assertEqual(gate.clippy_findings(gate.ROOT / "utils/gpu", clippy_line("src/gpu.rs"), TRACKED), expected)
        whole = str(gate.ROOT / "utils/gpu/src/gpu.rs")
        self.assertEqual(gate.clippy_findings(gate.ROOT / "apps/spectrolith/worker", clippy_line(whole), TRACKED), expected)

    def test_a_file_that_is_not_tracked_is_not_judged(self):
        self.assertEqual(gate.clippy_findings(gate.ROOT, clippy_line("core/src/lib.rs"), TRACKED), set())
        self.assertEqual(gate.clippy_findings(gate.ROOT, clippy_line("/elsewhere/lib.rs"), TRACKED), set())

    def test_a_compile_error_is_shown(self):
        line = clippy_line("src/gpu.rs", level="error", code="E0308", message="mismatched types")
        self.assertIn("mismatched types", gate.compiler_errors(line))


class Python(unittest.TestCase):
    def test_a_score_is_read(self):
        found = python_answer(1, [ruff_item("`check` is too complex (13 > 10)")])
        self.assertEqual(found, {("ruff C901", "host/tests/listeners.py", 3, 13)})

    def test_a_syntax_error_and_a_ruff_that_did_not_run_end_with_exit_2(self):
        for code, items in ((1, [ruff_item("Expected a parameter")]), (1, ""), (2, "")):
            with self.assertRaises(SystemExit) as raised:
                python_answer(code, items)
            self.assertEqual(raised.exception.code, 2)


if __name__ == "__main__":
    unittest.main()
