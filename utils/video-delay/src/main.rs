// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The picture delay as a program of its own: `wbs-video-delay --delay-video <job>` (the Tap runs itself the same way).

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments.first().map(String::as_str) != Some(wbs_video_delay::FLAG) {
        eprintln!("usage: wbs-video-delay {} '<job>'", wbs_video_delay::FLAG);
        std::process::exit(2);
    }
    std::process::exit(wbs_video_delay::run(&arguments[1..]));
}
