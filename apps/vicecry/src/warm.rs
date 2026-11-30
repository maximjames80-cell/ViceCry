//! `vicecry warm`: host pipelines made ahead of a run (`known_pipelines`), in
//! processes of their own: a compiler that crashes or hangs costs one pipeline.
//!
//! The workers are processes that live while the whole pass runs: a batch of
//! pipeline numbers arrives on a worker's stdin, it makes them and says so on
//! its stdout, and the next batch follows on the same stdin. One worker start
//! (and one load of the library's file) serves every batch of its thread, so a
//! long warm-up is not spent starting processes again and again. A worker that
//! stops saying anything for a while is killed: the pipeline it was at is
//! quarantined, and the ones after it are tried again in a later pass. A line
//! of progress comes every few seconds while it runs, so a warm-up is never
//! silent long enough to look stuck.

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use victory_hle::{known_pipelines as known, known_pipelines::WarmResult};

/// Pipelines a process makes before another takes its place: the compiler's
/// and the translations' memory goes with it.
const AT_ONCE: usize = 40;
/// Larger batch size when `--used` targets only early/slow pipelines and children
/// read `host-pipelines.bin`, cutting child process spawns and 436 MB library opens.
const AT_ONCE_USED: usize = 160;
/// A worker that says nothing longer than this between two words of its
/// pipelines is taken for one the compiler hangs on, and is killed.
const LONGEST: Duration = Duration::from_secs(180);
/// What a worker may take to its first pipeline word: loading the library's
/// file and the translations can take minutes on a slow disk, and a worker
/// killed in its start-up would quarantine pipelines it never reached.
const STARTUP: Duration = Duration::from_secs(600);
/// A line of progress at least this often while pipelines are made.
const PROGRESS_EVERY: Duration = Duration::from_secs(10);
/// Progress also every this many pipelines made.
const PROGRESS_COUNT: usize = 50;
/// Workers that ended are replaced this many times per thread of a pass.
const RESPAWNS: usize = 2;
/// Passes over the list: after the first, only the pipelines workers left
/// behind (a worker killed for hanging hands on the rest of its batch).
const PASSES: usize = 2;

/// As the runs count one that takes long.
const SLOW_MS: f64 = 1000.0;

fn folder() -> Result<PathBuf> {
    let cfg = victory_core::Config::load()?;
    Ok(cfg.cache_subdir("shaders")?.with_file_name("pipelines"))
}

/// What the pipelines made here are made for (`known::fingerprint`'s translator
/// and driver, this program's path and the card), as 16 hex digits, and the
/// card's name. The driver keeps what is made here by program path and card:
/// made by another copy of this program, or on the other card of a PC with
/// two, a pipeline is not made for this one (v2026.11.27.8 made them all on an
/// RTX 5060 Ti while the runs played on the RTX 5070 beside it: black parts in
/// the picture where the 5070 had not made a pipeline yet).
fn fingerprint() -> (String, String) {
    let program = std::env::current_exe().map(|p| p.to_string_lossy().to_lowercase()).unwrap_or_default();
    let card = victory_shader::emit::host::hardware_adapter().map(|(_, name, _)| name).unwrap_or_default();
    let mut h = blake3::Hasher::new();
    h.update(known::fingerprint().as_bytes());
    h.update(program.as_bytes());
    h.update(card.as_bytes());
    (h.finalize().to_hex()[..16].to_owned(), card)
}

/// The keys `warm-bad.txt` (`text`) holds against `fingerprint`: a pipeline
/// that ended a process stays out until the translator, the driver, this
/// program's path or the card changes, then it is tried again. Lines are
/// `<key> fp=<fingerprint> <why>` (the key first, as the older readers of the
/// journal take it), `<fingerprint> <key>` from builds that put it first, or
/// `<key> <why>` without one from builds before: those stay out whatever
/// the fingerprint. From TaynanGT's Vice-Tay#316, adapting BlueCatsz's
/// Belobug#294.
fn bad_keys<'a>(text: &'a str, fingerprint: &str) -> HashSet<&'a str> {
    let hex = |word: &str, len| word.len() == len && word.bytes().all(|b| b.is_ascii_hexdigit());
    text.lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let first = words.next()?;
            let second = words.next();
            let (key, recorded) = match second {
                Some(key) if hex(first, 16) && hex(key, 32) => (key, Some(first)),
                _ => (first, second.and_then(|word| word.strip_prefix("fp=")).filter(|fp| hex(fp, 16))),
            };
            (hex(key, 32) && recorded.is_none_or(|fp| fp.eq_ignore_ascii_case(fingerprint))).then_some(key)
        })
        .collect()
}

fn used_list_has_pipelines(list: &str) -> bool {
    list.lines().any(|line| !line.trim().is_empty())
}

/// Whether an earlier run left pipelines for `preload` to select by default.
/// A missing list is normal before the first run; other read errors are not
/// silently turned into an expensive all-pipeline warm-up.
pub fn used_pipelines_recorded() -> Result<bool> {
    let file = folder()?.join("early-pipelines.txt");
    match std::fs::read_to_string(&file) {
        Ok(list) => Ok(used_list_has_pipelines(&list)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).with_context(|| format!("reading {}", file.display())),
    }
}

