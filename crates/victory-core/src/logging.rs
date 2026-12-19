//! One tracing setup for every binary.
//!
//! Filter with `VICTORY_LOG` (falls back to `RUST_LOG`), e.g.
//! `VICTORY_LOG=victory_loader=trace,info`. Debug and trace output exist
//! only in builds with the `diagnostics` feature; a plain release build
//! logs info and above whatever the filter asks for.
//!
//! `VICTORY_LOG_FILE=<path>`: every line is added to that file too, without
//! colours (`victory play` names one for each start).
//!
//! `VICTORY_GAME_LOG_FILE=<path>`: the game output's own file, so a run can
//! be read apart from everything ours says. It gets what the title prints
//! (its debug strings, logged as `target: "title"`) and the warnings and
//! errors of the layer's crates (`victory_hle`, `victory_gpu`,
//! `victory_loader`); panics and crashes are appended by
//! `victory_loader::crash` too. Nothing else lands there.
//!
//! Lines are written by a thread of their own: the thread that logs only
//! hands its formatted line over. Written where they were logged, every line
//! was a write to the console's pipe on that thread, which a launcher that
//! reads the pipe line by line (`play-foxhound.ps1`) held up when it fell
//! behind: the submitting thread and the title's threads stood in a log
//! call, and the frames' statistics, some eighty lines every five seconds,
//! were a hitch of 30-40 ms in every five-second window (RTX 5060 Laptop,
//! Ryzen 7 H 260). A line that finds the queue full is dropped and counted,
//! never waited for. `VICTORY_LOG_SYNC=1`: written where they are logged,
//! as before.

use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::layer::{Layer as _, SubscriberExt};
use tracing_subscriber::util::SubscriberInitExt;

/// The most verbose level this build can log.
const CAP: LevelFilter = if cfg!(feature = "diagnostics") {
    LevelFilter::TRACE
} else {
    LevelFilter::INFO
};

/// Lines waiting for the writing thread at most.
const QUEUE: usize = 16_384;

/// Lines dropped because the queue was full, since the last time that was said.
static DROPPED: AtomicU64 = AtomicU64::new(0);

/// Where a line goes.
#[derive(Clone, Copy)]
enum To {
    Console,
    File,
    Game,
}

/// A formatted line on its way to the writing thread: sent when the layer is
/// done writing it (dropped).
struct Line {
    to: To,
    bytes: Vec<u8>,
    queue: SyncSender<(To, Vec<u8>)>,
}

