// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The site update from the release to the folder on disk, against a server in the test process: the answer of the API
//! (Application Programming Interface) of GitHub, the four files, the checks and the swap.

use super::*;
use crate::signature::test_key;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;

/// Serves `files` (path, bytes) on a free port of this computer until the test process ends; 404 for the rest. Gives
/// the address. `files` is made from that address.
fn serve(files: impl FnOnce(&str) -> HashMap<String, Vec<u8>>) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let files = files(&address);
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let (mut head, mut byte) = (Vec::new(), [0u8]);
            while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).is_ok_and(|length| length == 1) {
                head.push(byte[0]);
            }
            let path = String::from_utf8_lossy(&head).split_whitespace().nth(1).unwrap_or("").to_string();
            let (status, body) = files.get(&path).map_or(("404 Not Found", &[][..]), |body| ("200 OK", body));
            let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = stream.write_all(body);
        }
    });
    address
}

/// Gives the bytes of a `site.zip` of this version.
fn site_zip(version: &str) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, text) in [("index.html", version.to_string()), ("site-version.json", json!({"xtm_version": version}).to_string())] {
        writer.start_file(name, options).unwrap();
        writer.write_all(text.as_bytes()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

/// Serves a release of version 26.12.13-1 whose zip is `zip`, with `signature` (None: no site.zip.sig). Gives the
/// address of its API answer.
fn release_of(zip: Vec<u8>, signature: Option<Vec<u8>>) -> String {
    use sha2::Digest;
    let sum: String = sha2::Sha256::digest(&zip).iter().map(|byte| format!("{byte:02x}")).collect();
    let address = serve(|address| {
        let mut files = HashMap::from([
            ("/site.zip".to_string(), zip),
            ("/site.zip.sha256".into(), format!("{sum}  site.zip\n").into_bytes()),
            ("/site-version.json".into(), br#"{"xtm_version":"26.12.13-1"}"#.to_vec()),
        ]);
        files.extend(signature.map(|signature| ("/site.zip.sig".to_string(), signature)));
        let assets: Vec<Value> = files.keys().map(|path| json!({"name": &path[1..], "browser_download_url": format!("{address}{path}")})).collect();
        files.insert("/release".into(), json!({"tag_name": "v26.12.13", "html_url": address, "assets": assets}).to_string().into_bytes());
        files
    });
    format!("{address}/release")
}

/// Makes the folder of a site of version 26.12.12-1, gives it to `test` and removes it.
fn with_site(name: &str, test: impl FnOnce(&Path)) {
    let folder = std::env::temp_dir().join(format!("wbs-siteupdate-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let site = folder.join("site");
    std::fs::create_dir_all(&site).unwrap();
    std::fs::write(site.join("index.html"), "26.12.12-1").unwrap();
    test(&site);
    std::fs::remove_dir_all(&folder).unwrap();
}

/// Gives the text of the front page of `site`.
fn page(site: &Path) -> String {
    std::fs::read_to_string(site.join("index.html")).unwrap()
}

#[test]
fn a_signed_site_goes_from_the_release_to_the_disk_and_back() {
    with_site("download", |site| {
        let zip = site_zip("26.12.13-1");
        let signature = test_key::sign(&zip);
        let release = release::read(&release_of(zip, Some(signature))).unwrap();
        assert_eq!((release.version.as_str(), release.tag.as_str()), ("26.12.13-1", "v26.12.13"));
        replace(site, &release, &test_key::public()).unwrap();
        assert_eq!(page(site), "26.12.13-1");
        swap::rollback(site).unwrap();
        assert_eq!(page(site), "26.12.12-1");
    });
}

/// The checksum of each release is right: only the signature can tell.
#[test]
fn an_unsigned_or_wrongly_signed_site_stays_out() {
    assert_eq!(release::read(&release_of(site_zip("26.12.13-1"), None)).unwrap_err(), "the release carries no signed site");
    with_site("refused", |site| {
        let zip = site_zip("26.12.13-1");
        let good = test_key::sign(&zip);
        let mut long = good.clone();
        long.push(0);
        for signature in [test_key::sign(b"another file"), Vec::new(), long] {
            let release = release::read(&release_of(zip.clone(), Some(signature))).unwrap();
            let error = replace(site, &release, &test_key::public()).unwrap_err();
            assert!(error.contains("bad signature"), "{error}");
        }
        let release = release::read(&release_of(zip, Some(good))).unwrap();
        let error = replace(site, &release, &signature::public_key().unwrap()).unwrap_err();
        assert!(error.contains("bad signature"), "the key of this Tap did not sign it: {error}");
        assert_eq!(page(site), "26.12.12-1", "the site stays");
        assert_eq!(std::fs::read_dir(site.parent().unwrap()).unwrap().count(), 1, "no work file stays");
    });
}
