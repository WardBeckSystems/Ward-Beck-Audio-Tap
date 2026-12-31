#!/usr/bin/env python3
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""The signing step of the release, run here with a key that is thrown away.

Function: takes the text of the step "Sign site.zip" out of .github/workflows/release.yml and runs it in a temporary
folder: with the right key it writes a site.zip.sig that openssl accepts; with no key, or with another key than the
committed public one, it stops the publish. The private key file is gone afterwards.

Why: the step ran only in a real release, so a fault in it showed when the release was already half made.

Reads:  .github/workflows/release.yml.
Writes: a temporary folder, removed at the end.
Needs:  bash, openssl.
Usage:  python3 -I host/tests/site-signing.py
        exit 1 when a case fails.
"""
import pathlib
import subprocess
import sys
import tempfile
import textwrap

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent
STEP = '      - name: Sign site.zip\n'


def step_script():
    """Gives the shell text of the step. Why: what runs in the release is what is tested."""
    after = (ROOT / '.github/workflows/release.yml').read_text(encoding='utf-8').split(STEP, 1)[1]
    lines = after.split('        run: |\n', 1)[1].splitlines()
    body = []
    for line in lines:
        if line.strip() and not line.startswith(' ' * 10):
            break
        body.append(line)
    return textwrap.dedent('\n'.join(body))


def openssl(*arguments, **options):
    return subprocess.run(['openssl', *arguments], check=True, capture_output=True, **options).stdout


def new_key():
    """Gives (the private key as PEM (Privacy-Enhanced Mail) text, the public key as hexadecimal text)."""
    private = openssl('genpkey', '-algorithm', 'ed25519')
    return private.decode(), openssl('pkey', '-pubout', '-outform', 'DER', input=private)[-32:].hex()


def run_step(secret, public):
    """Runs the step in a new folder. Gives (exit code, output, the signature is good, a private key file stays)."""
    with tempfile.TemporaryDirectory() as folder:
        root = pathlib.Path(folder)
        for name in ('apps/siteupdate', 'assets', 'runner'):
            (root / name).mkdir(parents=True)
        (root / 'apps/siteupdate/site-signing-key.pub').write_text(f'# a comment\n{public}\n')
        (root / 'assets/site.zip').write_bytes(b'the site')
        done = subprocess.run(['bash', '-e', '-o', 'pipefail', '-c', step_script()], cwd=root, capture_output=True, text=True,
                              env={'PATH': '/usr/bin:/bin', 'RUNNER_TEMP': str(root / 'runner'), 'SITE_SIGNING_KEY': secret})
        signature = root / 'assets/site.zip.sig'
        good = False
        if signature.is_file():
            # the public key in its DER (Distinguished Encoding Rules) form: a fixed start, then the 32 bytes
            (root / 'public.der').write_bytes(bytes.fromhex('302a300506032b6570032100' + public))
            good = subprocess.run(['openssl', 'pkeyutl', '-verify', '-rawin', '-pubin', '-keyform', 'DER', '-inkey', 'public.der',
                                   '-in', 'assets/site.zip', '-sigfile', 'assets/site.zip.sig'], cwd=root, capture_output=True).returncode == 0
        return done.returncode, done.stdout + done.stderr, good, any((root / 'runner').iterdir())


def main():
    private, public = new_key()
    other_private, _ = new_key()
    cases = (
        ('the right key signs', private, 0, True, ''),
        ('no key stops the publish', '', 1, False, 'SITE_SIGNING_KEY is missing'),
        ('another key stops the publish', other_private, 1, False, 'does not match'),
    )
    failed = 0
    for what, secret, wanted_code, wanted_good, wanted_text in cases:
        code, output, good, left = run_step(secret, public)
        passed = code == wanted_code and good == wanted_good and wanted_text in output and not left
        failed += not passed
        print(f'{"ok" if passed else "FAILED"}: {what}' + ('' if passed else f' (exit {code}, signature good: {good}, key file stays: {left})\n{output}'))
    return 1 if failed else 0


if __name__ == '__main__':
    sys.exit(main())