impl Write for Line {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        if self.bytes.is_empty() {
            return;
        }
        let bytes = std::mem::take(&mut self.bytes);
        if let Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) = self.queue.try_send((self.to, bytes)) {
            DROPPED.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Makes a [`Line`] for each event, for one destination.
struct Queued {
    to: To,
    queue: SyncSender<(To, Vec<u8>)>,
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Queued {
    type Writer = Line;
    fn make_writer(&'a self) -> Line {
        Line { to: self.to, bytes: Vec::with_capacity(256), queue: self.queue.clone() }
    }
}

/// The writing thread: lines in the order they were handed over, to the
/// console, the file and the game's own file; a note of lines dropped, when
/// there were some.
fn write_lines(
    lines: Receiver<(To, Vec<u8>)>,
    mut file: Option<std::fs::File>,
    mut game: Option<std::fs::File>,
) {
    let mut console = std::io::stderr();
    while let Ok((to, bytes)) = lines.recv() {
        match to {
            To::Console => {
                let _ = console.write_all(&bytes);
            }
            To::File => {
                if let Some(file) = file.as_mut() {
                    let _ = file.write_all(&bytes);
                }
            }
            To::Game => {
                if let Some(game) = game.as_mut() {
                    let _ = game.write_all(&bytes);
                }
            }
        }
        let dropped = DROPPED.swap(0, Ordering::Relaxed);
        if dropped > 0 {
            let note = format!("[log] {dropped} lines dropped: the writing thread fell behind\n");
            let _ = console.write_all(note.as_bytes());
            if let Some(file) = file.as_mut() {
                let _ = file.write_all(note.as_bytes());
            }
        }
    }
}

pub fn init(default_level: &str) {
    let filter = std::env::var("VICTORY_LOG")
        .or_else(|_| std::env::var("RUST_LOG"))
        .ok()
        .and_then(|v| EnvFilter::try_new(v).ok())
        .unwrap_or_else(|| EnvFilter::new(default_level));
    // (Opened again right after it was made: a virus scanner may hold a new
    // file for a moment, so a refusal is tried again a few times.)
    let open = |path: &std::ffi::OsString| {
        let mut tries = 0;
        loop {
            match std::fs::OpenOptions::new().create(true).append(true).open(path) {
                Ok(file) => return Some(file),
                Err(_) if tries < 20 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                Err(e) => {
                    eprintln!("VICTORY_LOG_FILE: no log file ({e}); this run logs to this window only");
                    return None;
                }
            }
        }
    };
    let file = std::env::var_os("VICTORY_LOG_FILE").filter(|path| !path.is_empty()).and_then(|path| open(&path));
    let game = std::env::var_os("VICTORY_GAME_LOG_FILE")
        .filter(|path| !path.is_empty())
        .and_then(|path| open(&path));
    let sync = std::env::var_os("VICTORY_LOG_SYNC").is_some_and(|v| v == "1");
    if !sync {
        let (queue, lines) = std::sync::mpsc::sync_channel::<(To, Vec<u8>)>(QUEUE);
        let has_file = file.is_some();
        let writer_file = file;
        let has_game = game.is_some();
        let writer_game = game;
        let started = std::thread::Builder::new()
            .name("victory-log".to_owned())
            .spawn(move || write_lines(lines, writer_file, writer_game))
            .is_ok();
        if started {
            let file_layer = has_file.then(|| {
                tracing_subscriber::fmt::layer()
                    .with_target(true)
                    .with_ansi(false)
                    .with_writer(Queued { to: To::File, queue: queue.clone() })
            });
            let game_layer = has_game.then(|| {
                tracing_subscriber::fmt::layer()
                    .with_target(true)
                    .with_ansi(false)
                    .with_writer(Queued { to: To::Game, queue: queue.clone() })
                    .with_filter(game_targets())
            });
            let _ = tracing_subscriber::registry()
                .with(CAP)
                .with(filter)
                .with(tracing_subscriber::fmt::layer().with_target(true).with_writer(Queued { to: To::Console, queue }))
                .with(file_layer)
                .with(game_layer)
                .try_init();
            return;
        }
        // No thread for the lines: written where they are logged after all
        // (the files were handed to the thread that did not start).
        let file = std::env::var_os("VICTORY_LOG_FILE").filter(|path| !path.is_empty()).and_then(|path| open(&path));
        let game = std::env::var_os("VICTORY_GAME_LOG_FILE")
            .filter(|path| !path.is_empty())
            .and_then(|path| open(&path));
        init_sync(filter, file, game);
        return;
    }
    init_sync(filter, file, game);
}

/// What the game output's file takes: the title's own words (`target:
/// "title"`, from its debug strings) and the warnings and errors of the
/// layer's crates. Nothing else.
fn game_targets() -> tracing_subscriber::filter::Targets {
    tracing_subscriber::filter::Targets::new()
        .with_target("title", LevelFilter::INFO)
        .with_target("victory_hle", LevelFilter::WARN)
        .with_target("victory_gpu", LevelFilter::WARN)
        .with_target("victory_loader", LevelFilter::WARN)
}

/// Lines written where they are logged (`VICTORY_LOG_SYNC=1`), as before.
fn init_sync(
    filter: EnvFilter,
    file: Option<std::fs::File>,
    game: Option<std::fs::File>,
) {
    let file = file.map(|file| {
        tracing_subscriber::fmt::layer()
            .with_target(true)
            .with_ansi(false)
            .with_writer(std::sync::Mutex::new(file))
    });
    let game = game.map(|game| {
        tracing_subscriber::fmt::layer()
            .with_target(true)
            .with_ansi(false)
            .with_writer(std::sync::Mutex::new(game))
            .with_filter(game_targets())
    });
    let _ = tracing_subscriber::registry()
        .with(CAP)
        .with(filter)
        .with(tracing_subscriber::fmt::layer().with_target(true).with_writer(std::io::stderr))
        .with(file)
        .with(game)
        .try_init();
}