/// Precompiles all unique shaders from `known-shaders.bin` into the shader cache
/// in parallel, avoiding a full 100+ GB `.rpf` game-directory walk when `known-shaders.bin`
/// is already populated.
pub fn precompile_known_shaders(jobs: Option<usize>) -> Result<bool> {
    let dir = folder()?;
    let cfg = victory_core::Config::load()?;
    victory_hle::modules::d3d12x::use_shader_cache(cfg.cache_subdir("shaders")?);
    let threads = jobs.unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get()));
    let started = Instant::now();
    let Some((done, failed)) = known::precompile_known(&dir, threads, &|n| {
        println!("{n} shaders in the cache, {:.0} s", started.elapsed().as_secs_f64());
    }) else {
        return Ok(false);
    };
    println!(
        "{done} shaders in the cache, {failed} do not translate, {:.0} s",
        started.elapsed().as_secs_f64()
    );
    Ok(true)
}

fn warm_batch_size(used: bool) -> usize {
    if used { AT_ONCE_USED } else { AT_ONCE }
}

fn worker_count(jobs: Option<usize>, cores: usize, small: bool) -> usize {
    let default = (cores * 2 / 3).max(1);
    jobs.unwrap_or(if small { default.min(2) } else { default }).max(1)
}

pub fn run(jobs: Option<usize>, limit: Option<usize>, again: bool, used: bool, these: Option<String>, worker: bool) -> Result<()> {
    let dir = folder()?;
    if worker {
        return worker_main(&dir);
    }
    if let Some(these) = these {
        return make(&dir, &these);
    }
    let began = Instant::now();
    // (A first preload on a PC no run has written pipelines down on yet: none known.)
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    victory_hle::known_pipelines::use_translations(dir.with_file_name("shaders"));
    // `VICTORY_WARM_SHARED=0` reverts to per-exe-path marks; on by default for `--used`
    // so `warm-done.txt` and `host-pipelines.bin` stay valid across updates and
    // browser-renamed `victory (N).exe` downloads (full `--all` warm stays per-driver only
    // so 88k pipelines never bloat `host-pipelines.bin`).
    let shared = shared_on() && used;
    let (exe_fingerprint, card) = fingerprint();
    // Older exe-scoped marks could describe a library hit instead of a driver build.
    let driver_fingerprint = format!("driver-{exe_fingerprint}");
    let shared_fingerprint = mark_fingerprint(&known::fingerprint(), "", &card, true);
    let fingerprint = if shared { &shared_fingerprint } else { &exe_fingerprint };
    let done_fingerprint = if shared { &shared_fingerprint } else { &driver_fingerprint };
    let done_file = dir.join("warm-done.txt");
    let bad_file = dir.join("warm-bad.txt");
    let keys = known::keys(&dir);
    let listed = std::fs::read_to_string(&done_file).unwrap_or_default();
    // A shared mark means "stored in the library": without the library's file it is not trusted.
    let library_dir = library_folder(&dir, std::env::var_os("VICTORY_LIBRARY_DIR"));
    let library_there = library_dir.join(LIBRARY_FILE).is_file();
    if shared && !library_there {
        println!("VICTORY_WARM_SHARED: no {LIBRARY_FILE} in {}, earlier marks do not count", library_dir.display());
    }
    let mut done: HashSet<&str> = HashSet::new();
    for line in listed.lines() {
        if let Some((of, key)) = line.split_once(' ')
            && of == done_fingerprint
            && (!shared || library_there)
        {
            done.insert(key);
        }
    }
    // `--again` and `VICTORY_WARM_BAD=0`: those that ended a process are tried again too.
    let listed_bad = if again || std::env::var_os("VICTORY_WARM_BAD").is_some_and(|v| v == "0") {
        String::new()
    } else {
        std::fs::read_to_string(&bad_file).unwrap_or_default()
    };
    let bad = bad_keys(&listed_bad, fingerprint);
    let early = std::fs::read_to_string(dir.join("early-pipelines.txt")).unwrap_or_default();
    let early: HashSet<&str> = early.lines().collect();
    let slow = std::fs::read_to_string(dir.join("slow-pipelines.txt")).unwrap_or_default();
    let slow: HashSet<&str> = slow.lines().filter_map(|l| l.split(' ').next()).filter(|k| !k.is_empty()).collect();
    // Those earlier runs drew with first, the others in no order (by key).
    let mut all: Vec<usize> = (0..keys.len())
        .filter(|&n| {
            let key = keys[n].as_str();
            (again || !done.contains(key))
                && !bad.contains(key)
                && (!used || early.contains(key) || slow.contains(key))
        })
        .collect();
    all.sort_by_key(|&n| (!early.contains(keys[n].as_str()), &keys[n]));
    all.truncate(limit.unwrap_or(usize::MAX));
    let driver_done: HashSet<_> = if shared && !again {
        listed.lines().filter_map(|line| {
            let (of, key) = line.split_once(' ')?;
            (of == driver_fingerprint).then_some(key)
        }).collect()
    } else {
        HashSet::new()
    };
    let (cached, all): (Vec<_>, Vec<_>) = all.into_iter().partition(|&n| driver_done.contains(keys[n].as_str()));
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    let workers = worker_count(jobs, cores, victory_hle::smallcard::small_card());
    println!(
        "{} pipelines known, {} made before ({done_fingerprint}, on {card}), {} bad; {} to make, {workers} worker processes",
        keys.len(),
        done.len(),
        bad.len(),
        all.len()
    );
    let batch = warm_batch_size(used);
    let shared_state = Shared {
        keys: &keys,
        fingerprint,
        driver_fingerprint: &driver_fingerprint,
        shared_marks: shared,
        state: Mutex::new((Vec::<f64>::new(), 0usize, 0usize)),
        done_out: Mutex::new(std::fs::OpenOptions::new().create(true).append(true).open(&done_file)?),
        slow_out: Mutex::new(std::fs::OpenOptions::new().create(true).append(true).open(dir.join("slow-pipelines.txt"))?),
        bad_out: Mutex::new(std::fs::OpenOptions::new().create(true).append(true).open(&bad_file)?),
        // (Read back by the runs: these are made beside the others, not before.)
        made: Mutex::new(cached),
        progress: Mutex::new((0usize, 0f64, Instant::now())),
        leftover: Mutex::new(Vec::new()),
        threads: AtomicUsize::new(1),
        pass: AtomicUsize::new(0),
        batch,
        total: all.len(),
        began,
    };
    if all.is_empty() {
        println!("0 made in {:.0} s", began.elapsed().as_secs_f64());
        let made = shared_state.made.into_inner().unwrap_or_else(|e| e.into_inner());
        if !made.is_empty() {
            fill_library(&dir, &keys, fingerprint, &made, &shared_state.done_out, jobs)?;
        }
        return Ok(());
    }
    println!(
        "a line of progress comes at least every {} s; a worker that says nothing for {} s is \
         replaced (the pipeline it was at is quarantined, the rest is tried again)",
        PROGRESS_EVERY.as_secs(),
        LONGEST.as_secs()
    );
    shared_state.run_pass(&all, workers, 0);
    // The pipelines a worker left behind (it hung or died mid-batch): tried
    // again with fresh workers, less the one each was at (quarantined above).
    for pass in 1..PASSES {
        let rest = std::mem::take(&mut *lock(&shared_state.leftover));
        if rest.is_empty() {
            break;
        }
        println!(
            "pass {}: {} pipelines a worker left behind, tried again ({} batches of {batch})",
            pass + 1,
            rest.len(),
            rest.len().div_ceil(batch),
        );
        shared_state.run_pass(&rest, workers, pass);
    }
    let left = lock(&shared_state.leftover).len();
    if left > 0 {
        println!("{left} pipelines left for the next run (their workers ended too often)");
    }
    let (mut times, refused, crashed) = shared_state.state.into_inner().unwrap_or_else(|e| e.into_inner());
    times.sort_by(f64::total_cmp);
    let at = |q: f64| times.get((times.len() as f64 * q) as usize).copied().unwrap_or(0.0);
    println!(
        "{} made in {:.0} s ({refused} have no host pipeline, {crashed} ended their process); ms each: median {:.1}, p90 {:.1}, p99 {:.1}, most {:.0}, sum {:.0} s",
        times.len(),
        began.elapsed().as_secs_f64(),
        at(0.5),
        at(0.9),
        at(0.99),
        times.last().copied().unwrap_or(0.0),
        times.iter().sum::<f64>() / 1e3
    );
    // Only after the workers are gone: this process is the library's one writer.
    if shared {
        let mut made = shared_state.made.into_inner().unwrap_or_else(|e| e.into_inner());
        made.sort_unstable();
        if !made.is_empty() {
            fill_library(&dir, &keys, fingerprint, &made, &shared_state.done_out, jobs)?;
        }
    }
    Ok(())
}

