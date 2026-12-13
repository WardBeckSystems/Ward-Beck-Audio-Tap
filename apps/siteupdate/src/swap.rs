// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The update of the site on disk: check the SHA-256 of `site.zip`, unpack it beside the site, swap the folders.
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

/// The work paths beside a site folder. Why: the update and the rollback use the same names.
pub struct Work {
    pub zip: PathBuf,
    pub new: PathBuf,
    pub prev: PathBuf,
}

/// Gives the work paths of the site `site` (`site.new.zip`, `site.new`, `site.prev`). Why: see the module docs.
pub fn work(site: &Path) -> Work {
    let name = site.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "site".into());
    let at = |ext: &str| site.with_file_name(format!("{name}.{ext}"));
    Work { zip: at("new.zip"), new: at("new"), prev: at("prev") }
}

/// Gives the SHA-256 of a file as lowercase hex. Why: `verify` compares it with `site.zip.sha256`.
pub fn sha256_hex(path: &Path) -> Result<String, String> {
    let mut f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Gives the sum in the text of `site.zip.sha256` (`sha256sum` output: "<hex>  site.zip"). Why: `verify`.
pub fn expected_sum(text: &str) -> Option<String> {
    let s = text.split_whitespace().next()?.to_ascii_lowercase();
    (s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit())).then_some(s)
}

/// Checks the SHA-256 of `zip` against the text of `site.zip.sha256`. Err on a mismatch or a bad sum file.
/// Why: the Tap never unpacks a download that is not the file of the release.
pub fn verify(zip: &Path, sum_text: &str) -> Result<(), String> {
    let want = expected_sum(sum_text).ok_or("site.zip.sha256 holds no SHA-256")?;
    let got = sha256_hex(zip)?;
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
    std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    let f = std::fs::File::open(zip).map_err(|e| format!("{}: {e}", zip.display()))?;
    let mut z = zip::ZipArchive::new(f).map_err(|e| format!("site.zip: {e}"))?;
    for i in 0..z.len() {
        let mut e = z.by_index(i).map_err(|e| format!("site.zip: {e}"))?;
        let rel = e.enclosed_name().ok_or_else(|| format!("site.zip: {} points outside the site", e.name()))?;
        let out = to.join(rel);
        if e.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
            continue;
        }
        if let Some(d) = out.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        let mut w = std::fs::File::create(&out).map_err(|e| format!("{}: {e}", out.display()))?;
        std::io::copy(&mut e, &mut w).map_err(|e| format!("{}: {e}", out.display()))?;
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
    let prev = work(site).prev;
    if prev.exists() {
        std::fs::remove_dir_all(&prev).map_err(|e| format!("{}: {e}", prev.display()))?;
    }
    std::fs::rename(site, &prev).map_err(|e| format!("{} to {}: {e}", site.display(), prev.display()))?;
    if let Err(e) = std::fs::rename(new, site) {
        let _ = std::fs::rename(&prev, site);
        return Err(format!("{} to {}: {e}", new.display(), site.display()));
    }
    Ok(())
}

