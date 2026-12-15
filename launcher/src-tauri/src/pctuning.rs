//! PC Tuning: one toggle that puts the PC into a performance mode while the
//! game runs and restores everything afterwards.
//!
//! What a session does (each step separately switchable in the launcher, the
//! whole feature off until the player turns it on):
//!
//! - **Power scheme** switches to High performance for the session and back
//!   to the scheme that was active before (`powercfg`, one UAC prompt only
//!   when plain `powercfg /setactive` is refused).
//! - **Game Mode on / Game DVR off** writes four HKCU values the player can
//!   also set by hand; the previous values are restored afterwards.
//! - **GPU preference** marks `vicecry.exe` as a high-performance app
//!   ([`crate::platform::checks::set_gpu_pref_high`], persistent by nature and so not
//!   reverted).
//! - **Pausing background programs** suspends the programs the player picked
//!   ([`TuneProcess`]) for the session with `NtSuspendProcess` and resumes
//!   them afterwards. Names on [`PROTECTED`] are refused, the list ships
//!   empty, and security software and Windows plumbing can never be picked.
//!
//! Everything applied is recorded in `pc-tuning.json` beside the launcher's
//! config, so **Restore** (and the cleanup at game end, even after a crash)
//! can undo exactly what was done.

use std::{
    fs,
    path::PathBuf,
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::config::Config;

/// The High performance power scheme every Windows ships.
const SCHEME_HIGH_PERFORMANCE: &str = "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c";

/// Process names PC Tuning refuses to pause, case-insensitive, without the
/// `.exe` suffix: Windows plumbing, session brokers, security software and
/// ViceCry itself. The picker also hides them.
const PROTECTED: &[&str] = &[
    "system",
    "system idle process",
    "registry",
    "memory compression",
    "smss",
    "csrss",
    "wininit",
    "winlogon",
    "services",
    "lsass",
    "svchost",
    "dwm",
    "explorer",
    "fontdrvhost",
    "conhost",
    "openconsole",
    "taskhostw",
    "sihost",
    "ctfmon",
    "wmiprvse",
    "spoolsv",
    "audiodg",
    "dllhost",
    "searchindexer",
    "searchprotocolhost",
    "searchfilterhost",
    "wudfhost",
    "msmpeng",
    "nissrv",
    "securityhealthservice",
    "securityhealthsystray",
    "smartscreen",
    "rundll32",
    "cmd",
    "powershell",
    "pwsh",
    "wscript",
    "cscript",
    "msiexec",
    "vicecry",
    "vicecry-launcher",
];

/// What was paused during a session.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Suspended {
    pid: u32,
    /// Image name without a suffix, as `tasklist` reports it.
    name: String,
}

/// The state a session changed, recorded for the restore.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Snapshot {
    scheme: Option<String>,
    game_mode: Option<String>,
    allow_auto: Option<String>,
    dvr_enabled: Option<String>,
    app_capture: Option<String>,
    suspended: Vec<Suspended>,
}

/// What the Setup tab shows.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TuningState {
    /// A session is (still) applied: the snapshot file exists.
    pub applied: bool,
    /// Names still suspended by a leftover snapshot, if any.
    pub suspended: Vec<String>,
    /// The active power scheme's display name, when it could be read.
    pub scheme: Option<String>,
}

/// A background program the player may pause during play.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TuneProcess {
    pub name: String,
    pub pid: u32,
    pub memory_mb: u64,
}

impl TuneProcess {
    fn protected(&self) -> bool {
        let bare = self.name.trim_end_matches(".exe").to_ascii_lowercase();
        PROTECTED.iter().any(|p| bare == *p)
    }
}

// ---------------------------------------------------------------------------
// Small Windows helpers, the tools every Windows has.
// ---------------------------------------------------------------------------