/// What the passes and their workers share: the journals they write to and the
/// counters a line of progress is made from. All of it `Sync`, for the threads
/// of a pass.
struct Shared<'a> {
    keys: &'a [String],
    fingerprint: &'a str,
    driver_fingerprint: &'a str,
    /// Whether to also fill the shared pipeline library after the workers exit.
    shared_marks: bool,
    /// (each pipeline's ms, those with no host pipeline, those that ended a worker)
    state: Mutex<(Vec<f64>, usize, usize)>,
    done_out: Mutex<std::fs::File>,
    slow_out: Mutex<std::fs::File>,
    bad_out: Mutex<std::fs::File>,
    made: Mutex<Vec<usize>>,
    /// (made, their summed ms, when a line of progress was printed last)
    progress: Mutex<(usize, f64, Instant)>,
    /// Pipeline numbers a worker left behind, for the next pass.
    leftover: Mutex<Vec<usize>>,
    /// The workers of the pass at work now (for the pace's estimate).
    threads: AtomicUsize,
    /// The pass at work now (0: the whole list; after: only what was left).
    pass: AtomicUsize,
    /// Pipelines one batch holds.
    batch: usize,
    /// Pipelines the whole warm-up makes (the first pass's list).
    total: usize,
    began: Instant,
}

impl Shared<'_> {
    /// One pipeline made: its journal marks, its time, and a line of progress
    /// every [`PROGRESS_COUNT`] pipelines or [`PROGRESS_EVERY`], whichever
    /// comes first.
    fn note(&self, n: usize, ms: f64, outcome: WarmResult) {
        if ms >= SLOW_MS {
            let _ = writeln!(lock(&self.slow_out), "{} {ms:.0}", self.keys[n]);
        }
        let mut state = lock(&self.state);
        state.0.push(ms);
        state.1 += usize::from(outcome == WarmResult::Refused);
        drop(state);
        // One with no host pipeline was left out (a pipeline the run's
        // switches leave out, such as `CS_RaytracingResolve` without the
        // structure builder) or refused: not done, so that a warm with other
        // switches still makes it.
        // Shared: marked once the library has it (`fill_library`).
        if outcome != WarmResult::Refused && self.shared_marks {
            lock(&self.made).push(n);
        }
        if outcome == WarmResult::Driver {
            let _ = writeln!(lock(&self.done_out), "{} {}", self.driver_fingerprint, self.keys[n]);
        }
        let mut p = lock(&self.progress);
        p.0 += 1;
        p.1 += ms;
        if p.0.is_multiple_of(PROGRESS_COUNT) || p.2.elapsed() >= PROGRESS_EVERY {
            let threads = self.threads.load(Ordering::Relaxed).max(1);
            let average = p.1 / p.0 as f64;
            let eta = average * self.total.saturating_sub(p.0) as f64 / threads as f64 / 1e3;
            println!(
                "made {} of {} pipelines, {:.0} s, the last one {:.0} ms, ~{eta:.0} s to go at this pace",
                p.0,
                self.total,
                self.began.elapsed().as_secs_f64(),
                ms.max(0.0),
            );
            p.2 = Instant::now();
        }
    }

    /// One pass: `list` in batches, each thread of the pass driving workers
    /// over the batches it takes from the shared counter.
    fn run_pass(&self, list: &[usize], jobs: usize, pass: usize) {
        let chunks: Vec<&[usize]> = list.chunks(self.batch).collect();
        let threads = jobs.min(chunks.len()).max(1);
        self.threads.store(threads, Ordering::Relaxed);
        self.pass.store(pass, Ordering::Relaxed);
        let next = AtomicUsize::new(0);
        std::thread::scope(|s| {
            let (working, idle) = mpsc::channel::<()>();
            s.spawn(move || {
                loop {
                    let interval = PROGRESS_EVERY.saturating_sub(lock(&self.progress).2.elapsed());
                    if idle.recv_timeout(interval) != Err(mpsc::RecvTimeoutError::Timeout) {
                        break;
                    }
                    let mut progress = lock(&self.progress);
                    if progress.2.elapsed() >= PROGRESS_EVERY {
                        println!(
                            "made {} of {} pipelines, {:.0} s, workers still running",
                            progress.0, self.total, self.began.elapsed().as_secs_f64()
                        );
                        progress.2 = Instant::now();
                    }
                }
            });
            for _ in 0..threads {
                let working = working.clone();
                let next = &next;
                let chunks = &chunks;
                s.spawn(move || {
                    let _working = working;
                    let mut respawns = RESPAWNS;
                    // The worker of this thread: started with the first batch
                    // that needs it, kept for the batches after, replaced
                    // when it ends. `retry` holds a batch a failed start did
                    // not take, to give it to the next start instead.
                    let mut worker: Option<Worker> = None;
                    let mut retry: Option<&[usize]> = None;
                    loop {
                        let chunk = match retry.take() {
                            Some(chunk) => chunk,
                            None => match chunks.get(next.fetch_add(1, Ordering::Relaxed)) {
                                Some(&chunk) => chunk,
                                None => break,
                            },
                        };
                        if worker.is_none() {
                            match Worker::start(self.shared_marks) {
                                Ok(started) => worker = Some(started),
                                Err(e) => {
                                    if respawns == 0 {
                                        println!("warm worker error: {e}; {} pipelines go to the next run", chunk.len());
                                        lock(&self.leftover).extend(chunk.iter().copied());
                                        break;
                                    }
                                    respawns -= 1;
                                    retry = Some(chunk);
                                    continue;
                                }
                            }
                        }
                        let working = worker.as_mut().expect("set or returned just above");
                        let (made, ended) = working.drive(chunk, |n, ms, outcome| self.note(n, ms, outcome));
                        if matches!(ended, Ended::Done) {
                            // The worker stays, for the next batch on the same stdin.
                            continue;
                        }
                        let hung = matches!(ended, Ended::Hung);
                        let why = match ended {
                            Ended::Done => unreachable!("looked at just above"),
                            Ended::Hung => format!("hung for {} s", LONGEST.as_secs()),
                            Ended::Dead(why) => why,
                        };
                        // The worker is gone; the next batch starts a fresh one.
                        worker = None;
                        if made == 0 {
                            // The worker ended before it made one pipeline.
                            // A hang is the pipeline it stopped at's fault
                            // (on the last pass); anything else is the
                            // worker's own, and the batch is tried whole
                            // again, or goes to the next run.
                            if hung && self.final_pass() {
                                self.quarantine(chunk, 0, &why);
                            } else {
                                lock(&self.leftover).extend(chunk.iter().copied());
                            }
                        } else {
                            // The one it was at is quarantined, the ones
                            // after it are tried again in a later pass.
                            let at = made.min(chunk.len() - 1);
                            self.quarantine(chunk, at, &why);
                            lock(&self.leftover).extend(chunk[at + 1..].iter().copied());
                        }
                    }
                });
            }
            drop(working);
        });
        self.threads.store(1, Ordering::Relaxed);
    }

    /// Whether the pass at work now is the last one: a worker that ends before
    /// it made one pipeline is only then taken for the pipeline's fault.
    fn final_pass(&self) -> bool {
        self.pass.load(Ordering::Relaxed) + 1 >= PASSES
    }

    /// One pipeline of `batch` ended a worker: said, written to
    /// `warm-bad.txt` against this warm's fingerprint, and counted.
    fn quarantine(&self, batch: &[usize], at: usize, why: &str) {
        let n = batch[at];
        println!("pipeline {} {}: {why}", self.keys[n], why);
        let _ = writeln!(lock(&self.bad_out), "{} fp={} {why}", self.keys[n], self.fingerprint);
        lock(&self.state).2 += 1;
    }
}

