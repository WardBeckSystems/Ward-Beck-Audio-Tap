// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The GET that sets a rack module (/api/racks/<id>?<settings>), and who may send it.
//!
//! Why: the SDP (Session Description Protocol) of each transmitter prints this address (a=x-wbs-control), so that a
//! controller sets a module with one GET. A browser also sends a GET for an image or a link of any web page, and gives no
//! Origin with it, so the guard of the origins (wbs_common::guard) cannot tell it from a controller. The browser does say
//! where such a request comes from, in Sec-Fetch-Site.

use crate::server::Request;

/// The addresses under /api/racks/ that only read.
const READ_ONLY: [&str; 4] = ["flows", "gang", "video", "pairs"];

/// Tells if a GET of `path` can set a rack module. An id with no settings counts too: it makes a module that is not there.
fn sets_a_rack(path: &str) -> bool {
    path.strip_prefix("/api/racks/").is_some_and(|id| !id.is_empty() && !READ_ONLY.contains(&id))
}

/// Tells if the browser of a person sent this GET for a page of another site, and the GET can set a rack module.
///
/// Why: such a page must not change a module on air. These callers go on: the Tap's own page (same-origin), an address
/// that a person types or opens from a bookmark (none), and a controller or a script, which sends no Sec-Fetch-Site. A
/// request that names its Origin passed the guard, so it comes from a page that may also send a POST /api/racks.
pub fn comes_from_another_site(request: &Request, path: &str) -> bool {
    request.method == "GET"
        && sets_a_rack(path)
        && !request.has_header("Origin")
        && request.header("Sec-Fetch-Site").is_some_and(|site| site != "same-origin" && site != "none")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    /// What `refuse_peer` answers to a GET of the printed address with these headers: a status line, or None to go on.
    fn answer(path: &str, headers: &str) -> Option<String> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let mut connection = crate::server::Connection::new(listener.accept().unwrap().0);
        client.write_all(format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:8467\r\n{headers}\r\n").as_bytes()).unwrap();
        let mut request = connection.next_request().unwrap().unwrap();
        request.remote = Some("127.0.0.1:50000".parse().unwrap());
        let (path, _) = crate::http::split_target(&request.url);
        crate::http::refuse_peer(&mut connection, &request, &path)?;
        drop(connection);
        let mut text = String::new();
        client.read_to_string(&mut text).unwrap();
        text.lines().next().map(str::to_string)
    }

    /// The address as an SDP prints it (apps/racks/src/path.rs `control_url`).
    const PRINTED: &str = "/api/racks/M462B.2?on=true&lf_gain_db=3";
    const REFUSED: Option<&str> = Some("HTTP/1.1 403 Forbidden");

    #[test]
    fn an_image_of_another_site_sets_no_rack() {
        assert_eq!(answer(PRINTED, "Sec-Fetch-Site: cross-site\r\nSec-Fetch-Mode: no-cors\r\nSec-Fetch-Dest: image\r\n").as_deref(), REFUSED);
        // another port of this computer is the same site and not the Tap
        assert_eq!(answer(PRINTED, "Sec-Fetch-Site: same-site\r\nSec-Fetch-Mode: no-cors\r\nSec-Fetch-Dest: image\r\n").as_deref(), REFUSED);
        // with no settings, the GET makes a module
        assert_eq!(answer("/api/racks/M462B.9", "Sec-Fetch-Site: cross-site\r\n").as_deref(), REFUSED);
    }

    #[test]
    fn a_page_of_another_site_sets_no_rack() {
        for mode in ["navigate", "no-cors"] {
            assert_eq!(answer(PRINTED, &format!("Sec-Fetch-Site: cross-site\r\nSec-Fetch-Mode: {mode}\r\n")).as_deref(), REFUSED, "{mode}");
        }
        // it still reads what a link can read
        for path in ["/api/racks", "/api/racks/flows", "/api/racks/gang", "/api/racks/video", "/api/racks/pairs", "/api/snmp/mib"] {
            assert_eq!(answer(path, "Sec-Fetch-Site: cross-site\r\n"), None, "{path}");
        }
        // a page that the guard lets in names its Origin, and may set the racks by POST
        assert_eq!(answer(PRINTED, "Origin: https://xtm.wbsps.ca\r\nSec-Fetch-Site: cross-site\r\n"), None);
    }

    #[test]
    fn the_own_page_and_a_typed_address_set_a_rack() {
        for site in ["same-origin", "none"] {
            assert_eq!(answer(PRINTED, &format!("Sec-Fetch-Site: {site}\r\n")), None, "{site}");
        }
    }

    #[test]
    fn a_controller_sets_a_rack_with_the_printed_address() {
        // curl, and a controller that reads the SDP, send no Sec-Fetch-Site
        assert_eq!(answer(PRINTED, "User-Agent: curl/8.5.0\r\nAccept: */*\r\n"), None);
        assert_eq!(answer(PRINTED, ""), None);
    }
}
