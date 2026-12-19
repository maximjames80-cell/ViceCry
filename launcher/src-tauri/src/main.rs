#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bindings;
mod config;
mod cpu;
mod diagnostics;
mod first_run;
mod hardware;
mod instance;
mod mods;
mod pcsetup;
mod pctuning;
mod platform;
mod process;
mod quick_play;
mod runtimes;
mod save_import;
mod settings;
mod shortcut;
mod updater;
mod window_state;

#[cfg(test)]
mod tests_contract;

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

use anyhow::{Context, Result, ensure};
use config::{Config, LaunchOptions, validate_path};
use serde::Serialize;
use settings::Values;
use tauri::{AppHandle, Manager, State, WindowEvent, async_runtime};

#[derive(Clone)]
struct Launcher {
    base: PathBuf,
    operations: Arc<Mutex<()>>,
    pc_checks: Arc<Mutex<()>>,
    settings_io: Arc<Mutex<bool>>,
    session: Arc<Mutex<quick_play::Session>>,
    runner: process::Runner,
}

impl Launcher {
    fn new(base: PathBuf) -> Self {
        Self {
            base,
            operations: Arc::default(),
            pc_checks: Arc::default(),
            settings_io: Arc::default(),
            session: Arc::default(),
            runner: process::Runner::default(),
        }
    }
}

type Reply<T> = std::result::Result<T, String>;

fn reply<T>(result: Result<T>) -> Reply<T> {
    result.map_err(|error| format!("{error:#}"))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Bootstrap {
    platform: platform::Capabilities,
    first_run: bool,
    app_version: String,
    system_language: Option<String>,
    config: Config,
    config_path: PathBuf,
    default_launch: LaunchOptions,
    single_key_actions: &'static [&'static str],
    definitions: Vec<settings::Definition>,
    notice: Option<String>,
    startup_status: Option<serde_json::Value>,
}

#[tauri::command]
async fn bootstrap(state: State<'_, Launcher>) -> Reply<Bootstrap> {
    let state = state.inner().clone();
    async_runtime::spawn_blocking(move || load_bootstrap(&state))
        .await
        .map_err(|error| error.to_string())?
}

fn load_bootstrap(state: &Launcher) -> Reply<Bootstrap> {
    load_when_available(state, || {})
}

fn load_when_available(state: &Launcher, waiting: impl FnOnce()) -> Reply<Bootstrap> {
    // A reload during an update must not persist migrations. If the update
    // fails, resume bootstrap after rollback instead of leaving an unwired UI.
    let _settings = match settings_write(&state.settings_io) {
        Ok(guard) => guard,
        Err(_) => {
            waiting();
            let _operation = state.operations.lock().unwrap();
            settings_write(&state.settings_io)?
        }
    };
    let config_path = state.base.join("launcher-config.json");
    let first_run = first_run::no_config(&config_path);
    let (config, notice) = match Config::load(&state.base) {
        Ok(config) => (config, None),
        Err(error) => (Config::initial(&state.base), Some(format!("{error:#}"))),
    };
    Ok(Bootstrap {
        platform: platform::capabilities(&state.base, &config),
        first_run: first_run && notice.is_none(),
        app_version: updater::display_version(&state.base),
        system_language: config::system_language(),
        config,
        config_path,
        default_launch: LaunchOptions::default(),
        single_key_actions: bindings::SINGLE_KEY_ACTIONS,
        definitions: settings::definitions(),
        notice,
        startup_status: state.session.lock().unwrap().take_status(),
    })
}

#[tauri::command]
async fn hardware_info() -> Reply<hardware::Hardware> {
    async_runtime::spawn_blocking(hardware::detect).await.map_err(|e|e.to_string())
}

#[tauri::command(async)]
fn check_path(key: String, path: PathBuf) -> Reply<()> {
    reply(platform::check_path(&key, &path))
}