/// How a batch ended.
enum Ended {
    /// Every pipeline of the batch was made.
    Done,
    /// The worker said nothing for too long: killed.
    Hung,
    /// It ended before the batch was done, and not by our watchdog.
    Dead(String),
}

/// A worker process of one pass: batches go to its stdin, its words come off
/// its stdout, a watchdog kills it when it stops saying anything.
struct Worker {
    process: Arc<Mutex<Child>>,
    stdin: Mutex<ChildStdin>,
    /// Given back after every batch, so the next one can read it again.
    stdout: Mutex<Option<ChildStdout>>,
    /// (when it last spoke, it has said a word of its pipelines, it hung, it ended)
    last: Arc<Mutex<(Instant, bool, bool, bool)>>,
    cv: Arc<Condvar>,
}

fn worker_command(exe: PathBuf, shared: bool) -> Command {
    let mut command = Command::new(exe);
    command.args(["warm", "--worker"]);
    if !shared {
        command.env("VICTORY_LIBRARY_LOADS", "never");
    }
    command
}

impl Worker {
    /// Starts a worker of its own: `warm --worker`, idle in the PC's eyes, its
    /// stdin and stdout ours.
    fn start(shared: bool) -> Result<Worker, String> {
        let exe = std::env::current_exe().map_err(|e| format!("could not start worker: {e}"))?;
        use std::os::windows::process::CommandExt;
        const IDLE_PRIORITY_CLASS: u32 = 0x40;
        let mut process = worker_command(exe, shared)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(IDLE_PRIORITY_CLASS)
            .spawn()
            .map_err(|e| format!("could not start worker: {e}"))?;
        let stdin = process.stdin.take().ok_or("worker stdin unavailable")?;
        let stdout = process.stdout.take().ok_or("worker stdout unavailable")?;
        Ok(Worker {
            process: Arc::new(Mutex::new(process)),
            stdin: Mutex::new(stdin),
            stdout: Mutex::new(Some(stdout)),
            last: Arc::new(Mutex::new((Instant::now(), false, false, false))),
            cv: Arc::new(Condvar::new()),
        })
    }

