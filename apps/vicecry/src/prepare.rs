//! `prepare-shaders`: the launcher's "Prepare Shaders".
//!
//! Every shader container found in the title's folder is translated into
//! the run's shader cache, and the pipelines the chosen mode asks for are
//! requested from the host driver, so a run finds both there instead of
//! making them while the title waits for a frame. The progress and the
//! final summary are written in the records the launcher parses
//! (`PROGRESS done/total` on stdout, the `prepared done/total shaders (…)`
//! report, and `Shader preparation: N …` diagnostics on stderr).

use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use anyhow::Result;
use clap::ValueEnum;
use victory_shader::emit;
use victory_shader::emit::host::{self, Host};
use victory_shader::{Container, FourCC, HwStage, io, native_programs, resource};

use crate::shader::{MAX_FILE, sources};

/// How much to do beyond translating the shaders into the cache.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum PrepareMode {
    /// Translation only: the run compiles every pipeline itself.
    Fast,
    /// Also request compute pipelines, and graphics pipelines of shaders
    /// earlier runs drew (`pipelines/known-shaders.bin`).
    Balanced,
    /// Request a host pipeline for every translated shader.
    Full,
}

/// A line of progress at least this often, so the launcher never looks stuck.
const PROGRESS_INTERVAL: Duration = Duration::from_secs(2);

