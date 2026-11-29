//! `vicecry warm-files`: every file of the title is read once, and every file
//! of the derived cache, so that Windows' file cache holds them and a run
//! streams its textures, models and audio from memory instead of from a cold
//! disk. `preload` does this before its shaders; alone it is the part of a
//! preload that only the files, for a machine that plays while the shaders
//! are made.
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
use std::time::{Duration, Instant, UNIX_EPOCH};

use anyhow::{Context, Result};
use walkdir::WalkDir;

/// Files are read through in blocks of this size.
const BLOCK: usize = 4 << 20;
/// A line of progress at least this often.
const PROGRESS_EVERY: Duration = Duration::from_secs(5);
/// The index is written at least this often: stopped, the next warm leaves
/// out what was already read.
const SAVE_EVERY: Duration = Duration::from_secs(5);

/// A file's record in the index: its size in bytes and the nanoseconds since
/// 1970 of its last modification (0 where the file system does not tell).
type Record = (u64, u128);

/// A warm that ended: what was read now, what a former warm left out, what
/// could not be read.
pub struct Warmed {
    pub files: u64,
    pub bytes: u64,
    pub left_out: u64,
    pub errors: u64,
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
        "Files warmed: {} read again ({} GB), {} already warm, {} could not be read. \
         Windows' file cache holds them now; the index is {}.",
        warmed.files,
        warmed.bytes as f64 / 1e9,
        warmed.left_out,
        warmed.errors,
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
    let (mut read_files, mut read_bytes, mut left_out, mut errors) = (0u64, 0u64, 0u64, 0u64);
    let mut now = former.clone();
    let mut last_save = began;
    let mut last_line = began;
    for (path, record) in &files {
        let key = key_of(path);
        if !all && former.get(&key) == Some(record) {
            left_out += 1;
            continue;
        }
        match read_one(path, *record) {
            Ok(()) => {
                read_files += 1;
                read_bytes += record.0;
                now.insert(key, *record);
            }
            Err(_) => errors += 1,
        }
        if last_save.elapsed() >= SAVE_EVERY {
            write_index(index, &now);
            last_save = Instant::now();
        }
        if last_line.elapsed() >= PROGRESS_EVERY {
            println!(
                "warmed {} of {} files, {:.1} of {:.1} GB, {:.0} MB/s",
                read_files + left_out,
                files.len(),
                read_bytes as f64 / 1e9,
                total as f64 / 1e9,
                read_bytes as f64 / 1e6 / began.elapsed().as_secs_f64().max(1e-9),
            );
            last_line = Instant::now();
        }
    }
    write_index(index, &now);
    Ok(Warmed {
        files: read_files,
        bytes: read_bytes,
        left_out,
        errors,
    })
}

/// Reads one file through in blocks, so its bytes land in Windows' file
/// cache. The record is of the scan, kept for the index whatever the file
/// does while it is read.
fn read_one(path: &Path, record: Record) -> Result<()> {
    let mut file =
        std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut block = vec![0u8; BLOCK.min(record.0.max(1) as usize)];
    let mut read = 0u64;
    while read < record.0 {
        let want = block.len().min((record.0 - read) as usize);
        let got = file.read(&mut block[..want])?;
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