    /// Has the worker make `these`, and calls `each` as its words name the
    /// pipelines made. Blocks while the batch runs. The watchdog of the batch
    /// kills the worker when it says nothing for [`STARTUP`] (before its first
    /// pipeline word) or [`LONGEST`] (after one). A batch that ended well
    /// leaves the worker alive, for the next batch.
    fn drive(&self, these: &[usize], mut each: impl FnMut(usize, f64, WarmResult) + Send) -> (usize, Ended) {
        {
            let line = these.iter().map(usize::to_string).collect::<Vec<_>>().join(",");
            let written = {
                let mut stdin = lock(&self.stdin);
                stdin.write_all(line.as_bytes()).and_then(|()| stdin.write_all(b"\n")).and_then(|()| stdin.flush())
            };
            if written.is_err() {
                return (0, Ended::Dead("its stdin was closed".to_owned()));
            }
        }
        {
            let mut last = lock(&self.last);
            *last = (Instant::now(), false, false, false);
        }
        let batch = Mutex::new((0usize, false));
        let mut slot = lock(&self.stdout).take();
        let Some(out) = slot.as_mut() else {
            return (0, Ended::Dead("worker stdout unavailable".to_owned()));
        };
        let process = self.process.clone();
        let last = self.last.clone();
        let cv = self.cv.clone();
        std::thread::scope(|s| {
            s.spawn(|| {
                // The watchdog of the batch: nothing for too long, the worker
                // is killed, and the waiters are woken to see it.
                let mut state = lock(&last);
                while !state.3 {
                    let allowed = if state.1 { LONGEST } else { STARTUP };
                    let elapsed = state.0.elapsed();
                    if elapsed >= allowed {
                        state.2 = true;
                        state.3 = true;
                        let _ = lock(&process).kill();
                        cv.notify_all();
                        return;
                    }
                    let wait = (allowed - elapsed).min(Duration::from_secs(5));
                    let (next, _) = cv.wait_timeout(state, wait).unwrap_or_else(|e| e.into_inner());
                    state = next;
                }
            });
            s.spawn(|| {
                // The words of the worker: every one buys it new time; the
                // `made` ones name a pipeline made. `done` ends the batch, and
                // with it this reader: the worker says nothing else until the
                // next batch arrives.
                for line in BufReader::new(out).lines().map_while(Result::ok) {
                    {
                        let mut state = lock(&last);
                        state.0 = Instant::now();
                        if line.starts_with("at ") || line.starts_with("made ") || line.starts_with("done") {
                            state.1 = true;
                        }
                    }
                    let mut words = line.split(' ');
                    if words.next() == Some("made")
                        && let (Some(n), Some(ms), Some(code)) = (words.next(), words.next(), words.next())
                        && let (Ok(n), Ok(ms), Some(outcome)) = (n.parse(), ms.parse(), warm_result(code))
                    {
                        lock(&batch).0 += 1;
                        each(n, ms, outcome);
                    } else if line.starts_with("done") {
                        lock(&batch).1 = true;
                        cv.notify_all();
                        break;
                    }
                }
                lock(&last).3 = true;
                cv.notify_all();
            });
            let mut state = lock(&batch);
            while !state.1 && !lock(&last).3 {
                let (next, _) = cv.wait_timeout(state, Duration::from_secs(5)).unwrap_or_else(|e| e.into_inner());
                state = next;
            }
        });
        let (made, done) = *lock(&batch);
        // The stdout goes back, for the next batch to read.
        *lock(&self.stdout) = slot;
        let hung = lock(&last).2;
        let ended = if hung {
            let _ = lock(&process).wait();
            Ended::Hung
        } else if done {
            // The worker stays, for the next batch on the same stdin.
            Ended::Done
        } else {
            let status = lock(&process).wait();
            Ended::Dead(status.map_or_else(|e| e.to_string(), |s| s.to_string()))
        };
        (made, ended)
    }
}

fn warm_code(result: WarmResult) -> &'static str {
    match result {
        WarmResult::Refused => "0",
        WarmResult::Driver => "1",
        WarmResult::Library => "2",
    }
}