// The mutex serializes saves. A transition to frozen waits for the last
// writer, then releases the mutex so a late IPC cannot block the UI thread
// (including CloseRequested) during a download.
fn settings_write(io: &Mutex<bool>) -> Reply<MutexGuard<'_, bool>> {
    let frozen = io.lock().unwrap();
    if *frozen {
        return Err("An update is in progress".into());
    }
    Ok(frozen)
}

// Runs a blocking command body on the blocking pool. Never hold a lock or scan
// a disk on an async-runtime worker: the worker pool is what async commands
// (bootstrap, Play, checks) are polled on, and one blocked worker is one step
// toward the frozen-UI report.

// Adapted from an upstream race-condition fix. Always take operations
// first. While it is held, no update can freeze the launcher, so operations
// that don't touch settings can release the second guard immediately.
fn begin_operation<'a>(
    state: &'a Launcher,
    busy: &str,
) -> Reply<(MutexGuard<'a, ()>, MutexGuard<'a, bool>)> {
    let operation = state.operations.try_lock().map_err(|_| busy.to_owned())?;
    let settings = settings_write(&state.settings_io)?;
    Ok((operation, settings))
}

fn freeze_for_update<T>(state: &Launcher, update: impl FnOnce() -> Result<T>) -> Result<T> {
    let (_operation, mut frozen) =
        begin_operation(state, "Another installation or update is already in progress")
            .map_err(anyhow::Error::msg)?;
    ensure!(!state.runner.busy(), "Stop VICECRY before installing an update");
    // A PC probe may be waiting on the NVIDIA driver. Never freeze editing
    // behind it. New probes must pass the settings gate after taking this lock.
    let checks = state.pc_checks.try_lock()
        .map_err(|_| anyhow::anyhow!("Checking your PC…"))?;
    *frozen = true;
    drop(checks);
    drop(frozen);
    let result = update();
    // On success the replacement process owns settings from now on.
    if result.is_err() {
        *state.settings_io.lock().unwrap() = false;
    }
    result
}

#[test]
fn updater_rejects_a_busy_pc_probe_without_freezing_settings() {
    let state = Launcher::new(PathBuf::new());
    guarded_pc_checks(&state, || {
        let update = freeze_for_update(&state, || -> Result<()> { panic!("overlapped probe") });
        assert_eq!(update.unwrap_err().to_string(), "Checking your PC…");
        assert!(settings_write(&state.settings_io).is_ok());
    }).unwrap();
    freeze_for_update(&state, || Ok(())).unwrap();
}

#[test]
fn updater_webview_reload_can_bootstrap_after_a_failed_install() {
    let temp = tempfile::tempdir().unwrap();
    let state = Launcher::new(temp.path().to_owned());
    let replacement = state.clone();
    let mut reloaded = None;
    let failure = freeze_for_update(&state, || -> Result<()> {
        let (notify, pending) = std::sync::mpsc::channel();
        reloaded = Some(std::thread::spawn(move || {
            load_when_available(&replacement, || notify.send(()).unwrap())
        }));
        pending.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        anyhow::bail!("failed to restart")
    });
    assert_eq!(failure.unwrap_err().to_string(), "failed to restart");
    let boot = reloaded.unwrap().join().unwrap().unwrap();
    assert_eq!(boot.config_path, state.base.join("launcher-config.json"));
}

#[test]
fn updater_drains_saves_rejects_late_writes_and_reopens_only_on_failure() {
    let state = Launcher::new(PathBuf::new());
    let writer = settings_write(&state.settings_io).unwrap();
    std::thread::scope(|scope| {
        let child = scope.spawn(|| {
            freeze_for_update(&state, || -> Result<()> {
                assert!(state.operations.try_lock().is_err());
                assert!(*state.settings_io.try_lock().unwrap());
                assert!(settings_write(&state.settings_io).is_err());
                anyhow::bail!("simulated update failure")
            })
        });
        assert!(!child.is_finished());
        drop(writer);
        assert_eq!(
            child.join().unwrap().unwrap_err().to_string(),
            "simulated update failure"
        );
    });
    assert!(settings_write(&state.settings_io).is_ok());
    assert!(change_mod(&state, || Ok(())).is_ok());
    guarded_pc_checks(&state, || {
        assert!(state.operations.try_lock().is_ok());
        assert!(state.settings_io.try_lock().is_ok());
    })
    .unwrap();
    freeze_for_update(&state, || Ok(())).unwrap();
    assert!(settings_write(&state.settings_io).is_err());
}

