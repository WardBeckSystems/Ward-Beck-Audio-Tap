// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The update of the site on disk: check the SHA-256 and the signature of `site.zip`, unpack it beside the site,
//! swap the folders.
//!
//! Why a separate file: the files on disk are one job, apart from the network (release.rs) and the state (status.rs).
//!
//! For a site in `<dir>/site`, the work folders are its siblings, so that each rename stays on one disk:
//! `site.new.zip`, `site.new/` (the unpacked site), `site.prev/` (the site before, kept for a rollback).
//! The swap is two renames: `site` to `site.prev`, then `site.new` to `site`. On any fault `site/` stays as
//! it was.

use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::signature;

/// The work paths beside a site folder. Why: the update and the rollback use the same names.
pub struct Work {
    pub zip: PathBuf,
    pub new: PathBuf,
    pub previous: PathBuf,
}

/// Gives the work paths of the site `site` (`site.new.zip`, `site.new`, `site.prev`). Why: see the module documents.
pub fn work(site: &Path) -> Work {
    let name = site.file_name().map(|file_name| file_name.to_string_lossy().into_owned()).unwrap_or_else(|| "site".into());
    let at = |extension: &str| site.with_file_name(format!("{name}.{extension}"));
    Work { zip: at("new.zip"), new: at("new"), previous: at("prev") }
}

/// Gives the SHA-256 of a file as lowercase hexadecimal. Why: `verify` compares it with `site.zip.sha256`.
pub fn sha256_hexadecimal(path: &Path) -> Result<String, String> {
    let mut file = std::fs::File::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 16];
    loop {
        let read_count = file.read(&mut buffer).map_err(|error| error.to_string())?;
        if read_count == 0 {
            break;
        }
        hasher.update(&buffer[..read_count]);
    }
    Ok(hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Gives the sum in the text of `site.zip.sha256` (`sha256sum` output: "<hex>  site.zip"). Why: `verify`.
pub fn expected_sum(text: &str) -> Option<String> {
    let sum = text.split_whitespace().next()?.to_ascii_lowercase();
    (sum.len() == 64 && sum.chars().all(|character| character.is_ascii_hexdigit())).then_some(sum)
}

/// Checks the SHA-256 of `zip` against the text of `site.zip.sha256`. Err on a mismatch or a bad sum file.
/// Why: the Tap never unpacks a broken download. Who made the file is a different question (signature.rs).
pub fn verify(zip: &Path, sum_text: &str) -> Result<(), String> {
    let want = expected_sum(sum_text).ok_or("site.zip.sha256 holds no SHA-256")?;
    let got = sha256_hexadecimal(zip)?;
    if got == want {
        Ok(())
    } else {
        Err(format!("checksum mismatch: site.zip is {got}, the release says {want}"))
    }
}

/// Unpacks `zip` into the empty folder `to`, then checks that it is a site (index.html and site-version.json).
/// Entries that point outside the folder are refused. Why: the new site is whole before the swap.
pub fn unpack(zip: &Path, to: &Path) -> Result<(), String> {
    let _ = std::fs::remove_dir_all(to);
    std::fs::create_dir_all(to).map_err(|error| format!("{}: {error}", to.display()))?;
    let file = std::fs::File::open(zip).map_err(|error| format!("{}: {error}", zip.display()))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|error| format!("site.zip: {error}"))?;
    for entry_index in 0..archive.len() {
        let mut entry = archive.by_index(entry_index).map_err(|error| format!("site.zip: {error}"))?;
        let relative_path = entry.enclosed_name().ok_or_else(|| format!("site.zip: {} points outside the site", entry.name()))?;
        let out = to.join(relative_path);
        if entry.is_dir() {
            std::fs::create_dir_all(&out).map_err(|error| format!("{}: {error}", out.display()))?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|error| format!("{}: {error}", parent.display()))?;
        }
        let mut writer = std::fs::File::create(&out).map_err(|error| format!("{}: {error}", out.display()))?;
        std::io::copy(&mut entry, &mut writer).map_err(|error| format!("{}: {error}", out.display()))?;
    }
    for need in ["index.html", "site-version.json"] {
        if !to.join(need).is_file() {
            return Err(format!("site.zip has no {need}"));
        }
    }
    Ok(())
}

/// Swaps `new` in as `site`: an older `site.prev` goes, `site` becomes `site.prev`, `new` becomes `site`.
/// When the second rename fails, `site.prev` goes back to `site`. Why: the page never sees half a site.
pub fn swap_in(site: &Path, new: &Path) -> Result<(), String> {
    let previous = work(site).previous;
    if previous.exists() {
        std::fs::remove_dir_all(&previous).map_err(|error| format!("{}: {error}", previous.display()))?;
    }
    std::fs::rename(site, &previous).map_err(|error| format!("{} to {}: {error}", site.display(), previous.display()))?;
    if let Err(error) = std::fs::rename(new, site) {
        let _ = std::fs::rename(&previous, site);
        return Err(format!("{} to {}: {error}", new.display(), site.display()));
    }
    Ok(())
}