fn warm_result(code: &str) -> Option<WarmResult> {
    match code {
        "0" => Some(WarmResult::Refused),
        "1" => Some(WarmResult::Driver),
        "2" => Some(WarmResult::Library),
        _ => None,
    }
}

/// What a `--worker` process does: batches of pipeline numbers arrive on its
/// stdin, one line at a time; it makes each batch and says `done`. The words
/// per pipeline are `at n` before one, `made n ms outcome` after.
/// When its stdin closes (the warm is over, or it was stopped), it ends.
fn worker_main(dir: &Path) -> Result<()> {
    let cfg = victory_core::Config::load()?;
    // Shared workers load unchanged pipelines from `host-pipelines.bin`.
    // Driver-only workers must create them so library hits cannot fill
    // every `--limit` batch. Only the parent saves the library.
    victory_hle::known_pipelines::use_library(cfg.cache_subdir("shaders")?);
    let mut out = std::io::stdout();
    let _ = writeln!(out, "up");
    let _ = out.flush();
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let Ok(these) = line.split(',').map(str::trim).map(str::parse::<usize>).collect::<Result<Vec<_>, _>>() else {
            // A line that is not numbers: whoever asked is gone or wrong.
            break;
        };
        if these.is_empty() {
            continue;
        }
        let mut made = 0usize;
        known::make(dir, &these, |n, came| {
            let told = match came {
                None => writeln!(out, "at {n}"),
                Some((ms, outcome)) => {
                    made += 1;
                    writeln!(out, "made {n} {ms:.2} {}", warm_code(outcome))
                }
            };
            if told.and_then(|()| out.flush()).is_err() {
                // Whoever asked is gone.
                std::process::exit(1);
            }
        });
        if writeln!(out, "done {made}").and_then(|()| out.flush()).is_err() {
            std::process::exit(1);
        }
    }
    // Without what a run's end does (nothing to save, the host's threads).
    let _ = out.flush();
    std::process::exit(0)
}

/// Has a process make `these` (`--these`), for one warm-up step by hand.
fn make(dir: &Path, these: &str) -> Result<()> {
    let these: Vec<usize> = these.split(',').map(|n| n.parse().context("--these")).collect::<Result<_>>()?;
    let cfg = victory_core::Config::load()?;
    victory_hle::known_pipelines::use_library(cfg.cache_subdir("shaders")?);
    let mut out = std::io::stdout();
    known::make(dir, &these, |n, came| {
        let told = match came {
            None => writeln!(out, "at {n}"),
            Some((ms, outcome)) => writeln!(out, "made {n} {ms:.2} {}", warm_code(outcome)),
        };
        if told.and_then(|()| out.flush()).is_err() {
            // Whoever asked is gone.
            std::process::exit(1);
        }
    });
    // Without what a run's end does (nothing to save, the host's threads).
    let _ = out.flush();
    std::process::exit(0)
}

/// The library's file in the pipelines folder (`pipeline/library.rs`).
const LIBRARY_FILE: &str = "host-pipelines.bin";

/// The folder that holds the library's file: `VICTORY_LIBRARY_DIR` when it names one (a
/// library shared by several cache folders, as proposed upstream in #1583), else the
/// pipelines folder. The done marks stay in the pipelines folder either way.
fn library_folder(pipelines: &Path, shared_dir: Option<std::ffi::OsString>) -> PathBuf {
    match shared_dir {
        Some(d) if !d.is_empty() => PathBuf::from(d),
        _ => pipelines.to_path_buf(),
    }
}

/// `VICTORY_WARM_SHARED=0` disables shared pipeline-library marks; on by default
/// so `warm` stores compiled pipelines in `host-pipelines.bin` and marks them done
/// independent of the `.exe` filename.
fn shared_on() -> bool {
    std::env::var_os("VICTORY_WARM_SHARED").is_none_or(|v| v != "0")
}

/// What a warm's done marks are made under. `shared`: the translator, driver and samplers
/// (`base`) and the card, not the program; the word keeps these marks apart from the ones
/// that mean only "the driver's cache has it". Otherwise as it always was, with the
/// program (lowercased path), since the driver keeps what it makes by program and card.
fn mark_fingerprint(base: &str, program: &str, card: &str, shared: bool) -> String {
    let mut h = blake3::Hasher::new();
    h.update(base.as_bytes());
    if shared {
        h.update(b"shared-library");
    } else {
        h.update(program.as_bytes());
    }
    h.update(card.as_bytes());
    h.finalize().to_hex()[..16].to_owned()
}

fn fill_library_threads(jobs: Option<usize>, library_threads: Option<usize>, small: bool, pipelines: usize) -> usize {
    jobs.map(|n| n.max(1))
        .or_else(|| library_threads.map(|n| n.clamp(1, 16)))
        .unwrap_or(if small { 2 } else { 8 })
        .min(pipelines)
}

