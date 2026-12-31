#!/usr/bin/env python3
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""Reads a file of this crate with the EBU (European Broadcasting Union) ADM (Audio Definition Model) renderer, and renders it.

Why: a file that only its own writer can read proves nothing.
Usage: python3 -I second_reader.py <file> <rendered file> <layout of ITU-R BS.2051, such as 0+5+0>
Writes: the rendered file; on the standard output, as JSON (JavaScript Object Notation), what the renderer found.
Needs: the package `ear` in a virtual environment (`pip install ear "setuptools<80"`); second_reader.rs calls this.
"""
import json
import subprocess
import sys

import numpy
from ear.fileio import openBw64, openBw64Adm


def loudest(path):
    """Gives the largest sample of each channel of a file."""
    with openBw64(path) as reader:
        samples = reader.read(len(reader))
    return [round(float(value), 4) for value in numpy.max(numpy.abs(samples), axis=0)]


def channel_of(track):
    """Gives the channel format of a track, which older files name through its track format and its stream."""
    direct = getattr(track, "audioChannelFormat", None)
    return direct if direct is not None else track.audioTrackFormat.audioStreamFormat.audioChannelFormat


def described(model):
    """Gives what the renderer found of each object: its names, its content and its tracks."""
    objects = []
    for content in model.audioContents:
        for audio_object in content.audioObjects:
            objects.append({
                "content": content.audioContentName,
                "language": content.audioContentLanguage,
                "dialogue": content.dialogue,
                "object": audio_object.audioObjectName,
                "packs": [pack.audioPackFormatName for pack in audio_object.audioPackFormats],
                "tracks": [track.trackIndex for track in audio_object.audioTrackUIDs],
                "channels": [channel_of(track).audioChannelFormatName for track in audio_object.audioTrackUIDs],
            })
    return objects


def main():
    path, rendered, layout = sys.argv[1:4]
    with openBw64Adm(path) as reader:
        reader.adm.validate()
        found = {
            "programmes": [programme.audioProgrammeName for programme in reader.adm.audioProgrammes],
            "objects": described(reader.adm),
        }
    with openBw64(path) as reader:
        found["frames"] = len(reader)
    subprocess.run([sys.executable, "-I", "-m", "ear.cmdline.render_file", "-s", layout, path, rendered], check=True)
    found["rendered"] = loudest(rendered)
    print(json.dumps(found))


if __name__ == "__main__":
    main()