/// Puts `site.prev` back as `site`; the failed site goes. Err when there is no `site.prev`.
/// Why: POST {do: rollback}, when the new site does not load.
pub fn rollback(site: &Path) -> Result<(), String> {
    let previous = work(site).previous;
    if !previous.join("index.html").is_file() {
        return Err("there is no site before this one to go back to".into());
    }
    let bad = site.with_file_name(format!("{}.bad", site.file_name().map(|file_name| file_name.to_string_lossy().into_owned()).unwrap_or_default()));
    let _ = std::fs::remove_dir_all(&bad);
    std::fs::rename(site, &bad).map_err(|error| format!("{} to {}: {error}", site.display(), bad.display()))?;
    if let Err(error) = std::fs::rename(&previous, site) {
        let _ = std::fs::rename(&bad, site);
        return Err(format!("{} to {}: {error}", previous.display(), site.display()));
    }
    let _ = std::fs::remove_dir_all(&bad);
    Ok(())
}

/// The signature of a download and the key that must have made it.
pub struct Signed<'a> {
    pub signature: &'a [u8],
    pub public_key: &'a [u8; 32],
}

/// Checks that the unpacked site in `folder` is the version `version`. Why: an old site.zip with its old good
/// signature, put up again as a newer version, must not go in.
fn same_version(folder: &Path, version: &str) -> Result<(), String> {
    let text = std::fs::read_to_string(folder.join("site-version.json")).map_err(|error| format!("site-version.json: {error}"))?;
    match wbs_common::site::parse_version(&text).and_then(|parsed| parsed.xtm_version) {
        Some(found) if found == version => Ok(()),
        found => Err(format!("site.zip holds version {}, the release says {version}", found.as_deref().unwrap_or("none"))),
    }
}