/// `prepare-shaders <paths> --prepare-mode <mode>`: translation into the
/// cache, then the pipeline requests the mode asks for, counted per unique
/// container and summarised for the launcher.
pub fn run(paths: Vec<PathBuf>, mode: PrepareMode, jobs: Option<usize>) -> Result<()> {
    // `VICTORY_HOST_WAVE=32` / `VICTORY_HOST_RDNA=1` / `VICTORY_VIEW_LIMIT`:
    // emit as for a host capped the same way, exactly what `translate` does.
    if let Some(n) = std::env::var("VICTORY_HOST_WAVE")
        .or_else(|_| std::env::var("VICTORY_HOST_MAX_WAVE"))
        .ok()
        .and_then(|v| v.parse().ok())
    {
        victory_shader::emit::set_host_max_wave(n);
    }
    victory_shader::emit::set_host_rdna(
        std::env::var_os("VICTORY_HOST_RDNA").is_some_and(|v| v == "1"),
    );
    if let Some(n) = std::env::var("VICTORY_VIEW_LIMIT")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        victory_shader::emit::set_view_heap_limit(n);
    }

    // The same cache folder `run` reads and `shaders` fills: what is
    // prepared here is what the next start finds there.
    let cfg = victory_core::Config::load()?;
    let cache_dir = cfg.cache_subdir("shaders")?;
    victory_hle::modules::d3d12x::use_shader_cache(cache_dir.clone());
    let paths = crate::default_paths(paths)?;
    let threads =
        jobs.unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get()));
    let started = Instant::now();
    let check = mode != PrepareMode::Fast;
    // Fail fast with a clear error rather than translating everything and
    // then reporting no pipelines: the checks need a working host device.
    if check {
        Host::new(false).map_err(|e| anyhow::anyhow!("cannot create the host device: {e}"))?;
    }

    println!("prepare-shaders  mode={mode:?} threads={threads}");
    println!("cache_dir       {}", cache_dir.display());

    // Balanced checks graphics pipelines only for shaders the title drew
    // before (the pipeline book of earlier runs). A fresh install has none:
    // compute pipelines alone still warm the driver's cache.
    let drawn = if mode == PrepareMode::Balanced {
        drawn_shaders(&cache_dir)
    } else {
        HashSet::new()
    };
    if mode == PrepareMode::Balanced {
        println!("history         {} shaders earlier runs drew", drawn.len());
    }

    // Every unique container first, from metadata alone, so progress has a
    // total to print against (the walk is the same one `shaders` does). The
    // count is the total; the working set below starts empty so that the
    // first worker to reach a container is the one that prepares it.
    println!("containers      scanning for shaders");
    let total = scan(&paths)?.len();
    if total == 0 {
        println!("prepared     0/0 shaders (no shader containers found)");
        return Ok(());
    }
    println!("containers      {total} found");

    let seen = Mutex::new(HashSet::new());

    let cached = AtomicUsize::new(0);
    let newly = AtomicUsize::new(0);
    let skipped = AtomicUsize::new(0);
    let made = AtomicUsize::new(0);
    let failed = AtomicUsize::new(0);
    let unsupported_mesh = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);

    std::thread::scope(|scope| -> Result<()> {
        // A line of progress every few seconds while the workers run.
        scope.spawn(|| {
            let mut last = Instant::now();
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(200));
                if last.elapsed() >= PROGRESS_INTERVAL {
                    last = Instant::now();
                    println!(
                        "PROGRESS {}/{total}",
                        done.load(Ordering::Relaxed),
                    );
                }
            }
        });
        for root in &paths {
            for entry in walkdir::WalkDir::new(root)
                .into_iter()
                .filter_map(Result::ok)
            {
                if !entry.file_type().is_file()
                    || !crate::translate::may_hold_shaders(entry.path())
                    || entry.metadata().map_or(0, |m| m.len()) > MAX_FILE
                {
                    continue;
                }
                let Ok(data) = std::fs::read(entry.path()) else {
                    continue;
                };
                let jobs = sources(&data);
                let next = AtomicUsize::new(0);
                // A scope of the file's own: the workers borrow its bytes and
                // are joined before the next file is read.
                std::thread::scope(|workers| {
                    for _ in 0..threads.min(jobs.len()) {
                        workers.spawn(|| {
                            // Each worker owns a device of its own, as `translate
                            // --pipelines` does; a D3D12 device is not shared here.
                            let device = if check {
                                Host::new(false).ok().map(|h| (h, host::stub_ps()))
                            } else {
                                None
                            };
                            while let Some(job) =
                                jobs.get(next.fetch_add(1, Ordering::Relaxed))
                            {
                                let Some(bytes) = job.bytes() else { continue };
                                let hash = blake3::hash(&bytes);
                                // Whoever inserts first works on it; the others go on.
                                if !lock(&seen).insert(hash) {
                                    continue;
                                }
                                match contain_panic(|| {
                                    victory_hle::modules::d3d12x::precompile(&bytes)
                                }) {
                                    Ok(was_there) => {
                                        if was_there {
                                            cached.fetch_add(1, Ordering::Relaxed);
                                        } else {
                                            newly.fetch_add(1, Ordering::Relaxed);
                                        }
                                        if let Some((host_device, stub)) = &device {
                                            for shader in host_shaders(&bytes) {
                                                if wants_check(
                                                    mode,
                                                    &shader.stage,
                                                    &hash,
                                                    &drawn,
                                                ) {
                                                    check_pipeline(
                                                        host_device,
                                                        stub,
                                                        &shader,
                                                        &made,
                                                        &failed,
                                                        &unsupported_mesh,
                                                    );
                                                }
                                            }
                                        }
                                    }
                                    Err(_) => {
                                        skipped.fetch_add(1, Ordering::Relaxed);
                                    }
                                }
                                done.fetch_add(1, Ordering::Relaxed);
                            }
                        });
                    }
                });
            }
        }
        stop.store(true, Ordering::Relaxed);
        Ok(())
    })?;

    let unsupported_mesh = unsupported_mesh.load(Ordering::Relaxed);
    let failed_checks = failed.load(Ordering::Relaxed);
    let pipelines_made = made.load(Ordering::Relaxed);
    let skipped_count = skipped.load(Ordering::Relaxed);
    let cached_count = cached.load(Ordering::Relaxed);
    let newly_count = newly.load(Ordering::Relaxed);
    let prepared = total.saturating_sub(skipped_count);
    println!(
        "timing       {:.1} s on {threads} threads",
        started.elapsed().as_secs_f64()
    );
    if unsupported_mesh > 0 {
        eprintln!(
            "Shader preparation: {unsupported_mesh} mesh pipeline checks unsupported on this device."
        );
    }
    if failed_checks > 0 {
        eprintln!(
            "Shader preparation: {failed_checks} pipeline checks failed. These pipelines may need to compile during play."
        );
    }
    println!(
        "prepared     {prepared}/{total} shaders ({cached_count} cached, {newly_count} newly translated, {pipelines_made} pipelines, {skipped_count} skipped)"
    );
    Ok(())
}

/// Whether this mode asks for a pipeline of `stage` for a container the
/// title drew before (`drawn` holds the blake3 hashes of its containers).
fn wants_check(
    mode: PrepareMode,
    stage: &HwStage,
    hash: &blake3::Hash,
    drawn: &HashSet<[u8; 32]>,
) -> bool {
    match mode {
        PrepareMode::Fast => false,
        PrepareMode::Balanced => *stage == HwStage::Cs || drawn.contains(hash.as_bytes()),
        PrepareMode::Full => true,
    }
}

