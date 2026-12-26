// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The Tap's text screen: `ward-beck-audio-tap --tui` on Windows, Linux and macOS.
//!
//! Why: the user asked for it (user, 2026-12-22: "I would like the TUI of the Tap to be visible on DOS, Linux and OSX ... I would like the TUI to look like the
//! Microcom exports. A nice Ward-Beck ASCII (American Standard Code for Information Interchange) logo at the top ... to TUI monitor the cores and all the plugins, and access their errors, and launch the sites on
//! command"). It looks like MicroCOM II, the 1993 DOS program (modules/COMS.WBSps.ca/Microcom-Simulator, MC3.md): 80 by 25 cells, white and cyan on blue, double-line frames, a key
//! bar along the bottom.
//!
//! What it shows, read from a running Tap on `--url` (default http://127.0.0.1:8467) once a second:
//! - CORES: the machine's cores (one column each), the machine, the Tap's own load and the memory (/api/computer).
//! - PLUGINS: every plugin with its devices, and a mark where one reports an error (/api/plugins).
//! - ERRORS: the Tap's recent problems and the errors of the plugins (/api/diagnostics, /api/plugins).
//!
//! Keys: Tab changes the view, the arrows and Page keys move, O opens the XTM (Ward-Beck XTM console), T the Tap page, W wbsps.ca, B ward-beck.ca, R reads again, Q quits.
//! Nothing here changes the Tap: it only reads and opens pages.

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::style::{Color, Print, ResetColor, SetBackgroundColor, SetForegroundColor};
use crossterm::terminal::{self, EnterAlternateScreen, LeaveAlternateScreen};
use crossterm::{cursor, execute, queue};
use serde_json::Value;
use std::io::{stdout, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The CGA (Color Graphics Adapter) colours of MicroCOM II.
const BLUE: Color = Color::Rgb { r: 0, g: 0, b: 170 };
const CYAN: Color = Color::Rgb { r: 85, g: 255, b: 255 };
const WHITE: Color = Color::Rgb { r: 255, g: 255, b: 255 };
const YELLOW: Color = Color::Rgb { r: 255, g: 255, b: 85 };
const LIGHT_GREY: Color = Color::Rgb { r: 170, g: 170, b: 170 };
const BLACK: Color = Color::Rgb { r: 0, g: 0, b: 0 };
const RED: Color = Color::Rgb { r: 255, g: 85, b: 85 };
const GREEN: Color = Color::Rgb { r: 85, g: 255, b: 85 };
const ORANGE: Color = Color::Rgb { r: 255, g: 170, b: 0 };

/// The Ward-Beck logo (five lines) beside the name.
const LOGO: [&str; 5] = [
    r" __        ______   ____ ",
    r" \ \      / / __ ) / ___|",
    r"  \ \ /\ / /|  _ \ \___ \",
    r"   \ V  V / | |_) | ___) |",
    r"    \_/\_/  |____/ |____/ ",
];

/// What the last read of the Tap found.
#[derive(Default, Clone)]
struct Snapshot {
    /// False until a read has worked; the reason when the last one failed.
    online: bool,
    problem: String,
    version: String,
    host: String,
    uptime_seconds: u64,
    machine_percent: f64,
    tap_percent: f64,
    memory_percent: f64,
    memory_used_megabytes: f64,
    memory_total_megabytes: f64,
    load: Vec<f64>,
    cores: Vec<f64>,
    plugins: Vec<PluginRow>,
    recent_problems: Vec<String>,
}

/// One plugin of /api/plugins.
#[derive(Default, Clone)]
struct PluginRow {
    name: String,
    devices: Vec<String>,
    endpoints: usize,
    errors: Vec<String>,
}

/// The two views.
#[derive(Clone, Copy, PartialEq)]
enum View {
    Plugins,
    Errors,
}

fn text_of(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_string()
}

fn number_of(value: &Value) -> f64 {
    value.as_f64().unwrap_or(0.0)
}

/// Reads one answer of the Tap as JSON (JavaScript Object Notation).
fn read(base: &str, path: &str) -> Result<Value, String> {
    let answer = ureq::get(&format!("{base}{path}")).timeout(Duration::from_secs(4)).call().map_err(|error| error.to_string())?;
    let text = answer.into_string().map_err(|error| error.to_string())?;
    serde_json::from_str::<Value>(&text).map_err(|error| error.to_string())
}

/// Reads the Tap once into a snapshot. A failed part leaves the rest.
fn take_snapshot(base: &str) -> Snapshot {
    let mut snapshot = Snapshot::default();
    match read(base, "/api/computer") {
        Ok(computer) => {
            snapshot.online = true;
            let machine = &computer["machine"];
            snapshot.machine_percent = number_of(&machine["cpu"]);
            snapshot.memory_percent = number_of(&machine["mem_pct"]);
            snapshot.memory_used_megabytes = number_of(&machine["mem_used_mb"]);
            snapshot.memory_total_megabytes = number_of(&machine["mem_total_mb"]);
            snapshot.load = machine["load"].as_array().into_iter().flatten().map(number_of).collect();
            snapshot.cores = machine["cores"].as_array().into_iter().flatten().map(number_of).collect();
            snapshot.tap_percent = number_of(&computer["tap"]["cpu"]);
        }
        Err(error) => snapshot.problem = format!("NO TAP AT {base}: {error}"),
    }
    if let Ok(plugins) = read(base, "/api/plugins") {
        for plugin in plugins.as_array().into_iter().flatten() {
            let mut row = PluginRow { name: text_of(&plugin["name"]), endpoints: plugin["endpoints"].as_array().map_or(0, Vec::len), ..PluginRow::default() };
            for device in plugin["devices"].as_array().into_iter().flatten() {
                row.devices.push(text_of(&device["label"]));
                for place in [&device["extra"]["error"], &device["error"]] {
                    let error = text_of(place);
                    if !error.is_empty() {
                        row.errors.push(format!("{}: {error}", text_of(&device["label"])));
                    }
                }
            }
            snapshot.plugins.push(row);
        }
    }
    if let Ok(diagnostics) = read(base, "/api/diagnostics") {
        snapshot.version = text_of(&diagnostics["tap"]["version"]);
        snapshot.host = text_of(&diagnostics["tap"]["host"]);
        snapshot.uptime_seconds = diagnostics["tap"]["uptime_s"].as_u64().unwrap_or(0);
        snapshot.recent_problems = diagnostics["recent_problems"].as_array().into_iter().flatten().map(text_of).collect();
    }
    snapshot
}

/// Opens an address in the machine's browser.
fn open_page(address: &str) {
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("cmd").args(["/C", "start", "", address]).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(address).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(address).spawn();
}

/// One cell of the screen.
#[derive(Clone, Copy, PartialEq)]
struct Cell {
    character: char,
    foreground: Color,
    background: Color,
}

/// The screen as a grid of cells; `put` writes text and `frame` draws a double-line box.
struct Screen {
    columns: usize,
    rows: usize,
    cells: Vec<Cell>,
}

impl Screen {
    fn new(columns: usize, rows: usize) -> Screen {
        Screen { columns, rows, cells: vec![Cell { character: ' ', foreground: WHITE, background: BLUE }; columns * rows] }
    }

    fn put(&mut self, column: usize, row: usize, text: &str, foreground: Color, background: Color) {
        if row >= self.rows {
            return;
        }
        for (offset, character) in text.chars().enumerate() {
            if column + offset >= self.columns {
                break;
            }
            self.cells[row * self.columns + column + offset] = Cell { character, foreground, background };
        }
    }

    fn fill(&mut self, column: usize, row: usize, width: usize, foreground: Color, background: Color) {
        self.put(column, row, &" ".repeat(width), foreground, background);
    }

    /// A double-line box with its title in the top border.
    fn frame(&mut self, column: usize, row: usize, width: usize, height: usize, title: &str) {
        if width < 4 || height < 3 {
            return;
        }
        let top = format!("╔{}╗", "═".repeat(width - 2));
        self.put(column, row, &top, CYAN, BLUE);
        let bottom = format!("╚{}╝", "═".repeat(width - 2));
        self.put(column, row + height - 1, &bottom, CYAN, BLUE);
        for inner in 1..height - 1 {
            self.put(column, row + inner, "║", CYAN, BLUE);
            self.put(column + width - 1, row + inner, "║", CYAN, BLUE);
        }
        if !title.is_empty() {
            self.put(column + 2, row, &format!(" {title} "), YELLOW, BLUE);
        }
    }
}

/// Gives a bar of `width` cells for `percent`.
fn bar(percent: f64, width: usize) -> String {
    let filled = ((percent.clamp(0.0, 100.0) / 100.0) * width as f64).round() as usize;
    format!("{}{}", "█".repeat(filled), "░".repeat(width.saturating_sub(filled)))
}

/// Gives the colour of a load: green, then yellow, then red.
fn load_colour(percent: f64) -> Color {
    if percent >= 85.0 { RED } else if percent >= 60.0 { YELLOW } else { GREEN }
}

fn uptime_text(seconds: u64) -> String {
    format!("{}d {:02}:{:02}:{:02}", seconds / 86_400, (seconds / 3_600) % 24, (seconds / 60) % 60, seconds % 60)
}

/// Draws the whole screen from a snapshot.
fn draw(snapshot: &Snapshot, view: View, selected: usize, scroll: usize, base: &str, columns: usize, rows: usize) -> Screen {
    let mut screen = Screen::new(columns, rows);
    // the logo and the name
    for (line_index, line) in LOGO.iter().enumerate() {
        screen.put(1, line_index, line, WHITE, BLUE);
    }
    screen.put(32, 0, "WARD-BECK TAP", YELLOW, BLUE);
    screen.put(32, 1, "Ward-Beck Systems · Preservation Society", CYAN, BLUE);
    screen.put(32, 2, &format!("{}  v{}  up {}", if snapshot.host.is_empty() { "—" } else { &snapshot.host }, if snapshot.version.is_empty() { "—" } else { &snapshot.version }, uptime_text(snapshot.uptime_seconds)), LIGHT_GREY, BLUE);
    screen.put(32, 3, base, LIGHT_GREY, BLUE);
    let (state_text, state_colour) = if snapshot.online { ("● ON AIR", GREEN) } else { ("● NO TAP", RED) };
    screen.put(32, 4, state_text, state_colour, BLUE);
    // the cores
    let width = columns.saturating_sub(2).min(columns);
    screen.frame(0, 5, columns, 6, "CORES");
    if snapshot.online {
        screen.put(2, 6, &format!("MACHINE {:>3.0}% ", snapshot.machine_percent), WHITE, BLUE);
        screen.put(15, 6, &bar(snapshot.machine_percent, 14), load_colour(snapshot.machine_percent), BLUE);
        screen.put(31, 6, &format!("TAP {:>3.0}% ", snapshot.tap_percent), WHITE, BLUE);
        screen.put(41, 6, &bar(snapshot.tap_percent.min(100.0), 10), load_colour(snapshot.tap_percent), BLUE);
        screen.put(53, 6, &format!("MEM {:>3.0}% {:.1}/{:.1} GB", snapshot.memory_percent, snapshot.memory_used_megabytes / 1024.0, snapshot.memory_total_megabytes / 1024.0), WHITE, BLUE);
        let load_text: Vec<String> = snapshot.load.iter().map(|value| format!("{value:.2}")).collect();
        screen.put(2, 7, &format!("LOAD    {}", load_text.join(" ")), LIGHT_GREY, BLUE);
        // a column of eight steps for each core
        const STEPS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
        for (core_index, core) in snapshot.cores.iter().enumerate().take(width.saturating_sub(12) / 3) {
            let step = ((core.clamp(0.0, 100.0) / 100.0) * 7.0).round() as usize;
            screen.put(10 + core_index * 3, 8, &STEPS[step].to_string(), load_colour(*core), BLUE);
            screen.put(10 + core_index * 3, 9, &format!("{}", (core_index + 1) % 10), LIGHT_GREY, BLUE);
        }
        screen.put(2, 8, "CORES", WHITE, BLUE);
    } else {
        screen.put(2, 7, &snapshot.problem, RED, BLUE);
    }
    // the view
    let body_height = rows.saturating_sub(11 + 1);
    match view {
        View::Plugins => {
            screen.frame(0, 11, columns, body_height, &format!("PLUGINS  {}", snapshot.plugins.len()));
            let list_width = 28.min(columns.saturating_sub(4));
            let visible = body_height.saturating_sub(2);
            for (row_index, plugin) in snapshot.plugins.iter().enumerate().skip(scroll).take(visible) {
                let row = 12 + row_index - scroll;
                let chosen = row_index == selected;
                let (foreground, background) = if chosen { (BLACK, LIGHT_GREY) } else { (WHITE, BLUE) };
                screen.fill(1, row, list_width, foreground, background);
                let mark = if plugin.errors.is_empty() { ' ' } else { '!' };
                screen.put(2, row, &format!("{mark} {:<16} {:>3}", plugin.name, plugin.devices.len()), if !plugin.errors.is_empty() && !chosen { RED } else { foreground }, background);
            }
            if let Some(plugin) = snapshot.plugins.get(selected) {
                let detail_column = list_width + 3;
                screen.put(detail_column, 12, &format!("{}  ·  {} ENDPOINTS  ·  {} DEVICES", plugin.name.to_uppercase(), plugin.endpoints, plugin.devices.len()), YELLOW, BLUE);
                let mut row = 13;
                for device in plugin.devices.iter().take(visible.saturating_sub(4)) {
                    screen.put(detail_column, row, &format!("· {device}"), WHITE, BLUE);
                    row += 1;
                }
                for error in &plugin.errors {
                    if row + 1 >= 11 + body_height {
                        break;
                    }
                    screen.put(detail_column, row, &format!("! {error}"), RED, BLUE);
                    row += 1;
                }
                if plugin.errors.is_empty() && row + 1 < 11 + body_height {
                    screen.put(detail_column, row, "no errors reported", GREEN, BLUE);
                }
            }
        }
        View::Errors => {
            let plugin_errors: Vec<String> = snapshot.plugins.iter().flat_map(|plugin| plugin.errors.iter().map(|error| format!("{}  {error}", plugin.name.to_uppercase()))).collect();
            screen.frame(0, 11, columns, body_height, &format!("ERRORS  {} PLUGIN  {} RECENT", plugin_errors.len(), snapshot.recent_problems.len()));
            let lines: Vec<(Color, String)> = plugin_errors.into_iter().map(|line| (RED, line)).chain(snapshot.recent_problems.iter().map(|line| (ORANGE, line.clone()))).collect();
            for (offset, (colour, line)) in lines.iter().skip(scroll).take(body_height.saturating_sub(2)).enumerate() {
                screen.put(2, 12 + offset, &line.chars().take(columns.saturating_sub(4)).collect::<String>(), *colour, BLUE);
            }
            if lines.is_empty() {
                screen.put(2, 12, "no errors", GREEN, BLUE);
            }
        }
    }
    // the key bar
    screen.fill(0, rows - 1, columns, BLACK, LIGHT_GREY);
    let keys = [("TAB", "VIEW"), ("↑↓", "MOVE"), ("O", "XTM"), ("T", "TAP PAGE"), ("W", "WBSPS.CA"), ("B", "WARD-BECK.CA"), ("R", "READ"), ("Q", "QUIT")];
    let mut column = 1;
    for (key, name) in keys {
        screen.put(column, rows - 1, key, WHITE, Color::Rgb { r: 170, g: 0, b: 0 });
        screen.put(column + key.chars().count(), rows - 1, &format!(" {name}"), BLACK, LIGHT_GREY);
        column += key.chars().count() + name.chars().count() + 3;
    }
    screen
}

/// Writes the screen to the terminal.
fn paint(screen: &Screen) -> std::io::Result<()> {
    let mut out = stdout().lock();
    for row in 0..screen.rows {
        queue!(out, cursor::MoveTo(0, row as u16))?;
        let mut last: Option<(Color, Color)> = None;
        for column in 0..screen.columns {
            let cell = screen.cells[row * screen.columns + column];
            if last != Some((cell.foreground, cell.background)) {
                queue!(out, SetForegroundColor(cell.foreground), SetBackgroundColor(cell.background))?;
                last = Some((cell.foreground, cell.background));
            }
            queue!(out, Print(cell.character))?;
        }
    }
    queue!(out, ResetColor)?;
    out.flush()
}

/// Runs the text screen until Q. Gives the process exit code.
pub fn run(arguments: &[String]) -> i32 {
    let base = arguments.iter().position(|argument| argument == "--url").and_then(|position| arguments.get(position + 1)).cloned().unwrap_or_else(|| "http://127.0.0.1:8467".to_string());
    let base = base.trim_end_matches('/').to_string();
    let shared = Arc::new(Mutex::new(Snapshot::default()));
    let reader_base = base.clone();
    let reader_shared = shared.clone();
    let wanted = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let reader_wanted = wanted.clone();
    let reader = std::thread::spawn(move || {
        let mut waited = 0u32;
        while reader_wanted.load(std::sync::atomic::Ordering::Relaxed) {
            if waited == 0 {
                let snapshot = take_snapshot(&reader_base);
                *reader_shared.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = snapshot;
            }
            std::thread::sleep(Duration::from_millis(100));
            waited = (waited + 1) % 10;
        }
    });
    if terminal::enable_raw_mode().is_err() {
        eprintln!("The text screen needs a terminal.");
        return 1;
    }
    let _ = execute!(stdout(), EnterAlternateScreen, cursor::Hide);
    let (mut view, mut selected, mut scroll) = (View::Plugins, 0usize, 0usize);
    let mut exit_code = 0;
    loop {
        let (columns, rows) = terminal::size().map(|(columns, rows)| (columns as usize, rows as usize)).unwrap_or((80, 25));
        let snapshot = shared.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
        let list_length = match view {
            View::Plugins => snapshot.plugins.len(),
            View::Errors => snapshot.plugins.iter().map(|plugin| plugin.errors.len()).sum::<usize>() + snapshot.recent_problems.len(),
        };
        selected = selected.min(snapshot.plugins.len().saturating_sub(1));
        let visible = rows.saturating_sub(13).max(1);
        if view == View::Plugins {
            if selected < scroll { scroll = selected; }
            if selected >= scroll + visible { scroll = selected + 1 - visible; }
        } else {
            scroll = scroll.min(list_length.saturating_sub(1));
        }
        if paint(&draw(&snapshot, view, selected, scroll, &base, columns.max(80), rows.max(25))).is_err() {
            exit_code = 1;
            break;
        }
        if !event::poll(Duration::from_millis(250)).unwrap_or(false) {
            continue;
        }
        let Ok(Event::Key(key)) = event::read() else { continue };
        if key.kind == KeyEventKind::Release {
            continue;
        }
        let page = visible.saturating_sub(1).max(1);
        match key.code {
            KeyCode::Char('q') | KeyCode::Char('Q') | KeyCode::Esc => break,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
            KeyCode::Tab => { view = if view == View::Plugins { View::Errors } else { View::Plugins }; scroll = 0; }
            KeyCode::Up => if view == View::Plugins { selected = selected.saturating_sub(1) } else { scroll = scroll.saturating_sub(1) },
            KeyCode::Down => if view == View::Plugins { selected += 1 } else { scroll += 1 },
            KeyCode::PageUp => if view == View::Plugins { selected = selected.saturating_sub(page) } else { scroll = scroll.saturating_sub(page) },
            KeyCode::PageDown => if view == View::Plugins { selected += page } else { scroll += page },
            KeyCode::Home => { selected = 0; scroll = 0; }
            KeyCode::End => if view == View::Plugins { selected = snapshot.plugins.len().saturating_sub(1) } else { scroll = list_length.saturating_sub(1) },
            KeyCode::Char('e') | KeyCode::Char('E') => { view = View::Errors; scroll = 0; }
            KeyCode::Char('p') | KeyCode::Char('P') => { view = View::Plugins; scroll = 0; }
            KeyCode::Char('o') | KeyCode::Char('O') => open_page(&format!("{base}/")),
            KeyCode::Char('t') | KeyCode::Char('T') => open_page(&format!("{base}/tap")),
            KeyCode::Char('w') | KeyCode::Char('W') => open_page("https://wbsps.ca/"),
            KeyCode::Char('b') | KeyCode::Char('B') => open_page("https://ward-beck.ca/"),
            KeyCode::Char('r') | KeyCode::Char('R') => { let snapshot = take_snapshot(&base); *shared.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = snapshot; }
            _ => {}
        }
    }
    wanted.store(false, std::sync::atomic::Ordering::Relaxed);
    let _ = reader.join();
    let _ = execute!(stdout(), cursor::Show, LeaveAlternateScreen, ResetColor);
    let _ = terminal::disable_raw_mode();
    exit_code
}
