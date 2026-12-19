//! `vicecry warm-files`: every file of the title is read once, and every file
//! of the derived cache, so that Windows' file cache holds them and a run
//! streams its textures, models and audio from memory instead of from a cold
//! disk. `preload` does this before its shaders; alone it is the part of a
//! preload that only the files, for a machine that plays while the shaders
//! are made.
//!
//! The files are read by several threads at once (`VICTORY_WARM_FILES_THREADS`
//! names the count; by default as many as 12, or the PC's cores if fewer): one
//! reader at a time is what a disk gives one program, and a solid-state disk
//! gives several times that when the reads come together. Each reader takes
//! every `n`-th file of the list, so its own path through the tree stays
//! roughly in one place.
//!
//! Nothing is copied and nothing of the title is stored (docs/asset-policy.md):
//! the reading warms Windows' own file cache, and the only thing written is
//! an index of paths, sizes and modification times
//! (`<cache>\files\warm-files.txt`). A later warm reads again only what
//! changed; stopped, it goes on where it was, because the index is written
//! as it goes.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, UNIX_EPOCH};

use anyhow::{Context, Result};
use walkdir::WalkDir;

/// Files are read through in blocks of this size: 8 MiB, where 4 MiB was
/// measured at 1.4-1.7 GB/s on the laptop NVMe that a 4 GB card plays on.
const BLOCK: usize = 8 << 20;
/// A line of progress at least this often.
const PROGRESS_EVERY: Duration = Duration::from_secs(5);
/// The index is written at least this often: stopped, the next warm leaves
/// out what was already read.
const SAVE_EVERY: Duration = Duration::from_secs(5);
/// Readers at most, unless `VICTORY_WARM_FILES_THREADS` names more: a solid-
/// state disk stops helping much past this, and a hard disk is asked for one.
const READERS_MOST: usize = 16;

/// A file's record in the index: its size in bytes and the nanoseconds since
/// 1970 of its last modification (0 where the file system does not tell).
type Record = (u64, u128);

/// A warm that ended: what was read now, what a former warm left out, what
/// could not be read, and how many readers did it.
pub struct Warmed {
    pub files: u64,
    pub bytes: u64,
    pub left_out: u64,
    pub errors: u64,
    pub readers: usize,
}

/// Reads every file of `roots` and of the cache once; `all` reads again what
/// an earlier warm already read. The index goes beside the cache's other
/// folders (`<cache>\files\warm-files.txt`).
pub fn warm(paths: Vec<PathBuf>, all: bool) -> Result<()> {
    let cfg = victory_core::Config::load()?;
    let index = cfg.cache_subdir("files")?.join("warm-files.txt");
    let mut roots = paths;
    // The cache is warmed after the title, once, whether or not a root holds it.
    roots.retain(|root| !victory_core::policy::is_within(root, &cfg.cache_dir).unwrap_or(false));
    let warmed = warm_roots(&roots, &cfg.cache_dir, &index, all)?;
    println!(
        "Files warmed: {} read again ({} GB), {} already warm, {} could not be read, \
         on {} readers at a time. Windows' file cache holds them now; the index is {}.",
        warmed.files,
        warmed.bytes as f64 / 1e9,
        warmed.left_out,
        warmed.errors,
        warmed.readers,
        index.display()
    );
    Ok(())
}