#[test]
fn updater_success_rejects_late_operations_and_cannot_be_thawed_by_a_retry() {
    let temp = tempfile::tempdir().unwrap();
    let state = Launcher::new(temp.path().to_owned());
    let path = state.base.join("launcher-config.json");
    let original = br#"{"language":"obsolete"}"#;
    fs::write(&path, original).unwrap();

    freeze_for_update(&state, || Ok(())).unwrap();
    let frozen = "An update is in progress";
    let retry = freeze_for_update(&state, || -> Result<()> { panic!("ran a second update") });
    assert_eq!(retry.unwrap_err().to_string(), frozen);
    assert_eq!(load_bootstrap(&state).err().as_deref(), Some(frozen));
    assert_eq!(fs::read(path).unwrap().as_slice(), original);
    let change = change_mod(&state, || -> Result<()> { panic!("changed mods") });
    assert_eq!(change.unwrap_err(), frozen);
    assert_eq!(guarded_pc_checks(&state, || ()).unwrap_err(), frozen);
    let install = runtime_operation(&state, &state.base.join("vicecry.exe"), |_| panic!("installed"));
    assert_eq!(install.err().unwrap().to_string(), frozen);
    assert!(*state.settings_io.try_lock().unwrap());
    assert!(state.operations.try_lock().is_ok());
}

#[test]
fn updater_runtime_install_keeps_operations_exclusive_and_settings_available() {
    let temp = tempfile::tempdir().unwrap();
    let state = Launcher::new(temp.path().to_owned());
    let exe = state.base.join("vicecry.exe");
    fs::write(&exe, b"fixture").unwrap();
    runtime_operation(&state, &exe, |_| {
        assert!(!*state.settings_io.try_lock().unwrap());
        assert!(state.operations.try_lock().is_err());
        let update = freeze_for_update(&state, || -> Result<()> { panic!("overlapped install") });
        assert_eq!(
            update.unwrap_err().to_string(),
            "Another installation or update is already in progress"
        );
        Ok(())
    })
    .unwrap();
    freeze_for_update(&state, || Ok(())).unwrap();
}

// Every command below runs its body on a blocking thread. Tauri executes a
// sync `(async)` command on an async-runtime WORKER, and a command that blocks
// such a worker (a lock, a scan, a process wait) starves every other command
// future — the "one click and the launcher is dead" freeze. spawn_blocking
// keeps the runtime responsive no matter how busy the game disk is.

#[tauri::command]
async fn save_config(
    app: AppHandle,
    state: State<'_, Launcher>,
    config: Config,
) -> Reply<()> {
    let state = state.inner().clone();
    async_runtime::spawn_blocking(move || {
        let _lock = settings_write(&state.settings_io)?;
        reply(platform::ready(&state.base).and_then(|_| config.save(&state.base)))?;
        app.state::<window_state::Memory>().set_enabled(config.remember_window_state);
        Ok(())
    })
    .await
    .map_err(|error| error.to_string())?
}

// Every remaining command body executes on a blocking thread (spawn_blocking),
// never on the main thread and never on an async-runtime worker. A command
// that reads, writes or scans files on the main thread is what a busy game
// disk turns into a "Keine Rückmeldung" window — the game keeps running while
// the message pump is stuck in file I/O behind settings locks.

