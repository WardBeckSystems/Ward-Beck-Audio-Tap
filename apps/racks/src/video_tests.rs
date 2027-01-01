// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of video.rs: its decisions by themselves, and (ignored, it needs GStreamer and libmxl) picture and sound
//! together through the real programs on a private folder of MXL (Media eXchange Layer) flows.

use super::*;

fn sound(on: bool, programme: Value, blocks: u64) -> Sound {
    Sound { chosen: true, on, meters: json!({"programme_seconds": programme, "held_seconds": 2.7, "dumps": 3, "covering": true, "blocks": blocks}) }
}

#[test]
fn the_order_follows_the_sound_and_holds_back_when_it_stops() {
    let start = Instant::now();
    let mut blocks = Blocks { count: 0, moved: start };
    let order = order_of(&sound(true, json!(2.0), 5), "black", &mut blocks, start);
    assert_eq!(order, Order { delay_seconds: Some(2.0), keep_seconds: 2.7, dumps: 3, covering: true, cover: "black".into() });
    // no new block: the sound stopped, so the picture is not let through
    assert_eq!(order_of(&sound(true, json!(2.0), 5), "", &mut blocks, start + SOUND_STOOD).delay_seconds, None);
    // before the first block
    assert_eq!(order_of(&sound(true, Value::Null, 0), "", &mut Blocks { count: 0, moved: start }, start).delay_seconds, None);
    // OUT: the sound passes, and so does the picture
    let out = order_of(&sound(false, json!(2.0), 5), "", &mut blocks, start + SOUND_STOOD);
    assert_eq!((out.delay_seconds, out.covering), (Some(0.0), false));
    let unpatched = Sound { chosen: false, ..sound(false, json!(2.0), 9) };
    assert_eq!(order_of(&unpatched, "", &mut blocks, start).delay_seconds, None);
}

#[test]
fn more_than_a_picture_apart_is_an_alarm() {
    let order = Order { delay_seconds: Some(2.0), ..Order::default() };
    let report = |shown: Option<f64>| Report { shown_seconds: shown, picture: "programme".into(), most_seconds: 30.0, written: 9, picture_seconds: 0.04, fault: String::new() };
    let fresh = Duration::ZERO;
    assert_eq!(wrong(&order, &report(Some(2.0)), fresh), None);
    assert_eq!(wrong(&order, &report(Some(1.96)), fresh), None, "one picture is allowed");
    assert_eq!(wrong(&order, &report(Some(1.92)), fresh).as_deref(), Some("PICTURE 1.92 s, SOUND 2.00 s"));
    assert_eq!(wrong(&order, &report(None), fresh).as_deref(), Some("THE PICTURE IS NOT HELD YET"));
    assert_eq!(wrong(&order, &Report { most_seconds: 1.0, ..report(None) }, fresh).as_deref(), Some("THE PICTURE MEMORY HOLDS ONLY 1.0 s OF 2.0 s"));
    assert_eq!(wrong(&order, &report(Some(2.0)), REPORT_OLD).as_deref(), Some("NO PICTURE OUTPUT"));
    assert_eq!(wrong(&Order::default(), &report(None), fresh).as_deref(), Some("NO SOUND: THE PICTURE IS HELD BACK"));
    let covered = Order { covering: true, cover: "black".into(), ..order };
    assert_eq!(wrong(&covered, &report(None), fresh), None, "the cover was asked for");

    let start = Instant::now();
    let mut alarm = Alarm::default();
    assert!(!alarm.take(Some("WRONG".into()), start));
    assert!(!alarm.take(Some("WRONG".into()), start + HOLD / 2));
    assert!(alarm.take(Some("WRONG".into()), start + HOLD));
    assert_eq!(alarm.text, "WRONG");
    assert!(alarm.take(None, start + HOLD));
}