/// The whole warm over the title's `roots` and then the cache. Split from
/// [`warm`] for the tests, which name their own folders and index.
fn warm_roots(roots: &[PathBuf], cache: &Path, index: &Path, all: bool) -> Result<Warmed> {
    let began = Instant::now();
    let former: BTreeMap<String, Record> = read_index(index);
    // Scanned first, so the progress line has a total to print against.
    let mut files: Vec<(PathBuf, Record)> = Vec::new();
    for root in roots {
        anyhow::ensure!(root.is_dir(), "{}: not a folder", root.display());
        for entry in WalkDir::new(root).into_iter().filter_map(Result::ok) {
            if !entry.file_type().is_file() {
                continue;
            }
            let record = record_of(entry.path());
            files.push((entry.into_path(), record));
        }
    }
    for entry in WalkDir::new(cache).into_iter().filter_map(Result::ok) {
        if entry.file_type().is_file() && !entry.path().starts_with(index.parent().unwrap_or(index))
        {
            let record = record_of(entry.path());
            files.push((entry.into_path(), record));
        }
    }
    let total: u64 = files.iter().map(|(_, (len, _))| *len).sum();
    // Windows compares paths without their case; the index keeps the lowercased
    // form there so a folder spelled differently between runs is still known.
    // What an earlier warm left out is not read again; the rest is.
    let mut todo: Vec<(PathBuf, Record)> = Vec::new();
    let mut left_out = 0u64;
    for (path, record) in files {
        if !all && former.get(&key_of(&path)) == Some(&record) {
            left_out += 1;
        } else {
            todo.push((path, record));
        }
    }
    let readers = reader_count();
    let (read_files, read_bytes, errors) =
        (AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0));
    // What was read, for the index: taken and written by the keeper below, so
    // a stopped warm goes on where this one was.
    let read_now = std::sync::Mutex::new(Vec::<(String, Record)>::new());
    let mut now = former.clone();
    let active = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for t in 0..readers {
            let (todo, read_files, read_bytes, errors, read_now, active) =
                (&todo, &read_files, &read_bytes, &errors, &read_now, &active);
            active.fetch_add(1, Ordering::Relaxed);
            s.spawn(move || {
                let mut buffer = Vec::new();
                for (path, record) in todo.iter().skip(t).step_by(readers) {
                    match read_one(path, *record, &mut buffer) {
                        Ok(()) => {
                            read_files.fetch_add(1, Ordering::Relaxed);
                            read_bytes.fetch_add(record.0, Ordering::Relaxed);
                            lock(&read_now).push((key_of(path), *record));
                        }
                        Err(_) => {
                            errors.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
                active.fetch_sub(1, Ordering::Relaxed);
            });
        }
        // While the readers read: the index is written as the warm goes, and
        // a line of progress comes at least every [`PROGRESS_EVERY`].
        let mut last_save = began;
        let mut last_line = began;
        while active.load(Ordering::Relaxed) > 0 {
            std::thread::sleep(Duration::from_millis(250));
            for (key, record) in std::mem::take(&mut *lock(&read_now)) {
                now.insert(key, record);
            }
            if last_save.elapsed() >= SAVE_EVERY {
                write_index(index, &now);
                last_save = Instant::now();
            }
            if last_line.elapsed() >= PROGRESS_EVERY {
                let read = read_bytes.load(Ordering::Relaxed);
                println!(
                    "warmed {} of {} files, {:.1} of {:.1} GB, {:.0} MB/s, on {} readers",
                    read_files.load(Ordering::Relaxed) + left_out,
                    todo.len() as u64 + left_out,
                    read as f64 / 1e9,
                    total as f64 / 1e9,
                    read as f64 / 1e6 / began.elapsed().as_secs_f64().max(1e-9),
                    readers,
                );
                last_line = Instant::now();
            }
        }
        for (key, record) in std::mem::take(&mut *lock(&read_now)) {
            now.insert(key, record);
        }
    });
    write_index(index, &now);
    Ok(Warmed {
        files: read_files.load(Ordering::Relaxed),
        bytes: read_bytes.load(Ordering::Relaxed),
        left_out,
        errors: errors.load(Ordering::Relaxed),
        readers,
    })
}

/// How many readers warm the files: `VICTORY_WARM_FILES_THREADS` decides when
/// it names a count (1: one after the other, as before, kindest to a hard
/// disk); otherwise as many as [`READERS_MOST`], or the PC's cores if fewer.
fn reader_count() -> usize {
    let named = std::env::var("VICTORY_WARM_FILES_THREADS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|&n| n > 0);
    named
        .unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map_or(4, |n| n.get())
                .min(READERS_MOST)
        })
        .clamp(1, 32)
}

fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Reads one file through in blocks, so its bytes land in Windows' file
/// cache. The record is of the scan, kept for the index whatever the file
/// does while it is read. `buffer` is the reader's own, used again for the
/// next file.
fn read_one(path: &Path, record: Record, buffer: &mut Vec<u8>) -> Result<()> {
    let mut file =
        std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let block = BLOCK.min(record.0.max(1) as usize);
    if buffer.len() < block {
        buffer.resize(block, 0);
    }
    let mut read = 0u64;
    while read < record.0 {
        let want = block.min((record.0 - read) as usize);
        let got = file.read(&mut buffer[..want])?;
        if got == 0 {
            // Shorter than the scan said: read to the end and stop.
            break;
        }
        read += got as u64;
    }
    Ok(())
}

/// The size and the modification nanoseconds of a file that may not be there.
fn record_of(path: &Path) -> Record {
    let Ok(meta) = std::fs::metadata(path) else {
        return (0, 0);
    };
    let len = meta.len();
    let nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    (len, nanos)
}