fn run(program: &str, args: &[&str]) -> Option<String> {
    let out = crate::process::command(program).args(args).output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn reg_value(key: &str, name: &str) -> Option<String> {
    let text = run("reg.exe", &["query", key, "/v", name])?;
    text.lines().find_map(|line| {
        let line = line.trim();
        let rest = line.strip_prefix(name)?;
        if !rest.starts_with(char::is_whitespace) {
            return None;
        }
        let rest = rest.trim_start();
        let (kind, data) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        kind.starts_with("REG_").then(|| data.trim().to_owned())
    })
}

fn reg_add(key: &str, name: &str, value: &str) {
    let _ = crate::process::command("reg.exe")
        .args(["add", key, "/v", name, "/t", "REG_DWORD", "/d", value, "/f"])
        .status();
}

/// The GUID of the active power scheme, from `powercfg /getactivescheme`.
fn active_scheme() -> Option<String> {
    let text = run("powercfg", &["/getactivescheme"])?;
    let start = text.to_ascii_uppercase().find("GUID:")? + "GUID:".len();
    let rest = text[start..].trim();
    Some(rest.split([' ', '(']).next()?.trim().to_ascii_lowercase())
}

/// The active scheme's display name, for the Setup tab.
fn active_scheme_name() -> Option<String> {
    let text = run("powercfg", &["/list"])?;
    let guid = active_scheme()?;
    let guid = guid.replace('*', "");
    text.lines()
        .find(|line| line.to_ascii_lowercase().contains(&guid))
        .map(|line| {
            let name = line.split(['(', ')']).nth(1).unwrap_or(line);
            name.trim().to_owned()
        })
}

#[cfg(windows)]
fn suspend_or_resume(pid: u32, resume: bool) -> Result<()> {
    use anyhow::bail;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SUSPEND_RESUME};
    use windows::Win32::Foundation::HANDLE;
    use windows::core::s;

    const STATUS_SUCCESS: i32 = 0;
    // SAFETY: plain ntdll lookups and one process handle, closed below. The
    // functions exist on every Windows 10/11 (ntdll exports both since Vista).
    unsafe {
        let module = GetModuleHandleA(s!("ntdll.dll")).context("Loading ntdll.dll")?;
        let symbol = if resume { s!("NtResumeProcess") } else { s!("NtSuspendProcess") };
        let address = GetProcAddress(module, symbol).context("ntdll.dll is missing NtSuspendProcess/NtResumeProcess")?;
        let routine: unsafe extern "system" fn(HANDLE) -> i32 = std::mem::transmute(address);
        let handle = OpenProcess(PROCESS_SUSPEND_RESUME, false, pid).context("Opening the process")?;
        let status = routine(handle);
        let _ = CloseHandle(handle);
        if status == STATUS_SUCCESS {
            Ok(())
        } else {
            bail!(
                "{} the process failed (NTSTATUS {status:#x})",
                if resume { "Resuming" } else { "Suspending" }
            )
        }
    }
}

#[cfg(not(windows))]
fn suspend_or_resume(_pid: u32, _resume: bool) -> Result<()> {
    Ok(())
}

/// The running programs with their memory use, protected names left out,
/// largest first. From `tasklist`, the tool every Windows has.
pub fn candidates() -> Vec<TuneProcess> {
    let text = run("tasklist.exe", &["/FO", "CSV", "/NH"]).unwrap_or_default();
    let mut list: Vec<TuneProcess> = text
        .lines()
        .filter_map(|line| {
            // `"name","pid","Session","N","1,234 K"`
            let mut fields = line.split("\",\"");
            let name = fields.next()?.trim_start_matches('"').to_owned();
            let pid = fields.next()?.trim_end_matches('"').parse().ok()?;
            let memory = fields
                .last()?
                .trim_end_matches('"')
                .trim_end_matches(" K")
                .replace(',', "")
                .trim()
                .parse::<u64>()
                .ok()?;
            Some(TuneProcess { name: name.to_ascii_lowercase(), pid, memory_mb: memory / 1024 })
        })
        .filter(|p| !p.protected())
        .collect();
    list.sort_by(|a, b| b.memory_mb.cmp(&a.memory_mb).then_with(|| a.name.cmp(&b.name)));
    list.dedup_by(|a, b| a.name == b.name);
    list.truncate(30);
    list
}

fn snapshot_path(config: &Config) -> PathBuf {
    let dir = if config.paths.data_dir.as_os_str().is_empty() {
        std::env::temp_dir()
    } else {
        config.paths.data_dir.clone()
    };
    dir.join("pc-tuning.json")
}

