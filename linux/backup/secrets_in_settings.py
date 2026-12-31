# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""Takes passwords, tokens and keys out of a settings file (WardBeckSystems/WBSps.ca-Site-building-tools#164).

Why a separate file: a backup is copied to other places, so one file decides what is secret. The rule is that of
apps/diagnostics/src/redact.rs: it reads the names, not a list of files, so a module that is added later is covered.

- A field with a secret name ("password", "token", "stream_key" ...) is taken away. The programs read a field that is not
  there as "not set".
- In a text, the login in an address and the value after a secret name and "=" or ":" are taken away.
- Of a pair {"path": ..., "value": ...}, the value goes when the path names a secret.

Only the place of a secret is told, never the secret, its length or a checksum of the file that held it.
"""

import json
import re

SECRET_PARTS = ("password", "passwd", "passphrase", "secret", "token", "community", "credential", "authorization",
                "apikey", "privatekey", "streamkey", "accesskey", "psk")
# snmp.json keeps the community of an SNMP (Simple Network Management Protocol) version 2c source as "user".
MORE_NAMES = {"snmp.json": ("user",)}
# Names with a secret word in them that hold no secret. catalogue-roles.json names the role of a caller who showed the token:
# without the line nobody could lift a legal hold after a restore.
PLAIN_NAMES = {"catalogue-roles.json": ("this-computer-with-token",)}
# The well known default community, and what other programs write in the place of a secret.
NOT_SECRET = ("public", "[removed]", "[redacted]")

LOGIN_IN_ADDRESS = re.compile(r"(://)[^/\s?#\"'\\]*@")
NAME_AND_MARK = re.compile(
    r"(?P<before>[?&]|(?<![A-Za-z0-9_-]))(?P<name>[A-Za-z0-9_-]+)[\"'\\ ]{0,4}[=:][\"'\\ ]{0,4}(?:(?:Bearer|Basic) )?", re.IGNORECASE)
VALUE = re.compile(r"(?<=\")[^\"\\\n]+|(?<=')[^'\\\n]+|[^\s&,;\"'\\)}\]]+")


def is_secret_name(name):
    """Tells if a field name names a secret. A plain "key" does not: the racks keep a side chain source under it."""
    plain = re.sub(r"[^a-z0-9]", "", name.lower())
    return plain in ("pass", "pwd") or any(part in plain for part in SECRET_PARTS)


def holds_something(value):
    """Tells if the value of a secret field is set. A switch, an empty text and nothing hold no secret."""
    if isinstance(value, dict):
        return any(holds_something(item) for item in value.values())
    if isinstance(value, list):
        return any(holds_something(item) for item in value)
    if isinstance(value, str):
        return value != "" and value not in NOT_SECRET
    return value is not None and not isinstance(value, bool)


def clean_text(text):
    """Gives a text without the secrets in it."""
    text = LOGIN_IN_ADDRESS.sub(r"\1", text)
    kept, position = [], 0
    for match in NAME_AND_MARK.finditer(text):
        name = match["name"]
        # "key" is a secret in the query of an address only.
        if not (is_secret_name(name) or (name.lower() == "key" and match["before"])):
            continue
        value = VALUE.match(text, match.end())
        nothing = text.startswith(("[removed]", "[redacted]"), match.end()) or (value and value[0] in NOT_SECRET)
        if value and not nothing and match.end() >= position:
            kept.append(text[position:match.end()])
            position = value.end()
    return "".join(kept) + text[position:]


def names_a_secret(fields):
    """Tells if an object is a pair of a path (or key) that names a secret, and its value."""
    return any(isinstance(fields.get(name), str) and is_secret_name(fields[name]) for name in ("path", "key"))


def clean_object(fields, names, place, places):
    """Gives an object without its secrets, and adds the place of each to `places`."""
    clean = {}
    pair = names_a_secret(fields)
    for name, value in fields.items():
        here = f"{place}/{name}" if place else name
        more_names, plain_names = names
        secret = (is_secret_name(name) and name not in plain_names) or name in more_names or (pair and name == "value")
        if secret and holds_something(value):
            places.append(here)
        else:
            clean[name] = clean_tree(value, names, here, places)
    return clean


def clean_tree(value, names, place, places):
    """Gives a JSON (JavaScript Object Notation) tree without its secrets, and adds the place of each to `places`. `names` is
    (more names that are secrets in this file, names that are none in it)."""
    if isinstance(value, dict):
        return clean_object(value, names, place, places)
    if isinstance(value, list):
        return [clean_tree(item, names, f"{place}/{position}" if place else str(position), places) for position, item in enumerate(value)]
    if isinstance(value, str):
        clean = clean_text(value)
        if clean != value:
            places.append(f"{place} (inside the text)")
        return clean
    return value


def clean_settings(file_name, contents):
    """Gives (the bytes to keep, the places of the secrets) of a JSON file. The bytes stay as they are when it has none.

    Raises ValueError when the bytes are not JSON: the secrets in them cannot be found.
    """
    places = []
    try:
        names = (MORE_NAMES.get(file_name, ()), PLAIN_NAMES.get(file_name, ()))
        clean = clean_tree(json.loads(contents.decode("utf-8")), names, "", places)
    except RecursionError as error:
        raise ValueError("nested too deep") from error
    if not places:
        return contents, places
    return (json.dumps(clean, indent=2, ensure_ascii=False) + "\n").encode("utf-8", "surrogatepass"), places


def text_holds_a_secret(contents):
    """Tells if a file that is not JSON shows a secret, by its text or as a private key. A file with a zero byte is not
    text."""
    if b"\0" in contents:
        return False
    text = contents.decode("utf-8", "replace")
    return "PRIVATE KEY-----" in text or clean_text(text) != text


def lines_with_a_secret(lines):
    """Gives how many lines of a journal (one JSON object on each) hold a secret. Why: a journal is evidence and is not
    changed, so the backup can only warn."""
    count = 0
    for line in lines:
        places = []
        try:
            clean_tree(json.loads(line), ((), ()), "", places)
        except (ValueError, RecursionError):
            continue
        count += bool(places)
    return count
