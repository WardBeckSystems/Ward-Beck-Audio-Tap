#!/usr/bin/env python3
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""Tests of release-links.py: what it refuses. No network.

Usage: python3 -I host/tests/test_release_links.py
"""
import contextlib
import importlib.util
import io
import pathlib
import tempfile
import unittest

SOURCE = pathlib.Path(__file__).with_name("release-links.py")
SPECIFICATION = importlib.util.spec_from_file_location("release_links", SOURCE)
release_links = importlib.util.module_from_spec(SPECIFICATION)
SPECIFICATION.loader.exec_module(release_links)

BASE = "https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/releases/latest/download/"


def failures(name, assets=None):
    """Gives the number of failed links for one link to `name`."""
    with contextlib.redirect_stdout(io.StringIO()):
        return release_links.check({BASE + name: {"README.md"}}, assets)


class ReleaseLinks(unittest.TestCase):
    def test_a_name_that_no_release_makes_fails(self):
        self.assertEqual(failures("ward-beck-audio-tap-windows.zip"), 1)
        self.assertEqual(failures("ward-beck-audio-tap-dos.zip"), 0)

    def test_a_linked_name_must_be_among_the_built_files(self):
        with tempfile.TemporaryDirectory() as folder:
            assets = pathlib.Path(folder)
            self.assertEqual(failures("ward-beck-audio-tap-dos.zip", assets), 1)
            (assets / "ward-beck-audio-tap-dos.zip").write_bytes(b"")
            self.assertEqual(failures("ward-beck-audio-tap-dos.zip", assets), 0)


if __name__ == "__main__":
    unittest.main()