/// The index's key of a path.
#[cfg(windows)]
fn key_of(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

/// The index's key of a path.
#[cfg(not(windows))]
fn key_of(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// The index read: `size<TAB>nanoseconds<TAB>path` per line, as written
/// below. A line that does not parse is left out; a path with a tab in it is
/// matched only up to its tab, so such a file is read again — harmless, once
/// a run.
fn read_index(index: &Path) -> BTreeMap<String, Record> {
    let Ok(text) = std::fs::read_to_string(index) else {
        return BTreeMap::new();
    };
    text.lines()
        .filter_map(|line| {
            let (len, tail) = line.split_once('\t')?;
            let (nanos, path) = tail.split_once('\t')?;
            Some((path.to_owned(), (len.parse().ok()?, nanos.parse().ok()?)))
        })
        .collect()
}

/// The index written: sorted, so it does not change between runs that saw
/// the same files, and through a file beside it that takes its place.
fn write_index(index: &Path, records: &BTreeMap<String, Record>) {
    let mut text = String::with_capacity(records.len() * 64);
    for (path, (len, nanos)) in records {
        text.push_str(&format!("{len}\t{nanos}\t{path}\n"));
    }
    let temp = index.with_extension("txt.new");
    if std::fs::write(&temp, text)
        .and_then(|()| std::fs::rename(&temp, index))
        .is_err()
    {
        // Without an index the next warm reads everything again: not an error
        // worth stopping a warm over.
        let _ = std::fs::remove_file(&temp);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn warm_a_tree() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let game = tmp.path().join("game");
        let cache = tmp.path().join("cache");
        let files = game.join("gxt").join("strings");
        std::fs::create_dir_all(&files).unwrap();
        std::fs::write(game.join("game.exe"), [7u8; 3_000]).unwrap();
        std::fs::write(files.join("a.bin"), [1u8; 1_000]).unwrap();
        std::fs::write(files.join("b.bin"), [2u8; 2_000]).unwrap();
        std::fs::create_dir_all(&cache).unwrap();
        (tmp, game, cache)
    }

    /// A first warm reads everything; a second leaves it all out; a changed
    /// file is read again; `all` reads everything again.
    #[test]
    fn warms_once_then_only_what_changed() {
        let (_tmp, game, cache) = warm_a_tree();
        let index = tmp_index(&cache);
        let warmed = warm_roots(&[game.clone()], &cache, &index, false).unwrap();
        assert_eq!((warmed.files, warmed.bytes, warmed.left_out), (3, 6_000, 0));

        let warmed = warm_roots(&[game.clone()], &cache, &index, false).unwrap();
        assert_eq!((warmed.files, warmed.left_out), (0, 3));

        // Rewritten content: a new record, so it is read again. The size
        // changes too, because a file system may stamp two writes inside one
        // of its clock's steps with the same modification time.
        std::fs::write(game.join("gxt").join("strings").join("a.bin"), [3u8; 1_100]).unwrap();
        let warmed = warm_roots(&[game.clone()], &cache, &index, false).unwrap();
        assert_eq!((warmed.files, warmed.left_out), (1, 2));

        let warmed = warm_roots(&[game.clone()], &cache, &index, true).unwrap();
        assert_eq!((warmed.files, warmed.left_out), (3, 0));
    }

    /// The cache's own files are warmed with the title's, the index's folder
    /// is not, and a root inside the cache would not read the index itself.
    #[test]
    fn warms_the_cache_but_not_the_index() {
        let (_tmp, game, cache) = warm_a_tree();
        let index = tmp_index(&cache);
        std::fs::write(cache.join("host-pipelines.bin"), [9u8; 500]).unwrap();
        let warmed = warm_roots(&[game.clone()], &cache, &index, false).unwrap();
        assert_eq!(warmed.files, 4);

        // Again: everything warm, the index folder (its .new file left by a
        // stopped write) never counted.
        let warmed = warm_roots(&[game.clone()], &cache, &index, false).unwrap();
        assert_eq!(warmed.left_out, 4);
        assert_eq!(warmed.files, 0);
    }

    /// A root that is not a folder is refused, not silently empty.
    #[test]
    fn a_missing_root_is_refused() {
        let (_tmp, game, cache) = warm_a_tree();
        let index = tmp_index(&cache);
        let no = game.join("no-such-folder");
        assert!(warm_roots(&[no], &cache, &index, false).is_err());
    }

    /// The index round-trips through its file, and a line that does not
    /// parse is dropped, not fatal.
    #[test]
    fn the_index_round_trips() {
        let tmp = tempfile::tempdir().unwrap();
        let index = tmp.path().join("warm-files.txt");
        let mut records = BTreeMap::new();
        records.insert(r"d:\game\a.bin".to_owned(), (1_234, 56));
        records.insert("/game/b.bin".to_owned(), (0, 0));
        write_index(&index, &records);
        assert_eq!(read_index(&index), records);
        std::fs::write(&index, "not a line\n1234\t56\n").unwrap();
        assert!(read_index(&index).is_empty());
    }

    /// The index is written as the warm goes: a warm that stopped after a
    /// file's read leaves that file out the next time.
    #[test]
    fn a_stopped_warm_goes_on_where_it_was() {
        let (_tmp, game, cache) = warm_a_tree();
        let index = tmp_index(&cache);
        // Written by hand, as a stopped warm's index would hold it.
        let mut records = BTreeMap::new();
        let exe = key_of(&game.join("game.exe"));
        records.insert(exe, record_of(&game.join("game.exe")));
        write_index(&index, &records);

        let warmed = warm_roots(&[game.clone()], &cache, &index, false).unwrap();
        assert_eq!((warmed.files, warmed.left_out), (2, 1));
    }

    fn tmp_index(cache: &Path) -> PathBuf {
        let dir = cache.join("files");
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("warm-files.txt")
    }
}
