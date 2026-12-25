# Signing of site.zip

The site self-update downloads `site.zip` from the Tap's GitHub release. `site.zip.sha256` is in the same
release, so it finds a broken download only. The signature `site.zip.sig` (Ed25519) is made with a private key that
is not in the release, and the Tap checks it with the public key in `apps/siteupdate/site-signing-key.pub`.

While the key file names no key, the Tap checks the SHA-256 only and `release.yml` gives a warning.

## Turn it on (one time, by the owner of the repository)

On your own computer, not in a shared folder:

```sh
openssl genpkey -algorithm ed25519 -out site-signing.pem
gh secret set SITE_SIGNING_KEY -R WardBeckSystems/Ward-Beck-Audio-Tap < site-signing.pem
openssl pkey -in site-signing.pem -pubout -outform DER | tail -c 32 | od -An -v -tx1 | tr -d ' \n'; echo
```

1. Keep a copy of `site-signing.pem` in a safe place off line, then delete the file.
2. Put the printed line (64 characters) at the end of `apps/siteupdate/site-signing-key.pub`, commit and push.
3. The next publish signs `site.zip`. Taps built from that commit on refuse an unsigned or wrongly signed site.

The secret must be set before the public key is pushed: with a key and no secret, `publish` stops.

## Change or lose the key

A Tap trusts only the key it was built with. After a change of key, an older Tap refuses the new site
("bad signature") and keeps its own, until the Tap itself is updated.