#[test]
fn only_the_long_delay_takes_a_picture_and_never_its_own() {
    let mut setting = Setting::default();
    assert!(take("M466", &mut setting, &json!({"source": "a"})).is_err());
    assert!(take("M423", &mut setting, &json!({"source": output_flow("M423")})).is_err());
    assert!(take("M423", &mut setting, &json!({"source": "../a"})).is_err());
    assert!(take("M423", &mut setting, &json!({"sauce": "a"})).is_err());
    take("M423.2", &mut setting, &json!({"source": "a", "cover": "black"})).unwrap();
    assert_eq!(setting, Setting { source: "a".into(), cover: "black".into() });
    assert_eq!((output_flow("M423"), output_flow("M423.201")), ("57425343-4c44-4000-8000-000000000001".into(), "57425343-4c44-4000-8000-000000000201".into()));
    // A console's module is its own: its picture never shares the flow of the ordinary rack or of another console.
    let flows = [output_flow("M423"), output_flow("M423@Pauline"), output_flow("M423.2@Pauline"), output_flow("M423@Studio B"), output_flow("M423.2")];
    assert_eq!(flows[1], "57425343-4c44-4fc4-81cc-000000000001", "the same in each run");
    assert_eq!(&flows[2][..24], &flows[1][..24]);
    assert!(flows[2].ends_with("-000000000002"));
    assert!((0..flows.len()).all(|first| (first + 1..flows.len()).all(|second| flows[first] != flows[second])), "{flows:?}");
    assert!(flows.iter().all(|flow| flow.len() == 36));
    assert!(take("M423@Pauline", &mut setting, &json!({"source": output_flow("M423@Pauline")})).is_err());
    take("M423@Pauline", &mut setting, &json!({"source": output_flow("M423")})).unwrap();
}

/// Picture and sound together, through the real programs: `audiotestsrc` and `videotestsrc` (every picture different)
/// write libmxl flows in a private folder, the rack's M423 delays the sound, the picture delay follows it in its own
/// process, and both delays are measured from what comes out: the sound by finding the samples in its source, the
/// picture by finding the picture in its source. Delay grows, dumps, rebuilds, covers and alarms. It takes about two
/// minutes and must run alone (it sets the environment of the process):
///
/// `cargo build --release --manifest-path utils/video-delay/Cargo.toml`, then
/// `WBS_MXL_SO=<folder>/libmxl.so WBS_VIDEO_DELAY_PROGRAM=$PWD/utils/video-delay/target/release/wbs-video-delay
/// cargo test -p wbs-racks -- --ignored --exact video::tests::picture_and_sound_together --nocapture`
#[cfg(unix)]
#[test]
#[ignore = "needs GStreamer, its MXL plugin, libmxl and the built picture delay"]
fn picture_and_sound_together() {
    real::run();
}

#[cfg(unix)]
mod real {
    use super::super::*;
    use std::collections::{HashMap, VecDeque};
    use std::hash::{Hash, Hasher};
    use wbs_rackio::Reader;

    const RATE: u32 = 48_000;
    const PICTURES: u64 = 25;
    const AUDIO: &str = "aaaaaaaa-0000-4000-8000-0000000000a1";
    const VIDEO: &str = "aaaaaaaa-0000-4000-8000-0000000000b1";
    const COVER: &str = "aaaaaaaa-0000-4000-8000-0000000000c1";
    const COVER_SOUND: &str = "aaaaaaaa-0000-4000-8000-0000000000a2";

    /// Stops a child when it goes out of scope, a failed assertion too.
    struct Stopped(Child);
    impl Drop for Stopped {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn launch(line: &str) -> Stopped {
        Stopped(Command::new("gst-launch-1.0").arg("-q").args(line.split_whitespace()).env("LD_LIBRARY_PATH", library_path()).stdin(Stdio::null()).stdout(Stdio::null()).spawn().expect("gst-launch-1.0"))
    }
    fn video_source(domain: &Path, flow: &str, pattern: &str) -> Stopped {
        launch(&format!("videotestsrc is-live=true pattern={pattern} ! video/x-raw,format=v210,width=640,height=360,framerate={PICTURES}/1 ! mxlsink domain={} flow-id={flow} label={pattern}", domain.display()))
    }

