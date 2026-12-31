// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Who sent a request: a program inside the Tap, this computer, or another one (WBSps.ca-Site-building-tools#161), and the name
//! of its client.

use crate::server::Request;

/// Gives who sent the request, as far as the guard can tell. In a rack only the address that the supervisor passed on counts:
/// the address of the connection is that of the supervisor, which is always this computer.
pub(crate) fn caller_of(request: &Request, is_rack: bool) -> wbs_common::guard::Caller {
    let peer = if is_rack {
        request.header(crate::racks::REMOTE).and_then(|text| text.parse::<std::net::SocketAddr>().ok()).map(|address| address.ip())
    } else {
        request.remote.map(|address| address.ip())
    };
    wbs_common::guard::caller_of(peer, request.header("Authorization"), wbs_common::guard::policy())
}

/// Gives the client of a request: its X-WBS-Client header (the window of the XTM (Ward-Beck XTM console), at most 64 characters), else the peer address.
/// Why: the change log says who made each change, and Control+Z undoes only this client's changes.
pub(crate) fn client_of(request: &Request) -> String {
    match request.header("X-WBS-Client").map(str::trim).filter(|client| !client.is_empty()) {
        Some(client) => client.chars().filter(|character| !character.is_control()).take(64).collect(),
        None => request.remote.map(|address| address.ip().to_string()).unwrap_or_else(|| "tap".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A rack never takes the address of the supervisor for that of the page (WBSps.ca-Site-building-tools#161).
    #[test]
    fn a_rack_knows_the_caller_only_from_what_the_supervisor_passes_on() {
        use wbs_common::guard::Caller;
        let request = |headers: &[(&str, &str)]| Request {
            method: "POST".into(),
            url: "/api/catalogue".into(),
            http11: true,
            headers: headers.iter().map(|(key, value)| (key.to_string(), value.to_string())).collect(),
            remote: Some("127.0.0.1:50000".parse().unwrap()),
            body: Vec::new(),
            body_error: None,
        };
        let remote = crate::racks::REMOTE;
        assert_eq!(caller_of(&request(&[]), true), Caller::Inside);
        assert_eq!(caller_of(&request(&[(remote, "not an address")]), true), Caller::Inside);
        assert_eq!(caller_of(&request(&[(remote, "192.0.2.7:4000")]), true), Caller::AnotherComputer);
        assert_eq!(caller_of(&request(&[(remote, "127.0.0.1:4000")]), true), Caller::ThisComputer);
        // Without racks the header is only text that a page wrote.
        assert_eq!(caller_of(&request(&[(remote, "192.0.2.7:4000")]), false), Caller::ThisComputer);
    }
}