/// Loads or makes the host pipelines of `made` in this process and saves the game's
/// host pipeline library. Each is marked done after a save that has it.
fn fill_library(dir: &Path, keys: &[String], fingerprint: &str, made: &[usize], done_out: &Mutex<std::fs::File>, jobs: Option<usize>) -> Result<()> {
    /// Saved (and marked) again after this many pipelines (each save is the whole file).
    const SAVE_EVERY: usize = 1000;
    let began = Instant::now();
    let cfg = victory_core::Config::load()?;
    known::use_library(cfg.cache_subdir("shaders")?);
    let library_threads = std::env::var("VICTORY_WARM_LIBRARY_THREADS").ok().and_then(|v| v.trim().parse().ok());
    let threads = fill_library_threads(jobs, library_threads, victory_hle::smallcard::small_card(), made.len());
    let (count, stored) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let pending = Mutex::new(Vec::<usize>::new());
    let flush = || {
        // Taken before the save: everything in the list was stored before it was put there.
        let taken = std::mem::take(&mut *lock(&pending));
        known::keep_library();
        let mut out = lock(done_out);
        for n in taken {
            let _ = writeln!(out, "{fingerprint} {}", keys[n]);
        }
    };
    println!("host pipeline library: making {} pipelines on {threads} threads", made.len());
    std::thread::scope(|s| {
        for t in 0..threads {
            let these: Vec<usize> = made.iter().copied().skip(t).step_by(threads).collect();
            let (count, stored, pending, flush) = (&count, &stored, &pending, &flush);
            s.spawn(move || {
                let mut last = None;
                known::make(dir, &these, |n, came| match came {
                    None => last = Some(n),
                    Some((_, outcome)) => {
                        if outcome != WarmResult::Refused && last == Some(n) {
                            stored.fetch_add(1, Ordering::Relaxed);
                            lock(pending).push(n);
                        }
                        let c = count.fetch_add(1, Ordering::Relaxed) + 1;
                        if c.is_multiple_of(250) {
                            println!("{c} of {} in the library, {:.0} s", made.len(), began.elapsed().as_secs_f64());
                        }
                        if c.is_multiple_of(SAVE_EVERY) {
                            flush();
                        }
                    }
                });
            });
        }
    });
    flush();
    println!(
        "host pipeline library: {} of {} stored and marked, {:.0} s",
        stored.load(Ordering::Relaxed),
        made.len(),
        began.elapsed().as_secs_f64()
    );
    Ok(())
}

fn library_workers(jobs: Option<usize>, pipelines: usize) -> usize {
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    worker_count(jobs, cores, victory_hle::smallcard::small_card()).min(pipelines)
}