    fn hash(bytes: &[u8]) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        // a piece of every 4096 bytes: enough to tell one noise picture from another, and quick at 1920 x 1080
        bytes.chunks(4096).for_each(|piece| piece[..piece.len().min(64)].hash(&mut hasher));
        hasher.finish()
    }

    /// One picture that came out: its grain index, and what it was.
    #[derive(Clone, Copy, Debug)]
    struct Out {
        index: u64,
        /// The source's grain index the picture is, when it is one.
        from: Option<u64>,
        cover: bool,
    }

    /// Reads every picture of the output as it is written, and remembers every picture of the source.
    struct Pictures {
        out: Arc<Mutex<Vec<Out>>>,
    }

    fn watch_pictures(domain: PathBuf, output: String) -> Pictures {
        let out = Arc::new(Mutex::new(Vec::new()));
        let kept = out.clone();
        std::thread::spawn(move || {
            let api = mxl::load_api(std::env::var("WBS_MXL_SO").expect("WBS_MXL_SO")).expect("libmxl");
            let instance = mxl::MxlInstance::new(api, domain.to_str().unwrap(), "").expect("instance");
            let reader = |flow: &str| loop {
                match instance.create_flow_reader(flow).and_then(|reader| reader.to_grain_reader()) {
                    Ok(reader) => break reader,
                    Err(_) => std::thread::sleep(Duration::from_millis(20)),
                }
            };
            let (source, cover, delayed) = (reader(VIDEO), reader(COVER), reader(&output));
            let mut sources: HashMap<u64, u64> = HashMap::new();
            let mut covers = std::collections::HashSet::new();
            let (mut next_source, mut next_cover, mut next) = (source.get_runtime_info().unwrap().headIndex, cover.get_runtime_info().unwrap().headIndex, delayed.get_runtime_info().unwrap().headIndex);
            loop {
                while let Ok(grain) = source.get_complete_grain(next_source, Duration::ZERO) {
                    sources.insert(hash(grain.payload), next_source);
                    next_source += 1;
                }
                while let Ok(grain) = cover.get_complete_grain(next_cover, Duration::ZERO) {
                    covers.insert(hash(grain.payload));
                    next_cover += 1;
                }
                // a reader that fell behind its ring goes on from the newest picture
                for (flow, place) in [(&source, &mut next_source), (&cover, &mut next_cover)] {
                    let head = flow.get_runtime_info().map_or(0, |runtime| runtime.headIndex);
                    if head > *place + 3 {
                        println!("the test's reader fell behind by {} pictures", head - *place);
                        *place = head;
                    }
                }
                if let Ok(grain) = delayed.get_complete_grain(next, Duration::from_millis(2)) {
                    let key = hash(grain.payload);
                    kept.lock().unwrap().push(Out { index: next, from: sources.get(&key).copied(), cover: covers.contains(&key) });
                    next += 1;
                } else if delayed.get_runtime_info().is_ok_and(|runtime| runtime.headIndex > next + 3) {
                    next = delayed.get_runtime_info().unwrap().headIndex;
                } else {
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        });
        Pictures { out }
    }

    impl Pictures {
        fn since(&self, from: usize) -> Vec<Out> {
            self.out.lock().unwrap()[from..].to_vec()
        }
        fn count(&self) -> usize {
            self.out.lock().unwrap().len()
        }
        /// The delay of the newest programme picture, seconds, measured from which picture it is.
        fn delay(&self) -> Option<f64> {
            let last = *self.out.lock().unwrap().last()?;
            Some((last.index - last.from?) as f64 / PICTURES as f64)
        }
    }

    /// Follows one audio flow: every sample of its first channel, as one long line.
    struct Line {
        reader: Reader,
        cursor: usize,
        samples: VecDeque<f32>,
        total: u64,
    }
    impl Line {
        fn open(flow: &str) -> Line {
            let started = Instant::now();
            loop {
                if let Some(reader) = Reader::open(flow) {
                    if let Some(cursor) = reader.head() {
                        return Line { reader, cursor, samples: VecDeque::new(), total: 0 };
                    }
                }
                assert!(started.elapsed() < Duration::from_secs(10), "no audio flow {flow}");
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        fn take(&mut self) {
            let Some(head) = self.reader.head() else { return };
            let length = self.reader.ring_length();
            let available = (head + length - self.cursor) % length;
            if available > 0 {
                let channels = self.reader.read(self.cursor, available);
                self.total += channels[0].len() as u64;
                self.samples.extend(channels[0].iter().copied());
                self.cursor = head;
                while self.samples.len() > 8 * RATE as usize {
                    self.samples.pop_front();
                }
            }
        }
    }

    /// The sound's source and output; `delay` finds the newest output samples in the source.
    struct Sounds {
        source: Line,
        output: Line,
    }
    impl Sounds {
        fn take(&mut self) {
            self.output.take();
            self.source.take();
        }
        /// The delay of the sound, seconds, with the noise's own samples as its time stamp; None while it is silent or
        /// between two places (a splice).
        fn delay(&mut self) -> Option<f64> {
            self.take();
            const WINDOW: usize = 64;
            let output: Vec<f32> = self.output.samples.iter().rev().take(WINDOW).rev().copied().collect();
            if output.len() < WINDOW || output.iter().all(|sample| *sample == 0.0) {
                return None;
            }
            let source = self.source.samples.make_contiguous();
            let end = (WINDOW..=source.len()).rev().find(|&end| source[end - 1] == output[WINDOW - 1] && source[end - WINDOW..end] == output[..])?;
            Some((source.len() - end) as f64 / RATE as f64)
        }
    }

    /// The newest grain index of the video source.
    fn source_head(domain: &Path) -> u64 {
        let bytes = std::fs::read(domain.join(format!("{VIDEO}.mxl-flow")).join("data")).expect("the source's head");
        u64::from_le_bytes(bytes[200..208].try_into().unwrap())
    }

    /// Takes the sound for `time`, so that no sample is missed.
    fn wait(sounds: &mut Sounds, time: Duration) {
        let started = Instant::now();
        while started.elapsed() < time {
            sounds.take();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn set(body: Value) -> Value {
        crate::post(body.as_object().unwrap()).expect("POST")
    }
    fn video_status() -> Value {
        crate::status()["racks"]["M423"]["meters"]["video"].clone()
    }

    /// Both delays measured now, and no alarm: they agree within one picture. Gives (sound, picture).
    fn both(sounds: &mut Sounds, pictures: &Pictures, when: &str) -> (f64, f64) {
        for _ in 0..50 {
            if let (Some(sound), Some(picture)) = (sounds.delay(), pictures.delay()) {
                let status = video_status();
                println!("{when}: sound {sound:.3} s, picture {picture:.3} s, alarm '{}'", status["alarm"].as_str().unwrap_or(""));
                assert!((sound - picture).abs() <= 1.0 / PICTURES as f64 + 1e-9, "{when}: sound {sound}, picture {picture}");
                assert_eq!(status["alarm"], "", "{when}: {status}");
                return (sound, picture);
            }
            wait(sounds, Duration::from_millis(30));
        }
        panic!("{when}: nothing to measure; {} ; last picture {:?}", video_status(), pictures.since(pictures.count().saturating_sub(1)));
    }

    pub fn run() {
        let base = PathBuf::from(format!("/dev/shm/wbs-video-delay-test-{}", std::process::id()));
        /// Removes the private folder, also after a failed assertion.
        struct Removed(PathBuf);
        impl Drop for Removed {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _removed = Removed(base.clone());
        std::fs::create_dir_all(&base).unwrap();
        std::fs::set_permissions(&base, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        std::env::set_var("WBS_SHM_BASE", &base);
        std::env::set_var("WBS_LOG_FILE", base.join("tap.log"));
        std::env::set_var("WBS_IDLE_SECS", "0");
        // the Tap's own finder of flows, so that the module reads the libmxl flows as in the Tap
        wbs_mxl_app::plug();
        let domain = base.join("domain-test");
        std::fs::create_dir_all(&domain).unwrap();

        let _audio = launch(&format!("audiotestsrc is-live=true wave=white-noise samplesperbuffer=480 ! audio/x-raw,format=F32LE,rate={RATE},channels=2,layout=interleaved,channel-mask=(bitmask)0x3 ! mxlsink domain={} flow-id={AUDIO} label=SOUND", domain.display()));
        let video = video_source(&domain, VIDEO, "snow");
        let _cover = video_source(&domain, COVER, "red");
        std::thread::sleep(Duration::from_secs(2));

        // 1. the delay, picture and sound
        set(json!({"id": "M423", "settings": {"ms": 2000.0}, "source": AUDIO, "video": {"source": VIDEO}}));
        let pictures = watch_pictures(domain.clone(), output_flow("M423"));
        let mut sounds = Sounds { source: Line::open(AUDIO), output: Line::open(&crate::out_flow_id("M423")) };
        wait(&mut sounds, Duration::from_secs(7));
        let (sound, _) = both(&mut sounds, &pictures, "settled at TIME 2 s");
        assert!((sound - 2.0).abs() < 0.04, "{sound}");

        // 2. DUMP: both go at once, and no picture held back ever comes out
        set(json!({"id": "M423", "settings": {"ms": 1000.0}}));
        wait(&mut sounds, Duration::from_secs(3));
        both(&mut sounds, &pictures, "TIME 1 s");
        let at_dump = pictures.count();
        let newest_before = pictures.since(at_dump - 1)[0].index;
        let pressed = source_head(&domain);
        set(json!({"id": "M423", "settings": {"dump": true}}));
        wait(&mut sounds, Duration::from_millis(600));
        let (sound, picture) = both(&mut sounds, &pictures, "after DUMP");
        assert!(sound < 0.05 && picture <= 0.04, "{sound} {picture}");
        let after: Vec<Out> = pictures.since(at_dump);
        let held_back: Vec<&Out> = after.iter().filter(|out| out.index > newest_before + 1 && out.from.is_some_and(|from| from <= newest_before)).collect();
        assert!(held_back.is_empty(), "held back before the DUMP and shown after it: {held_back:?}");
        // the pictures that still went out a second late after the press: the time the press took to reach the picture
        let late = after.iter().filter(|out| out.index > pressed && out.from.is_some_and(|from| out.index - from > 1)).count();
        println!("DUMP: {late} delayed pictures written after the press ({} ms)", late as u64 * 1000 / PICTURES);

        // 3. the rebuild, both growing together
        let mut last = 0.0;
        for second in [10, 20, 30, 40] {
            wait(&mut sounds, Duration::from_secs(10));
            let (sound, _) = both(&mut sounds, &pictures, &format!("rebuilding, {second} s"));
            assert!(sound > last + 0.15 && sound < 0.95, "{sound} after {last}");
            last = sound;
        }
        wait(&mut sounds, Duration::from_secs(14));
        let (sound, _) = both(&mut sounds, &pictures, "rebuilt");
        assert!((sound - 1.0).abs() < 0.04, "{sound}");
        assert_eq!(crate::status()["racks"]["M423"]["meters"]["covering"], false);

        // 4. TIME lengthened outside a rebuild jumps
        set(json!({"id": "M423", "settings": {"ms": 1200.0}}));
        wait(&mut sounds, Duration::from_secs(2));
        let (sound, _) = both(&mut sounds, &pictures, "TIME 1.2 s, 2 s later");
        assert!((sound - 1.2).abs() < 0.04, "{sound}");

        // 5. the cover while rebuilding: a video flow, then black
        set(json!({"id": "M423", "settings": {"ms": 200.0}}));
        wait(&mut sounds, Duration::from_secs(1));
        for (cover, seen) in [(COVER, "a video flow"), ("black", "black")] {
            set(json!({"id": "M423", "video": {"cover": cover}}));
            wait(&mut sounds, Duration::from_millis(1500));
            set(json!({"id": "M423", "settings": {"dump": true}}));
            wait(&mut sounds, Duration::from_millis(1000));
            let from = pictures.count();
            wait(&mut sounds, Duration::from_secs(2));
            let covered = pictures.since(from);
            println!("cover {seen}: {} pictures, {} the cover, {} of the source", covered.len(), covered.iter().filter(|out| out.cover).count(), covered.iter().filter(|out| out.from.is_some()).count());
            assert!(covered.len() > 30 && covered.iter().all(|out| out.from.is_none() && out.cover == (cover == COVER)), "{seen}: {covered:?}");
            assert_eq!(video_status()["alarm"], "", "{}", video_status());
            // 200 milliseconds at 2 percent: 10 seconds
            wait(&mut sounds, Duration::from_secs(9));
            let (sound, _) = both(&mut sounds, &pictures, &format!("after cover {seen}"));
            assert!((sound - 0.2).abs() < 0.04, "{sound}");
        }

        // 6. the cover sound (the KEY) while rebuilding, then the programme again
        let _cover_sound = launch(&format!("audiotestsrc is-live=true wave=pink-noise samplesperbuffer=480 ! audio/x-raw,format=F32LE,rate={RATE},channels=2,layout=interleaved,channel-mask=(bitmask)0x3 ! mxlsink domain={} flow-id={COVER_SOUND} label=JINGLE", domain.display()));
        std::thread::sleep(Duration::from_secs(1));
        set(json!({"id": "M423", "settings": {"cover": true}, "video": {"cover": "black"}}));
        set(json!({"id": "M423", "key": COVER_SOUND}));
        let mut covering = Sounds { source: Line::open(COVER_SOUND), output: Line::open(&crate::out_flow_id("M423")) };
        wait(&mut sounds, Duration::from_secs(2));
        set(json!({"id": "M423", "settings": {"dump": true}}));
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(3) {
            covering.take();
            std::thread::sleep(Duration::from_millis(5));
        }
        let behind = covering.delay().expect("the output is the cover sound");
        println!("cover sound: the output is the KEY, {behind:.3} s behind it");
        assert!(behind < 0.1, "{behind}");
        sounds = Sounds { source: Line::open(AUDIO), output: Line::open(&crate::out_flow_id("M423")) };
        wait(&mut sounds, Duration::from_secs(10));
        let (sound, _) = both(&mut sounds, &pictures, "after the cover sound");
        assert!((sound - 0.2).abs() < 0.04, "{sound}");
        set(json!({"id": "M423", "settings": {"cover": false}}));

        // 7. the alarm when the picture cannot follow: too little memory for the delay
        std::env::set_var("WBS_VIDEO_DELAY_MEGABYTES", "10");
        set(json!({"id": "M423", "video": {"source": ""}}));
        std::thread::sleep(Duration::from_secs(1));
        set(json!({"id": "M423", "settings": {"ms": 2000.0}, "video": {"source": VIDEO}}));
        wait(&mut sounds, Duration::from_secs(5));
        let status = video_status();
        println!("too little memory: alarm {}", status["alarm"]);
        assert!(status["alarm"].as_str().is_some_and(|alarm| alarm.starts_with("THE PICTURE MEMORY HOLDS ONLY")), "{status}");
        assert_eq!(status["picture"], "black", "{status}");
        std::env::remove_var("WBS_VIDEO_DELAY_MEGABYTES");

        // 8. the alarm: the picture source goes away
        drop(video);
        wait(&mut sounds, Duration::from_secs(2));
        let status = video_status();
        println!("picture source stopped: alarm '{}'", status["alarm"]);
        assert_eq!(status["alarm"], "NO PICTURE FROM THE SOURCE");

        // 9. the sound goes away: the picture is held back
        set(json!({"id": "M423", "source": ""}));
        wait(&mut sounds, Duration::from_secs(1));
        println!("sound unpatched: alarm '{}'", video_status()["alarm"]);
        set(json!({"id": "M423", "video": {"source": ""}}));
        std::thread::sleep(Duration::from_secs(2));
        assert!(video_status().is_null());
        assert!(!domain.join(format!("{}.mxl-flow", output_flow("M423"))).exists(), "the output flow goes with the source");
    }
}