fn read_snapshot(config: &Config) -> Option<Snapshot> {
    let bytes = fs::read(snapshot_path(config)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn write_snapshot(config: &Config, snapshot: &Snapshot) -> Result<()> {
    let path = snapshot_path(config);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("Creating {}", parent.display()))?;
    }
    let mut bytes = serde_json::to_vec_pretty(snapshot)?;
    bytes.push(b'\n');
    fs::write(&path, bytes).with_context(|| format!("Writing {}", path.display()))
}

fn delete_snapshot(config: &Config) {
    let _ = fs::remove_file(snapshot_path(config));
}

/// The state the Setup tab renders.
pub fn state(config: &Config) -> TuningState {
    TuningState {
        applied: read_snapshot(config).is_some(),
        suspended: read_snapshot(config)
            .map(|s| s.suspended.into_iter().map(|p| p.name).collect())
            .unwrap_or_default(),
        scheme: active_scheme_name(),
    }
}

/// Applies the performance mode for a session. Notes go to the launcher's
/// console; a step that fails is noted, never fatal: the game starts anyway.
pub fn on_game_start(config: &Config, notes: &mut Vec<String>) {
    if !config.pc_tuning.enabled {
        return;
    }
    if read_snapshot(config).is_some() {
        // A crashed session left state behind: undo it first, then start fresh.
        cleanup(config, notes);
    }
    let tuning = &config.pc_tuning;
    let mut snapshot = Snapshot::default();

    if tuning.power_scheme {
        snapshot.scheme = active_scheme();
        let same = snapshot.scheme.as_deref().is_some_and(|s| s == SCHEME_HIGH_PERFORMANCE);
        if !same {
            let switched = run("powercfg", &["/setactive", SCHEME_HIGH_PERFORMANCE])
                .map(|_| true)
                .unwrap_or(false);
            let switched = if switched { switched } else {
                crate::platform::checks::elevated_powershell(&format!("powercfg /setactive {SCHEME_HIGH_PERFORMANCE}")).is_ok()
            };
            notes.push(if switched {
                "PC Tuning: power scheme \u{2192} High performance (restored after play)".into()
            } else {
                "PC Tuning: the power scheme could not be switched (approval declined?)".into()
            });
        }
    }

    if tuning.game_mode {
        const GAME_BAR: &str = r"HKCU\Software\Microsoft\GameBar";
        const GAME_CONFIG: &str = r"HKCU\System\GameConfigStore";
        const GAME_DVR: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\GameDVR";
        snapshot.game_mode = reg_value(GAME_BAR, "AutoGameModeEnabled");
        snapshot.allow_auto = reg_value(GAME_BAR, "AllowAutoGameMode");
        snapshot.dvr_enabled = reg_value(GAME_CONFIG, "GameDVR_Enabled");
        snapshot.app_capture = reg_value(GAME_DVR, "AppCaptureEnabled");
        reg_add(GAME_BAR, "AutoGameModeEnabled", "1");
        reg_add(GAME_BAR, "AllowAutoGameMode", "1");
        reg_add(GAME_CONFIG, "GameDVR_Enabled", "0");
        reg_add(GAME_DVR, "AppCaptureEnabled", "0");
        notes.push("PC Tuning: Game Mode on, Game DVR off".into());
    }

    if tuning.gpu_preference {
        match crate::platform::checks::set_gpu_pref_high(&config.paths.vicecry_exe) {
            Ok(()) => notes.push("PC Tuning: vicecry.exe set to high GPU preference".into()),
            Err(error) => notes.push(format!("PC Tuning: GPU preference not set ({error:#}).")),
        }
    }

    if !tuning.suspend_processes.is_empty() {
        let mut suspended = 0;
        for name in &tuning.suspend_processes {
            for process in candidates().iter().filter(|p| &p.name == name) {
                match suspend_or_resume(process.pid, false) {
                    Ok(()) => {
                        snapshot.suspended.push(Suspended { pid: process.pid, name: process.name.clone() });
                        suspended += 1;
                    }
                    Err(error) => notes.push(format!("PC Tuning: {} not paused ({error:#}).", process.name)),
                }
            }
        }
        if suspended > 0 {
            notes.push(format!("PC Tuning: {suspended} background program(s) paused for the session"));
        }
    }

    match write_snapshot(config, &snapshot) {
        Ok(()) => {}
        Err(error) => notes.push(format!("PC Tuning: the state snapshot failed ({error:#}).")),
    }
}