async fn settings_command<T, F>(state: State<'_, Launcher>, work: F) -> Reply<T>
where
    T: Send + 'static,
    F: FnOnce(&Launcher) -> Reply<T> + Send + 'static,
{
    let state = state.inner().clone();
    async_runtime::spawn_blocking(move || work(&state))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn load_settings(state: State<'_, Launcher>, data_dir: PathBuf) -> Reply<Values> {
    settings_command(state, move |launcher| {
        let _lock = launcher.settings_io.lock().unwrap();
        reply(config::data_dir(&data_dir).and_then(|dir| settings::load(&dir)))
    })
    .await
}

#[tauri::command]
async fn save_settings(state: State<'_, Launcher>, data_dir: PathBuf, changes: Values) -> Reply<Values> {
    settings_command(state, move |launcher| {
        let _lock = settings_write(&launcher.settings_io)?;
        reply(config::data_dir(&data_dir).and_then(|dir| settings::save(&dir, &changes)))
    })
    .await
}

#[tauri::command]
async fn load_bindings(
    state: State<'_, Launcher>,
    bindings_path: PathBuf,
    game_dir: PathBuf,
    data_dir: PathBuf,
) -> Reply<bindings::BindingsPayload> {
    settings_command(state, move |launcher| {
        let _lock = launcher.settings_io.lock().unwrap();
        let target = bindings::resolve_path(&bindings_path, &game_dir, &data_dir, &launcher.base);
        reply(bindings::load(&target))
    })
    .await
}

#[tauri::command]
async fn save_bindings(
    state: State<'_, Launcher>,
    bindings_path: PathBuf,
    game_dir: PathBuf,
    data_dir: PathBuf,
    expected: bindings::Source,
    bindings: bindings::Bindings,
) -> Reply<bindings::BindingsPayload> {
    settings_command(state, move |launcher| {
        let _lock = settings_write(&launcher.settings_io)?;
        reply(bindings::write_resolved(
            &bindings_path, &game_dir, &data_dir, &launcher.base, Some(&expected),
            |path| bindings::edit(path, &expected, Some(bindings.clone())),
        ))
    })
    .await
}

#[tauri::command]
async fn reset_bindings(
    state: State<'_, Launcher>,
    bindings_path: PathBuf,
    game_dir: PathBuf,
    data_dir: PathBuf,
    expected: bindings::Source,
) -> Reply<bindings::BindingsPayload> {
    settings_command(state, move |launcher| {
        let _lock = settings_write(&launcher.settings_io)?;
        reply(bindings::write_resolved(
            &bindings_path, &game_dir, &data_dir, &launcher.base, Some(&expected),
            |path| bindings::edit(path, &expected, None),
        ))
    })
    .await
}

#[tauri::command]
async fn start_process(
    app: AppHandle,
    state: State<'_, Launcher>,
    config: Config,
    kind: process::Kind,
    changes: Values,
) -> Reply<()> {
    let state = state.inner().clone();
    async_runtime::spawn_blocking(move || launch_process(app, &state, Some(config), kind, changes))
        .await.map_err(|e| e.to_string())?
}

fn launch_process(
    app: AppHandle,
    state: &Launcher,
    config: Option<Config>,
    kind: process::Kind,
    changes: Values,
) -> Reply<()> {
    guarded_start(state, config, |config| {
        reply(state.runner.start(app, &state.base, config, kind, changes))
    })
}

fn guarded_start(
    state: &Launcher,
    config: Option<Config>,
    start: impl FnOnce(Config) -> Reply<()>,
) -> Reply<()> {
    let (_operation, _settings) =
        begin_operation(state, "Another installation or update is already in progress")?;
    if state.runner.busy() {
        return Err("An operation is already running".into());
    }
    // Only the owner may load (and potentially migrate) saved settings. Hold
    // the same guards for that read and the entire Play preflight.
    let config = match config {
        Some(config) => config,
        None => reply(Config::load(&state.base))?,
    };
    start(config)
}

#[tauri::command]
async fn stop_process(state: State<'_, Launcher>) -> Reply<()> {
    let state = state.inner().clone();
    async_runtime::spawn_blocking(move || reply(state.runner.stop()))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn runtime_status(vicecry_exe: PathBuf) -> Reply<Vec<runtimes::Status>> {
    async_runtime::spawn_blocking(move || {
        let root = platform::validate_runtime(&vicecry_exe).and_then(|_| process::runtime_dir(&vicecry_exe)).ok();
        runtimes::list(root.as_deref())
    })
    .await
    .map_err(|error| error.to_string())
}

fn runtime_operation(
    state: &Launcher,
    exe: &Path,
    action: impl FnOnce(&Path) -> Result<()>,
) -> Result<Vec<runtimes::Status>> {
    let (_operation, settings) = begin_operation(state, "An installation is already in progress")
        .map_err(anyhow::Error::msg)?;
    drop(settings);
    ensure!(
        !state.runner.busy(),
        "Stop the current VICECRY operation before installing runtimes"
    );
    let root = process::runtime_dir(exe)?;
    let _installation = instance::lock_install(&root)?;
    action(&root)?;
    Ok(runtimes::list(Some(&root)))
}

#[tauri::command]
async fn install_runtimes(
    app: AppHandle,
    state: State<'_, Launcher>,
    vicecry_exe: PathBuf,
    id: Option<String>,
) -> Reply<Vec<runtimes::Status>> {
    let state = state.inner().clone();
    async_runtime::spawn_blocking(move || {
        reply(runtime_operation(&state, &vicecry_exe, |root| {
            platform::validate_runtime(&vicecry_exe)?;
            runtimes::install(&app, root, id.as_deref())
        }))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn import_runtime(
    app: AppHandle,
    state: State<'_, Launcher>,
    vicecry_exe: PathBuf,
    id: String,
    files: Vec<PathBuf>,
) -> Reply<Vec<runtimes::Status>> {
    let state = state.inner().clone();
    async_runtime::spawn_blocking(move || {
        reply(runtime_operation(&state, &vicecry_exe, |root| {
            platform::validate_runtime(&vicecry_exe)?;
            runtimes::import(&app, root, &id, &files)
        }))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn check_update(state: State<'_, Launcher>) -> Reply<updater::UpdateInfo> {
    platform::authorize_update()?;
    let base = state.base.clone();
    async_runtime::spawn_blocking(move || {
        let mut info = reply(updater::check())?;
        updater::apply_installed_version(&mut info, &base);
        Ok(info)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn previous_releases() -> Reply<Vec<updater::UpdateInfo>> {
    platform::authorize_update()?;
    async_runtime::spawn_blocking(|| reply(updater::previous_releases()))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn install_update(
    app: AppHandle,
    state: State<'_, Launcher>,
    vicecry_exe: PathBuf,
    version: Option<String>,
) -> Reply<updater::UpdateInfo> {
    platform::authorize_update()?;
    let state = state.inner().clone();
    async_runtime::spawn_blocking(move || {
        reply(freeze_for_update(&state, || {
            updater::install_and_restart(&app, &state.base, &vicecry_exe, version.as_deref())
        }))
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Community links the launcher may open. Only these fixed URLs are accepted.
const COMMUNITY_LINKS: &[(&str, &str)] = &[
    ("project", "https://github.com/maximjames80-cell/ViceCry"),
    ("sdk-license", "https://learn.microsoft.com/legal/windows-sdk/license"),
    ("releases", "https://github.com/maximjames80-cell/ViceCry/releases"),
    ("report-issue", diagnostics::ISSUE_URL),
    ("larpcity-releases", "https://github.com/larpcity/larp/releases"),
    ("nvidia-driver", "https://www.nvidia.com/en-us/geforce/drivers/"),
];

/// The folder `vicecry.exe` runs from (its runtimes, the MFG ini), or the
/// launcher's own folder when vicecry.exe is not chosen yet.
fn runtime_root(state: &Launcher, config: &Config) -> PathBuf {
    process::runtime_dir(&config.paths.vicecry_exe).unwrap_or_else(|_| state.base.clone())
}

// The NVIDIA check runs the nvprofile command, which can save driver settings.
// This automatic startup task must not reserve Play's operation lock.
fn guarded_pc_checks<T>(state: &Launcher, check: impl FnOnce() -> T) -> Reply<T> {
    let _checks = state.pc_checks.lock().unwrap();
    drop(settings_write(&state.settings_io)?);
    Ok(check())
}

#[tauri::command]
async fn pc_checks(state: State<'_, Launcher>, config: Config, console: String, texture: String) -> Reply<Vec<pcsetup::Check>> {
    let state = state.inner().clone();
    async_runtime::spawn_blocking(move || {
        guarded_pc_checks(&state, || {
            let root = runtime_root(&state, &config);
            pcsetup::run_checks(&config, &root, &console, &texture)
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn pc_fix(state: State<'_, Launcher>, config: Config, id: String) -> Reply<String> {
    let state = state.inner().clone();
    async_runtime::spawn_blocking(move || {
        let (_operation, settings) =
            begin_operation(&state, "Another launcher operation is in progress")?;
        drop(settings);
        let root = runtime_root(&state, &config);
        reply(pcsetup::apply(&id, &config, &root))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn pc_tuning_state(config: Config) -> Reply<pctuning::TuningState> {
    let result = async_runtime::spawn_blocking(move || pctuning::state(&config))
        .await
        .map_err(|error| error.to_string())?;
    Ok(result)
}

#[tauri::command]
async fn pc_tuning_restore(config: Config) -> Reply<Vec<String>> {
    let result = async_runtime::spawn_blocking(move || pctuning::restore(&config))
        .await
        .map_err(|error| error.to_string())?;
    reply(result)
}

#[tauri::command]
async fn pc_tuning_processes() -> Reply<Vec<pctuning::TuneProcess>> {
    let result = async_runtime::spawn_blocking(pctuning::candidates)
        .await
        .map_err(|error| error.to_string())?;
    Ok(result)
}

#[tauri::command]
async fn find_saves(data_dir: PathBuf, extra: Option<PathBuf>) -> Vec<pcsetup::SaveSource> {
    async_runtime::spawn_blocking(move || pcsetup::find_saves(&data_dir, extra.as_deref()))
        .await
        .unwrap_or_default()
}

#[tauri::command]
async fn open_link(name: String) -> Reply<()> {
    async_runtime::spawn_blocking(move || {
        reply((|| {
            let url = COMMUNITY_LINKS
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, url)| *url)
                .context("Unknown link")?;
            platform::open(url.as_ref())
        })())
    })
    .await
    .map_err(|error| error.to_string())?
}

async fn mods_command<T, F>(state: State<'_, Launcher>, change: F) -> Reply<T>
where
    T: Send + 'static,
    F: FnOnce(&Launcher) -> Reply<T> + Send + 'static,
{
    let state = state.inner().clone();
    async_runtime::spawn_blocking(move || change(&state))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn list_mods(config: Config) -> mods::ModList {
    async_runtime::spawn_blocking(move || mods::list(&config))
        .await
        .unwrap_or_default()
}

// Serialize changes with Play, shader preparation, save imports and updates.
fn change_mod<T>(state: &Launcher, change: impl FnOnce() -> Result<T>) -> Reply<T> {
    let (_operation, _settings) =
        begin_operation(state, "Another launcher operation is in progress")?;
    if state.runner.busy() {
        return Err("Stop the current operation before changing mods.".into());
    }
    reply(change())
}

#[tauri::command]
async fn check_mods_dir(config: Config, path: PathBuf) -> Reply<PathBuf> {
    async_runtime::spawn_blocking(move || reply(mods::validate_extra_dir(&config, &path)))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn toggle_mod(state: State<'_, Launcher>, config: Config, path: PathBuf, enabled: bool) -> Reply<PathBuf> {
    mods_command(state, move |launcher| {
        change_mod(launcher, || mods::set_enabled(&config, &path, enabled))
    })
    .await
}

#[tauri::command]
async fn toggle_vise(state: State<'_, Launcher>, config: Config, enabled: bool) -> Reply<()> {
    mods_command(state, move |launcher| {
        change_mod(launcher, || mods::set_vise_enabled(&config, enabled))
    })
    .await
}

#[tauri::command]
async fn toggle_vise_item(state: State<'_, Launcher>, config: Config, kind: String, name: String, enabled: bool) -> Reply<()> {
    mods_command(state, move |launcher| {
        change_mod(launcher, || mods::set_vise_item_enabled(&config, &kind, &name, enabled))
    })
    .await
}

#[tauri::command]
async fn open_mods_folder(state: State<'_, Launcher>, config: Config, kind: String) -> Reply<()> {
    mods_command(state, move |launcher| {
        let dir = {
            let _settings = settings_write(&launcher.settings_io)?;
            reply(mods::open_target(&config, &kind))? // May create the folder.
        };
        reply(open_directory(&dir))
    })
    .await
}

fn open_directory(path: &Path) -> Result<()> {
    platform::open(path.as_os_str())
}

#[tauri::command]
async fn open_logs(state: State<'_, Launcher>) -> Reply<()> {
    settings_command(state, move |launcher| {
        let logs = launcher.base.join("logs");
        if !logs.is_dir() {
            let _settings = settings_write(&launcher.settings_io)?;
            reply(fs::create_dir_all(&logs).context("Creating the logs folder"))?;
        }
        reply(open_directory(&logs))
    })
    .await
}

fn open_cache_dir(path: &Path) -> Reply<()> {
    reply((|| {
        validate_path("cacheDir", &path)?;
        ensure!(path.is_dir(), "The cache folder does not exist yet. Prepare shaders first.");
        open_directory(&path)
    })())
}

#[tauri::command]
async fn open_cache(path: PathBuf) -> Reply<()> {
    async_runtime::spawn_blocking(move || open_cache_dir(&path))
        .await
        .map_err(|error| error.to_string())?
}

#[test]
fn open_cache_rejects_missing_or_relative_paths_without_creating_them() {
    let temp = tempfile::tempdir().unwrap();
    let missing = temp.path().join("missing");
    assert!(open_cache_dir(&missing).is_err());
    assert!(!missing.exists());
    assert!(open_cache_dir(&PathBuf::from(".")).is_err());
}

/// The build's identity (`build.rs`), kept in the executable as
/// `VICECRY-BUILD-ID:<id>;` for scripts/build-release.ps1 to check.
#[used]
static BUILD_ID: &str = concat!("VICECRY-BUILD-ID:", env!("VICECRY_BUILD_ID"), ";");

fn startup_failure(app: &AppHandle, error: anyhow::Error) {
    platform::close_presplash();
    let message = format!("{error:#}");
    eprintln!("{message}");
    platform::startup_error(app, message);
}

/// The webview intro splash has painted (one real frame); retire the native
/// pre-splash window so the HTML intro takes over seamlessly. Fire-and-forget:
/// it must never delay or block the interface on either side.
#[tauri::command]
async fn splash_takeover() -> Reply<()> {
    platform::close_presplash();
    Ok(())
}

fn setup_launcher(app: &AppHandle) -> Result<()> {
    let base = platform::base_dir(&shortcut::launcher_path(app)?, || Ok(app.path().app_config_dir()?))?;
    app.manage(Launcher::new(base.clone()));
    instance::enter(app)?;
    let play = std::env::args_os().nth(1).is_some_and(|arg| arg == quick_play::ARG);
    // Paint first, clean up later: the window and its splash show while the
    // version stamp and stale-binary housekeeping run on a side thread,
    // instead of delaying the first frame. Both only affect later runs, so
    // racing them against bootstrap is harmless (bootstrap falls back to the
    // compiled version until the stamp lands).
    let started = quick_play::start(app, play);
    std::thread::spawn(move || {
        updater::write_version_stamp(&base);
        if platform::UPDATES {
            updater::cleanup_old_launcher();
        }
    });
    started
}

fn main() {
    #[cfg(all(target_os = "linux", not(test)))]
    if platform::lease::monitor_requested() {
        platform::lease::monitor().expect("Monitoring the runner lease");
        return;
    }
    // Keep the release identity in stripped ELF binaries under linker GC.
    #[cfg(target_os = "linux")]
    std::hint::black_box(concat!(
        "VICECRY-SOURCE:", env!("VICECRY_SOURCE_COMMIT"), ":", env!("CARGO_PKG_VERSION"), ";"
    ));
    std::hint::black_box(BUILD_ID);
    // Record-time first paint: show the native pre-splash BEFORE the webview
    // exists (WebView2 init is the slowest part of a cold start). A quick-play
    // start stays hidden, so no pre-splash there. The frontend retires it via
    // the splash_takeover command once the HTML intro is on screen.
    let play_start = std::env::args_os().nth(1).is_some_and(|arg| arg == quick_play::ARG);
    platform::show_presplash(play_start);
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            if let Err(error) = setup_launcher(app.handle()) {
                startup_failure(app.handle(), error);
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event
                && (window.state::<Launcher>().runner.busy() || !updater::begin_close())
            {
                api.prevent_close();
            }
            window_state::event(window, event);
        })
        .invoke_handler(tauri::generate_handler![
            bootstrap,
            splash_takeover,
            platform::check_setup,
            platform::install_compiler_ipc,
            platform::import_launcher_settings,
            hardware_info,
            check_path,
            first_run::inspect_game_dir,
            save_config,
            shortcut::create_desktop_shortcut,
            shortcut::remove_desktop_shortcut,
            load_settings,
            save_settings,
            load_bindings,
            save_bindings,
            reset_bindings,
            start_process,
            stop_process,
            diagnostics::build_diagnostics,
            runtime_status,
            runtimes::open_runtime_folder,
            first_run::resolve_game_path,
            install_runtimes,
            import_runtime,
            check_update,
            previous_releases,
            install_update,
            open_logs,
            open_cache,
            list_mods,
            check_mods_dir,
            toggle_mod,
            open_mods_folder,
            toggle_vise,
            toggle_vise_item,
            open_link,
            pc_checks,
            pc_fix,
            pc_tuning_state,
            pc_tuning_restore,
            pc_tuning_processes,
            find_saves,
            save_import::commands::import_saves,
            save_import::commands::current_saves,
            save_import::commands::list_save_backups,
            save_import::commands::backup_saves,
            save_import::commands::restore_saves,
            save_import::commands::preview_save_import,
            save_import::commands::import_save_slots,
            save_import::commands::open_saves_folder,
        ])
        .run(tauri::generate_context!())
        .expect("VICECRY Launcher failed to start");
}

// Preserve existing installations without selecting a developer-specific drive
// on a new player's PC just because a folder happens to exist there.
#[cfg(any(windows, test))]
fn use_legacy_directory(dir: &Path, debug: bool) -> bool {
    dir.join("launcher-config.json").is_file() || (debug && dir.parent().is_some_and(Path::is_dir))
}

#[test]
fn release_only_reuses_an_existing_legacy_configuration() {
    let tmp = tempfile::tempdir().unwrap();
    let old = tmp.path().join("vicecry-launcher");
    assert!(use_legacy_directory(&old, true));
    assert!(!use_legacy_directory(&old, false));
    fs::create_dir(&old).unwrap();
    assert!(!use_legacy_directory(&old, false));
    fs::write(old.join("launcher-config.json"), b"{}").unwrap();
    assert!(use_legacy_directory(&old, false));
}

fn portable_directory(dir: &Path) -> bool {
    dir.join("launcher-config.json").is_file() || dir.join("vicecry-portable.txt").is_file()
}

#[test]
fn portable_mode_accepts_a_marker_or_an_existing_configuration() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    assert!(!portable_directory(dir));
    let marker = dir.join("vicecry-portable.txt");
    fs::write(&marker, b"").unwrap();
    assert!(portable_directory(dir));
    assert!(!dir.join("launcher-config.json").exists());
    fs::remove_file(&marker).unwrap();
    fs::create_dir(&marker).unwrap();
    assert!(!portable_directory(dir));
    fs::write(dir.join("launcher-config.json"), b"{}").unwrap();
    assert!(portable_directory(dir));
}