/// `vicecry preload`'s last step: the pipelines a run makes while it loads
/// (the early list) and those that take a second or more, made again in this
/// process and stored in the host pipeline library the runs load at their
/// start. `run` made them in processes of their own first, so the driver has
/// them and they come quickly; those that ended a process are left out. Not
/// all the known ones: one process holding the compiler's memory for 88,000
/// pipelines is what `AT_ONCE` keeps `run` from.
pub fn into_library(jobs: Option<usize>) -> Result<()> {
    let dir = folder()?;
    let cfg = victory_core::Config::load()?;
    known::use_library(cfg.cache_subdir("shaders")?);
    let keys = known::keys(&dir);
    let read = |file: &str| std::fs::read_to_string(dir.join(file)).unwrap_or_default();
    let (bad, early, slow, listed_done) = (
        read("warm-bad.txt"),
        read("early-pipelines.txt"),
        read("slow-pipelines.txt"),
        read("warm-done.txt"),
    );
    // As `run` took them: one that ended a process for another translator,
    // driver or card was tried again there.
    let (_, card) = fingerprint();
    let shared_fp = mark_fingerprint(&known::fingerprint(), "", &card, true);
    let bad = bad_keys(&bad, &shared_fp);
    let library_dir = library_folder(&dir, std::env::var_os("VICTORY_LIBRARY_DIR"));
    let library_there = library_dir.join(LIBRARY_FILE).is_file();
    let mut done: HashSet<&str> = HashSet::new();
    if library_there && shared_on() {
        for line in listed_done.lines() {
            if let Some((of, key)) = line.split_once(' ')
                && of == shared_fp
            {
                done.insert(key);
            }
        }
    }
    let early: HashSet<&str> = early.lines().collect();
    let slow: HashSet<&str> = slow.lines().filter_map(|l| l.split(' ').next()).filter(|k| !k.is_empty()).collect();
    let mut all: Vec<usize> = (0..keys.len())
        .filter(|&n| {
            let key = keys[n].as_str();
            !done.contains(key) && !bad.contains(key) && (early.contains(key) || slow.contains(key))
        })
        .collect();
    if all.is_empty() {
        println!("into the pipeline library: 0 pipelines (loading and slow ones)");
        println!("0 of 0 in the pipeline library in 0 s");
        return Ok(());
    }
    all.sort_by_key(|&n| (!early.contains(keys[n].as_str()), &keys[n]));
    let threads = library_workers(jobs, all.len());
    println!("into the pipeline library: {} pipelines (loading and slow ones), {threads} threads", all.len());
    let began = Instant::now();
    let (count, made) = (AtomicUsize::new(0), AtomicUsize::new(0));
    std::thread::scope(|s| {
        for t in 0..threads {
            let these: Vec<usize> = all.iter().copied().skip(t).step_by(threads).collect();
            let (count, made, total, dir) = (&count, &made, all.len(), &dir);
            s.spawn(move || {
                known::make(dir, &these, |_, came| {
                    let Some((_, outcome)) = came else { return };
                    made.fetch_add(usize::from(outcome != WarmResult::Refused), Ordering::Relaxed);
                    let n = count.fetch_add(1, Ordering::Relaxed) + 1;
                    if n.is_multiple_of(500) {
                        println!("{n} of {total} in the library, {:.0} s", began.elapsed().as_secs_f64());
                    }
                });
            });
        }
    });
    known::keep_library();
    println!(
        "{} of {} in the pipeline library in {:.0} s",
        made.load(Ordering::Relaxed),
        all.len(),
        began.elapsed().as_secs_f64()
    );
    Ok(())
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_driver_warm_workers_force_library_loads_off() {
        let driver = worker_command(PathBuf::from("vicecry.exe"), false);
        let shared = worker_command(PathBuf::from("vicecry.exe"), true);
        let loads = |(key, _): (&std::ffi::OsStr, Option<&std::ffi::OsStr>)| key == "VICTORY_LIBRARY_LOADS";
        assert!(driver.get_envs().any(|entry| loads(entry) && entry.1 == Some("never".as_ref())));
        assert!(!shared.get_envs().any(loads));
    }

    #[test]
    fn the_worker_wire_results_distinguish_library_hits_from_driver_builds() {
        for outcome in [WarmResult::Refused, WarmResult::Driver, WarmResult::Library] {
            assert_eq!(warm_result(warm_code(outcome)), Some(outcome));
        }
        assert_eq!(warm_result("unknown"), None);
    }

    #[test]
    fn a_small_card_defaults_to_two_workers_but_keeps_the_override() {
        assert_eq!(worker_count(None, 16, true), 2);
        assert_eq!(worker_count(None, 1, true), 1);
        assert_eq!(worker_count(Some(8), 16, true), 8);
        assert_eq!(worker_count(None, 16, false), 10);
    }

    /// A pipeline that ended a process stays out under the fingerprint it did
    /// so under, and is tried again under another; lines without one stay out
    /// whatever the fingerprint, and those with the fingerprint first are read.
    #[test]
    fn the_quarantine_follows_the_fingerprint_and_keeps_older_lines() {
        let [current, stale, legacy, first] = ['1', '2', '3', '4'].map(|c| c.to_string().repeat(32));
        let fp = "1234567890abcdef";
        let other = "ffffffffffffffff";
        let listed = format!(
            "# not a key\n\n{current} fp={fp} timed out\n{stale} fp={other} ended the process\n{legacy} timed out\n{fp} {first}\n"
        );
        assert_eq!(bad_keys(&listed, fp), HashSet::from([current.as_str(), legacy.as_str(), first.as_str()]));
        assert_eq!(bad_keys(&listed, other), HashSet::from([stale.as_str(), legacy.as_str()]));
        // A fingerprint is compared without case; a word that is not one is a reason.
        assert!(bad_keys(&format!("{current} fp=1234567890ABCDEF x"), fp).contains(current.as_str()));
        assert!(bad_keys(&format!("{current} fp=nothex x"), other).contains(current.as_str()));
    }

    #[test]
    fn library_workers_each_have_a_pipeline() {
        assert_eq!(library_workers(Some(64), 0), 0);
        assert_eq!(library_workers(Some(64), 3), 3);
        assert_eq!(library_workers(Some(2), 9), 2);
        assert_eq!(library_workers(Some(0), 1), 1);
    }

    #[test]
    fn shared_library_fill_honors_jobs_before_the_library_specific_default() {
        assert_eq!(fill_library_threads(Some(6), None, true, 30), 6);
        assert_eq!(fill_library_threads(Some(6), Some(12), true, 30), 6);
        assert_eq!(fill_library_threads(Some(0), None, true, 30), 1);
        assert_eq!(fill_library_threads(None, Some(32), true, 30), 16);
        assert_eq!(fill_library_threads(None, None, true, 30), 2);
        assert_eq!(fill_library_threads(None, None, false, 3), 3);
    }

    #[test]
    fn used_list_ignores_empty_lines() {
        assert!(!super::used_list_has_pipelines(""));
        assert!(!super::used_list_has_pipelines("  \n\t\n"));
        assert!(super::used_list_has_pipelines("0123456789abcdef\n"));
        assert!(super::used_list_has_pipelines("\n  \n0123456789abcdef"));
    }

    use std::path::Path;

    #[test]
    fn library_folder_follows_a_shared_folder_when_named() {
        let here = Path::new("pipelines");
        assert_eq!(library_folder(here, None), here);
        assert_eq!(library_folder(here, Some("".into())), here);
        assert_eq!(library_folder(here, Some("shared".into())), Path::new("shared"));
    }

    #[test]
    fn shared_mark_ignores_the_program() {
        let a = mark_fingerprint("base", r"e:\a\target\diag\vicecry.exe", "card", true);
        let b = mark_fingerprint("base", r"e:\b\target\diag\vicecry.exe", "card", true);
        assert_eq!(a, b);
    }

    #[test]
    fn shared_mark_follows_translator_driver_and_card() {
        let a = mark_fingerprint("base", "p", "card", true);
        assert_ne!(a, mark_fingerprint("base2", "p", "card", true), "translator, driver, samplers");
        assert_ne!(a, mark_fingerprint("base", "p", "card2", true), "card");
    }

    #[test]
    fn default_mark_keeps_the_program_and_its_old_value() {
        let a = mark_fingerprint("base", r"e:\a\vicecry.exe", "card", false);
        assert_ne!(a, mark_fingerprint("base", r"e:\b\vicecry.exe", "card", false));
        // The value as it was made before VICTORY_WARM_SHARED existed.
        let mut h = blake3::Hasher::new();
        h.update(b"base");
        h.update(r"e:\a\vicecry.exe".as_bytes());
        h.update(b"card");
        assert_eq!(a, h.finalize().to_hex()[..16].to_owned());
    }

    #[test]
    fn shared_and_default_marks_differ() {
        assert_ne!(mark_fingerprint("base", "p", "card", true), mark_fingerprint("base", "p", "card", false));
    }

    #[test]
    fn used_warm_batches_larger_and_shared_defaults_on() {
        assert!(warm_batch_size(true) > warm_batch_size(false));
        if std::env::var_os("VICTORY_WARM_SHARED").is_none() {
            assert!(shared_on());
        }
    }
}
