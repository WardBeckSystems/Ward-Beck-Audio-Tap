// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The player's HTTP (Hypertext Transfer Protocol) interface alone, on 127.0.0.1: for a test of the player and its face
//! with no Tap, no sound device and nothing announced on the network.
//!
//! `WBS_SHM_BASE=/dev/shm/a-private-folder WBS_AVPLAYER_DIR=media cargo run -p wbs-x-player --example serve -- 8999`

fn main() {
    let port: u16 = std::env::args().nth(1).and_then(|text| text.parse().ok()).unwrap_or(8999);
    wbs_x_player::plug();
    let server = tiny_http::Server::http(("127.0.0.1", port)).expect("port");
    println!("A/V PLAYER on http://127.0.0.1:{port}/api/avplayer");
    for mut request in server.incoming_requests() {
        let mut body = String::new();
        if std::io::Read::read_to_string(request.as_reader(), &mut body).is_err() {
            continue;
        }
        let address = request.url().to_string();
        let (path, query) = address.split_once('?').unwrap_or((address.as_str(), ""));
        let answer = match request.method() {
            tiny_http::Method::Get => wbs_plugin::route_get(path, query),
            tiny_http::Method::Post => wbs_plugin::route_post(path, &body),
            // the browser asks before it sends a command from a page of another port
            tiny_http::Method::Options => Some(Ok(wbs_plugin::Reply::Json(204, Vec::new()))),
            _ => None,
        };
        let (status, text) = match answer {
            Some(Ok(wbs_plugin::Reply::Json(status, bytes))) => (status, bytes),
            Some(Err(error)) => (500, serde_json::json!({"error": error}).to_string().into_bytes()),
            _ => (404, b"{}".to_vec()),
        };
        let mut response = tiny_http::Response::from_data(text).with_status_code(status);
        for (name, value) in [("Content-Type", "application/json"), ("Access-Control-Allow-Origin", "*"), ("Access-Control-Allow-Headers", "*"), ("Access-Control-Allow-Private-Network", "true")] {
            response.add_header(tiny_http::Header::from_bytes(name, value).expect("header"));
        }
        let _ = request.respond(response);
    }
}
