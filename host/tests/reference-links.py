#!/usr/bin/env python3
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""Every reference document is one link from the read-me (WardBeckSystems/WBSps.ca-Site-building-tools#66).

The reference documents are the Markdown files under docs/ and beside README.md. --add appends the missing ones to the
read-me's "Reference documents" section, each with its own title.

    python3 -I reference-links.py          exit 1: a document that README.md does not link
    python3 -I reference-links.py --add    add the missing links
"""
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(subprocess.check_output(["git", "-C", str(pathlib.Path(__file__).resolve().parent), "rev-parse", "--show-toplevel"], text=True).strip())
HEADING = "## Reference documents"

readme = (ROOT / "README.md").read_text()
tracked = subprocess.check_output(["git", "-C", str(ROOT), "ls-files", "-z", "*.md"], text=True).split("\0")
documents = [name for name in sorted(tracked) if name and (name.startswith("docs/") or "/" not in name) and name != "README.md"]
linked = {target.removeprefix("./") for target in re.findall(r"\]\(([^)#\s]+)(?:#[^)]*)?\)", readme)}
missing = [name for name in documents if name not in linked]

if missing and "--add" in sys.argv[1:]:
    def title(name):
        found = re.search(r"^#+\s+(.+)$", (ROOT / name).read_text(), re.M)
        return found[1].strip() if found else name
    lines = "".join(f"- [{name}]({name}): {title(name)}\n" for name in missing)
    if HEADING in readme:
        readme = readme.replace(HEADING + "\n\n", HEADING + "\n\n" + lines, 1)
    else:
        section = f"{HEADING}\n\n{lines}\n"
        # before the closing sections of a read-me, else at its end
        closing = re.search(r"^## (?:No connection or affiliation|📄 License|License)", readme, re.M)
        readme = readme[:closing.start()] + section + readme[closing.start():] if closing else readme.rstrip("\n") + "\n\n" + section.rstrip("\n") + "\n"
    (ROOT / "README.md").write_text(readme)
    print(f"{len(missing)} links added")
elif missing:
    sys.exit("README.md does not link:\n" + "\n".join(missing))
else:
    print(f"reference documents: {len(documents)} linked from README.md")