/// One pipeline request for one emitted shader, counted by outcome. A mesh
/// refusal is a device gap, not a broken translation: counted on its own.
fn check_pipeline(
    host_device: &Host,
    stub: &emit::HostShader,
    shader: &emit::HostShader,
    made: &AtomicUsize,
    failed: &AtomicUsize,
    unsupported_mesh: &AtomicUsize,
) {
    let result = match shader.stage {
        HwStage::Vs => host_device.pipeline(shader, stub).map(|_| ()),
        HwStage::Cs => host_device.compute_pipeline(shader).map(|_| ()),
        HwStage::Ms => host_device.mesh_pipeline(shader, stub).map(|_| ()),
        _ => host::stub_vs(shader).and_then(|vs| host_device.pipeline(&vs, shader).map(|_| ())),
    };
    match result {
        Ok(()) => {
            made.fetch_add(1, Ordering::Relaxed);
        }
        Err(_) if shader.stage == HwStage::Ms => {
            unsupported_mesh.fetch_add(1, Ordering::Relaxed);
        }
        Err(_) => {
            failed.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// The host shaders one container translates to (empty: nothing to check).
/// The same passes as the runtime's translation, so a pipeline made here is
/// made for the shader the run will hold.
fn host_shaders(container: &[u8]) -> Vec<emit::HostShader> {
    use victory_shader::spill;
    use victory_shader::structure;
    let Ok(container) = Container::parse(container) else {
        return Vec::new();
    };
    let Some(dxil) = container
        .part(FourCC::DXIL)
        .or_else(|| container.part(FourCC::ACCC))
        .map(|part| part.data)
    else {
        return Vec::new();
    };
    let Ok(programs) = native_programs(dxil) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for p in programs {
        let checkable = matches!(p.stage, HwStage::Vs | HwStage::Ps)
            || p.stage == HwStage::Cs
            || p.stage == HwStage::Ms;
        if !checkable {
            continue;
        }
        let Ok(program) = spill::build(&p) else {
            continue;
        };
        let Ok(structured) = structure::structure(&program) else {
            continue;
        };
        let Ok(res) = resource::track(&program, &p.layout, p.stage, Some(&structured)) else {
            continue;
        };
        let Ok(raised) = io::raise(&program, &p) else {
            continue;
        };
        if let Ok(shader) = emit::emit(&container, &p, &program, &structured, &raised, &res) {
            out.push(shader);
        }
    }
    out
}

/// The shaders earlier runs drew, from the pipeline book's
/// `known-shaders.bin` (per record: stage byte, blake3 of the container,
/// then the container). Compute is wanted in every checking mode; only the
/// graphics stages gate Balanced.
fn drawn_shaders(cache_dir: &Path) -> HashSet<[u8; 32]> {
    const COMPUTE: u8 = 5;
    let mut drawn = HashSet::new();
    let file = match std::fs::File::open(
        cache_dir
            .with_file_name("pipelines")
            .join("known-shaders.bin"),
    ) {
        Ok(file) => file,
        Err(_) => return drawn,
    };
    let len = file.metadata().map_or(0, |m| m.len());
    let mut file = std::io::BufReader::new(file);
    let mut head = [0u8; 37];
    let mut at = 0u64;
    loop {
        use std::io::Read;
        if file.read_exact(&mut head).is_err() {
            break;
        }
        let size = u32::from_le_bytes([head[33], head[34], head[35], head[36]]);
        if at + 37 + u64::from(size) > len || file.seek_relative(i64::from(size)).is_err() {
            break;
        }
        if head[0] != COMPUTE {
            let mut hash = [0; 32];
            hash.copy_from_slice(&head[1..33]);
            drawn.insert(hash);
        }
        at += 37 + u64::from(size);
    }
    drawn
}

/// Every unique container under `paths`, by the blake3 of its bytes, with
/// the same file filters the batch translator uses.
fn scan(paths: &[PathBuf]) -> Result<HashSet<blake3::Hash>> {
    let mut seen = HashSet::new();
    for root in paths {
        for entry in walkdir::WalkDir::new(root)
            .into_iter()
            .filter_map(Result::ok)
        {
            if !entry.file_type().is_file()
                || !crate::translate::may_hold_shaders(entry.path())
                || entry.metadata().map_or(0, |m| m.len()) > MAX_FILE
            {
                continue;
            }
            let Ok(data) = std::fs::read(entry.path()) else {
                continue;
            };
            for job in sources(&data) {
                if let Some(bytes) = job.bytes() {
                    seen.insert(blake3::hash(&bytes));
                }
            }
        }
    }
    Ok(seen)
}

/// Runs one container's preparation so a panic is recorded as that
/// container's failure instead of escaping a scoped worker.
fn contain_panic(f: impl FnOnce() -> Result<bool, String>) -> Result<bool, String> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(result) => result,
        Err(payload) => Err(format!(
            "translation panicked: {}",
            panic_text(payload.as_ref())
        )),
    }
}

/// What a caught panic said, for the failure summary.
fn panic_text(payload: &(dyn std::any::Any + Send)) -> &str {
    if let Some(text) = payload.downcast_ref::<&str>() {
        text
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text
    } else {
        "non-string panic"
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