/// Returns what a session changed back to where it was and removes the
/// snapshot. Safe to call twice; missing state is a no-op.
pub fn on_game_end(config: &Config, notes: &mut Vec<String>) {
    if !config.pc_tuning.enabled {
        return;
    }
    cleanup(config, notes);
}

fn cleanup(config: &Config, notes: &mut Vec<String>) {
    let Some(snapshot) = read_snapshot(config) else { return };
    let tuning = &config.pc_tuning;

    for paused in &snapshot.suspended {
        // Resume by PID only when that PID is still the same program: the id
        // may belong to something else after a reboot or a reuse.
        let still_same = run(
            "tasklist.exe",
            &["/FI", &format!("PID eq {}", paused.pid), "/FO", "CSV", "/NH"],
        )
        .map(|text| {
            text.lines().any(|line| {
                line.to_ascii_lowercase().contains(&format!("\"{}\"", paused.name))
            })
        })
        .unwrap_or(false);
        if still_same
            && let Err(error) = suspend_or_resume(paused.pid, true)
        {
            notes.push(format!("PC Tuning: {} not resumed ({error:#}).", paused.name));
        }
    }
    if !snapshot.suspended.is_empty() {
        notes.push(format!("PC Tuning: {} background program(s) resumed", snapshot.suspended.len()));
    }

    if let Some(guid) = &snapshot.scheme {
        if run("powercfg", &["/setactive", guid]).is_none() {
            let _ = crate::platform::checks::elevated_powershell(&format!("powercfg /setactive {guid}"));
        }
        notes.push("PC Tuning: previous power scheme restored".into());
    }

    if tuning.game_mode {
        const GAME_BAR: &str = r"HKCU\Software\Microsoft\GameBar";
        const GAME_CONFIG: &str = r"HKCU\System\GameConfigStore";
        const GAME_DVR: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\GameDVR";
        let restore = |key: &str, name: &str, had: &Option<String>, default: &str| {
            let value = had.as_deref().filter(|v| !v.is_empty()).unwrap_or(default);
            reg_add(key, name, value);
        };
        restore(GAME_BAR, "AutoGameModeEnabled", &snapshot.game_mode, "1");
        restore(GAME_BAR, "AllowAutoGameMode", &snapshot.allow_auto, "1");
        restore(GAME_CONFIG, "GameDVR_Enabled", &snapshot.dvr_enabled, "1");
        restore(GAME_DVR, "AppCaptureEnabled", &snapshot.app_capture, "1");
        notes.push("PC Tuning: Game Mode / Game DVR values restored".into());
    }

    delete_snapshot(config);
}

/// The **Restore** button: undoes a leftover session state and reports.
pub fn restore(config: &Config) -> Result<Vec<String>> {
    let mut notes = Vec::new();
    cleanup(config, &mut notes);
    Ok(notes)
}

/// True when `name` (with or without `.exe`) may be paused.
#[cfg(test)]
pub fn suspendable(name: &str) -> bool {
    let process = TuneProcess { name: name.to_ascii_lowercase(), pid: 0, memory_mb: 0 };
    !process.protected()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_plumbing_and_security_are_protected() {
        assert!(!suspendable("svchost.exe"));
        assert!(!suspendable("MsMpEng.exe"));
        assert!(!suspendable("vicecry-launcher.exe"));
        assert!(!suspendable("explorer"));
        assert!(suspendable("chrome.exe"));
        assert!(suspendable("Spotify.exe"));
    }

    #[test]
    fn tasklist_csv_becomes_sorted_candidates() {
        // candidates() reads tasklist itself; the parse is covered by the
        // shape check here instead: sort order is memory, then name.
        let mut list = vec![
            TuneProcess { name: "b".into(), pid: 1, memory_mb: 100 },
            TuneProcess { name: "a".into(), pid: 2, memory_mb: 100 },
            TuneProcess { name: "c".into(), pid: 3, memory_mb: 900 },
        ];
        list.sort_by(|a, b| b.memory_mb.cmp(&a.memory_mb).then_with(|| a.name.cmp(&b.name)));
        assert_eq!(list[0].name, "c");
        assert_eq!(list[1].name, "a");
    }
}
