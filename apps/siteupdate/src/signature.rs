// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The signature of `site.zip`: Ed25519, checked against the public key that is built into the Tap
//! (`site-signing-key.pub`).
//!
//! Why a separate file: `site.zip.sha256` comes from the same release as `site.zip`, so it shows a broken download
//! only. Whoever can write the release writes both. The private key is not in the release, so the signature shows
//! who made the zip. release.yml makes it: `openssl pkeyutl -sign -rawin` writes `site.zip.sig` (64 raw bytes).

use ring::signature::{UnparsedPublicKey, ED25519};
use std::path::Path;

/// The key file, built into the Tap. Why: a key from the network proves nothing.
const PUBLIC_KEY_FILE: &str = include_str!("../site-signing-key.pub");

/// The size of an Ed25519 signature. Why: the download of `site.zip.sig` reads no more than it needs.
pub const SIGNATURE_BYTES: usize = 64;

/// Gives the key in the text of the key file. Err when it names none (only comments and empty lines) or a line is not one
/// key. Why: a key that is lost or typed wrong must not turn the check off.
pub fn parse_public_key(text: &str) -> Result<[u8; 32], String> {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')).collect();
    let bad = || "site-signing-key.pub does not hold one key of 64 hexadecimal characters".to_string();
    match lines[..] {
        [] => Err("this Tap was built with no key in site-signing-key.pub: it cannot tell who made a site".into()),
        [line] if line.len() == 64 && line.bytes().all(|byte| byte.is_ascii_hexdigit()) => {
            let mut key = [0u8; 32];
            for (position, byte) in key.iter_mut().enumerate() {
                *byte = u8::from_str_radix(&line[position * 2..position * 2 + 2], 16).map_err(|_| bad())?;
            }
            Ok(key)
        }
        _ => Err(bad()),
    }
}

/// Gives the key of this Tap. Why: the check and the update ask for it.
pub fn public_key() -> Result<[u8; 32], String> {
    parse_public_key(PUBLIC_KEY_FILE)
}

/// Checks `signature` of the file `zip` with `public_key`. Why: the Tap never unpacks a site that the key did not sign.
pub fn verify(zip: &Path, signature: &[u8], public_key: &[u8; 32]) -> Result<(), String> {
    // Ed25519 takes the whole message at once; a site is tens of MB.
    let message = std::fs::read(zip).map_err(|error| format!("{}: {error}", zip.display()))?;
    UnparsedPublicKey::new(&ED25519, public_key).verify(&message, signature).map_err(|_| "bad signature: site.zip.sig does not sign this site.zip with the key of this Tap".to_string())
}

/// A key pair for the tests of this crate: its public key, and what it signs.
#[cfg(test)]
pub mod test_key {
    use ring::signature::{Ed25519KeyPair, KeyPair};

    fn pair() -> Ed25519KeyPair {
        Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap()
    }
    pub fn public() -> [u8; 32] {
        pair().public_key().as_ref().try_into().unwrap()
    }
    pub fn sign(message: &[u8]) -> Vec<u8> {
        pair().sign(message).as_ref().to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Made with a key that was thrown away, by the commands of release.yml:
    // openssl genpkey -algorithm ed25519; openssl pkeyutl -sign -rawin.
    const TEST_KEY: &str = "3fd760a501ede8eb8fca2771b04a65090a0cea1bfea7583b585e576de251cd79";
    const TEST_SIGNATURE: &str = "a10da263920b3e3982145a44c249203b74220f365b20748593c064af469d8f859dacc9ae6cc7edf760e20d8b623e87213f52c856fafa0414156ac646649bc40e";

    /// Gives the bytes of a hexadecimal text. Why: the test vector above.
    fn bytes(text: &str) -> Vec<u8> {
        (0..text.len()).step_by(2).map(|position| u8::from_str_radix(&text[position..position + 2], 16).unwrap()).collect()
    }

    #[test]
    fn an_openssl_signature_passes_and_a_changed_file_does_not() {
        let path = std::env::temp_dir().join(format!("wbs-siteupdate-signature-{}", std::process::id()));
        let key = parse_public_key(TEST_KEY).unwrap();
        std::fs::write(&path, "site").unwrap();
        verify(&path, &bytes(TEST_SIGNATURE), &key).unwrap();
        assert!(verify(&path, &[], &key).is_err(), "no signature");
        assert!(verify(&path, &bytes(TEST_SIGNATURE), &[7; 32]).is_err(), "another key");
        std::fs::write(&path, "evil").unwrap();
        assert!(verify(&path, &bytes(TEST_SIGNATURE), &key).unwrap_err().contains("bad signature"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_key_file_names_one_key() {
        public_key().expect("the committed key file names a key");
        assert!(parse_public_key("# no key yet\n\n").is_err(), "no key");
        assert_eq!(parse_public_key(&format!("# the key\n{}\n", "0a".repeat(32))), Ok([10; 32]));
        assert!(parse_public_key("0a0a").is_err(), "too short");
        assert!(parse_public_key(&"+f".repeat(32)).is_err(), "not hexadecimal");
        assert!(parse_public_key(&format!("{0}\n{0}", "0a".repeat(32))).is_err(), "two keys");
    }
}