/// Puts `site.prev` back as `site`; the failed site goes. Err when there is no `site.prev`.
/// Why: POST {do: rollback}, when the new site does not load.
pub fn rollback(site: &Path) -> Result<(), String> {
    let prev = work(site).prev;
    if !prev.join("index.html").is_file() {
        return Err("there is no site before this one to go back to".into());
    }
    let bad = site.with_file_name(format!("{}.bad", site.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
    let _ = std::fs::remove_dir_all(&bad);
    std::fs::rename(site, &bad).map_err(|e| format!("{} to {}: {e}", site.display(), bad.display()))?;
    if let Err(e) = std::fs::rename(&prev, site) {
        let _ = std::fs::rename(&bad, site);
        return Err(format!("{} to {}: {e}", prev.display(), site.display()));
    }
    let _ = std::fs::remove_dir_all(&bad);
    Ok(())
}

/// Installs a downloaded `site.zip` (at `work(site).zip`): verify, unpack to `site.new`, swap. `swapping` is
/// called after the checksum passed. The work files go in all cases.
/// Why: the update after the download; one call, so that a fault anywhere keeps `site/`.
pub fn install(site: &Path, sum_text: &str, swapping: impl FnOnce()) -> Result<(), String> {
    let w = work(site);
    let r = verify(&w.zip, sum_text).and_then(|_| {
        swapping();
        unpack(&w.zip, &w.new).and_then(|_| swap_in(site, &w.new))
    });
    let _ = std::fs::remove_file(&w.zip);
    let _ = std::fs::remove_dir_all(&w.new);
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// A temporary folder. The drop removes it.
    struct Tmp(PathBuf);
    impl Tmp {
        /// Makes an empty folder for the test `tag`.
        fn new(tag: &str) -> Tmp {
            let d = std::env::temp_dir().join(format!("wbs-siteupdate-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Tmp(d)
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Makes a site folder of version `v`.
    fn site(dir: &Path, v: &str) {
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        std::fs::write(dir.join("index.html"), format!("<div id=app>{v}")).unwrap();
        std::fs::write(dir.join("site-version.json"), format!("{{\"xtm_version\":\"{v}\"}}")).unwrap();
        std::fs::write(dir.join("assets/a.js"), v).unwrap();
    }

    /// Writes a zip of the files (name, text) to `at`.
    fn zip_of(at: &Path, files: &[(&str, &str)]) {
        let mut z = zip::ZipWriter::new(std::fs::File::create(at).unwrap());
        let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (n, t) in files {
            z.start_file(*n, o).unwrap();
            z.write_all(t.as_bytes()).unwrap();
        }
        z.finish().unwrap();
    }

    /// Gives the "sha256sum" line of a file.
    fn sum_line(p: &Path) -> String {
        format!("{}  site.zip\n", sha256_hex(p).unwrap())
    }

    #[test]
    fn sums() {
        let t = Tmp::new("sum");
        let p = t.0.join("x");
        std::fs::write(&p, "abc").unwrap();
        assert_eq!(sha256_hex(&p).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(expected_sum("BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD  site.zip").as_deref(), Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));
        assert_eq!(expected_sum("not a sum"), None);
        assert_eq!(expected_sum(""), None);
    }

    #[test]
    fn install_swaps_and_rollback_puts_the_old_site_back() {
        let t = Tmp::new("swap");
        let s = t.0.join("site");
        site(&s, "26.12.12-1");
        let w = work(&s);
        zip_of(&w.zip, &[("index.html", "<div id=app>26.12.13-1"), ("site-version.json", "{\"xtm_version\":\"26.12.13-1\"}"), ("assets/b.js", "new")]);
        let sum = sum_line(&w.zip);
        install(&s, &sum, || ()).unwrap();
        assert_eq!(std::fs::read_to_string(s.join("index.html")).unwrap(), "<div id=app>26.12.13-1", "the new site is in place");
        assert!(s.join("assets/b.js").is_file() && !s.join("assets/a.js").exists(), "the new files only");
        assert_eq!(std::fs::read_to_string(w.prev.join("index.html")).unwrap(), "<div id=app>26.12.12-1", "the old site is kept");
        assert!(!w.zip.exists() && !w.new.exists(), "the work files go");
        rollback(&s).unwrap();
        assert_eq!(std::fs::read_to_string(s.join("index.html")).unwrap(), "<div id=app>26.12.12-1", "rollback");
        assert!(!w.prev.exists());
        assert!(rollback(&s).is_err(), "no second rollback");
    }

    #[test]
    fn a_bad_checksum_or_a_bad_zip_keeps_the_site() {
        let t = Tmp::new("bad");
        let s = t.0.join("site");
        site(&s, "26.12.12-1");
        let w = work(&s);
        zip_of(&w.zip, &[("index.html", "x"), ("site-version.json", "{}")]);
        let wrong = format!("{}  site.zip", "0".repeat(64));
        let e = install(&s, &wrong, || panic!("no swap after a bad checksum")).unwrap_err();
        assert!(e.contains("checksum mismatch"), "{e}");
        assert_eq!(std::fs::read_to_string(s.join("index.html")).unwrap(), "<div id=app>26.12.12-1", "refused: the site stays");
        assert!(!w.prev.exists() && !w.zip.exists());
        // the right sum, but no site-version.json in the zip
        zip_of(&w.zip, &[("index.html", "x")]);
        let e = install(&s, &sum_line(&w.zip), || ()).unwrap_err();
        assert!(e.contains("site-version.json"), "{e}");
        assert!(s.join("assets/a.js").is_file(), "the site stays");
        // an entry that climbs out of the folder
        zip_of(&w.zip, &[("../evil.html", "x"), ("index.html", "x"), ("site-version.json", "{}")]);
        let e = install(&s, &sum_line(&w.zip), || ()).unwrap_err();
        assert!(e.contains("outside"), "{e}");
        assert!(!t.0.join("evil.html").exists());
    }
}