/// Installs a downloaded `site.zip` (at `work(site).zip`): verify the checksum and the signature, unpack to `site.new`, check the version, swap. `swapping` is called after the checks of the zip
/// passed. The work files go in all cases.
/// Why: the update after the download; one call, so that a fault anywhere keeps `site/`.
pub fn install(site: &Path, sum_text: &str, signed: Signed, version: &str, swapping: impl FnOnce()) -> Result<(), String> {
    let work = work(site);
    let result = verify(&work.zip, sum_text)
        .and_then(|_| signature::verify(&work.zip, signed.signature, signed.public_key))
        .and_then(|_| {
            swapping();
            unpack(&work.zip, &work.new)?;
            same_version(&work.new, version)?;
            swap_in(site, &work.new)
        });
    let _ = std::fs::remove_file(&work.zip);
    let _ = std::fs::remove_dir_all(&work.new);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// A temporary folder. The drop removes it.
    struct TemporaryFolder(PathBuf);
    impl TemporaryFolder {
        /// Makes an empty folder for the test `tag`.
        fn new(tag: &str) -> TemporaryFolder {
            let folder = std::env::temp_dir().join(format!("wbs-siteupdate-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder).unwrap();
            TemporaryFolder(folder)
        }
    }
    impl Drop for TemporaryFolder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Makes a site folder of version `version`.
    fn site(folder: &Path, version: &str) {
        std::fs::create_dir_all(folder.join("assets")).unwrap();
        std::fs::write(folder.join("index.html"), format!("<div id=app>{version}")).unwrap();
        std::fs::write(folder.join("site-version.json"), format!("{{\"xtm_version\":\"{version}\"}}")).unwrap();
        std::fs::write(folder.join("assets/a.js"), version).unwrap();
    }

    /// Writes a zip of the files (name, text) to `at`.
    fn zip_of(at: &Path, files: &[(&str, &str)]) {
        let mut writer = zip::ZipWriter::new(std::fs::File::create(at).unwrap());
        let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (name, text) in files {
            writer.start_file(*name, options).unwrap();
            writer.write_all(text.as_bytes()).unwrap();
        }
        writer.finish().unwrap();
    }

    /// Gives the "sha256sum" line of a file.
    fn sum_line(path: &Path) -> String {
        format!("{}  site.zip\n", sha256_hexadecimal(path).unwrap())
    }

    /// Gives the signature of a file by the key of the tests.
    fn signature_of(path: &Path) -> Vec<u8> {
        signature::test_key::sign(&std::fs::read(path).unwrap())
    }

    /// Gives `signature` with the key of the tests.
    fn signed(signature: &[u8]) -> Signed<'_> {
        static KEY: std::sync::OnceLock<[u8; 32]> = std::sync::OnceLock::new();
        Signed { signature, public_key: KEY.get_or_init(signature::test_key::public) }
    }

    #[test]
    fn sums() {
        let temporary = TemporaryFolder::new("sum");
        let path = temporary.0.join("x");
        std::fs::write(&path, "abc").unwrap();
        assert_eq!(sha256_hexadecimal(&path).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(expected_sum("BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD  site.zip").as_deref(), Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));
        assert_eq!(expected_sum("not a sum"), None);
        assert_eq!(expected_sum(""), None);
    }

    #[test]
    fn install_swaps_and_rollback_puts_the_old_site_back() {
        let temporary = TemporaryFolder::new("swap");
        let site_folder = temporary.0.join("site");
        site(&site_folder, "26.12.12-1");
        let work = work(&site_folder);
        zip_of(&work.zip, &[("index.html", "<div id=app>26.12.13-1"), ("site-version.json", "{\"xtm_version\":\"26.12.13-1\"}"), ("assets/b.js", "new")]);
        let sum = sum_line(&work.zip);
        install(&site_folder, &sum, signed(&signature_of(&work.zip)), "26.12.13-1", || ()).unwrap();
        assert_eq!(std::fs::read_to_string(site_folder.join("index.html")).unwrap(), "<div id=app>26.12.13-1", "the new site is in place");
        assert!(site_folder.join("assets/b.js").is_file() && !site_folder.join("assets/a.js").exists(), "the new files only");
        assert_eq!(std::fs::read_to_string(work.previous.join("index.html")).unwrap(), "<div id=app>26.12.12-1", "the old site is kept");
        assert!(!work.zip.exists() && !work.new.exists(), "the work files go");
        rollback(&site_folder).unwrap();
        assert_eq!(std::fs::read_to_string(site_folder.join("index.html")).unwrap(), "<div id=app>26.12.12-1", "rollback");
        assert!(!work.previous.exists());
        assert!(rollback(&site_folder).is_err(), "no second rollback");
    }

    #[test]
    fn a_bad_checksum_or_a_bad_zip_keeps_the_site() {
        let temporary = TemporaryFolder::new("bad");
        let site_folder = temporary.0.join("site");
        site(&site_folder, "26.12.12-1");
        let work = work(&site_folder);
        zip_of(&work.zip, &[("index.html", "x"), ("site-version.json", "{}")]);
        let wrong = format!("{}  site.zip", "0".repeat(64));
        let error = install(&site_folder, &wrong, signed(&signature_of(&work.zip)), "26.12.13-1", || panic!("no swap after a bad checksum")).unwrap_err();
        assert!(error.contains("checksum mismatch"), "{error}");
        assert_eq!(std::fs::read_to_string(site_folder.join("index.html")).unwrap(), "<div id=app>26.12.12-1", "refused: the site stays");
        assert!(!work.previous.exists() && !work.zip.exists());
        // the right sum, but no site-version.json in the zip
        zip_of(&work.zip, &[("index.html", "x")]);
        let error = install(&site_folder, &sum_line(&work.zip), signed(&signature_of(&work.zip)), "26.12.13-1", || ()).unwrap_err();
        assert!(error.contains("site-version.json"), "{error}");
        assert!(site_folder.join("assets/a.js").is_file(), "the site stays");
        // an entry that climbs out of the folder
        zip_of(&work.zip, &[("../evil.html", "x"), ("index.html", "x"), ("site-version.json", "{}")]);
        let error = install(&site_folder, &sum_line(&work.zip), signed(&signature_of(&work.zip)), "26.12.13-1", || ()).unwrap_err();
        assert!(error.contains("outside"), "{error}");
        assert!(!temporary.0.join("evil.html").exists());
    }

    #[test]
    fn a_bad_signature_or_another_version_keeps_the_site() {
        let temporary = TemporaryFolder::new("signed");
        let site_folder = temporary.0.join("site");
        site(&site_folder, "26.12.12-1");
        let work = work(&site_folder);
        let files = [("index.html", "x"), ("site-version.json", "{\"xtm_version\":\"26.12.11-1\"}")];
        zip_of(&work.zip, &files);
        let error = install(&site_folder, &sum_line(&work.zip), signed(&[0; 64]), "26.12.13-1", || panic!("no swap after a bad signature")).unwrap_err();
        assert!(error.contains("bad signature"), "{error}");
        assert!(!work.zip.exists());
        // an old site under a newer version
        zip_of(&work.zip, &files);
        let error = install(&site_folder, &sum_line(&work.zip), signed(&signature_of(&work.zip)), "26.12.13-1", || ()).unwrap_err();
        assert!(error.contains("26.12.11-1"), "{error}");
        assert_eq!(std::fs::read_to_string(site_folder.join("index.html")).unwrap(), "<div id=app>26.12.12-1", "the site stays");
    }
}
